use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use memchr::memmem::Finder;
use mibz2::{Kernels, StreamDecoder};
use rayon::prelude::*;

use super::super::parallel_stream::{parallel_decode_threads, run_ordered_mmap_pipeline};
use super::super::platform;

const BZ2_BLOCK_MAGIC: [u8; 6] = [0x31, 0x41, 0x59, 0x26, 0x53, 0x59];
const BZ2_EOS_MAGIC: [u8; 6] = [0x17, 0x72, 0x45, 0x38, 0x50, 0x90];
const BZ2_STREAM_FEED_CHUNK: usize = 4 * 1024 * 1024;
const BZ2_MIN_MULTISTREAM_SCAN_BYTES: usize = 32;

fn find_bz2_multistream_spans(mmap: &[u8]) -> Option<Vec<(usize, usize)>> {
    if mmap.len() < BZ2_MIN_MULTISTREAM_SCAN_BYTES {
        return None;
    }
    let finder = Finder::new(b"BZh");
    let mut starts = Vec::new();
    let mut pos = 0usize;

    while let Some(rel) = finder.find(&mmap[pos..]) {
        let idx = pos + rel;
        if idx + 10 <= mmap.len()
            && matches!(mmap[idx + 3], b'1'..=b'9')
            && (mmap[idx + 4..idx + 10] == BZ2_BLOCK_MAGIC
                || (idx + 14 <= mmap.len() && mmap[idx + 4..idx + 10] == BZ2_EOS_MAGIC))
        {
            starts.push(idx);
        }
        pos = idx + 3;
    }

    if starts.len() < 2 || starts[0] != 0 {
        return None;
    }

    let mut spans = Vec::with_capacity(starts.len());
    for i in 0..starts.len() {
        let start = starts[i];
        let end = if i + 1 < starts.len() {
            starts[i + 1]
        } else {
            mmap.len()
        };
        if end <= start {
            return None;
        }
        spans.push((start, end));
    }
    Some(spans)
}

fn decode_single_stream_bz2_mmap<W: FnMut(&[u8]) -> io::Result<()>>(
    mmap: &[u8],
    threads: usize,
    should_cancel: &mut impl FnMut() -> bool,
    mut sink: W,
) -> io::Result<u64> {
    let slots = threads.clamp(1, 32).saturating_mul(4).max(4);
    let dec = Arc::new(StreamDecoder::new(
        threads.clamp(1, 32),
        slots,
        Kernels::detect(),
    ));
    let feed_cancel = Arc::new(AtomicBool::new(false));
    let feed_err = Arc::new(Mutex::new(Option::<io::Error>::None));

    let total_res = std::thread::scope(|scope| -> io::Result<u64> {
        let dec_feeder = Arc::clone(&dec);
        let cancel_feeder = Arc::clone(&feed_cancel);
        let err_feeder = Arc::clone(&feed_err);

        let feeder = scope.spawn(move || {
            platform::configure_worker_thread();
            for chunk in mmap.chunks(BZ2_STREAM_FEED_CHUNK) {
                if cancel_feeder.load(Ordering::Relaxed) {
                    break;
                }
                if dec_feeder.write(chunk.to_vec()).is_err() {
                    break;
                }
            }
            let _ = &err_feeder;
            dec_feeder.close();
        });

        let mut total_bytes = 0u64;
        let mut recycle_buf = Vec::new();
        loop {
            if should_cancel() {
                feed_cancel.store(true, Ordering::Relaxed);
                dec.cancel();
                let _ = feeder.join();
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Operation canceled",
                ));
            }
            match dec.read_block(std::mem::take(&mut recycle_buf)) {
                Ok(Some(block)) => {
                    if !block.is_empty() {
                        if let Err(err) = sink(&block) {
                            feed_cancel.store(true, Ordering::Relaxed);
                            dec.cancel();
                            let _ = feeder.join();
                            return Err(err);
                        }
                        total_bytes += block.len() as u64;
                    }
                    recycle_buf = block;
                }
                Ok(None) => break,
                Err(err) => {
                    feed_cancel.store(true, Ordering::Relaxed);
                    dec.cancel();
                    let _ = feeder.join();
                    return Err(err.into());
                }
            }
        }

        let _ = feeder.join();
        if let Ok(mut slot) = feed_err.lock()
            && let Some(err) = slot.take()
        {
            return Err(err);
        }
        Ok(total_bytes)
    });

    total_res
}

