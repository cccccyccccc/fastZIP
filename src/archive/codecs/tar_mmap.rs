use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;

use super::super::native::{ArchiveInputReader, open_archive_input_reader};
use super::super::test::TestReport;
use super::super::{
    ArchiveFormat, ExtractOptions, ExtractPathPlan, ExtractionReport, contains_unsafe_components,
    ensure_directory_cached, resolve_output_path, sanitize_relative_path, try_mmap_file,
};
use crate::archive::codecs::{
    MmapWriteItem, check_destination_overwrite, create_parent_dirs_for_items,
    extract_mmap_items_parallel, push_dedup_mmap_item,
};

struct TarScannedEntry {
    path: PathBuf,
    is_dir: bool,
    data_start: usize,
    data_len: usize,
}

fn parse_tar_octal(field: &[u8]) -> Option<u64> {
    let trimmed = field
        .iter()
        .copied()
        .skip_while(|&b| b == b' ' || b == 0)
        .take_while(|&b| b != 0 && b != b' ')
        .collect::<Vec<u8>>();
    if trimmed.is_empty() {
        return Some(0);
    }
    let mut val = 0u64;
    for b in trimmed {
        if !(b'0'..=b'7').contains(&b) {
            return None;
        }
        val = val.checked_mul(8)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(val)
}

fn parse_tar_size(field: &[u8]) -> Option<u64> {
    if field.first().is_some_and(|&b| b & 0x80 != 0) {
        // GNU base-256 big-endian binary size (only non-negative sizes supported here).
        if field.len() != 12 || field[0] & 0x40 != 0 {
            return None;
        }
        let mut buf = [0u8; 8];
        // Bytes 4..12 carry the lower 64 bits; bytes 0..4 must be 0x80,0,0,0.
        if field[0] != 0x80 || field[1] != 0 || field[2] != 0 || field[3] != 0 {
            return None;
        }
        buf.copy_from_slice(&field[4..12]);
        return Some(u64::from_be_bytes(buf));
    }
    parse_tar_octal(field)
}

fn verify_tar_header_checksum(hdr: &[u8]) -> bool {
    let Some(expected) = parse_tar_octal(&hdr[148..156]) else {
        return false;
    };
    let mut unsigned_sum = 0u32;
    let mut signed_sum = 0i32;
    for (idx, &b) in hdr.iter().enumerate() {
        let effective = if (148..156).contains(&idx) { b' ' } else { b };
        unsigned_sum += u32::from(effective);
        signed_sum += i32::from(effective as i8);
    }
    u64::from(unsigned_sum) == expected || (signed_sum >= 0 && (signed_sum as u64) == expected)
}

fn cstr_slice(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    &bytes[..end]
}

fn parse_pax_records(data: &[u8]) -> Option<(Option<String>, Option<u64>)> {
    let mut path_override = None;
    let mut size_override = None;
    let mut pos = 0usize;
    while pos < data.len() {
        let rest = &data[pos..];
        let space_rel = rest.iter().position(|&b| b == b' ')?;
        let len_str = std::str::from_utf8(&rest[..space_rel]).ok()?;
        let rec_len: usize = len_str.parse().ok()?;
        if rec_len == 0 || pos + rec_len > data.len() || rec_len <= space_rel + 2 {
            return None;
        }
        let rec = &rest[space_rel + 1..rec_len];
        if !rec.ends_with(b"\n") {
            return None;
        }
        let kv = &rec[..rec.len() - 1];
        if let Some(eq_rel) = kv.iter().position(|&b| b == b'=') {
            let key = std::str::from_utf8(&kv[..eq_rel]).ok()?;
            let val = &kv[eq_rel + 1..];
            match key {
                "path" => {
                    path_override = Some(std::str::from_utf8(val).ok()?.to_string());
                }
                "size" => {
                    let s = std::str::from_utf8(val).ok()?.parse::<u64>().ok()?;
                    size_override = Some(s);
                }
                _ => {}
            }
        }
        pos += rec_len;
    }
    Some((path_override, size_override))
}

fn scan_tar_mmap_entries(mmap: &[u8]) -> Option<Vec<TarScannedEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    let mut next_pax_path: Option<String> = None;
    let mut next_pax_size: Option<u64> = None;
    let mut next_gnu_longname: Option<String> = None;

    while pos < mmap.len() {
        let hdr_end = pos.checked_add(512)?;
        if hdr_end > mmap.len() {
            return None;
        }
        let hdr = &mmap[pos..hdr_end];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        if !verify_tar_header_checksum(hdr) {
            return None;
        }

        let header_size = parse_tar_size(&hdr[124..136])?;
        let typeflag = hdr[156];

        match typeflag {
            b'x' => {
                let sz = usize::try_from(header_size).ok()?;
                let data_start = hdr_end;
                let data_end = data_start.checked_add(sz)?;
                let aligned = sz.checked_add(511)? & !511;
                let next_pos = data_start.checked_add(aligned)?;
                if next_pos > mmap.len() {
                    return None;
                }
                let (pax_p, pax_s) = parse_pax_records(&mmap[data_start..data_end])?;
                if pax_p.is_some() {
                    next_pax_path = pax_p;
                }
                if pax_s.is_some() {
                    next_pax_size = pax_s;
                }
                pos = next_pos;
                continue;
            }
            b'L' => {
                let sz = usize::try_from(header_size).ok()?;
                let data_start = hdr_end;
                let data_end = data_start.checked_add(sz)?;
                let aligned = sz.checked_add(511)? & !511;
                let next_pos = data_start.checked_add(aligned)?;
                if next_pos > mmap.len() {
                    return None;
                }
                let raw_name = cstr_slice(&mmap[data_start..data_end]);
                let name = std::str::from_utf8(raw_name).ok()?.to_string();
                next_gnu_longname = Some(name);
                pos = next_pos;
                continue;
            }
            b'0' | 0 | b'5' => {}
            // Delegate symlinks, hardlinks, global PAX headers, GNU sparse, devices to `tar::Archive`.
            _ => return None,
        }

        let is_dir = typeflag == b'5';
        let effective_size = next_pax_size.take().unwrap_or(header_size);
        let sz = usize::try_from(effective_size).ok()?;
        let data_start = hdr_end;
        let data_end = data_start.checked_add(sz)?;
        let aligned = sz.checked_add(511)? & !511;
        let next_pos = data_start.checked_add(aligned)?;
        if data_end > mmap.len() || next_pos > mmap.len() {
            return None;
        }

        let raw_path_str = if let Some(p) = next_pax_path.take() {
            let _ = next_gnu_longname.take();
            p
        } else if let Some(p) = next_gnu_longname.take() {
            p
        } else {
            let name = std::str::from_utf8(cstr_slice(&hdr[0..100])).ok()?;
            let magic = &hdr[257..262];
            let prefix = if magic == b"ustar" {
                std::str::from_utf8(cstr_slice(&hdr[345..500])).ok()?
            } else {
                ""
            };
            if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            }
        };

        entries.push(TarScannedEntry {
            path: PathBuf::from(raw_path_str),
            is_dir,
            data_start,
            data_len: if is_dir { 0 } else { sz },
        });
        pos = next_pos;
    }

    Some(entries)
}

