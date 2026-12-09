use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use rayon::prelude::*;

const MAX_CLUSTER_FILES: usize = 65_536;
const MIN_SAMPLE_BYTES: u64 = 64;
const GRAM_SAMPLE_BYTES: usize = 16 * 1024;
const SIMHASH_SAMPLE_BYTES: usize = 8 * 1024;
const MAX_GRAMS: usize = 32;
const ANCHORS_PER_FILE: usize = 8;
const BUCKET_CAP: usize = 64;
const MAX_SCORED_CANDIDATES: usize = 128;
const SIMHASH_LINK_THRESHOLD: u32 = 14;
const MAX_RECENT_WINDOW_FILES: usize = 4;

#[derive(Clone, Copy)]
pub(crate) struct FileReuseSignature {
    simhash: u64,
    head_grams: [u32; MAX_GRAMS],
    head_len: u8,
    tail_grams: [u32; MAX_GRAMS],
    tail_len: u8,
    file_len: u64,
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn feed_simhash_window(data: &[u8], counts: &mut [u32; 64], total_shingles: &mut u32) {
    let mut i = 0usize;
    while i + 4 <= data.len() {
        let w = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        let h = splitmix64(u64::from(w));
        for (bit, cnt) in counts.iter_mut().enumerate() {
            *cnt += ((h >> bit) & 1) as u32;
        }
        *total_shingles += 1;
        i += 2;
    }
}

fn sample_min_grams(data: &[u8]) -> ([u32; MAX_GRAMS], u8) {
    let mut out = [0u32; MAX_GRAMS];
    if data.len() < 8 {
        return (out, 0);
    }
    let mut hashes = Vec::with_capacity((data.len() / 4).min(4096));
    let mut i = 0usize;
    while i + 8 <= data.len() {
        let w = u64::from_le_bytes(data[i..i + 8].try_into().unwrap());
        let h = splitmix64(w);
        let h32 = ((h ^ (h >> 32)) as u32) | 1;
        hashes.push(h32);
        i += 4;
    }
    if hashes.is_empty() {
        return (out, 0);
    }
    hashes.sort_unstable();
    hashes.dedup();
    let count = hashes.len().min(MAX_GRAMS);
    out[..count].copy_from_slice(&hashes[..count]);
    (out, count as u8)
}

#[cfg(test)]
pub(crate) fn compute_content_simhash(path: &Path, file_len: u64) -> Option<u64> {
    if file_len < 128 {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let head_len = (file_len as usize).min(SIMHASH_SAMPLE_BYTES);
    let mut buf = vec![0u8; head_len];
    if file.read_exact(&mut buf).is_err() {
        return None;
    }

    let mut counts = [0u32; 64];
    let mut total_shingles = 0u32;
    feed_simhash_window(&buf, &mut counts, &mut total_shingles);

    if file_len > 16 * 1024 {
        let mut tail = [0u8; SIMHASH_SAMPLE_BYTES];
        if file
            .seek(SeekFrom::Start(file_len - SIMHASH_SAMPLE_BYTES as u64))
            .is_ok()
            && file.read_exact(&mut tail).is_ok()
        {
            feed_simhash_window(&tail, &mut counts, &mut total_shingles);
        }
    }

    if total_shingles == 0 {
        return None;
    }
    let mut simhash = 0u64;
    for (bit, &cnt) in counts.iter().enumerate() {
        if cnt.saturating_mul(2) >= total_shingles {
            simhash |= 1u64 << bit;
        }
    }
    Some(simhash)
}

fn compute_file_reuse_signature(path: &Path, file_len: u64) -> Option<FileReuseSignature> {
    if file_len < MIN_SAMPLE_BYTES {
        return None;
    }
    let mut file = File::open(path).ok()?;

    let head_read_len = (file_len as usize).min(GRAM_SAMPLE_BYTES);
    let mut head_buf = vec![0u8; head_read_len];
    file.read_exact(&mut head_buf).ok()?;

    let mut counts = [0u32; 64];
    let mut total_shingles = 0u32;
    let simhash_head_end = head_read_len.min(SIMHASH_SAMPLE_BYTES);
    feed_simhash_window(
        &head_buf[..simhash_head_end],
        &mut counts,
        &mut total_shingles,
    );

    let (head_grams, head_len) = sample_min_grams(&head_buf);
    let (tail_grams, tail_len) = if file_len <= GRAM_SAMPLE_BYTES as u64 {
        if file_len > SIMHASH_SAMPLE_BYTES as u64 {
            let tail_start = head_read_len - SIMHASH_SAMPLE_BYTES;
            feed_simhash_window(&head_buf[tail_start..], &mut counts, &mut total_shingles);
        }
        let tail_slice = if head_buf.len() > SIMHASH_SAMPLE_BYTES {
            &head_buf[head_buf.len() - SIMHASH_SAMPLE_BYTES..]
        } else {
            &head_buf[..]
        };
        sample_min_grams(tail_slice)
    } else {
        let tail_start = file_len - GRAM_SAMPLE_BYTES as u64;
        let mut tail_buf = vec![0u8; GRAM_SAMPLE_BYTES];
        if file.seek(SeekFrom::Start(tail_start)).is_ok() && file.read_exact(&mut tail_buf).is_ok()
        {
            let tail_sim_start = GRAM_SAMPLE_BYTES - SIMHASH_SAMPLE_BYTES;
            feed_simhash_window(
                &tail_buf[tail_sim_start..],
                &mut counts,
                &mut total_shingles,
            );
            sample_min_grams(&tail_buf)
        } else {
            ([0u32; MAX_GRAMS], 0)
        }
    };

    if total_shingles == 0 {
        return None;
    }
    let mut simhash = 0u64;
    for (bit, &cnt) in counts.iter().enumerate() {
        if cnt.saturating_mul(2) >= total_shingles {
            simhash |= 1u64 << bit;
        }
    }

    Some(FileReuseSignature {
        simhash,
        head_grams,
        head_len,
        tail_grams,
        tail_len,
        file_len,
    })
}

#[inline]
fn count_sorted_intersection(a: &[u32], b: &[u32]) -> u32 {
    let mut i = 0usize;
    let mut j = 0usize;
    let mut hits = 0u32;
    while i < a.len() && j < b.len() {
        let va = a[i];
        let vb = b[j];
        if va == vb {
            hits += 1;
            i += 1;
            j += 1;
        } else if va < vb {
            i += 1;
        } else {
            j += 1;
        }
    }
    hits
}

/// Clusters files in place using 4-band Multi-Index Hashing + directed tail->head dictionary overlap
/// scoring so files that share content sit adjacent inside the same solid compression window.
pub(crate) fn cluster_files_for_solid_reuse<T, P, L>(
    slice: &mut [T],
    dict_window_bytes: u64,
    path_of: P,
    len_of: L,
) where
    T: Sync,
    P: Fn(&T) -> &Path + Sync,
    L: Fn(&T) -> u64 + Sync,
{
    let n = slice.len();
    if n < 4 || n > MAX_CLUSTER_FILES {
        return;
    }

    let sigs: Vec<Option<FileReuseSignature>> = slice
        .par_iter()
        .map(|item| compute_file_reuse_signature(path_of(item), len_of(item)))
        .collect();

    cluster_slice_with_signatures(slice, &sigs, dict_window_bytes);
}

fn cluster_slice_with_signatures<T>(
    slice: &mut [T],
    sigs: &[Option<FileReuseSignature>],
    dict_window_bytes: u64,
) {
    let n = slice.len();
    if n < 4 || sigs.len() != n {
        return;
    }

    let effective_window = dict_window_bytes.max(1024 * 1024);

    // 4-band 16-bit Multi-Index Hashing + exact tail->head anchor inverted index.
    let mut mih: [HashMap<u16, Vec<usize>>; 4] = std::array::from_fn(|_| HashMap::new());
    let mut head_anchors: HashMap<u32, Vec<usize>> = HashMap::new();

    for (idx, sig_opt) in sigs.iter().enumerate() {
        let Some(sig) = sig_opt else {
            continue;
        };
        for (band, table) in mih.iter_mut().enumerate() {
            let key = (sig.simhash >> (band * 16)) as u16;
            let bucket = table.entry(key).or_default();
            if bucket.len() < BUCKET_CAP {
                bucket.push(idx);
            }
        }
        let anchor_count = (sig.head_len as usize).min(ANCHORS_PER_FILE);
        for &gram in &sig.head_grams[..anchor_count] {
            let bucket = head_anchors.entry(gram).or_default();
            if bucket.len() < BUCKET_CAP {
                bucket.push(idx);
            }
        }
    }

    let mut visited = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let mut seen_epoch = vec![0u32; n];
    let mut epoch = 0u32;
    let mut candidates = Vec::with_capacity(MAX_SCORED_CANDIDATES);
    let mut recent: VecDeque<(usize, u64)> = VecDeque::with_capacity(MAX_RECENT_WINDOW_FILES);
    let mut next_fallback = 0usize;

    while order.len() < n {
        while next_fallback < n && visited[next_fallback] {
            next_fallback += 1;
        }
        if next_fallback >= n {
            break;
        }
        let mut cur = next_fallback;
        recent.clear();
        let mut recent_bytes = 0u64;

        loop {
            visited[cur] = true;
            order.push(cur);

            let Some(cur_sig) = sigs[cur] else {
                break;
            };

            while recent.len() >= MAX_RECENT_WINDOW_FILES
                || (!recent.is_empty()
                    && recent_bytes.saturating_add(cur_sig.file_len) > effective_window)
            {
                if let Some((_, evicted_len)) = recent.pop_front() {
                    recent_bytes = recent_bytes.saturating_sub(evicted_len);
                }
            }
            recent.push_back((cur, cur_sig.file_len));
            recent_bytes = recent_bytes.saturating_add(cur_sig.file_len);

            epoch = epoch.wrapping_add(1);
            if epoch == 0 {
                seen_epoch.fill(0);
                epoch = 1;
            }
            candidates.clear();

            let tail_anchors = (cur_sig.tail_len as usize).min(ANCHORS_PER_FILE);
            for &gram in &cur_sig.tail_grams[..tail_anchors] {
                if let Some(bucket) = head_anchors.get(&gram) {
                    for &cand in bucket {
                        if !visited[cand] && seen_epoch[cand] != epoch {
                            seen_epoch[cand] = epoch;
                            candidates.push(cand);
                            if candidates.len() >= MAX_SCORED_CANDIDATES {
                                break;
                            }
                        }
                    }
                }
                if candidates.len() >= MAX_SCORED_CANDIDATES {
                    break;
                }
            }

            if candidates.len() < MAX_SCORED_CANDIDATES {
                for (band, table) in mih.iter().enumerate() {
                    let key = (cur_sig.simhash >> (band * 16)) as u16;
                    if let Some(bucket) = table.get(&key) {
                        for &cand in bucket {
                            if !visited[cand] && seen_epoch[cand] != epoch {
                                seen_epoch[cand] = epoch;
                                candidates.push(cand);
                                if candidates.len() >= MAX_SCORED_CANDIDATES {
                                    break;
                                }
                            }
                        }
                    }
                    if candidates.len() >= MAX_SCORED_CANDIDATES {
                        break;
                    }
                }
            }

            let cur_tail = &cur_sig.tail_grams[..cur_sig.tail_len as usize];
            let mut best: Option<(u32, usize)> = None;
            for &cand in &candidates {
                let Some(cand_sig) = sigs[cand] else {
                    continue;
                };
                let cand_head = &cand_sig.head_grams[..cand_sig.head_len as usize];
                let direct_hits = count_sorted_intersection(cur_tail, cand_head);

                let mut window_hits = 0u32;
                for &(prev_idx, _) in &recent {
                    if prev_idx == cur {
                        continue;
                    }
                    if let Some(prev_sig) = sigs[prev_idx] {
                        let prev_tail = &prev_sig.tail_grams[..prev_sig.tail_len as usize];
                        let prev_head = &prev_sig.head_grams[..prev_sig.head_len as usize];
                        let hits = count_sorted_intersection(prev_tail, cand_head)
                            .max(count_sorted_intersection(prev_head, cand_head));
                        if hits > window_hits {
                            window_hits = hits;
                        }
                    }
                }

                let hamming = (cur_sig.simhash ^ cand_sig.simhash).count_ones();
                if direct_hits < 2 && window_hits < 3 && hamming > SIMHASH_LINK_THRESHOLD {
                    continue;
                }

                let simhash_bonus = if hamming <= SIMHASH_LINK_THRESHOLD {
                    16u32.saturating_sub(hamming)
                } else {
                    0
                };
                let score = direct_hits
                    .saturating_mul(6)
                    .saturating_add(window_hits.saturating_mul(3))
                    .saturating_add(simhash_bonus);

                let replace = match best {
                    None => true,
                    Some((best_score, best_idx)) => {
                        score > best_score || (score == best_score && cand < best_idx)
                    }
                };
                if replace {
                    best = Some((score, cand));
                }
            }

            if let Some((_, next_idx)) = best {
                cur = next_idx;
            } else {
                break;
            }
        }
    }

    // Apply permutation strictly in-place via cycle decomposition (no T::Clone needed).
    for i in 0..n {
        if order[i] == i {
            continue;
        }
        let mut cur = i;
        loop {
            let next = order[cur];
            order[cur] = cur;
            if next == i {
                break;
            }
            slice.swap(cur, next);
            cur = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn directed_overlap_places_tail_before_matching_head() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let shared_block: Vec<u8> = (0..260u32)
            .flat_map(|i| format!("SHARED_DICT_RECORD_KEY_{i:04}_ALPHA_OMEGA\n").into_bytes())
            .collect();
        let noise_a: Vec<u8> = (0..180u32)
            .flat_map(|i| format!("prefix_noise_aaa_{i:04}_end\n").into_bytes())
            .collect();
        let noise_b: Vec<u8> = (0..180u32)
            .flat_map(|i| format!("suffix_noise_bbb_{i:04}_fin\n").into_bytes())
            .collect();
        let unrelated_1: Vec<u8> = (0..500u32)
            .flat_map(|i| format!("unrelated_stream_1_{i:04}_xyz\n").into_bytes())
            .collect();
        let unrelated_2: Vec<u8> = (0..500u32)
            .flat_map(|i| format!("unrelated_stream_2_{i:04}_uvw\n").into_bytes())
            .collect();

        // A ends with shared_block; B starts with shared_block.
        let mut data_a = noise_a;
        data_a.extend_from_slice(&shared_block);
        let mut data_b = shared_block;
        data_b.extend_from_slice(&noise_b);

        let p_a = root.join("00_first.bin");
        let p_u1 = root.join("01_u1.bin");
        let p_u2 = root.join("02_u2.bin");
        let p_b = root.join("03_target.bin");
        fs::write(&p_a, &data_a).unwrap();
        fs::write(&p_u1, &unrelated_1).unwrap();
        fs::write(&p_u2, &unrelated_2).unwrap();
        fs::write(&p_b, &data_b).unwrap();

        let mut items = vec![
            (p_a.clone(), data_a.len() as u64, "A"),
            (p_u1.clone(), unrelated_1.len() as u64, "U1"),
            (p_u2.clone(), unrelated_2.len() as u64, "U2"),
            (p_b.clone(), data_b.len() as u64, "B"),
        ];
        cluster_files_for_solid_reuse(&mut items, 16 * 1024 * 1024, |x| x.0.as_path(), |x| x.1);
        let order: Vec<&str> = items.iter().map(|x| x.2).collect();
        let pos_a = order.iter().position(|&t| t == "A").unwrap();
        let pos_b = order.iter().position(|&t| t == "B").unwrap();
        assert_eq!(
            pos_b,
            pos_a + 1,
            "expected A immediately followed by B: {order:?}"
        );
    }

    #[test]
    fn scale_clustering_handles_10k_items_beyond_old_8192_limit() {
        let n = 10_000usize;
        let mut sigs: Vec<Option<FileReuseSignature>> = (0..n)
            .map(|i| {
                let mut h = [0u32; MAX_GRAMS];
                let base = ((i as u32).wrapping_mul(2_654_435_761)) | 1;
                for (k, slot) in h.iter_mut().enumerate() {
                    *slot = base.wrapping_add((k as u32) * 17) | 1;
                }
                h.sort_unstable();
                Some(FileReuseSignature {
                    simhash: splitmix64((i as u64) + 1),
                    head_grams: h,
                    head_len: 16,
                    tail_grams: h,
                    tail_len: 16,
                    file_len: 4096,
                })
            })
            .collect();

        // Inject two identical clones far apart in the fallback order (indices 100 and 9500).
        let clone_sig = FileReuseSignature {
            simhash: 0xDEAD_BEEF_CAFE_BABEu64,
            head_grams: [
                0x101, 0x203, 0x305, 0x407, 0x509, 0x60B, 0x70D, 0x80F, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            head_len: 8,
            tail_grams: [
                0x101, 0x203, 0x305, 0x407, 0x509, 0x60B, 0x70D, 0x80F, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            tail_len: 8,
            file_len: 8192,
        };
        sigs[100] = Some(clone_sig);
        sigs[9500] = Some(clone_sig);

        let mut items: Vec<usize> = (0..n).collect();
        cluster_slice_with_signatures(&mut items, &sigs, 16 * 1024 * 1024);

        let pos_100 = items.iter().position(|&v| v == 100).unwrap();
        let pos_9500 = items.iter().position(|&v| v == 9500).unwrap();
        assert_eq!(pos_100.abs_diff(pos_9500), 1);
    }

    #[test]
    fn dictionary_reuse_clustering_shrinks_multiversion_7z_vs_unsorted() {
        use std::path::PathBuf;

        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(&src).unwrap();

        // Build alternating non-repeating 160 KiB families: interleaved gap (160+160 > 256 KiB)
        // exceeds the 256 KiB dictionary unless clustering groups each family together.
        let make_lcg = |mut state: u64, len: usize| -> Vec<u8> {
            let mut out = Vec::with_capacity(len);
            while out.len() < len {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                out.extend_from_slice(&state.to_le_bytes());
            }
            out.truncate(len);
            out
        };
        let big_a = make_lcg(0x1234_5678_9ABC_DEF0, 160 * 1024);
        let big_b = make_lcg(0xFEDC_BA98_7654_3211, 160 * 1024);

        let mut files: Vec<(PathBuf, u64, String)> = Vec::new();
        for i in 0..4usize {
            let pa = src.join(format!("f_{i:02}_alpha.dat"));
            let mut da = big_a.clone();
            da.extend_from_slice(format!("a-{i}").as_bytes());
            fs::write(&pa, &da).unwrap();
            files.push((pa, da.len() as u64, format!("f_{i:02}_alpha.dat")));

            let pb = src.join(format!("f_{i:02}_beta.dat"));
            let mut db = big_b.clone();
            db.extend_from_slice(format!("b-{i}").as_bytes());
            fs::write(&pb, &db).unwrap();
            files.push((pb, db.len() as u64, format!("f_{i:02}_beta.dat")));
        }

        let encode_solid = |ordered: &[(PathBuf, u64, String)], out_path: &Path| {
            let mut w = sevenz_turbo::ArchiveWriter::create(out_path).unwrap();
            let mut opts = sevenz_turbo::encoder_options::Lzma2Options::from_level(3);
            opts.set_dictionary_size(256 * 1024);
            w.set_content_methods(vec![opts.into()]);
            let paths: Vec<PathBuf> = ordered.iter().map(|x| x.0.clone()).collect();
            let names: Vec<String> = ordered.iter().map(|x| x.2.clone()).collect();
            let entries: Vec<sevenz_turbo::ArchiveEntry> = paths
                .iter()
                .zip(names.iter())
                .map(|(p, n)| sevenz_turbo::ArchiveEntry::from_path(p, n.clone()))
                .collect();
            let readers: Vec<sevenz_turbo::SourceReader<File>> = paths
                .iter()
                .map(|p| sevenz_turbo::SourceReader::new(File::open(p).unwrap()))
                .collect();
            w.push_archive_entries(entries, readers).unwrap();
            w.finish().unwrap();
        };

        let plain_arc = dir.path().join("plain.7z");
        encode_solid(&files, &plain_arc);

        let mut clustered = files.clone();
        cluster_files_for_solid_reuse(&mut clustered, 256 * 1024, |x| x.0.as_path(), |x| x.1);
        let clustered_arc = dir.path().join("clustered.7z");
        encode_solid(&clustered, &clustered_arc);

        let plain_size = fs::metadata(&plain_arc).unwrap().len();
        let clustered_size = fs::metadata(&clustered_arc).unwrap().len();
        assert!(
            clustered_size < plain_size,
            "expected clustered 7z ({clustered_size}) < unsorted ({plain_size})"
        );
    }
}