pub(crate) fn try_extract_bz2_mmap_parallel(
    mmap: &[u8],
    destination: &Path,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<io::Result<u64>> {
    if mmap.is_empty() {
        return None;
    }
    if should_cancel() {
        return Some(Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Operation canceled",
        )));
    }

    let threads = parallel_decode_threads();

    // Fast Path 1: multi-stream .bz2 (pbzip2 / ParallelBzip2Writer) decoded cleanly in parallel.
    if let Some(spans) = find_bz2_multistream_spans(mmap) {
        let mut out_file = match platform::create_output_file(
            destination,
            (mmap.len() as u64).saturating_mul(3),
        ) {
            Ok(f) => f,
            Err(err) => return Some(Err(err)),
        };
        let mut total_written = 0u64;
        let max_inflight = threads.saturating_mul(2).max(2);

        let par_res = run_ordered_mmap_pipeline(
            spans.len(),
            threads,
            max_inflight,
            should_cancel,
            || Ok(()),
            |_, idx| {
                let (start, end) = spans[idx];
                mibz2::decode(&mmap[start..end]).map_err(|e| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("BZ2 stream decode failed: {e}"),
                    )
                })
            },
            |decoded| {
                if !decoded.is_empty() {
                    out_file.write_all(&decoded)?;
                    total_written += decoded.len() as u64;
                }
                Ok(())
            },
        );

        drop(out_file);
        match par_res {
            Ok(()) => return Some(Ok(total_written)),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
            // Could be a false-positive `BZh` inside payload OR real corruption:
            // fall through to authoritative single-stream parallel `StreamDecoder`.
            Err(_) => {
                let _ = std::fs::remove_file(destination);
            }
        }
    }

    // Fast Path 2: single-stream .bz2 fed directly from &mmap into mibz2::StreamDecoder -> file.
    let mut out_file =
        match platform::create_output_file(destination, (mmap.len() as u64).saturating_mul(3)) {
            Ok(f) => f,
            Err(err) => return Some(Err(err)),
        };
    let res = decode_single_stream_bz2_mmap(mmap, threads, should_cancel, |block| {
        out_file.write_all(block)
    });
    drop(out_file);

    if res.is_err() {
        let _ = std::fs::remove_file(destination);
    }
    Some(res)
}

pub(crate) fn try_test_bz2_mmap_parallel(mmap: &[u8]) -> Option<io::Result<u64>> {
    if mmap.is_empty() {
        return None;
    }

    // Fast Path 1: multi-stream parallel Huffman + BWT verification.
    if let Some(spans) = find_bz2_multistream_spans(mmap) {
        let par_res: Result<u64, mibz2::Error> = spans
            .par_iter()
            .map(|&(start, end)| {
                platform::configure_worker_thread();
                mibz2::decode(&mmap[start..end]).map(|decoded| decoded.len() as u64)
            })
            .try_reduce(|| 0u64, |a, b| Ok(a + b));
        if let Ok(total) = par_res {
            return Some(Ok(total));
        }
        // Fall back to authoritative full-stream validation on mismatch or false-positive magic.
    }

    // Fast Path 2: single-stream mibz2::StreamDecoder over zero-copy mmap.
    let threads = parallel_decode_threads();
    let res = decode_single_stream_bz2_mmap(mmap, threads, &mut || false, |_block| Ok(()));
    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bzip2_turbo::Compression as BzCompression;
    use bzip2_turbo::write::BzEncoder;
    use tempfile::tempdir;

    use crate::archive::parallel_stream::compress_bzip2_mmap_parallel;

    #[test]
    fn parallel_bz2_extract_and_test_multistream_and_singlestream() {
        let dir = tempdir().unwrap();
        let mut payload = Vec::with_capacity(3 * 1024 * 1024);
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..(3 * 1024 * 1024usize) {
            if (i & 3) == 0 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                payload.push((x & 0xFF) as u8);
            } else {
                payload.push(((i * 19 + (i >> 8)) & 0xFF) as u8);
            }
        }

        // 1. Multi-stream BZ2 (several 900 KiB streams)
        let mut multi_bz2 = Vec::new();
        compress_bzip2_mmap_parallel(&payload, &mut multi_bz2, 6, 4, &mut |_| {}, &mut || false)
            .unwrap();
        assert!(find_bz2_multistream_spans(&multi_bz2).unwrap().len() >= 2);

        let dest1 = dir.path().join("bz2_multi.bin");
        let n1 = try_extract_bz2_mmap_parallel(&multi_bz2, &dest1, &mut || false)
            .unwrap()
            .unwrap();
        assert_eq!(n1, payload.len() as u64);
        assert_eq!(std::fs::read(&dest1).unwrap(), payload);
        assert_eq!(
            try_test_bz2_mmap_parallel(&multi_bz2).unwrap().unwrap(),
            payload.len() as u64
        );

        // 2. Single-stream BZ2
        let mut enc = BzEncoder::new(Vec::new(), BzCompression::new(6));
        enc.write_all(&payload).unwrap();
        let single_bz2 = enc.finish().unwrap();

        let dest2 = dir.path().join("bz2_single.bin");
        let n2 = try_extract_bz2_mmap_parallel(&single_bz2, &dest2, &mut || false)
            .unwrap()
            .unwrap();
        assert_eq!(n2, payload.len() as u64);
        assert_eq!(std::fs::read(&dest2).unwrap(), payload);
        assert_eq!(
            try_test_bz2_mmap_parallel(&single_bz2).unwrap().unwrap(),
            payload.len() as u64
        );

        // 3. Bit-flip corruption rejected
        let mut corrupt = multi_bz2.clone();
        let mid = corrupt.len() / 2;
        corrupt[mid] ^= 0xFF;
        assert!(try_test_bz2_mmap_parallel(&corrupt).unwrap().is_err());

        // 4. Cancel returns Interrupted
        let dest_cancel = dir.path().join("bz2_cancel.bin");
        let cancel_err = try_extract_bz2_mmap_parallel(&multi_bz2, &dest_cancel, &mut || true)
            .unwrap()
            .unwrap_err();
        assert_eq!(cancel_err.kind(), io::ErrorKind::Interrupted);
    }
}