pub(crate) fn try_extract_tar_mmap_parallel<F>(
    path: &Path,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<Option<ExtractionReport>>
where
    F: FnMut(u64),
{
    let (input_reader, _) = open_archive_input_reader(path)?;
    let ArchiveInputReader::Single(buf_reader) = input_reader else {
        return Ok(None);
    };
    let file = buf_reader.into_inner();
    let Some(mmap) = try_mmap_file(&file) else {
        return Ok(None);
    };
    let Some(scanned) = scan_tar_mmap_entries(&mmap[..]) else {
        return Ok(None);
    };

    let mut report = ExtractionReport::new(options.output_dir.clone());
    let mut known_dirs: HashSet<PathBuf> = HashSet::new();
    let mut prepared_items: Vec<MmapWriteItem> = Vec::with_capacity(scanned.len());
    let mut seen_dests: BTreeMap<PathBuf, usize> = BTreeMap::new();

    for entry in scanned {
        if should_cancel() {
            anyhow::bail!("Operation canceled");
        }
        if contains_unsafe_components(&entry.path) {
            continue;
        }
        let safe_path = sanitize_relative_path(&entry.path);
        if safe_path.as_os_str().is_empty() || plan.should_skip(&safe_path) {
            continue;
        }

        let destination = resolve_output_path(&safe_path, options, plan)?;
        if entry.is_dir {
            ensure_directory_cached(&destination, &mut report, &mut known_dirs)?;
            continue;
        }

        let Some(atomic_replace) =
            check_destination_overwrite(&destination, options.overwrite_mode)?
        else {
            continue;
        };

        let scan_name = entry.path.to_string_lossy().into_owned();
        push_dedup_mmap_item(
            &mut prepared_items,
            &mut seen_dests,
            MmapWriteItem {
                destination,
                data_start: entry.data_start,
                data_len: entry.data_len,
                atomic_replace,
                scan_name,
            },
            options.overwrite_mode,
        )?;
    }

    if !prepared_items.is_empty() {
        create_parent_dirs_for_items(&prepared_items, &mut report, &mut known_dirs)?;
        extract_mmap_items_parallel(
            Some(&file),
            &mmap[..],
            &prepared_items,
            options,
            progress,
            should_cancel,
        )?;
        report.files_written += prepared_items.len();
    }

    Ok(Some(report))
}

pub(crate) fn try_test_tar_mmap(
    path: &Path,
    format: &ArchiveFormat,
    started: Instant,
) -> Result<Option<TestReport>> {
    let (input_reader, _) = open_archive_input_reader(path)?;
    let ArchiveInputReader::Single(buf_reader) = input_reader else {
        return Ok(None);
    };
    let file = buf_reader.into_inner();
    let Some(mmap) = try_mmap_file(&file) else {
        return Ok(None);
    };
    let Some(scanned) = scan_tar_mmap_entries(&mmap[..]) else {
        return Ok(None);
    };

    let mut report = TestReport::new_empty(path, *format, started);
    for entry in scanned {
        if !entry.is_dir {
            report.entries_tested += 1;
            report.bytes_read += entry.data_len as u64;
        }
    }
    report.elapsed = started.elapsed();
    Ok(Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Write;
    use tempfile::tempdir;

    use crate::archive::OverwriteMode;

    fn write_tar_header(
        hdr: &mut [u8; 512],
        name: &[u8],
        size: u64,
        typeflag: u8,
        prefix: Option<&[u8]>,
    ) {
        hdr.fill(0);
        let name_len = name.len().min(100);
        hdr[..name_len].copy_from_slice(&name[..name_len]);
        hdr[100..108].copy_from_slice(if typeflag == b'5' {
            b"0000755\0"
        } else {
            b"0000644\0"
        });
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let sz_str = format!("{size:011o}\0");
        hdr[124..136].copy_from_slice(sz_str.as_bytes());
        hdr[136..148].copy_from_slice(b"00000000000\0");
        hdr[148..156].fill(b' ');
        hdr[156] = typeflag;
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        if let Some(pref) = prefix {
            let plen = pref.len().min(155);
            hdr[345..345 + plen].copy_from_slice(&pref[..plen]);
        }
        let sum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let sum_str = format!("{sum:06o}\0 ");
        hdr[148..156].copy_from_slice(sum_str.as_bytes());
    }

    fn push_tar_record(archive: &mut Vec<u8>, name: &[u8], typeflag: u8, data: &[u8]) {
        let mut hdr = [0u8; 512];
        write_tar_header(&mut hdr, name, data.len() as u64, typeflag, None);
        archive.extend_from_slice(&hdr);
        archive.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        archive.resize(archive.len() + pad, 0);
    }

    fn make_pax_record(key: &str, val: &str) -> Vec<u8> {
        let body = format!(" {key}={val}\n");
        let mut total_len = body.len() + 1;
        loop {
            let s = format!("{total_len}{body}");
            if s.len() == total_len {
                return s.into_bytes();
            }
            total_len = s.len();
        }
    }

    #[test]
    fn tar_mmap_extracts_and_tests_pax_gnu_duplicates_and_overwrite_modes() {
        let dir = tempdir().unwrap();
        let tar_path = dir.path().join("sample.tar");

        let mut tar_bytes = Vec::new();
        // 1. Directory entry
        push_tar_record(&mut tar_bytes, b"sub/", b'5', b"");
        // 2. Regular USTAR file (2x versions to test duplicate handling)
        push_tar_record(&mut tar_bytes, b"sub/dup.txt", b'0', b"first-version");
        push_tar_record(&mut tar_bytes, b"sub/dup.txt", b'0', b"second-version");
        // 3. GNU 'L' longname entry (>100 chars)
        let gnu_long = "gnu_dir/".to_string() + &"a".repeat(115) + ".txt";
        let mut gnu_name_payload = gnu_long.as_bytes().to_vec();
        gnu_name_payload.push(0);
        push_tar_record(&mut tar_bytes, b"././@LongLink", b'L', &gnu_name_payload);
        push_tar_record(
            &mut tar_bytes,
            b"truncated_placeholder",
            b'0',
            b"gnu-long-body",
        );
        // 4. PAX 'x' extended header entry (>100 chars UTF-8 + explicit size)
        let pax_path = "pax_dir/".to_string() + &"b".repeat(110) + "_utf8.bin";
        let pax_payload_data = vec![0x7Au8; 4096];
        let mut pax_rec = make_pax_record("path", &pax_path);
        pax_rec.extend_from_slice(&make_pax_record(
            "size",
            &pax_payload_data.len().to_string(),
        ));
        push_tar_record(&mut tar_bytes, b"PaxHeader", b'x', &pax_rec);
        push_tar_record(&mut tar_bytes, b"pax_fallback", b'0', &pax_payload_data);
        // Two terminating zero blocks
        tar_bytes.resize(tar_bytes.len() + 1024, 0);

        {
            let mut f = File::create(&tar_path).unwrap();
            f.write_all(&tar_bytes).unwrap();
        }

        // Test fast verification
        let test_rep = try_test_tar_mmap(&tar_path, &ArchiveFormat::Tar, Instant::now())
            .unwrap()
            .unwrap();
        assert_eq!(test_rep.entries_tested, 4);
        assert_eq!(test_rep.entries_failed, 0);

        // Extract with Overwrite (duplicate picks second-version)
        let out_over = dir.path().join("out_over");
        let plan_over = ExtractPathPlan::default();
        let opts_over = ExtractOptions {
            output_dir: out_over.clone(),
            overwrite_mode: OverwriteMode::Overwrite,
            ..ExtractOptions::default()
        };
        let rep = try_extract_tar_mmap_parallel(
            &tar_path,
            &opts_over,
            &plan_over,
            &mut |_| {},
            &mut || false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(rep.files_written, 3);
        assert_eq!(
            fs::read_to_string(out_over.join("sub/dup.txt")).unwrap(),
            "second-version"
        );
        assert_eq!(
            fs::read_to_string(out_over.join(&gnu_long)).unwrap(),
            "gnu-long-body"
        );
        assert_eq!(
            fs::read(out_over.join(&pax_path)).unwrap(),
            pax_payload_data
        );

        // Extract again with Skip (keeps sentinel content on existing file)
        fs::write(out_over.join("sub/dup.txt"), b"keep-existing").unwrap();
        let opts_skip = ExtractOptions {
            output_dir: out_over.clone(),
            overwrite_mode: OverwriteMode::Skip,
            ..ExtractOptions::default()
        };
        let _ = try_extract_tar_mmap_parallel(
            &tar_path,
            &opts_skip,
            &plan_over,
            &mut |_| {},
            &mut || false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            fs::read_to_string(out_over.join("sub/dup.txt")).unwrap(),
            "keep-existing"
        );

        // Extract again with Error must error on existing/duplicate file
        let opts_err = ExtractOptions {
            output_dir: out_over.clone(),
            overwrite_mode: OverwriteMode::Error,
            ..ExtractOptions::default()
        };
        assert!(
            try_extract_tar_mmap_parallel(
                &tar_path,
                &opts_err,
                &plan_over,
                &mut |_| {},
                &mut || false,
            )
            .is_err()
        );

        // Cancel stops cleanly
        let out_cancel = dir.path().join("out_cancel");
        let opts_cancel = ExtractOptions {
            output_dir: out_cancel,
            ..ExtractOptions::default()
        };
        assert!(
            try_extract_tar_mmap_parallel(
                &tar_path,
                &opts_cancel,
                &plan_over,
                &mut |_| {},
                &mut || true,
            )
            .is_err()
        );

        // Exotic entry type (symlink '2') cleanly falls back to Ok(None)
        let symlink_tar = dir.path().join("symlink.tar");
        let mut sym_bytes = Vec::new();
        push_tar_record(&mut sym_bytes, b"link.txt", b'2', b"");
        sym_bytes.resize(sym_bytes.len() + 1024, 0);
        fs::write(&symlink_tar, &sym_bytes).unwrap();
        assert!(
            try_test_tar_mmap(&symlink_tar, &ArchiveFormat::Tar, Instant::now())
                .unwrap()
                .is_none()
        );
    }
}
