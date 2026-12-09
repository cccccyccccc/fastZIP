use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
#[cfg(not(unix))]
use std::fs::OpenOptions;
use std::hash::Hasher;
use std::io::{self, Cursor, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use bzip2_turbo::{Encoder as BzTurboEncoder, EncoderOptions as BzTurboOptions};
use crc32fast::Hasher as Crc32Hasher;
use flate2::{
    Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status as FlateStatus,
};
use lz4_flex::frame::FrameDecoder as Lz4FrameDecoder;
use memmap2::Mmap;
#[cfg(not(unix))]
use memmap2::MmapMut;
use rayon::prelude::*;
use twox_hash::XxHash32;
use zstd::bulk::{Compressor as ZstdBulkCompressor, Decompressor as ZstdBulkDecompressor};
use zstd::zstd_safe;

const GZIP_CHUNK_BYTES: usize = 2 * 1024 * 1024;
const GZIP_DICT_BYTES: usize = 32 * 1024;
const GZIP_SCRATCH_BYTES: usize = 256 * 1024;
const GZIP_INDEP_FEXTRA_HEADER: [u8; 18] = [
    0x1f, 0x8b, 8, 0x04, 0, 0, 0, 0, 0, 0xff, 6, 0, b'F', b'Z', 2, 0, 1, 0,
];
const GZIP_EMPTY_STORED_BLOCK: [u8; 5] = [0x00, 0x00, 0x00, 0xFF, 0xFF];
const GZIP_INDEP_MARKER: [u8; 9] = [0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0xFF, 0xFF];
const GZIP_PAR_DECODE_BUDGET_BYTES: usize = 64 * 1024 * 1024;
const GZIP_PAR_MAX_CHUNK_COMP_BYTES: usize = 8 * 1024 * 1024;
const BZIP2_BLOCK_BYTES: usize = 900 * 1024;

const LZ4_FRAME_MAGIC: u32 = 0x184D_2204;
const LZ4_BLOCK_BYTES: usize = 4 * 1024 * 1024;
const LZ4_FLG_VERSION_MASK: u8 = 0b1100_0000;
const LZ4_FLG_VERSION_BITS: u8 = 0b0100_0000;
const LZ4_FLG_RESERVED_MASK: u8 = 0b0000_0010;
const LZ4_FLG_INDEP_BLOCKS: u8 = 0b0010_0000;
const LZ4_FLG_BLOCK_CHECKSUM: u8 = 0b0001_0000;
const LZ4_FLG_CONTENT_SIZE: u8 = 0b0000_1000;
const LZ4_FLG_CONTENT_CHECKSUM: u8 = 0b0000_0100;
const LZ4_FLG_DICT_ID: u8 = 0b0000_0001;
const LZ4_FLG_INDEP_AND_BLOCK_CHECKSUM: u8 =
    LZ4_FLG_VERSION_BITS | LZ4_FLG_INDEP_BLOCKS | LZ4_FLG_BLOCK_CHECKSUM;
const LZ4_FLG_INDEP_BLOCK_CRC_AND_SIZE: u8 =
    LZ4_FLG_INDEP_AND_BLOCK_CHECKSUM | LZ4_FLG_CONTENT_SIZE;
const LZ4_BD_MAX_4MB: u8 = 0x70;
const LZ4_UNCOMPRESSED_BIT: u32 = 0x8000_0000;

/// Bounded pool of reusable output buffers shared between worker threads and the ordered writer.
struct FrameBufPool {
    bufs: Mutex<Vec<Vec<u8>>>,
    max_cached: usize,
    default_cap: usize,
}

impl FrameBufPool {
    fn new(max_cached: usize, default_cap: usize) -> Self {
        Self {
            bufs: Mutex::new(Vec::with_capacity(max_cached)),
            max_cached,
            default_cap,
        }
    }

    fn pop(&self) -> Vec<u8> {
        if let Ok(mut guard) = self.bufs.lock()
            && let Some(mut buf) = guard.pop()
        {
            buf.clear();
            return buf;
        }
        Vec::with_capacity(self.default_cap)
    }

    fn push(&self, mut buf: Vec<u8>) {
        buf.clear();
        if let Ok(mut guard) = self.bufs.lock()
            && guard.len() < self.max_cached
        {
            guard.push(buf);
        }
    }
}

struct OrderedPipelineState {
    next_claim: usize,
    next_write: usize,
}

pub(crate) fn run_ordered_mmap_pipeline<S, T, Init, Work, Consume>(
    total_items: usize,
    worker_count: usize,
    max_inflight: usize,
    should_cancel: &mut impl FnMut() -> bool,
    init_state: Init,
    work: Work,
    mut consume: Consume,
) -> io::Result<()>
where
    S: Send,
    T: Send,
    Init: Fn() -> io::Result<S> + Sync,
    Work: Fn(&mut S, usize) -> io::Result<T> + Sync,
    Consume: FnMut(T) -> io::Result<()>,
{
    if total_items == 0 {
        return Ok(());
    }
    if should_cancel() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Operation canceled",
        ));
    }

    let workers = worker_count.max(1).min(total_items);
    if workers <= 1 || total_items <= 1 {
        super::platform::configure_worker_thread();
        let mut state = init_state()?;
        for idx in 0..total_items {
            if should_cancel() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Operation canceled",
                ));
            }
            let item = work(&mut state, idx)?;
            consume(item)?;
        }
        return Ok(());
    }

    let inflight_limit = max_inflight.max(workers);
    let shared = Arc::new((
        Mutex::new(OrderedPipelineState {
            next_claim: 0,
            next_write: 0,
        }),
        Condvar::new(),
    ));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<(usize, io::Result<T>)>();

    let init_ref = &init_state;
    let work_ref = &work;

    std::thread::scope(|scope| -> io::Result<()> {
        for _ in 0..workers {
            let shared = Arc::clone(&shared);
            let cancel = Arc::clone(&cancel);
            let tx = tx.clone();
            scope.spawn(move || {
                super::platform::configure_worker_thread();
                let mut local = match init_ref() {
                    Ok(state) => state,
                    Err(err) => {
                        cancel.store(true, Ordering::Relaxed);
                        let (lock, cvar) = &*shared;
                        if let Ok(_g) = lock.lock() {
                            cvar.notify_all();
                        }
                        let _ = tx.send((usize::MAX, Err(err)));
                        return;
                    }
                };

                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let idx = {
                        let (lock, cvar) = &*shared;
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        while !cancel.load(Ordering::Relaxed)
                            && guard.next_claim < total_items
                            && guard.next_claim.saturating_sub(guard.next_write) >= inflight_limit
                        {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if cancel.load(Ordering::Relaxed) || guard.next_claim >= total_items {
                            break;
                        }
                        let claimed = guard.next_claim;
                        guard.next_claim += 1;
                        claimed
                    };

                    let res = work_ref(&mut local, idx);
                    let failed = res.is_err();
                    if failed {
                        cancel.store(true, Ordering::Relaxed);
                        let (lock, cvar) = &*shared;
                        if let Ok(_g) = lock.lock() {
                            cvar.notify_all();
                        }
                    }
                    if tx.send((idx, res)).is_err() || failed {
                        break;
                    }
                }
            });
        }
        drop(tx);

        let mut next_write = 0usize;
        let mut pending: BTreeMap<usize, T> = BTreeMap::new();

        while next_write < total_items {
            let msg = match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(msg) => Some(msg),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if should_cancel() {
                        cancel.store(true, Ordering::Relaxed);
                        let (lock, cvar) = &*shared;
                        if let Ok(_g) = lock.lock() {
                            cvar.notify_all();
                        }
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "Operation canceled",
                        ));
                    }
                    None
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    cancel.store(true, Ordering::Relaxed);
                    let (lock, cvar) = &*shared;
                    if let Ok(_g) = lock.lock() {
                        cvar.notify_all();
                    }
                    return Err(io::Error::other(
                        "Parallel mmap pipeline exited unexpectedly",
                    ));
                }
            };

            if let Some((idx, res)) = msg {
                match res {
                    Ok(item) => {
                        pending.insert(idx, item);
                    }
                    Err(err) => {
                        cancel.store(true, Ordering::Relaxed);
                        let (lock, cvar) = &*shared;
                        if let Ok(_g) = lock.lock() {
                            cvar.notify_all();
                        }
                        return Err(err);
                    }
                }
            }

            while let Ok((idx, res)) = rx.try_recv() {
                match res {
                    Ok(item) => {
                        pending.insert(idx, item);
                    }
                    Err(err) => {
                        cancel.store(true, Ordering::Relaxed);
                        let (lock, cvar) = &*shared;
                        if let Ok(_g) = lock.lock() {
                            cvar.notify_all();
                        }
                        return Err(err);
                    }
                }
            }

            let prev_write = next_write;
            while let Some(item) = pending.remove(&next_write) {
                if let Err(err) = consume(item) {
                    cancel.store(true, Ordering::Relaxed);
                    let (lock, cvar) = &*shared;
                    if let Ok(_g) = lock.lock() {
                        cvar.notify_all();
                    }
                    return Err(err);
                }
                next_write += 1;
                if should_cancel() {
                    cancel.store(true, Ordering::Relaxed);
                    let (lock, cvar) = &*shared;
                    if let Ok(_g) = lock.lock() {
                        cvar.notify_all();
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Operation canceled",
                    ));
                }
            }

            if next_write != prev_write {
                let (lock, cvar) = &*shared;
                if let Ok(mut guard) = lock.lock() {
                    guard.next_write = next_write;
                    cvar.notify_all();
                }
            }
        }

        Ok(())
    })
}

pub(crate) fn parallel_decode_threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 32)
}

pub(crate) fn open_parallel_bzip2_reader<R: Read + Send + 'static>(reader: R) -> Box<dyn Read> {
    let threads = parallel_decode_threads();
    if threads > 1 {
        Box::new(mibz2::BzReader::parallel(reader, threads))
    } else {
        Box::new(mibz2::BzReader::new(reader))
    }
}

struct GzipChunkJob {
    index: usize,
    data: Vec<u8>,
    dict: Option<Vec<u8>>,
    is_last: bool,
}

struct GzipChunkResult {
    index: usize,
    compressed: Vec<u8>,
    crc: Crc32Hasher,
    raw_len: usize,
    recycled_data: Vec<u8>,
}

struct SharedGzipQueue {
    jobs: VecDeque<GzipChunkJob>,
    closed: bool,
}

/// Multi-threaded RFC 1952 single-member GZIP writer (`pigz`-style).
///
/// Splits the stream into independent-output deflate blocks synced at byte boundaries
/// while carrying a trailing 32 KiB preset dictionary between adjacent chunks to
/// preserve compression ratio across threads.
pub(crate) struct ParallelGzipWriter<W: Write> {
    inner: Option<W>,
    worker_count: usize,
    max_inflight: usize,
    inflight_count: usize,
    independent_chunks: bool,
    next_submit_index: usize,
    next_write_index: usize,
    pending_outputs: BTreeMap<usize, GzipChunkResult>,
    pending_full_chunk: Option<Vec<u8>>,
    prev_tail: Option<Vec<u8>>,
    active_buf: Vec<u8>,
    total_in: u64,
    combined_crc: Crc32Hasher,
    header_written: bool,
    finished: bool,
    first_error: Option<io::Error>,

    queue: Arc<(Mutex<SharedGzipQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_rx: mpsc::Receiver<io::Result<GzipChunkResult>>,
    recycled_buffers: Vec<Vec<u8>>,
    workers: Vec<JoinHandle<()>>,
}

impl<W: Write> ParallelGzipWriter<W> {
    pub(crate) fn new(writer: W, level: u32, threads: usize) -> io::Result<Self> {
        let worker_count = threads.clamp(1, 32);
        let max_inflight = worker_count.saturating_mul(2).max(2);
        let level = level.clamp(1, 9);
        let independent_chunks = level <= 7;

        let queue = Arc::new((
            Mutex::new(SharedGzipQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let cancel = Arc::clone(&cancel);
            let result_tx = result_tx.clone();
            workers.push(thread::spawn(move || {
                gzip_worker_loop(queue, cancel, result_tx, level, independent_chunks);
            }));
        }

        let mut writer_obj = Self {
            inner: Some(writer),
            worker_count,
            max_inflight,
            inflight_count: 0,
            independent_chunks,
            next_submit_index: 0,
            next_write_index: 0,
            pending_outputs: BTreeMap::new(),
            pending_full_chunk: None,
            prev_tail: None,
            active_buf: Vec::with_capacity(GZIP_CHUNK_BYTES),
            total_in: 0,
            combined_crc: Crc32Hasher::new(),
            header_written: false,
            finished: false,
            first_error: None,
            queue,
            cancel,
            result_rx,
            recycled_buffers: Vec::new(),
            workers,
        };
        writer_obj.write_header()?;
        Ok(writer_obj)
    }

    fn write_header(&mut self) -> io::Result<()> {
        if !self.header_written {
            if self.independent_chunks {
                self.inner_mut()?.write_all(&GZIP_INDEP_FEXTRA_HEADER)?;
            } else {
                const HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
                self.inner_mut()?.write_all(&HEADER)?;
            }
            self.header_written = true;
        }
        Ok(())
    }

    fn inner_mut(&mut self) -> io::Result<&mut W> {
        self.inner
            .as_mut()
            .ok_or_else(|| io::Error::other("ParallelGzipWriter already consumed"))
    }

    fn take_chunk_buffer(&mut self) -> Vec<u8> {
        if let Some(mut buf) = self.recycled_buffers.pop() {
            buf.clear();
            buf
        } else {
            Vec::with_capacity(GZIP_CHUNK_BYTES)
        }
    }

    fn drain_ready_results(&mut self) -> io::Result<()> {
        while let Ok(res) = self.result_rx.try_recv() {
            self.handle_worker_result(res)?;
        }
        self.flush_ordered_outputs()
    }

    fn wait_for_one_result(&mut self) -> io::Result<()> {
        let res = self
            .result_rx
            .recv()
            .map_err(|_| io::Error::other("Parallel GZIP worker channel closed unexpectedly"))?;
        self.handle_worker_result(res)?;
        while let Ok(res) = self.result_rx.try_recv() {
            self.handle_worker_result(res)?;
        }
        self.flush_ordered_outputs()
    }

    fn handle_worker_result(&mut self, res: io::Result<GzipChunkResult>) -> io::Result<()> {
        self.inflight_count = self.inflight_count.saturating_sub(1);
        match res {
            Ok(chunk) => {
                self.pending_outputs.insert(chunk.index, chunk);
                Ok(())
            }
            Err(err) => {
                self.cancel.store(true, Ordering::Relaxed);
                if self.first_error.is_none() {
                    self.first_error = Some(io::Error::new(err.kind(), err.to_string()));
                }
                Err(err)
            }
        }
    }

    fn flush_ordered_outputs(&mut self) -> io::Result<()> {
        while let Some(mut chunk) = self.pending_outputs.remove(&self.next_write_index) {
            if !chunk.compressed.is_empty() {
                self.inner_mut()?.write_all(&chunk.compressed)?;
            }
            self.combined_crc.combine(&chunk.crc);
            self.total_in = self.total_in.wrapping_add(chunk.raw_len as u64);
            if self.recycled_buffers.len() < self.worker_count.saturating_mul(2) {
                chunk.recycled_data.clear();
                self.recycled_buffers.push(chunk.recycled_data);
            }
            self.next_write_index += 1;
        }
        Ok(())
    }

    fn submit_chunk(&mut self, data: Vec<u8>, is_last: bool) -> io::Result<()> {
        if let Some(err) = self.first_error.take() {
            return Err(err);
        }

        self.drain_ready_results()?;
        while self.inflight_count >= self.max_inflight {
            self.wait_for_one_result()?;
        }

        let dict = if self.independent_chunks {
            self.prev_tail = None;
            None
        } else {
            let next_tail = if !is_last && !data.is_empty() {
                let start = data.len().saturating_sub(GZIP_DICT_BYTES);
                Some(data[start..].to_vec())
            } else {
                None
            };
            let prev = self.prev_tail.take();
            self.prev_tail = next_tail;
            prev
        };

        let index = self.next_submit_index;
        self.next_submit_index += 1;
        self.inflight_count += 1;

        let (lock, cvar) = &*self.queue;
        {
            let mut guard = lock
                .lock()
                .map_err(|_| io::Error::other("Parallel GZIP queue lock poisoned"))?;
            guard.jobs.push_back(GzipChunkJob {
                index,
                data,
                dict,
                is_last,
            });
        }
        cvar.notify_one();
        Ok(())
    }

    fn shutdown_workers(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            cvar.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }

    pub(crate) fn finish(mut self) -> io::Result<W> {
        self.finished = true;

        if let Some(err) = self.first_error.take() {
            self.shutdown_workers();
            return Err(err);
        }

        let res = (|| -> io::Result<()> {
            self.write_header()?;
            let tail_buf = std::mem::take(&mut self.active_buf);
            if let Some(pending) = self.pending_full_chunk.take() {
                if !tail_buf.is_empty() {
                    self.submit_chunk(pending, false)?;
                    self.submit_chunk(tail_buf, true)?;
                } else {
                    self.submit_chunk(pending, true)?;
                }
            } else {
                self.submit_chunk(tail_buf, true)?;
            }

            {
                let (lock, cvar) = &*self.queue;
                let mut guard = lock
                    .lock()
                    .map_err(|_| io::Error::other("Parallel GZIP queue lock poisoned"))?;
                guard.closed = true;
                cvar.notify_all();
            }

            while self.inflight_count > 0 {
                self.wait_for_one_result()?;
            }
            self.flush_ordered_outputs()?;

            if let Some(err) = self.first_error.take() {
                return Err(err);
            }

            let crc_val = self.combined_crc.clone().finalize();
            let isize_val = (self.total_in & 0xffff_ffff) as u32;
            let mut trailer = [0u8; 8];
            trailer[..4].copy_from_slice(&crc_val.to_le_bytes());
            trailer[4..8].copy_from_slice(&isize_val.to_le_bytes());
            let writer = self.inner_mut()?;
            writer.write_all(&trailer)?;
            writer.flush()?;
            Ok(())
        })();

        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }

        res?;
        self.inner
            .take()
            .ok_or_else(|| io::Error::other("Missing inner writer after GZIP finish"))
    }
}

impl<W: Write> Drop for ParallelGzipWriter<W> {
    fn drop(&mut self) {
        if !self.finished && !self.workers.is_empty() {
            self.shutdown_workers();
        }
    }
}

impl<W: Write> Write for ParallelGzipWriter<W> {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let written = buf.len();
        while !buf.is_empty() {
            let space = GZIP_CHUNK_BYTES - self.active_buf.len();
            if space == 0 {
                if let Some(prev) = self.pending_full_chunk.take() {
                    self.submit_chunk(prev, false)?;
                }
                let next_buf = self.take_chunk_buffer();
                let filled = std::mem::replace(&mut self.active_buf, next_buf);
                self.pending_full_chunk = Some(filled);
                continue;
            }

            let to_copy = buf.len().min(space);
            self.active_buf.extend_from_slice(&buf[..to_copy]);
            buf = &buf[to_copy..];
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain_ready_results()?;
        self.inner_mut()?.flush()
    }
}

fn gzip_worker_loop(
    queue: Arc<(Mutex<SharedGzipQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_tx: mpsc::Sender<io::Result<GzipChunkResult>>,
    level: u32,
    emit_indep_marker: bool,
) {
    let mut compressor = Compress::new(Compression::new(level), false);
    let mut scratch = vec![0u8; GZIP_SCRATCH_BYTES];

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let job = {
            let (lock, cvar) = &*queue;
            let Ok(mut guard) = lock.lock() else {
                break;
            };
            while guard.jobs.is_empty() && !guard.closed && !cancel.load(Ordering::Relaxed) {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match guard.jobs.pop_front() {
                Some(job) => job,
                None if guard.closed => break,
                None => continue,
            }
        };

        let result =
            deflate_gzip_chunk(job, level, &mut compressor, &mut scratch, emit_indep_marker);
        let is_err = result.is_err();
        if result_tx.send(result).is_err() || is_err {
            break;
        }
    }
}

fn deflate_raw_slice(
    data: &[u8],
    dict: Option<&[u8]>,
    level: u32,
    is_last: bool,
    compressor: &mut Compress,
    scratch: &mut [u8],
    emit_indep_marker: bool,
) -> io::Result<(Vec<u8>, Crc32Hasher)> {
    let raw_len = data.len();
    let mut crc = Crc32Hasher::new();
    crc.update(data);

    if level == 1 && dict.is_none() {
        let mut compressed =
            crate::archive::codecs::deflate_turbo::compress_raw_deflate(data, is_last);
        if !is_last && emit_indep_marker {
            if !compressed.ends_with(&[0x00, 0x00, 0xFF, 0xFF]) {
                return Err(io::Error::other(
                    "Parallel GZIP turbo chunk did not terminate with DEFLATE sync marker",
                ));
            }
            compressed.extend_from_slice(&GZIP_EMPTY_STORED_BLOCK);
        }
        return Ok((compressed, crc));
    }

    compressor.reset();
    if let Some(dict) = dict.filter(|d| !d.is_empty()) {
        compressor.set_dictionary(dict).map_err(io::Error::other)?;
    }

    let mut compressed = Vec::with_capacity(raw_len / 2 + 256);
    let mut offset = 0usize;
    let final_flush = if is_last {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };

    loop {
        let before_in = compressor.total_in();
        let before_out = compressor.total_out();
        let flush = if offset >= data.len() {
            final_flush
        } else {
            FlushCompress::None
        };
        let status = compressor
            .compress(&data[offset..], scratch, flush)
            .map_err(io::Error::other)?;
        let consumed = (compressor.total_in() - before_in) as usize;
        let produced = (compressor.total_out() - before_out) as usize;
        offset += consumed;
        if produced > 0 {
            compressed.extend_from_slice(&scratch[..produced]);
        }

        if offset >= data.len() {
            match flush {
                FlushCompress::Finish if status == FlateStatus::StreamEnd => break,
                FlushCompress::Sync
                    if produced < scratch.len() || status == FlateStatus::BufError =>
                {
                    break;
                }
                _ => {}
            }
        }

        if consumed == 0 && produced == 0 {
            return Err(io::Error::other("Parallel GZIP compressor stalled"));
        }
    }

    if !is_last && emit_indep_marker {
        if !compressed.ends_with(&[0x00, 0x00, 0xFF, 0xFF]) {
            return Err(io::Error::other(
                "Parallel GZIP chunk did not terminate with DEFLATE sync marker",
            ));
        }
        compressed.extend_from_slice(&GZIP_EMPTY_STORED_BLOCK);
    }

    Ok((compressed, crc))
}

fn deflate_gzip_chunk(
    job: GzipChunkJob,
    level: u32,
    compressor: &mut Compress,
    scratch: &mut [u8],
    emit_indep_marker: bool,
) -> io::Result<GzipChunkResult> {
    let raw_len = job.data.len();
    let (compressed, crc) = deflate_raw_slice(
        &job.data,
        job.dict.as_deref(),
        level,
        job.is_last,
        compressor,
        scratch,
        emit_indep_marker,
    )?;

    Ok(GzipChunkResult {
        index: job.index,
        compressed,
        crc,
        raw_len,
        recycled_data: job.data,
    })
}

pub(crate) fn compress_gzip_mmap_parallel<W: Write>(
    mmap: &[u8],
    writer: &mut W,
    level: u32,
    threads: usize,
    progress: &mut impl FnMut(u64),
    should_cancel: &mut impl FnMut() -> bool,
) -> io::Result<()> {
    let level = level.clamp(1, 9);
    let independent_chunks = level <= 7;
    if independent_chunks {
        writer.write_all(&GZIP_INDEP_FEXTRA_HEADER)?;
    } else {
        writer.write_all(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff])?;
    }

    if mmap.is_empty() {
        let mut comp = Compress::new(Compression::new(level), false);
        let mut scratch = vec![0u8; GZIP_SCRATCH_BYTES];
        let (compressed, crc) =
            deflate_raw_slice(&[], None, level, true, &mut comp, &mut scratch, false)?;
        writer.write_all(&compressed)?;
        let mut trailer = [0u8; 8];
        trailer[..4].copy_from_slice(&crc.finalize().to_le_bytes());
        writer.write_all(&trailer)?;
        return Ok(());
    }

    let requested_workers = threads.clamp(1, 32);
    let worker_count = if independent_chunks {
        requested_workers
    } else {
        super::platform::HardwareTopology::current().heavy_compress_threads(requested_workers)
    };
    let total_chunks = mmap.len().div_ceil(GZIP_CHUNK_BYTES);
    let max_inflight = worker_count.saturating_mul(2).max(2);
    let mut combined_crc = Crc32Hasher::new();

    run_ordered_mmap_pipeline(
        total_chunks,
        worker_count,
        max_inflight,
        should_cancel,
        || {
            Ok((
                Compress::new(Compression::new(level), false),
                vec![0u8; GZIP_SCRATCH_BYTES],
            ))
        },
        |(comp, scratch), idx| {
            let start = idx * GZIP_CHUNK_BYTES;
            let end = (start + GZIP_CHUNK_BYTES).min(mmap.len());
            let is_last = idx + 1 == total_chunks;
            let dict = (!independent_chunks && start > 0)
                .then(|| &mmap[start.saturating_sub(GZIP_DICT_BYTES)..start]);
            let (compressed, crc) = deflate_raw_slice(
                &mmap[start..end],
                dict,
                level,
                is_last,
                comp,
                scratch,
                independent_chunks,
            )?;
            Ok((compressed, crc, (end - start) as u64))
        },
        |(compressed, crc, raw_len)| {
            writer.write_all(&compressed)?;
            combined_crc.combine(&crc);
            if raw_len > 0 {
                progress(raw_len);
            }
            Ok(())
        },
    )?;

    let mut trailer = [0u8; 8];
    trailer[..4].copy_from_slice(&combined_crc.finalize().to_le_bytes());
    trailer[4..8].copy_from_slice(&((mmap.len() as u64 & 0xffff_ffff) as u32).to_le_bytes());
    writer.write_all(&trailer)?;
    Ok(())
}

pub(crate) fn compress_bzip2_mmap_parallel<W: Write>(
    mmap: &[u8],
    writer: &mut W,
    level: u32,
    threads: usize,
    progress: &mut impl FnMut(u64),
    should_cancel: &mut impl FnMut() -> bool,
) -> io::Result<()> {
    let level = level.clamp(1, 9);
    if mmap.is_empty() {
        let encoder = BzTurboEncoder::new(
            Vec::new(),
            BzTurboOptions {
                level,
                threads: 1,
                block_size: None,
                passes: None,
            },
        );
        let empty = encoder.finish()?;
        writer.write_all(&empty)?;
        return Ok(());
    }

    let worker_count =
        super::platform::HardwareTopology::current().heavy_compress_threads(threads.clamp(1, 32));
    let max_inflight = worker_count.saturating_mul(2).max(2);
    let total_chunks = mmap.len().div_ceil(BZIP2_BLOCK_BYTES);

    run_ordered_mmap_pipeline(
        total_chunks,
        worker_count,
        max_inflight,
        should_cancel,
        || Ok(()),
        |_, idx| {
            let start = idx * BZIP2_BLOCK_BYTES;
            let end = (start + BZIP2_BLOCK_BYTES).min(mmap.len());
            let slice = &mmap[start..end];
            let mut encoder = BzTurboEncoder::new(
                Vec::with_capacity(slice.len() / 2 + 256),
                BzTurboOptions {
                    level: level.clamp(1, 9),
                    threads: 1,
                    block_size: None,
                    passes: None,
                },
            );
            encoder.write_all(slice)?;
            let compressed = encoder.finish()?;
            Ok((compressed, slice.len() as u64))
        },
        |(compressed, raw_len)| {
            writer.write_all(&compressed)?;
            if raw_len > 0 {
                progress(raw_len);
            }
            Ok(())
        },
    )?;
    Ok(())
}

/// Multi-threaded multi-stream BZip2 writer (`pbzip2`-style).
///
/// Emits concatenated standard `.bz2` member streams, decodable by `MultiBzDecoder`
/// and standard external bzip2 utilities while scaling across CPU cores.
pub(crate) struct ParallelBzip2Writer<W: Write> {
    inner: Option<W>,
    level: u32,
    threads: usize,
    block_buf: Vec<u8>,
    batch: Vec<Vec<u8>>,
    total_in: u64,
}

impl<W: Write> ParallelBzip2Writer<W> {
    pub(crate) fn new(writer: W, level: u32, threads: usize) -> Self {
        Self {
            inner: Some(writer),
            level: level.clamp(1, 9),
            threads: threads.clamp(1, 32),
            block_buf: Vec::with_capacity(BZIP2_BLOCK_BYTES),
            batch: Vec::new(),
            total_in: 0,
        }
    }

    fn flush_batch(&mut self) -> io::Result<()> {
        if self.batch.is_empty() {
            return Ok(());
        }
        let blocks = std::mem::take(&mut self.batch);
        let level = self.level;
        let compressed_blocks: Vec<io::Result<Vec<u8>>> = blocks
            .into_par_iter()
            .map(|block| {
                let mut encoder = BzTurboEncoder::new(
                    Vec::new(),
                    BzTurboOptions {
                        level: level.clamp(1, 9),
                        threads: 1,
                        block_size: None,
                        passes: None,
                    },
                );
                encoder.write_all(&block)?;
                encoder.finish()
            })
            .collect();

        let writer = self
            .inner
            .as_mut()
            .ok_or_else(|| io::Error::other("ParallelBzip2Writer already finished"))?;
        for res in compressed_blocks {
            let bytes = res?;
            writer.write_all(&bytes)?;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> io::Result<W> {
        if !self.block_buf.is_empty() || (self.total_in == 0 && self.batch.is_empty()) {
            let tail = std::mem::take(&mut self.block_buf);
            self.batch.push(tail);
        }
        self.flush_batch()?;
        let mut writer = self
            .inner
            .take()
            .ok_or_else(|| io::Error::other("ParallelBzip2Writer already finished"))?;
        writer.flush()?;
        Ok(writer)
    }
}

impl<W: Write> Write for ParallelBzip2Writer<W> {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let written = buf.len();
        self.total_in = self.total_in.wrapping_add(written as u64);

        while !buf.is_empty() {
            let space = BZIP2_BLOCK_BYTES - self.block_buf.len();
            if space == 0 {
                let full =
                    std::mem::replace(&mut self.block_buf, Vec::with_capacity(BZIP2_BLOCK_BYTES));
                self.batch.push(full);
                if self.batch.len() >= self.threads {
                    self.flush_batch()?;
                }
                continue;
            }
            let take = buf.len().min(space);
            self.block_buf.extend_from_slice(&buf[..take]);
            buf = &buf[take..];
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_batch()?;
        if let Some(writer) = self.inner.as_mut() {
            writer.flush()?;
        }
        Ok(())
    }
}

struct Lz4WriteJob {
    index: usize,
    data: Vec<u8>,
}

struct Lz4WriteResult {
    index: usize,
    compressed: Option<Vec<u8>>,
    block_size_header: u32,
    block_crc: u32,
    recycled_data: Vec<u8>,
}

struct SharedLz4WriteQueue {
    jobs: VecDeque<Lz4WriteJob>,
    closed: bool,
}

/// Multi-threaded standard LZ4 Frame writer (`Max4MB` independent blocks + block checksums).
///
/// Each 4 MiB chunk is compressed and checksummed independently across worker threads while the
/// ordered output writer preserves frame sequence and fallback-stores incompressible chunks verbatim.
pub(crate) struct ParallelLz4Writer<W: Write> {
    inner: Option<W>,
    worker_count: usize,
    max_inflight: usize,
    inflight_count: usize,
    next_submit_index: usize,
    next_write_index: usize,
    pending_outputs: BTreeMap<usize, Lz4WriteResult>,
    active_buf: Vec<u8>,
    header_written: bool,
    finished: bool,
    first_error: Option<io::Error>,

    queue: Arc<(Mutex<SharedLz4WriteQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_rx: mpsc::Receiver<io::Result<Lz4WriteResult>>,
    recycled_buffers: Vec<Vec<u8>>,
    comp_pool: Arc<FrameBufPool>,
    workers: Vec<JoinHandle<()>>,
}

impl<W: Write> ParallelLz4Writer<W> {
    #[cfg(test)]
    pub(crate) fn new(writer: W, threads: usize) -> io::Result<Self> {
        Self::new_with_level(writer, threads, 3)
    }

    pub(crate) fn new_with_level(writer: W, threads: usize, level: u32) -> io::Result<Self> {
        let worker_count = threads.clamp(1, 32);
        let max_inflight = worker_count.saturating_mul(2).max(2);
        let comp_pool = Arc::new(FrameBufPool::new(
            max_inflight.saturating_add(2),
            crate::archive::codecs::lz4_native::compress_bound(LZ4_BLOCK_BYTES),
        ));

        let queue = Arc::new((
            Mutex::new(SharedLz4WriteQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let cancel = Arc::clone(&cancel);
            let result_tx = result_tx.clone();
            let comp_pool = Arc::clone(&comp_pool);
            workers.push(thread::spawn(move || {
                lz4_write_worker_loop(queue, cancel, result_tx, comp_pool, level);
            }));
        }

        let mut writer_obj = Self {
            inner: Some(writer),
            worker_count,
            max_inflight,
            inflight_count: 0,
            next_submit_index: 0,
            next_write_index: 0,
            pending_outputs: BTreeMap::new(),
            active_buf: Vec::with_capacity(LZ4_BLOCK_BYTES),
            header_written: false,
            finished: false,
            first_error: None,
            queue,
            cancel,
            result_rx,
            recycled_buffers: Vec::new(),
            comp_pool,
            workers,
        };
        writer_obj.write_header()?;
        Ok(writer_obj)
    }

    fn write_header(&mut self) -> io::Result<()> {
        if !self.header_written {
            let desc = [LZ4_FLG_INDEP_AND_BLOCK_CHECKSUM, LZ4_BD_MAX_4MB];
            let hc = ((XxHash32::oneshot(0, &desc) >> 8) & 0xff) as u8;
            let mut header = [0u8; 7];
            header[..4].copy_from_slice(&LZ4_FRAME_MAGIC.to_le_bytes());
            header[4] = desc[0];
            header[5] = desc[1];
            header[6] = hc;
            self.inner_mut()?.write_all(&header)?;
            self.header_written = true;
        }
        Ok(())
    }

    fn inner_mut(&mut self) -> io::Result<&mut W> {
        self.inner
            .as_mut()
            .ok_or_else(|| io::Error::other("ParallelLz4Writer already consumed"))
    }

    fn take_chunk_buffer(&mut self) -> Vec<u8> {
        if let Some(mut buf) = self.recycled_buffers.pop() {
            buf.clear();
            buf
        } else {
            Vec::with_capacity(LZ4_BLOCK_BYTES)
        }
    }

    fn drain_ready_results(&mut self) -> io::Result<()> {
        while let Ok(res) = self.result_rx.try_recv() {
            self.handle_worker_result(res)?;
        }
        self.flush_ordered_outputs()
    }

    fn wait_for_one_result(&mut self) -> io::Result<()> {
        let res = self
            .result_rx
            .recv()
            .map_err(|_| io::Error::other("Parallel LZ4 worker channel closed unexpectedly"))?;
        self.handle_worker_result(res)?;
        while let Ok(res) = self.result_rx.try_recv() {
            self.handle_worker_result(res)?;
        }
        self.flush_ordered_outputs()
    }

    fn handle_worker_result(&mut self, res: io::Result<Lz4WriteResult>) -> io::Result<()> {
        self.inflight_count = self.inflight_count.saturating_sub(1);
        match res {
            Ok(chunk) => {
                self.pending_outputs.insert(chunk.index, chunk);
                Ok(())
            }
            Err(err) => {
                self.cancel.store(true, Ordering::Relaxed);
                if self.first_error.is_none() {
                    self.first_error = Some(io::Error::new(err.kind(), err.to_string()));
                }
                Err(err)
            }
        }
    }

    fn flush_ordered_outputs(&mut self) -> io::Result<()> {
        while let Some(mut chunk) = self.pending_outputs.remove(&self.next_write_index) {
            let mut comp_to_recycle = None;
            {
                let writer = self.inner_mut()?;
                writer.write_all(&chunk.block_size_header.to_le_bytes())?;
                if let Some(comp) = chunk.compressed.take() {
                    writer.write_all(&comp)?;
                    comp_to_recycle = Some(comp);
                } else {
                    writer.write_all(&chunk.recycled_data)?;
                }
                writer.write_all(&chunk.block_crc.to_le_bytes())?;
            }
            if let Some(comp) = comp_to_recycle {
                self.comp_pool.push(comp);
            }
            if self.recycled_buffers.len() < self.worker_count.saturating_mul(2) {
                chunk.recycled_data.clear();
                self.recycled_buffers.push(chunk.recycled_data);
            }
            self.next_write_index += 1;
        }
        Ok(())
    }

    fn submit_chunk(&mut self, data: Vec<u8>) -> io::Result<()> {
        if let Some(err) = self.first_error.take() {
            return Err(err);
        }
        if data.is_empty() {
            return Ok(());
        }

        self.drain_ready_results()?;
        while self.inflight_count >= self.max_inflight {
            self.wait_for_one_result()?;
        }

        let index = self.next_submit_index;
        self.next_submit_index += 1;
        self.inflight_count += 1;

        let (lock, cvar) = &*self.queue;
        {
            let mut guard = lock
                .lock()
                .map_err(|_| io::Error::other("Parallel LZ4 queue lock poisoned"))?;
            guard.jobs.push_back(Lz4WriteJob { index, data });
        }
        cvar.notify_one();
        Ok(())
    }

    fn shutdown_workers(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            cvar.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }

    pub(crate) fn finish(mut self) -> io::Result<W> {
        self.finished = true;

        if let Some(err) = self.first_error.take() {
            self.shutdown_workers();
            return Err(err);
        }

        let res = (|| -> io::Result<()> {
            self.write_header()?;
            let tail_buf = std::mem::take(&mut self.active_buf);
            if !tail_buf.is_empty() {
                self.submit_chunk(tail_buf)?;
            }

            {
                let (lock, cvar) = &*self.queue;
                let mut guard = lock
                    .lock()
                    .map_err(|_| io::Error::other("Parallel LZ4 queue lock poisoned"))?;
                guard.closed = true;
                cvar.notify_all();
            }

            while self.inflight_count > 0 {
                self.wait_for_one_result()?;
            }
            self.flush_ordered_outputs()?;

            if let Some(err) = self.first_error.take() {
                return Err(err);
            }

            let writer = self.inner_mut()?;
            writer.write_all(&[0u8; 4])?;
            writer.flush()?;
            Ok(())
        })();

        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }

        res?;
        self.inner
            .take()
            .ok_or_else(|| io::Error::other("Missing inner writer after LZ4 finish"))
    }
}

impl<W: Write> Drop for ParallelLz4Writer<W> {
    fn drop(&mut self) {
        if !self.finished && !self.workers.is_empty() {
            self.shutdown_workers();
        }
    }
}

impl<W: Write> Write for ParallelLz4Writer<W> {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let written = buf.len();
        while !buf.is_empty() {
            let space = LZ4_BLOCK_BYTES - self.active_buf.len();
            if space == 0 {
                let next_buf = self.take_chunk_buffer();
                let filled = std::mem::replace(&mut self.active_buf, next_buf);
                self.submit_chunk(filled)?;
                continue;
            }

            let to_copy = buf.len().min(space);
            self.active_buf.extend_from_slice(&buf[..to_copy]);
            buf = &buf[to_copy..];
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain_ready_results()?;
        self.inner_mut()?.flush()
    }
}

fn lz4_write_worker_loop(
    queue: Arc<(Mutex<SharedLz4WriteQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_tx: mpsc::Sender<io::Result<Lz4WriteResult>>,
    comp_pool: Arc<FrameBufPool>,
    level: u32,
) {
    let mut compressor = crate::archive::codecs::lz4_native::Lz4BlockCompressor::new();
    let mut local_scratch: Option<Vec<u8>> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let job = {
            let (lock, cvar) = &*queue;
            let Ok(mut guard) = lock.lock() else {
                break;
            };
            while guard.jobs.is_empty() && !guard.closed && !cancel.load(Ordering::Relaxed) {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match guard.jobs.pop_front() {
                Some(job) => job,
                None if guard.closed => break,
                None => continue,
            }
        };

        let result = (|| -> io::Result<Lz4WriteResult> {
            let raw_len = job.data.len();
            let mut out_buf = local_scratch.take().unwrap_or_else(|| comp_pool.pop());
            let comp_len = compressor
                .compress_block_into(&job.data, &mut out_buf, level)
                .map_err(|e| io::Error::other(format!("LZ4 block compression error: {e}")))?;

            if comp_len < raw_len {
                let block_crc = XxHash32::oneshot(0, &out_buf[..comp_len]);
                Ok(Lz4WriteResult {
                    index: job.index,
                    compressed: Some(out_buf),
                    block_size_header: comp_len as u32,
                    block_crc,
                    recycled_data: job.data,
                })
            } else {
                local_scratch = Some(out_buf);
                let block_crc = XxHash32::oneshot(0, &job.data);
                Ok(Lz4WriteResult {
                    index: job.index,
                    compressed: None,
                    block_size_header: LZ4_UNCOMPRESSED_BIT | (raw_len as u32),
                    block_crc,
                    recycled_data: job.data,
                })
            }
        })();

        let is_err = result.is_err();
        if result_tx.send(result).is_err() || is_err {
            break;
        }
    }
}

pub(crate) fn compress_lz4_mmap_parallel<W: Write>(
    mmap: &[u8],
    writer: &mut W,
    level: u32,
    threads: usize,
    progress: &mut impl FnMut(u64),
    should_cancel: &mut impl FnMut() -> bool,
) -> io::Result<()> {
    let mut header = [0u8; 15];
    header[..4].copy_from_slice(&LZ4_FRAME_MAGIC.to_le_bytes());
    header[4] = LZ4_FLG_INDEP_BLOCK_CRC_AND_SIZE;
    header[5] = LZ4_BD_MAX_4MB;
    header[6..14].copy_from_slice(&(mmap.len() as u64).to_le_bytes());
    header[14] = ((XxHash32::oneshot(0, &header[4..14]) >> 8) & 0xff) as u8;
    writer.write_all(&header)?;

    let worker_count = threads.clamp(1, 32);
    let total_blocks = mmap.len().div_ceil(LZ4_BLOCK_BYTES);
    let max_inflight = worker_count.saturating_mul(2).max(2);
    let max_out = crate::archive::codecs::lz4_native::compress_bound(LZ4_BLOCK_BYTES);
    let comp_pool = FrameBufPool::new(max_inflight.saturating_add(2), max_out);

    run_ordered_mmap_pipeline(
        total_blocks,
        worker_count,
        max_inflight,
        should_cancel,
        || {
            Ok((
                crate::archive::codecs::lz4_native::Lz4BlockCompressor::new(),
                None::<Vec<u8>>,
            ))
        },
        |(compressor, local_scratch), idx| {
            let start = idx * LZ4_BLOCK_BYTES;
            let end = (start + LZ4_BLOCK_BYTES).min(mmap.len());
            let slice = &mmap[start..end];
            let raw_len = slice.len();
            let mut out_buf = local_scratch.take().unwrap_or_else(|| comp_pool.pop());
            let comp_len = compressor
                .compress_block_into(slice, &mut out_buf, level)
                .map_err(|e| io::Error::other(format!("LZ4 block compression error: {e}")))?;
            if comp_len < raw_len {
                let crc = XxHash32::oneshot(0, &out_buf[..comp_len]);
                Ok((comp_len as u32, Some(out_buf), crc, start, end))
            } else {
                *local_scratch = Some(out_buf);
                let crc = XxHash32::oneshot(0, slice);
                Ok((
                    LZ4_UNCOMPRESSED_BIT | (raw_len as u32),
                    None,
                    crc,
                    start,
                    end,
                ))
            }
        },
        |(hdr, comp_opt, crc, start, end)| {
            writer.write_all(&hdr.to_le_bytes())?;
            if let Some(comp) = comp_opt {
                writer.write_all(&comp)?;
                comp_pool.push(comp);
            } else {
                writer.write_all(&mmap[start..end])?;
            }
            writer.write_all(&crc.to_le_bytes())?;
            let raw_len = (end - start) as u64;
            if raw_len > 0 {
                progress(raw_len);
            }
            Ok(())
        },
    )?;

    writer.write_all(&[0u8; 4])?;
    Ok(())
}

struct Lz4FrameSpec {
    max_block_bytes: usize,
    has_block_checksum: bool,
    has_content_checksum: bool,
}

enum Lz4HeaderProbe {
    Parallel(Lz4FrameSpec),
    Sequential(Vec<u8>),
    Eof,
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn probe_lz4_frame_header<R: Read>(reader: &mut R) -> io::Result<Lz4HeaderProbe> {
    let mut magic_buf = [0u8; 4];
    let n = read_exact_or_eof(reader, &mut magic_buf)?;
    if n == 0 {
        return Ok(Lz4HeaderProbe::Eof);
    }
    if n < 4 || u32::from_le_bytes(magic_buf) != LZ4_FRAME_MAGIC {
        return Ok(Lz4HeaderProbe::Sequential(magic_buf[..n].to_vec()));
    }

    let mut desc = [0u8; 2];
    let dn = read_exact_or_eof(reader, &mut desc)?;
    if dn < 2 {
        let mut prefix = Vec::with_capacity(4 + dn);
        prefix.extend_from_slice(&magic_buf);
        prefix.extend_from_slice(&desc[..dn]);
        return Ok(Lz4HeaderProbe::Sequential(prefix));
    }

    let flg = desc[0];
    let bd = desc[1];
    let version_ok = (flg & LZ4_FLG_VERSION_MASK) == LZ4_FLG_VERSION_BITS;
    let reserved_ok = (flg & LZ4_FLG_RESERVED_MASK) == 0;
    let indep = (flg & LZ4_FLG_INDEP_BLOCKS) != 0;
    let has_content_size = (flg & LZ4_FLG_CONTENT_SIZE) != 0;
    let has_dict_id = (flg & LZ4_FLG_DICT_ID) != 0;
    let max_block_bytes = match (bd >> 4) & 0x07 {
        4 => Some(64 * 1024),
        5 => Some(256 * 1024),
        6 => Some(1024 * 1024),
        7 => Some(4 * 1024 * 1024),
        8 => Some(8 * 1024 * 1024),
        _ => None,
    };

    let mut raw_desc = Vec::with_capacity(14);
    raw_desc.extend_from_slice(&desc);

    if has_content_size {
        let mut csize = [0u8; 8];
        let cn = read_exact_or_eof(reader, &mut csize)?;
        raw_desc.extend_from_slice(&csize[..cn]);
        if cn < 8 {
            let mut prefix = Vec::with_capacity(4 + raw_desc.len());
            prefix.extend_from_slice(&magic_buf);
            prefix.extend_from_slice(&raw_desc);
            return Ok(Lz4HeaderProbe::Sequential(prefix));
        }
    }

    if has_dict_id {
        let mut did = [0u8; 4];
        let d_n = read_exact_or_eof(reader, &mut did)?;
        raw_desc.extend_from_slice(&did[..d_n]);
        let mut prefix = Vec::with_capacity(4 + raw_desc.len());
        prefix.extend_from_slice(&magic_buf);
        prefix.extend_from_slice(&raw_desc);
        return Ok(Lz4HeaderProbe::Sequential(prefix));
    }

    let mut hc = [0u8; 1];
    let hn = read_exact_or_eof(reader, &mut hc)?;
    if hn == 0 {
        let mut prefix = Vec::with_capacity(4 + raw_desc.len());
        prefix.extend_from_slice(&magic_buf);
        prefix.extend_from_slice(&raw_desc);
        return Ok(Lz4HeaderProbe::Sequential(prefix));
    }

    let expected_hc = ((XxHash32::oneshot(0, &raw_desc) >> 8) & 0xff) as u8;
    let Some(max_block_bytes) = max_block_bytes else {
        let mut prefix = Vec::with_capacity(5 + raw_desc.len());
        prefix.extend_from_slice(&magic_buf);
        prefix.extend_from_slice(&raw_desc);
        prefix.push(hc[0]);
        return Ok(Lz4HeaderProbe::Sequential(prefix));
    };

    if !version_ok || !reserved_ok || !indep || hc[0] != expected_hc {
        let mut prefix = Vec::with_capacity(5 + raw_desc.len());
        prefix.extend_from_slice(&magic_buf);
        prefix.extend_from_slice(&raw_desc);
        prefix.push(hc[0]);
        return Ok(Lz4HeaderProbe::Sequential(prefix));
    }

    Ok(Lz4HeaderProbe::Parallel(Lz4FrameSpec {
        max_block_bytes,
        has_block_checksum: (flg & LZ4_FLG_BLOCK_CHECKSUM) != 0,
        has_content_checksum: (flg & LZ4_FLG_CONTENT_CHECKSUM) != 0,
    }))
}

struct Lz4ReadJob {
    index: usize,
    payload: Vec<u8>,
    is_uncompressed: bool,
    max_block_bytes: usize,
    expected_block_crc: Option<u32>,
}

struct SharedLz4ReadQueue {
    jobs: VecDeque<Lz4ReadJob>,
    closed: bool,
}

enum Lz4DecodedItem<R> {
    Block { buf: Vec<u8>, len: usize },
    FrameEnd { expected_content_crc: Option<u32> },
    SwitchSequential { prefix: Vec<u8>, reader: R },
}

enum Lz4ReaderState<R: Read + Send + 'static> {
    Init {
        reader: Option<R>,
        threads: usize,
    },
    Parallel {
        result_rx: mpsc::Receiver<io::Result<(usize, Lz4DecodedItem<R>)>>,
        pending: BTreeMap<usize, Lz4DecodedItem<R>>,
        next_index: usize,
        cur_block: Vec<u8>,
        cur_len: usize,
        cur_pos: usize,
        recycled_out: Arc<Mutex<Vec<Vec<u8>>>>,
        max_recycled: usize,
        content_hasher: XxHash32,
        queue: Arc<(Mutex<SharedLz4ReadQueue>, Condvar)>,
        cancel: Arc<AtomicBool>,
        handles: Vec<JoinHandle<()>>,
        feeder_done: bool,
    },
    Sequential {
        decoder: Box<dyn Read>,
    },
    Done,
}

/// Multi-threaded LZ4 Frame reader (`ParallelLz4Reader`).
///
/// Decodes standard LZ4 frames with independent blocks across worker threads while
/// transparently falling back to `lz4_flex::frame::FrameDecoder` for linked blocks,
/// dictionary frames, legacy frames, or single-threaded mode.
pub(crate) struct ParallelLz4Reader<R: Read + Send + 'static> {
    state: Lz4ReaderState<R>,
}

impl<R: Read + Send + 'static> ParallelLz4Reader<R> {
    pub(crate) fn new(reader: R, threads: usize) -> Self {
        Self {
            state: Lz4ReaderState::Init {
                reader: Some(reader),
                threads: threads.clamp(1, 16),
            },
        }
    }

    fn init_reader(&mut self) -> io::Result<()> {
        let Lz4ReaderState::Init { reader, threads } = &mut self.state else {
            return Ok(());
        };
        let mut inner = reader
            .take()
            .ok_or_else(|| io::Error::other("ParallelLz4Reader already initialized"))?;

        if *threads <= 1 {
            self.state = Lz4ReaderState::Sequential {
                decoder: Box::new(Lz4FrameDecoder::new(inner)),
            };
            return Ok(());
        }

        let first_spec = match probe_lz4_frame_header(&mut inner)? {
            Lz4HeaderProbe::Eof => {
                self.state = Lz4ReaderState::Done;
                return Ok(());
            }
            Lz4HeaderProbe::Sequential(prefix) => {
                self.state = Lz4ReaderState::Sequential {
                    decoder: Box::new(Lz4FrameDecoder::new(Cursor::new(prefix).chain(inner))),
                };
                return Ok(());
            }
            Lz4HeaderProbe::Parallel(spec) => spec,
        };

        let worker_count = (*threads).clamp(2, 32);
        let max_queued_jobs = worker_count.saturating_mul(2);
        let max_recycled = worker_count.saturating_mul(2);
        let cancel = Arc::new(AtomicBool::new(false));
        let queue = Arc::new((
            Mutex::new(SharedLz4ReadQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let recycled_out = Arc::new(Mutex::new(Vec::<Vec<u8>>::with_capacity(max_recycled)));
        let (res_tx, res_rx) = mpsc::channel::<io::Result<(usize, Lz4DecodedItem<R>)>>();
        let mut handles = Vec::with_capacity(worker_count + 1);

        for _ in 0..worker_count {
            let q = Arc::clone(&queue);
            let tx = res_tx.clone();
            let cancel_flag = Arc::clone(&cancel);
            let recycle = Arc::clone(&recycled_out);
            handles.push(thread::spawn(move || {
                loop {
                    if cancel_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let job = {
                        let (lock, cvar) = &*q;
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        while guard.jobs.is_empty()
                            && !guard.closed
                            && !cancel_flag.load(Ordering::Relaxed)
                        {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if cancel_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        match guard.jobs.pop_front() {
                            Some(j) => {
                                cvar.notify_one();
                                j
                            }
                            None if guard.closed => break,
                            None => continue,
                        }
                    };

                    let out_res = (|| -> io::Result<(usize, Lz4DecodedItem<R>)> {
                        if let Some(expected_crc) = job.expected_block_crc {
                            let actual_crc = XxHash32::oneshot(0, &job.payload);
                            if actual_crc != expected_crc {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "LZ4 block checksum mismatch",
                                ));
                            }
                        }
                        if job.is_uncompressed {
                            let len = job.payload.len();
                            return Ok((
                                job.index,
                                Lz4DecodedItem::Block {
                                    buf: job.payload,
                                    len,
                                },
                            ));
                        }
                        let mut out = recycle
                            .lock()
                            .ok()
                            .and_then(|mut pool| pool.pop())
                            .unwrap_or_default();
                        let written = crate::archive::codecs::lz4_native::decompress_block_into(
                            &job.payload,
                            &mut out,
                            job.max_block_bytes,
                        )
                        .map_err(|e| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!("LZ4 block decode error: {e}"),
                            )
                        })?;
                        Ok((
                            job.index,
                            Lz4DecodedItem::Block {
                                buf: out,
                                len: written,
                            },
                        ))
                    })();

                    let is_err = out_res.is_err();
                    if tx.send(out_res).is_err() || is_err {
                        break;
                    }
                }
            }));
        }

        let feeder_tx = res_tx.clone();
        let feeder_cancel = Arc::clone(&cancel);
        let feeder_queue = Arc::clone(&queue);
        drop(res_tx);
        handles.push(thread::spawn(move || {
            let close_queue = || {
                let (lock, cvar) = &*feeder_queue;
                if let Ok(mut guard) = lock.lock() {
                    guard.closed = true;
                    cvar.notify_all();
                }
            };
            let mut spec = first_spec;
            let mut next_index = 0usize;

            loop {
                if feeder_cancel.load(Ordering::Relaxed) {
                    break;
                }

                let mut len_buf = [0u8; 4];
                if let Err(err) = inner.read_exact(&mut len_buf) {
                    let _ = feeder_tx.send(Err(err));
                    break;
                }
                let raw_header = u32::from_le_bytes(len_buf);

                if raw_header == 0 {
                    let expected_content_crc = if spec.has_content_checksum {
                        let mut crc_buf = [0u8; 4];
                        if let Err(err) = inner.read_exact(&mut crc_buf) {
                            let _ = feeder_tx.send(Err(err));
                            break;
                        }
                        Some(u32::from_le_bytes(crc_buf))
                    } else {
                        None
                    };

                    let end_idx = next_index;
                    next_index += 1;
                    if feeder_tx
                        .send(Ok((
                            end_idx,
                            Lz4DecodedItem::FrameEnd {
                                expected_content_crc,
                            },
                        )))
                        .is_err()
                    {
                        break;
                    }

                    match probe_lz4_frame_header(&mut inner) {
                        Ok(Lz4HeaderProbe::Eof) => break,
                        Ok(Lz4HeaderProbe::Parallel(next_spec)) => {
                            spec = next_spec;
                            continue;
                        }
                        Ok(Lz4HeaderProbe::Sequential(prefix)) => {
                            let sw_idx = next_index;
                            let _ = feeder_tx.send(Ok((
                                sw_idx,
                                Lz4DecodedItem::SwitchSequential {
                                    prefix,
                                    reader: inner,
                                },
                            )));
                            break;
                        }
                        Err(err) => {
                            let _ = feeder_tx.send(Err(err));
                            break;
                        }
                    }
                }

                let is_uncompressed = (raw_header & LZ4_UNCOMPRESSED_BIT) != 0;
                let payload_len = (raw_header & !LZ4_UNCOMPRESSED_BIT) as usize;
                if payload_len > spec.max_block_bytes {
                    let _ = feeder_tx.send(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "LZ4 block size ({payload_len}) exceeds frame maximum ({})",
                            spec.max_block_bytes
                        ),
                    )));
                    break;
                }

                let mut payload = vec![0u8; payload_len];
                if let Err(err) = inner.read_exact(&mut payload) {
                    let _ = feeder_tx.send(Err(err));
                    break;
                }

                let expected_block_crc = if spec.has_block_checksum {
                    let mut crc_buf = [0u8; 4];
                    if let Err(err) = inner.read_exact(&mut crc_buf) {
                        let _ = feeder_tx.send(Err(err));
                        break;
                    }
                    Some(u32::from_le_bytes(crc_buf))
                } else {
                    None
                };

                let job_idx = next_index;
                next_index += 1;
                let (lock, cvar) = &*feeder_queue;
                let Ok(mut guard) = lock.lock() else {
                    break;
                };
                while guard.jobs.len() >= max_queued_jobs
                    && !guard.closed
                    && !feeder_cancel.load(Ordering::Relaxed)
                {
                    guard = match cvar.wait(guard) {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                }
                if feeder_cancel.load(Ordering::Relaxed) || guard.closed {
                    break;
                }
                guard.jobs.push_back(Lz4ReadJob {
                    index: job_idx,
                    payload,
                    is_uncompressed,
                    max_block_bytes: spec.max_block_bytes,
                    expected_block_crc,
                });
                cvar.notify_one();
            }
            close_queue();
        }));

        self.state = Lz4ReaderState::Parallel {
            result_rx: res_rx,
            pending: BTreeMap::new(),
            next_index: 0,
            cur_block: Vec::new(),
            cur_len: 0,
            cur_pos: 0,
            recycled_out,
            max_recycled,
            content_hasher: XxHash32::with_seed(0),
            queue,
            cancel,
            handles,
            feeder_done: false,
        };
        Ok(())
    }
}

impl<R: Read + Send + 'static> Drop for ParallelLz4Reader<R> {
    fn drop(&mut self) {
        if let Lz4ReaderState::Parallel {
            queue,
            cancel,
            handles,
            ..
        } = &mut self.state
        {
            cancel.store(true, Ordering::Relaxed);
            {
                let (lock, cvar) = &**queue;
                if let Ok(mut guard) = lock.lock() {
                    guard.closed = true;
                    cvar.notify_all();
                }
            }
            for h in handles.drain(..) {
                let _ = h.join();
            }
        }
    }
}

impl<R: Read + Send + 'static> Read for ParallelLz4Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        loop {
            match &mut self.state {
                Lz4ReaderState::Init { .. } => {
                    self.init_reader()?;
                }
                Lz4ReaderState::Done => return Ok(0),
                Lz4ReaderState::Sequential { decoder } => return decoder.read(buf),
                Lz4ReaderState::Parallel {
                    result_rx,
                    pending,
                    next_index,
                    cur_block,
                    cur_len,
                    cur_pos,
                    recycled_out,
                    max_recycled,
                    content_hasher,
                    queue,
                    cancel,
                    handles,
                    feeder_done,
                } => {
                    if *cur_pos < *cur_len {
                        let avail = *cur_len - *cur_pos;
                        let n = avail.min(buf.len());
                        buf[..n].copy_from_slice(&cur_block[*cur_pos..(*cur_pos + n)]);
                        *cur_pos += n;
                        return Ok(n);
                    }

                    if !cur_block.is_empty() {
                        let old = std::mem::take(cur_block);
                        *cur_len = 0;
                        *cur_pos = 0;
                        if let Ok(mut pool) = recycled_out.lock()
                            && pool.len() < *max_recycled
                        {
                            pool.push(old);
                        }
                    }

                    while !pending.contains_key(next_index) {
                        if *feeder_done {
                            for h in handles.drain(..) {
                                let _ = h.join();
                            }
                            self.state = Lz4ReaderState::Done;
                            return Ok(0);
                        }
                        match result_rx.recv() {
                            Ok(Ok((idx, item))) => {
                                pending.insert(idx, item);
                            }
                            Ok(Err(err)) => {
                                cancel.store(true, Ordering::Relaxed);
                                {
                                    let (lock, cvar) = &**queue;
                                    if let Ok(mut guard) = lock.lock() {
                                        guard.closed = true;
                                        cvar.notify_all();
                                    }
                                }
                                for h in handles.drain(..) {
                                    let _ = h.join();
                                }
                                self.state = Lz4ReaderState::Done;
                                return Err(err);
                            }
                            Err(_) => {
                                *feeder_done = true;
                                if pending.is_empty() {
                                    for h in handles.drain(..) {
                                        let _ = h.join();
                                    }
                                    self.state = Lz4ReaderState::Done;
                                    return Ok(0);
                                }
                            }
                        }
                    }

                    let item = pending.remove(next_index).unwrap();
                    *next_index += 1;

                    match item {
                        Lz4DecodedItem::Block {
                            buf: decoded,
                            len: decoded_len,
                        } => {
                            content_hasher.write(&decoded[..decoded_len]);
                            *cur_block = decoded;
                            *cur_len = decoded_len;
                            *cur_pos = 0;
                        }
                        Lz4DecodedItem::FrameEnd {
                            expected_content_crc,
                        } => {
                            if let Some(expected) = expected_content_crc {
                                let actual = content_hasher.finish_32();
                                if actual != expected {
                                    cancel.store(true, Ordering::Relaxed);
                                    {
                                        let (lock, cvar) = &**queue;
                                        if let Ok(mut guard) = lock.lock() {
                                            guard.closed = true;
                                            cvar.notify_all();
                                        }
                                    }
                                    for h in handles.drain(..) {
                                        let _ = h.join();
                                    }
                                    self.state = Lz4ReaderState::Done;
                                    return Err(io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "LZ4 frame content checksum mismatch",
                                    ));
                                }
                            }
                            *content_hasher = XxHash32::with_seed(0);
                        }
                        Lz4DecodedItem::SwitchSequential { prefix, reader } => {
                            for h in handles.drain(..) {
                                let _ = h.join();
                            }
                            self.state = Lz4ReaderState::Sequential {
                                decoder: Box::new(Lz4FrameDecoder::new(
                                    Cursor::new(prefix).chain(reader),
                                )),
                            };
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use bzip2_turbo::Compression as BzCompression;
    use bzip2_turbo::read::MultiBzDecoder;
    use bzip2_turbo::write::BzEncoder;
    use flate2::read::{GzDecoder, MultiGzDecoder};

    use super::*;

    #[test]
    fn parallel_gzip_roundtrips_with_strict_single_member_decoder() {
        for size in [0usize, 137, 6 * 1024 * 1024 + 321] {
            let payload: Vec<u8> = (0..size)
                .map(|i| b"fastzip-parallel-gzip-stream\n"[i % 29])
                .collect();
            let mut writer = ParallelGzipWriter::new(Vec::new(), 6, 4).unwrap();
            for chunk in payload.chunks(77_777) {
                writer.write_all(chunk).unwrap();
            }
            let compressed = writer.finish().unwrap();

            let mut decoded_single = Vec::new();
            GzDecoder::new(&compressed[..])
                .read_to_end(&mut decoded_single)
                .unwrap();
            assert_eq!(decoded_single, payload);

            let mut decoded_multi = Vec::new();
            MultiGzDecoder::new(&compressed[..])
                .read_to_end(&mut decoded_multi)
                .unwrap();
            assert_eq!(decoded_multi, payload);
        }
    }

    #[test]
    fn parallel_gzip_reader_roundtrips_and_verifies_crc() {
        let size = 6 * 1024 * 1024 + 543;
        let payload: Vec<u8> = (0..size)
            .map(|i| b"fastzip-parallel-gzip-reader-payload\n"[i % 37])
            .collect();

        let mut writer = ParallelGzipWriter::new(Vec::new(), 6, 4).unwrap();
        writer.write_all(&payload).unwrap();
        let compressed = writer.finish().unwrap();

        let temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(temp.path(), &compressed).unwrap();
        let mmap = unsafe { Mmap::map(temp.as_file()).unwrap() };
        let mut reader = ParallelGzipReader::try_from_mmap(Arc::new(mmap), 4)
            .expect("FZ single-member gzip should use parallel reader");
        assert!(reader.chunk_count() >= 2);
        let mut decoded = Vec::new();
        reader.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, payload);

        // Corrupt the CRC32 trailer and confirm ParallelGzipReader rejects it.
        let mut bad = compressed;
        let last_idx = bad.len() - 4;
        bad[last_idx] ^= 0x5A;
        let bad_temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(bad_temp.path(), &bad).unwrap();
        let bad_mmap = unsafe { Mmap::map(bad_temp.as_file()).unwrap() };
        let mut bad_reader = ParallelGzipReader::try_from_mmap(Arc::new(bad_mmap), 4)
            .expect("header + chunks intact so reader engages before trailer verify");
        let mut bad_out = Vec::new();
        assert!(bad_reader.read_to_end(&mut bad_out).is_err());
    }

    #[test]
    fn parallel_gzip_reader_falls_back_on_concatenated_members() {
        let payload_a: Vec<u8> = (0..(5 * 1024 * 1024 + 17))
            .map(|i| b"member-one-fastzip-parallel-gzip\n"[i % 33])
            .collect();
        let payload_b: Vec<u8> = (0..(3 * 1024 * 1024 + 29))
            .map(|i| b"member-two-concatenated-gzip-data\n"[i % 34])
            .collect();

        let mut wa = ParallelGzipWriter::new(Vec::new(), 6, 4).unwrap();
        wa.write_all(&payload_a).unwrap();
        let gz_a = wa.finish().unwrap();

        let mut wb = ParallelGzipWriter::new(Vec::new(), 6, 4).unwrap();
        wb.write_all(&payload_b).unwrap();
        let gz_b = wb.finish().unwrap();

        // Case 1: two FastZIP independent-chunk members concatenated
        let mut cat_fz = Vec::with_capacity(gz_a.len() + gz_b.len());
        cat_fz.extend_from_slice(&gz_a);
        cat_fz.extend_from_slice(&gz_b);
        let t1 = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(t1.path(), &cat_fz).unwrap();
        let m1 = unsafe { Mmap::map(t1.as_file()).unwrap() };
        assert!(ParallelGzipReader::try_from_mmap(Arc::new(m1), 4).is_none());

        let (mut r1, _) =
            crate::archive::native::open_parallel_gzip_reader_for_path(t1.path()).unwrap();
        let mut out1 = Vec::new();
        r1.read_to_end(&mut out1).unwrap();
        assert_eq!(out1.len(), payload_a.len() + payload_b.len());
        assert_eq!(&out1[..payload_a.len()], &payload_a[..]);
        assert_eq!(&out1[payload_a.len()..], &payload_b[..]);

        // Case 2: FastZIP member concatenated with standard GzEncoder member
        let mut std_enc = flate2::write::GzEncoder::new(Vec::new(), Compression::new(6));
        std_enc.write_all(&payload_b).unwrap();
        let gz_std = std_enc.finish().unwrap();
        let mut cat_mixed = Vec::with_capacity(gz_a.len() + gz_std.len());
        cat_mixed.extend_from_slice(&gz_a);
        cat_mixed.extend_from_slice(&gz_std);
        let t2 = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(t2.path(), &cat_mixed).unwrap();
        let m2 = unsafe { Mmap::map(t2.as_file()).unwrap() };
        assert!(ParallelGzipReader::try_from_mmap(Arc::new(m2), 4).is_none());

        let (mut r2, _) =
            crate::archive::native::open_parallel_gzip_reader_for_path(t2.path()).unwrap();
        let mut out2 = Vec::new();
        r2.read_to_end(&mut out2).unwrap();
        assert_eq!(out2.len(), payload_a.len() + payload_b.len());
        assert_eq!(&out2[..payload_a.len()], &payload_a[..]);
        assert_eq!(&out2[payload_a.len()..], &payload_b[..]);
    }

    #[test]
    fn parallel_gzip_reader_returns_none_for_standard_gzip() {
        let payload = vec![b'A'; 5 * 1024 * 1024 + 123];
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), Compression::new(6));
        enc.write_all(&payload).unwrap();
        let compressed = enc.finish().unwrap();

        let temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(temp.path(), &compressed).unwrap();
        let mmap = unsafe { Mmap::map(temp.as_file()).unwrap() };
        assert!(ParallelGzipReader::try_from_mmap(Arc::new(mmap), 4).is_none());
    }

    #[test]
    fn parallel_bzip2_roundtrips_with_multi_stream_decoder() {
        for size in [0usize, 256, 3 * 1024 * 1024 + 513] {
            let payload: Vec<u8> = (0..size)
                .map(|i| b"fastzip-parallel-bzip2-payload\n"[i % 31])
                .collect();
            let mut writer = ParallelBzip2Writer::new(Vec::new(), 6, 4);
            writer.write_all(&payload).unwrap();
            let compressed = writer.finish().unwrap();

            let mut decoded = Vec::new();
            MultiBzDecoder::new(&compressed[..])
                .read_to_end(&mut decoded)
                .unwrap();
            assert_eq!(decoded, payload);
        }
    }

    #[test]
    fn parallel_bzip2_decodes_single_and_multi_stream_with_mibz2() {
        let compressible: Vec<u8> = (0..(3 * 1024 * 1024 + 777))
            .map(|i| b"fastzip-mibz2-parallel-bzip2\n"[i % 29])
            .collect();

        // Single-stream standard BZip2 encoded via bzip2 crate
        let mut single_enc = BzEncoder::new(Vec::new(), BzCompression::new(6));
        single_enc.write_all(&compressible).unwrap();
        let single_bz2 = single_enc.finish().unwrap();

        let mut out_single = Vec::new();
        open_parallel_bzip2_reader(Cursor::new(single_bz2))
            .read_to_end(&mut out_single)
            .unwrap();
        assert_eq!(out_single, compressible);

        // Multi-stream BZip2 encoded via ParallelBzip2Writer
        let mut multi_enc = ParallelBzip2Writer::new(Vec::new(), 6, 4);
        multi_enc.write_all(&compressible).unwrap();
        let multi_bz2 = multi_enc.finish().unwrap();

        let mut out_multi = Vec::new();
        open_parallel_bzip2_reader(Cursor::new(multi_bz2))
            .read_to_end(&mut out_multi)
            .unwrap();
        assert_eq!(out_multi, compressible);

        // Empty payload
        let empty_enc = ParallelBzip2Writer::new(Vec::new(), 6, 4);
        let empty_bz2 = empty_enc.finish().unwrap();
        let mut out_empty = Vec::new();
        open_parallel_bzip2_reader(Cursor::new(empty_bz2))
            .read_to_end(&mut out_empty)
            .unwrap();
        assert!(out_empty.is_empty());
    }

    #[test]
    fn bzip2_handles_large_single_byte_bucket_without_abort() {
        // Construct a 900 KiB payload with >300 KiB of 0x00 bytes distributed across
        // pairs/singletons so the 0x00 BWT bucket exceeds 0x40000 (where libbz2-rs-sys 0.2.3
        // aborted with internal error 1002).
        let mut payload = Vec::with_capacity(900 * 1024);
        for i in 0..(300 * 1024) {
            payload.push(0x00);
            payload.push(((i * 37) ^ (i >> 3) | 1) as u8);
            if i % 3 == 0 {
                payload.push(((i * 13) | 1) as u8);
            }
            if payload.len() >= 900 * 1024 {
                break;
            }
        }
        payload.truncate(900 * 1024);

        let mut writer = ParallelBzip2Writer::new(Vec::new(), 6, 4);
        writer.write_all(&payload).unwrap();
        let compressed = writer.finish().unwrap();

        let mut out_std = Vec::new();
        MultiBzDecoder::new(Cursor::new(&compressed))
            .read_to_end(&mut out_std)
            .unwrap();
        assert_eq!(out_std, payload);

        let mut out_par = Vec::new();
        open_parallel_bzip2_reader(Cursor::new(compressed))
            .read_to_end(&mut out_par)
            .unwrap();
        assert_eq!(out_par, payload);
    }

    #[test]
    fn parallel_lz4_roundtrips_with_standard_and_parallel_decoders() {
        // Compressible + incompressible mixed 14 MiB payload across multiple 4 MiB blocks
        let mut payload = Vec::with_capacity(14 * 1024 * 1024 + 123);
        for i in 0..(9 * 1024 * 1024 + 123) {
            payload.push(b"fastzip-parallel-lz4-frame-compressible-block\n"[i % 46]);
        }
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..(5 * 1024 * 1024) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            payload.push((state >> 24) as u8);
        }

        for test_slice in [&[][..], &payload[..137], &payload[..]] {
            let mut writer = ParallelLz4Writer::new(Vec::new(), 4).unwrap();
            for chunk in test_slice.chunks(99_991) {
                writer.write_all(chunk).unwrap();
            }
            let compressed = writer.finish().unwrap();

            let mut decoded_std = Vec::new();
            Lz4FrameDecoder::new(&compressed[..])
                .read_to_end(&mut decoded_std)
                .unwrap();
            assert_eq!(decoded_std, test_slice);

            let mut decoded_par = Vec::new();
            ParallelLz4Reader::new(Cursor::new(compressed.clone()), 4)
                .read_to_end(&mut decoded_par)
                .unwrap();
            assert_eq!(decoded_par, test_slice);
        }

        // Concatenated LZ4 frames + linked-block fallback via ParallelLz4Reader
        let part_a = b"first-concatenated-frame-payload".repeat(250_000);
        let part_b = b"second-concatenated-frame-payload".repeat(150_000);
        let mut w1 = ParallelLz4Writer::new(Vec::new(), 4).unwrap();
        w1.write_all(&part_a).unwrap();
        let mut combined = w1.finish().unwrap();

        let linked_info = lz4_flex::frame::FrameInfo::new()
            .block_size(lz4_flex::frame::BlockSize::Max64KB)
            .block_mode(lz4_flex::frame::BlockMode::Linked);
        let mut w2 = lz4_flex::frame::FrameEncoder::with_frame_info(linked_info, Vec::new());
        w2.write_all(&part_b).unwrap();
        combined.extend_from_slice(&w2.finish().unwrap());

        let mut expected = part_a;
        expected.extend_from_slice(&part_b);
        let mut decoded_concat = Vec::new();
        ParallelLz4Reader::new(Cursor::new(combined), 4)
            .read_to_end(&mut decoded_concat)
            .unwrap();
        assert_eq!(decoded_concat, expected);
    }

    #[test]
    fn parallel_zstd_roundtrips_with_standard_and_parallel_decoders() {
        let mut payload = Vec::with_capacity(20 * 1024 * 1024 + 333);
        for i in 0..(14 * 1024 * 1024 + 333) {
            payload.push(b"fastzip-parallel-zstd-frame-compressible-block\n"[i % 47]);
        }
        let mut state: u64 = 0x517c_c1b7_2722_0a95;
        for _ in 0..(6 * 1024 * 1024) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            payload.push((state >> 16) as u8);
        }

        // Multi-frame ZSTD roundtrip & standard single-threaded decoder compatibility
        let mut writer = ParallelZstdWriter::new(Vec::new(), 9, 4).unwrap();
        for chunk in payload.chunks(131_071) {
            writer.write_all(chunk).unwrap();
        }
        let compressed = writer.finish().unwrap();

        let mut decoded_std = Vec::new();
        zstd::stream::Decoder::new(&compressed[..])
            .unwrap()
            .read_to_end(&mut decoded_std)
            .unwrap();
        assert_eq!(decoded_std, payload);

        let dir = tempfile::tempdir().unwrap();
        let multi_path = dir.path().join("multi.zst");
        std::fs::write(&multi_path, &compressed).unwrap();
        let file = std::fs::File::open(&multi_path).unwrap();
        let mmap = unsafe { Mmap::map(&file).unwrap() };
        let mut par = ParallelZstdReader::try_from_mmap(Arc::new(mmap), 4)
            .expect("multi-frame .zst should use ParallelZstdReader");
        assert!(par.frame_count() >= 2);
        let mut decoded_par = Vec::new();
        par.read_to_end(&mut decoded_par).unwrap();
        assert_eq!(decoded_par, payload);

        // Empty 0-byte payload roundtrip via standard decoder
        let empty_writer = ParallelZstdWriter::new(Vec::new(), 9, 4).unwrap();
        let empty_zst = empty_writer.finish().unwrap();
        let mut empty_out = Vec::new();
        zstd::stream::Decoder::new(&empty_zst[..])
            .unwrap()
            .read_to_end(&mut empty_out)
            .unwrap();
        assert!(empty_out.is_empty());

        // Single-frame ZSTD cleanly returns None from try_from_mmap
        let single_zst = zstd::encode_all(&payload[..512 * 1024], 3).unwrap();
        let single_path = dir.path().join("single.zst");
        std::fs::write(&single_path, &single_zst).unwrap();
        let single_file = std::fs::File::open(&single_path).unwrap();
        let single_mmap = unsafe { Mmap::map(&single_file).unwrap() };
        assert!(ParallelZstdReader::try_from_mmap(Arc::new(single_mmap), 4).is_none());
    }

    #[test]
    fn mmap_parallel_zstd_lz4_and_gzip_extract_and_test_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let payload: Vec<u8> = (0..(10 * 1024 * 1024 + 4321))
            .map(|i| b"fastzip-mmap-parallel-stream-payload-0123456789\n"[i % 48])
            .collect();

        // 1. Multi-frame ZSTD extract + test + single-frame None fallback
        let mut zst_writer = ParallelZstdWriter::new(Vec::new(), 3, 4).unwrap();
        zst_writer.write_all(&payload).unwrap();
        let zst_bytes = zst_writer.finish().unwrap();
        let zst_dest = dir.path().join("zst_out.bin");
        assert_eq!(
            try_extract_zstd_mmap_parallel(&zst_bytes, &zst_dest, &mut || false)
                .unwrap()
                .unwrap(),
            payload.len() as u64
        );
        assert_eq!(std::fs::read(&zst_dest).unwrap(), payload);
        assert_eq!(
            try_test_zstd_mmap_parallel(&zst_bytes).unwrap().unwrap(),
            payload.len() as u64
        );
        let single_zst = zstd::encode_all(&payload[..128 * 1024], 3).unwrap();
        assert!(try_extract_zstd_mmap_parallel(&single_zst, &zst_dest, &mut || false).is_none());

        // 2. Multi-block LZ4 extract + test + short-block fallback + corrupt checksum error
        let mut lz4_writer = ParallelLz4Writer::new(Vec::new(), 4).unwrap();
        lz4_writer.write_all(&payload).unwrap();
        let lz4_bytes = lz4_writer.finish().unwrap();
        let lz4_dest = dir.path().join("lz4_out.bin");
        assert_eq!(
            try_extract_lz4_mmap_parallel(&lz4_bytes, &lz4_dest, &mut || false)
                .unwrap()
                .unwrap(),
            payload.len() as u64
        );
        assert_eq!(std::fs::read(&lz4_dest).unwrap(), payload);
        assert_eq!(
            try_test_lz4_mmap_parallel(&lz4_bytes).unwrap().unwrap(),
            payload.len() as u64
        );

        let mut bad_lz4 = lz4_bytes.clone();
        let block_crc_pos = bad_lz4.len() - 5;
        bad_lz4[block_crc_pos] ^= 0xFF;
        let bad_lz4_dest = dir.path().join("bad_lz4.bin");
        assert!(
            try_extract_lz4_mmap_parallel(&bad_lz4, &bad_lz4_dest, &mut || false)
                .unwrap()
                .is_err()
        );
        assert!(!bad_lz4_dest.exists());

        // Also ensure external LZ4 frames carrying C.Checksum detect trailing corruption.
        let mut ext_lz4_enc = lz4_flex::frame::FrameEncoder::with_frame_info(
            lz4_flex::frame::FrameInfo::new()
                .block_size(lz4_flex::frame::BlockSize::Max4MB)
                .block_mode(lz4_flex::frame::BlockMode::Independent)
                .content_checksum(true),
            Vec::new(),
        );
        ext_lz4_enc.write_all(&payload).unwrap();
        let mut bad_ext_lz4 = ext_lz4_enc.finish().unwrap();
        let ext_last = bad_ext_lz4.len() - 1;
        bad_ext_lz4[ext_last] ^= 0xFF;
        assert!(
            try_extract_lz4_mmap_parallel(&bad_ext_lz4, &bad_lz4_dest, &mut || false)
                .unwrap()
                .is_err()
        );
        assert!(!bad_lz4_dest.exists());

        // Short non-final LZ4 block (valid linked/flushed block < max_block_bytes) cleanly falls back (None)
        let mut short_lz4_writer = lz4_flex::frame::FrameEncoder::with_frame_info(
            lz4_flex::frame::FrameInfo::new()
                .block_size(lz4_flex::frame::BlockSize::Max4MB)
                .block_mode(lz4_flex::frame::BlockMode::Independent),
            Vec::new(),
        );
        short_lz4_writer.write_all(&payload[..300_000]).unwrap();
        short_lz4_writer.flush().unwrap();
        short_lz4_writer
            .write_all(&payload[300_000..600_000])
            .unwrap();
        let short_lz4_bytes = short_lz4_writer.finish().unwrap();
        let short_dest = dir.path().join("short_lz4.bin");
        assert!(
            try_extract_lz4_mmap_parallel(&short_lz4_bytes, &short_dest, &mut || false).is_none()
        );
        assert!(!short_dest.exists());

        // 3. FZ parallel GZIP extract + test + concatenated fallback + corrupt CRC
        let mut gz_writer = ParallelGzipWriter::new(Vec::new(), 6, 4).unwrap();
        gz_writer.write_all(&payload).unwrap();
        let gz_bytes = gz_writer.finish().unwrap();
        let gz_dest = dir.path().join("gz_out.bin");
        assert_eq!(
            try_extract_gzip_mmap_parallel(&gz_bytes, &gz_dest, &mut || false)
                .unwrap()
                .unwrap(),
            payload.len() as u64
        );
        assert_eq!(std::fs::read(&gz_dest).unwrap(), payload);
        assert_eq!(
            try_test_gzip_mmap_parallel(&gz_bytes).unwrap().unwrap(),
            payload.len() as u64
        );

        let mut concat_gz = gz_bytes.clone();
        concat_gz.extend_from_slice(&gz_bytes);
        assert!(try_extract_gzip_mmap_parallel(&concat_gz, &gz_dest, &mut || false).is_none());

        let mut bad_gz = gz_bytes.clone();
        let crc_pos = bad_gz.len() - 8;
        bad_gz[crc_pos] ^= 0xFF;
        let bad_gz_dest = dir.path().join("bad_gz.bin");
        assert!(
            try_extract_gzip_mmap_parallel(&bad_gz, &bad_gz_dest, &mut || false)
                .unwrap()
                .is_err()
        );
        assert!(!bad_gz_dest.exists());
    }

    #[test]
    fn mmap_parallel_stream_compressors_roundtrip_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let payload: Vec<u8> = (0..(10 * 1024 * 1024 + 3333))
            .map(|i| b"fastzip-mmap-parallel-compress-roundtrip-0123456789\n"[i % 52])
            .collect();

        // 1. LZ4 zero-copy mmap compressor (B.Checksum + C.Size, no C.Checksum)
        let mut lz4_out = Vec::new();
        compress_lz4_mmap_parallel(&payload, &mut lz4_out, 3, 4, &mut |_| {}, &mut || false)
            .unwrap();

        let mut lz4_hc_out = Vec::new();
        compress_lz4_mmap_parallel(&payload, &mut lz4_hc_out, 12, 4, &mut |_| {}, &mut || false)
            .unwrap();
        assert!(lz4_hc_out.len() <= lz4_out.len());
        let mut hc_decoded = Vec::new();
        Lz4FrameDecoder::new(&lz4_hc_out[..])
            .read_to_end(&mut hc_decoded)
            .unwrap();
        assert_eq!(hc_decoded, payload);
        let flg = lz4_out[4];
        assert_ne!(flg & LZ4_FLG_BLOCK_CHECKSUM, 0);
        assert_ne!(flg & LZ4_FLG_CONTENT_SIZE, 0);
        assert_eq!(flg & LZ4_FLG_CONTENT_CHECKSUM, 0);
        let declared_size = u64::from_le_bytes(lz4_out[6..14].try_into().unwrap());
        assert_eq!(declared_size, payload.len() as u64);

        let mut lz4_std_decoded = Vec::new();
        Lz4FrameDecoder::new(&lz4_out[..])
            .read_to_end(&mut lz4_std_decoded)
            .unwrap();
        assert_eq!(lz4_std_decoded, payload);
        let lz4_dest = dir.path().join("lz4_mmap.bin");
        assert_eq!(
            try_extract_lz4_mmap_parallel(&lz4_out, &lz4_dest, &mut || false)
                .unwrap()
                .unwrap(),
            payload.len() as u64
        );
        assert_eq!(std::fs::read(&lz4_dest).unwrap(), payload);
        assert_eq!(
            try_test_lz4_mmap_parallel(&lz4_out).unwrap().unwrap(),
            payload.len() as u64
        );

        // 2. ZSTD zero-copy mmap compressor
        let mut zst_out = Vec::new();
        compress_zstd_mmap_parallel(&payload, &mut zst_out, 3, 4, &mut |_| {}, &mut || false)
            .unwrap();
        let mut zst_std_decoded = Vec::new();
        zstd::stream::Decoder::new(&zst_out[..])
            .unwrap()
            .read_to_end(&mut zst_std_decoded)
            .unwrap();
        assert_eq!(zst_std_decoded, payload);
        let zst_dest = dir.path().join("zst_mmap.bin");
        assert_eq!(
            try_extract_zstd_mmap_parallel(&zst_out, &zst_dest, &mut || false)
                .unwrap()
                .unwrap(),
            payload.len() as u64
        );
        assert_eq!(std::fs::read(&zst_dest).unwrap(), payload);
        assert_eq!(
            try_test_zstd_mmap_parallel(&zst_out).unwrap().unwrap(),
            payload.len() as u64
        );

        // 3. GZIP zero-copy mmap compressor at level 6 (FZ parallel) and level 8 (32 KiB dict)
        let mut gz6_out = Vec::new();
        compress_gzip_mmap_parallel(&payload, &mut gz6_out, 6, 4, &mut |_| {}, &mut || false)
            .unwrap();
        let mut gz6_std = Vec::new();
        GzDecoder::new(&gz6_out[..])
            .read_to_end(&mut gz6_std)
            .unwrap();
        assert_eq!(gz6_std, payload);
        let gz_dest = dir.path().join("gz_mmap.bin");
        assert_eq!(
            try_extract_gzip_mmap_parallel(&gz6_out, &gz_dest, &mut || false)
                .unwrap()
                .unwrap(),
            payload.len() as u64
        );
        assert_eq!(std::fs::read(&gz_dest).unwrap(), payload);
        assert_eq!(
            try_test_gzip_mmap_parallel(&gz6_out).unwrap().unwrap(),
            payload.len() as u64
        );

        let mut gz8_out = Vec::new();
        compress_gzip_mmap_parallel(&payload, &mut gz8_out, 8, 4, &mut |_| {}, &mut || false)
            .unwrap();
        let mut gz8_std = Vec::new();
        MultiGzDecoder::new(&gz8_out[..])
            .read_to_end(&mut gz8_std)
            .unwrap();
        assert_eq!(gz8_std, payload);

        // 4. BZIP2 zero-copy mmap compressor
        let mut bz2_out = Vec::new();
        compress_bzip2_mmap_parallel(&payload, &mut bz2_out, 6, 4, &mut |_| {}, &mut || false)
            .unwrap();
        let mut bz2_std = Vec::new();
        MultiBzDecoder::new(&bz2_out[..])
            .read_to_end(&mut bz2_std)
            .unwrap();
        assert_eq!(bz2_std, payload);

        // 5. Cancellation mid-stream returns Interrupted (threads=1 => wave_size=2 across 6 2 MiB chunks)
        let mut calls = 0usize;
        let cancel_res =
            compress_gzip_mmap_parallel(&payload, &mut Vec::new(), 6, 1, &mut |_| {}, &mut || {
                calls += 1;
                calls > 1
            });
        assert_eq!(cancel_res.unwrap_err().kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn zstd_mmap_test_reuses_tls_buffer_from_small_to_large_frame() {
        let sizes = [200 * 1024usize, 300 * 1024usize, 512 * 1024usize];
        let mut concatenated = Vec::new();
        for (frame_idx, &sz) in sizes.iter().enumerate() {
            let mut frame_data = vec![0u8; sz];
            for (i, byte) in frame_data.iter_mut().enumerate() {
                *byte = ((i * 31 + frame_idx * 17 + (i >> 8)) & 0xFF) as u8;
            }
            let compressed = zstd::bulk::compress(&frame_data, 3).unwrap();
            concatenated.extend_from_slice(&compressed);
        }

        let expected_total: u64 = sizes.iter().map(|&sz| sz as u64).sum();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        pool.install(|| {
            assert_eq!(
                try_test_zstd_mmap_parallel(&concatenated).unwrap().unwrap(),
                expected_total
            );

            let small_input: Vec<u8> = (0..100 * 1024usize)
                .map(|i| ((i * 13 + (i >> 7)) & 0xFF) as u8)
                .collect();
            let large_input: Vec<u8> = (0..512 * 1024usize)
                .map(|i| ((i * 29 + (i >> 9)) & 0xFF) as u8)
                .collect();

            let mut small_out = Vec::new();
            compress_zstd_mmap_parallel(
                &small_input,
                &mut small_out,
                3,
                1,
                &mut |_| {},
                &mut || false,
            )
            .unwrap();

            let mut large_out = Vec::new();
            compress_zstd_mmap_parallel(
                &large_input,
                &mut large_out,
                3,
                1,
                &mut |_| {},
                &mut || false,
            )
            .unwrap();

            let mut decoded = Vec::new();
            zstd::stream::Decoder::new(&large_out[..])
                .unwrap()
                .read_to_end(&mut decoded)
                .unwrap();
            assert_eq!(decoded, large_input);
        });
    }
}

const ZSTD_PAR_DECODE_MAX_FRAME_BYTES: u64 = 64 * 1024 * 1024;
const ZSTD_PAR_DECODE_BUDGET_BYTES: usize = 256 * 1024 * 1024;

pub(crate) fn zstd_parallel_profile(level: i32, requested_threads: usize) -> (usize, usize) {
    if level <= 3 {
        (2 * 1024 * 1024, requested_threads.clamp(1, 32))
    } else if level <= 9 {
        (4 * 1024 * 1024, requested_threads.clamp(1, 32))
    } else if level <= 15 {
        (8 * 1024 * 1024, requested_threads.clamp(1, 16))
    } else {
        (16 * 1024 * 1024, requested_threads.clamp(1, 8))
    }
}

fn build_zstd_bulk_compressor<'d>(
    level: i32,
    frame_bytes: usize,
    dict: Option<&'d [u8]>,
) -> io::Result<ZstdBulkCompressor<'d>> {
    let mut comp = match dict {
        Some(d) => ZstdBulkCompressor::with_dictionary(level, d)?,
        None => ZstdBulkCompressor::new(level)?,
    };
    let _ = comp.include_checksum(true);
    if frame_bytes >= 16 * 1024 * 1024 {
        let _ = comp.long_distance_matching(true);
    }
    Ok(comp)
}

#[cfg(test)]
pub(crate) fn compress_zstd_mmap_parallel<W: Write>(
    mmap: &[u8],
    writer: &mut W,
    level: i32,
    threads: usize,
    progress: &mut impl FnMut(u64),
    should_cancel: &mut impl FnMut() -> bool,
) -> io::Result<()> {
    compress_zstd_mmap_parallel_with_dict(
        mmap,
        writer,
        level,
        threads,
        None,
        progress,
        should_cancel,
    )
}

pub(crate) fn compress_zstd_mmap_parallel_with_dict<W: Write>(
    mmap: &[u8],
    writer: &mut W,
    level: i32,
    threads: usize,
    dict: Option<&[u8]>,
    progress: &mut impl FnMut(u64),
    should_cancel: &mut impl FnMut() -> bool,
) -> io::Result<()> {
    if mmap.is_empty() {
        let mut comp = build_zstd_bulk_compressor(level, 0, dict)?;
        let z = comp.compress(b"")?;
        writer.write_all(&z)?;
        return Ok(());
    }

    let (frame_bytes, raw_workers) = zstd_parallel_profile(level, threads);
    let worker_count = if level >= 10 {
        super::platform::HardwareTopology::current().heavy_compress_threads(raw_workers)
    } else {
        raw_workers
    };
    let total_frames = mmap.len().div_ceil(frame_bytes);
    let max_inflight = worker_count.saturating_mul(2).max(2);
    let comp_pool = FrameBufPool::new(
        max_inflight.saturating_add(2),
        zstd_safe::compress_bound(frame_bytes),
    );

    run_ordered_mmap_pipeline(
        total_frames,
        worker_count,
        max_inflight,
        should_cancel,
        || build_zstd_bulk_compressor(level, frame_bytes, dict),
        |comp, idx| {
            let start = idx * frame_bytes;
            let end = (start + frame_bytes).min(mmap.len());
            let slice = &mmap[start..end];
            let mut out_buf = comp_pool.pop();
            let needed = zstd_safe::compress_bound(slice.len());
            if out_buf.capacity() < needed {
                out_buf.reserve(needed);
            }
            let written = comp.compress_to_buffer(slice, &mut out_buf)?;
            Ok((out_buf, written, slice.len() as u64))
        },
        |(compressed, written, raw_len)| {
            writer.write_all(&compressed[..written])?;
            comp_pool.push(compressed);
            if raw_len > 0 {
                progress(raw_len);
            }
            Ok(())
        },
    )
}

struct ZstdWriteJob {
    index: usize,
    data: Vec<u8>,
}

struct ZstdWriteResult {
    index: usize,
    compressed: Vec<u8>,
    written: usize,
    recycled_data: Vec<u8>,
}

struct SharedZstdWriteQueue {
    jobs: VecDeque<ZstdWriteJob>,
    closed: bool,
}

/// Multi-threaded standard ZSTD Writer emitting concatenated independent RFC 8878 frames.
///
/// Each frame declares its uncompressed `Frame_Content_Size` and optional xxHash64 content
/// checksum, allowing standard single-threaded decoders (`zstd -d`) to read seamlessly while
/// enabling multi-core random-frame decompression via [`ParallelZstdReader`].
pub(crate) struct ParallelZstdWriter<W: Write> {
    inner: Option<W>,
    level: i32,
    frame_bytes: usize,
    worker_count: usize,
    max_inflight: usize,
    inflight_count: usize,
    next_submit_index: usize,
    next_write_index: usize,
    pending_outputs: BTreeMap<usize, ZstdWriteResult>,
    active_buf: Vec<u8>,
    finished: bool,
    first_error: Option<io::Error>,
    dict: Option<Arc<Vec<u8>>>,

    queue: Arc<(Mutex<SharedZstdWriteQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_rx: mpsc::Receiver<io::Result<ZstdWriteResult>>,
    recycled_buffers: Vec<Vec<u8>>,
    comp_pool: Arc<FrameBufPool>,
    workers: Vec<JoinHandle<()>>,
}

impl<W: Write> ParallelZstdWriter<W> {
    #[cfg(test)]
    pub(crate) fn new(writer: W, level: i32, threads: usize) -> io::Result<Self> {
        Self::new_with_dict(writer, level, threads, None)
    }

    pub(crate) fn new_with_dict(
        writer: W,
        level: i32,
        threads: usize,
        dict: Option<Arc<Vec<u8>>>,
    ) -> io::Result<Self> {
        let (frame_bytes, worker_count) = zstd_parallel_profile(level, threads);
        let max_inflight = worker_count.saturating_mul(2).max(2);
        let comp_pool = Arc::new(FrameBufPool::new(
            max_inflight.saturating_add(2),
            zstd_safe::compress_bound(frame_bytes),
        ));

        let queue = Arc::new((
            Mutex::new(SharedZstdWriteQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let cancel = Arc::clone(&cancel);
            let result_tx = result_tx.clone();
            let comp_pool = Arc::clone(&comp_pool);
            let dict = dict.clone();
            workers.push(thread::spawn(move || {
                zstd_write_worker_loop(
                    level,
                    frame_bytes,
                    dict,
                    queue,
                    cancel,
                    result_tx,
                    comp_pool,
                );
            }));
        }

        Ok(Self {
            inner: Some(writer),
            level,
            frame_bytes,
            worker_count,
            max_inflight,
            inflight_count: 0,
            next_submit_index: 0,
            next_write_index: 0,
            pending_outputs: BTreeMap::new(),
            active_buf: Vec::with_capacity(frame_bytes),
            finished: false,
            first_error: None,
            dict,
            queue,
            cancel,
            result_rx,
            recycled_buffers: Vec::new(),
            comp_pool,
            workers,
        })
    }

    fn inner_mut(&mut self) -> io::Result<&mut W> {
        self.inner
            .as_mut()
            .ok_or_else(|| io::Error::other("ParallelZstdWriter already finished"))
    }

    fn take_frame_buffer(&mut self) -> Vec<u8> {
        if let Some(mut buf) = self.recycled_buffers.pop() {
            buf.clear();
            buf
        } else {
            Vec::with_capacity(self.frame_bytes)
        }
    }

    fn handle_worker_result(&mut self, res: io::Result<ZstdWriteResult>) -> io::Result<()> {
        self.inflight_count = self.inflight_count.saturating_sub(1);
        match res {
            Ok(out) => {
                self.pending_outputs.insert(out.index, out);
                Ok(())
            }
            Err(err) => {
                if self.first_error.is_none() {
                    self.first_error = Some(err);
                }
                self.cancel.store(true, Ordering::Relaxed);
                Err(self
                    .first_error
                    .as_ref()
                    .map(|e| io::Error::new(e.kind(), e.to_string()))
                    .unwrap_or_else(|| io::Error::other("Parallel ZSTD compression error")))
            }
        }
    }

    fn drain_ready_results(&mut self) -> io::Result<()> {
        while let Ok(res) = self.result_rx.try_recv() {
            self.handle_worker_result(res)?;
        }
        self.flush_ordered_outputs()
    }

    fn wait_for_one_result(&mut self) -> io::Result<()> {
        let res = self
            .result_rx
            .recv()
            .map_err(|_| io::Error::other("Parallel ZSTD worker disconnected unexpectedly"))?;
        self.handle_worker_result(res)?;
        self.drain_ready_results()
    }

    fn flush_ordered_outputs(&mut self) -> io::Result<()> {
        while let Some(mut chunk) = self.pending_outputs.remove(&self.next_write_index) {
            let writer = self.inner_mut()?;
            writer.write_all(&chunk.compressed[..chunk.written])?;
            self.comp_pool.push(chunk.compressed);
            if self.recycled_buffers.len() < self.worker_count.saturating_mul(2) {
                chunk.recycled_data.clear();
                self.recycled_buffers.push(chunk.recycled_data);
            }
            self.next_write_index += 1;
        }
        Ok(())
    }

    fn submit_frame(&mut self, data: Vec<u8>) -> io::Result<()> {
        if let Some(err) = self.first_error.take() {
            return Err(err);
        }
        if data.is_empty() {
            return Ok(());
        }

        self.drain_ready_results()?;
        while self.inflight_count >= self.max_inflight {
            self.wait_for_one_result()?;
        }

        let index = self.next_submit_index;
        self.next_submit_index += 1;
        self.inflight_count += 1;

        let (lock, cvar) = &*self.queue;
        {
            let mut guard = lock
                .lock()
                .map_err(|_| io::Error::other("Parallel ZSTD queue lock poisoned"))?;
            guard.jobs.push_back(ZstdWriteJob { index, data });
        }
        cvar.notify_one();
        Ok(())
    }

    fn shutdown_workers(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            cvar.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }

    pub(crate) fn finish(mut self) -> io::Result<W> {
        self.finished = true;

        if let Some(err) = self.first_error.take() {
            self.shutdown_workers();
            return Err(err);
        }

        let res = (|| -> io::Result<()> {
            let tail_buf = std::mem::take(&mut self.active_buf);
            if !tail_buf.is_empty() {
                self.submit_frame(tail_buf)?;
            }

            {
                let (lock, cvar) = &*self.queue;
                let mut guard = lock
                    .lock()
                    .map_err(|_| io::Error::other("Parallel ZSTD queue lock poisoned"))?;
                guard.closed = true;
                cvar.notify_all();
            }

            while self.inflight_count > 0 {
                self.wait_for_one_result()?;
            }
            self.flush_ordered_outputs()?;

            if let Some(err) = self.first_error.take() {
                return Err(err);
            }

            if self.next_write_index == 0 {
                let empty_frame = {
                    let mut comp = build_zstd_bulk_compressor(
                        self.level,
                        0,
                        self.dict.as_deref().map(|v| v.as_slice()),
                    )?;
                    comp.compress(&[])?
                };
                self.inner_mut()?.write_all(&empty_frame)?;
            }

            self.inner_mut()?.flush()?;
            Ok(())
        })();

        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }

        res?;
        self.inner
            .take()
            .ok_or_else(|| io::Error::other("Missing inner writer after ZSTD finish"))
    }
}

impl<W: Write> Drop for ParallelZstdWriter<W> {
    fn drop(&mut self) {
        if !self.finished && !self.workers.is_empty() {
            self.shutdown_workers();
        }
    }
}

impl<W: Write> Write for ParallelZstdWriter<W> {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let written = buf.len();
        while !buf.is_empty() {
            let space = self.frame_bytes - self.active_buf.len();
            if space == 0 {
                let next_buf = self.take_frame_buffer();
                let filled = std::mem::replace(&mut self.active_buf, next_buf);
                self.submit_frame(filled)?;
                continue;
            }

            let to_copy = buf.len().min(space);
            self.active_buf.extend_from_slice(&buf[..to_copy]);
            buf = &buf[to_copy..];
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain_ready_results()?;
        self.inner_mut()?.flush()
    }
}

fn zstd_write_worker_loop(
    level: i32,
    frame_bytes: usize,
    dict: Option<Arc<Vec<u8>>>,
    queue: Arc<(Mutex<SharedZstdWriteQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_tx: mpsc::Sender<io::Result<ZstdWriteResult>>,
    comp_pool: Arc<FrameBufPool>,
) {
    let mut compressor =
        match build_zstd_bulk_compressor(level, frame_bytes, dict.as_deref().map(|v| v.as_slice()))
        {
            Ok(comp) => comp,
            Err(err) => {
                cancel.store(true, Ordering::Relaxed);
                let _ = result_tx.send(Err(err));
                return;
            }
        };

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let job = {
            let (lock, cvar) = &*queue;
            let Ok(mut guard) = lock.lock() else {
                break;
            };
            while guard.jobs.is_empty() && !guard.closed && !cancel.load(Ordering::Relaxed) {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match guard.jobs.pop_front() {
                Some(job) => job,
                None if guard.closed => break,
                None => continue,
            }
        };

        let mut out_buf = comp_pool.pop();
        let needed = zstd_safe::compress_bound(job.data.len());
        if out_buf.capacity() < needed {
            out_buf.reserve(needed);
        }
        let outcome = compressor
            .compress_to_buffer(&job.data, &mut out_buf)
            .map(|written| ZstdWriteResult {
                index: job.index,
                compressed: out_buf,
                written,
                recycled_data: job.data,
            });
        let failed = outcome.is_err();
        if result_tx.send(outcome).is_err() || failed {
            cancel.store(true, Ordering::Relaxed);
            break;
        }
    }
}

#[derive(Clone, Copy)]
struct ZstdFrameSpan {
    offset: usize,
    comp_len: usize,
    uncomp_len: usize,
}

struct SharedZstdDecodeQueue {
    jobs: VecDeque<usize>,
    closed: bool,
}

/// Multi-threaded memory-mapped ZSTD frame decoder.
///
/// Scans concatenated RFC 8878 frames upfront via `zstd_safe::find_frame_compressed_size` and
/// dispatches bounded windows of frames across worker threads with reused `zstd::bulk::Decompressor`
/// instances. Returns `None` from [`Self::try_from_mmap`] for single-frame or streaming-unknown-size
/// `.zst` inputs so callers seamlessly delegate to `zstd::stream::Decoder`.
pub(crate) struct ParallelZstdReader {
    frames: Arc<Vec<ZstdFrameSpan>>,
    queue: Arc<(Mutex<SharedZstdDecodeQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_rx: mpsc::Receiver<io::Result<(usize, Vec<u8>)>>,
    workers: Vec<JoinHandle<()>>,

    max_inflight: usize,
    inflight: usize,
    next_submit: usize,
    next_consume: usize,
    pending_decoded: BTreeMap<usize, Vec<u8>>,
    current_buf: Vec<u8>,
    current_pos: usize,
    finished: bool,
}

fn parse_zstd_frame_spans(slice: &[u8]) -> Option<Vec<ZstdFrameSpan>> {
    let mut frames = Vec::new();
    let mut pos = 0usize;

    while pos < slice.len() {
        let comp_len = zstd_safe::find_frame_compressed_size(&slice[pos..]).ok()?;
        if comp_len == 0 || pos.saturating_add(comp_len) > slice.len() {
            return None;
        }
        let frame_slice = &slice[pos..pos + comp_len];
        let uncomp = match zstd_safe::get_frame_content_size(frame_slice) {
            Ok(Some(sz)) if sz <= ZSTD_PAR_DECODE_MAX_FRAME_BYTES => sz as usize,
            _ => return None,
        };
        frames.push(ZstdFrameSpan {
            offset: pos,
            comp_len,
            uncomp_len: uncomp,
        });
        pos += comp_len;
    }

    (frames.len() >= 2).then_some(frames)
}

#[cfg(test)]
pub(crate) fn try_extract_zstd_mmap_parallel(
    mmap: &[u8],
    destination: &Path,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<io::Result<u64>> {
    try_extract_zstd_mmap_parallel_with_dict(mmap, destination, None, should_cancel)
}

pub(crate) fn try_extract_zstd_mmap_parallel_with_dict(
    mmap: &[u8],
    destination: &Path,
    dict: Option<&[u8]>,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<io::Result<u64>> {
    let frames = parse_zstd_frame_spans(mmap)?;
    let mut total_uncomp = 0usize;
    for span in &frames {
        total_uncomp = total_uncomp.checked_add(span.uncomp_len)?;
    }
    if total_uncomp == 0 || total_uncomp > isize::MAX as usize {
        return None;
    }
    if should_cancel() {
        return Some(Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Operation canceled",
        )));
    }

    #[cfg(unix)]
    {
        let sink = match super::platform::ParallelFileSink::open(destination, total_uncomp as u64) {
            Ok(s) => s,
            Err(_) => return None,
        };

        let mut offsets = Vec::with_capacity(frames.len());
        let mut cursor = 0u64;
        for span in &frames {
            offsets.push((*span, cursor));
            cursor += span.uncomp_len as u64;
        }

        let decode_res: io::Result<()> = if let Some(dict_bytes) = dict {
            offsets.into_par_iter().try_for_each_init(
                || ZstdBulkDecompressor::with_dictionary(dict_bytes).map(|d| (d, Vec::new())),
                |slot_res, (span, out_off)| {
                    super::platform::configure_worker_thread();
                    if span.uncomp_len == 0 {
                        return Ok(());
                    }
                    let (dec, buf) = match slot_res {
                        Ok(pair) => pair,
                        Err(err) => {
                            return Err(io::Error::new(err.kind(), err.to_string()));
                        }
                    };
                    buf.clear();
                    if buf.capacity() < span.uncomp_len {
                        buf.reserve(span.uncomp_len);
                    }
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let written = dec.decompress_to_buffer(src, buf)?;
                    if written != span.uncomp_len {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "ZSTD frame decompressed size mismatch: expected {}, got {written}",
                                span.uncomp_len
                            ),
                        ));
                    }
                    sink.write_chunk(out_off, &buf[..written])
                },
            )
        } else {
            offsets.into_par_iter().try_for_each(|(span, out_off)| {
                super::platform::configure_worker_thread();
                if span.uncomp_len == 0 {
                    return Ok(());
                }
                thread_local! {
                    static ZSTD_SINK_CTX: RefCell<Option<(ZstdBulkDecompressor<'static>, Vec<u8>)>> =
                        const { RefCell::new(None) };
                }
                ZSTD_SINK_CTX.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    if slot.is_none() {
                        *slot = Some((ZstdBulkDecompressor::new()?, Vec::new()));
                    }
                    let (dec, buf) = slot.as_mut().expect("zstd context initialized");
                    buf.clear();
                    if buf.capacity() < span.uncomp_len {
                        buf.reserve(span.uncomp_len);
                    }
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let written = dec.decompress_to_buffer(src, buf)?;
                    if written != span.uncomp_len {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "ZSTD frame decompressed size mismatch: expected {}, got {written}",
                                span.uncomp_len
                            ),
                        ));
                    }
                    sink.write_chunk(out_off, &buf[..written])
                })
            })
        };

        drop(sink);

        if let Err(err) = decode_res {
            let _ = std::fs::remove_file(destination);
            return Some(Err(err));
        }
        if should_cancel() {
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }
        Some(Ok(total_uncomp as u64))
    }

    #[cfg(not(unix))]
    {
        let out_file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(destination)
        {
            Ok(f) => f,
            Err(_) => return None,
        };
        if super::platform::preallocate_and_set_len(&out_file, total_uncomp as u64).is_err() {
            drop(out_file);
            let _ = std::fs::remove_file(destination);
            return None;
        }
        let mut out_mmap = match unsafe { MmapMut::map_mut(&out_file) } {
            Ok(m) => m,
            Err(_) => {
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return None;
            }
        };

        let mut work: Vec<(ZstdFrameSpan, &mut [u8])> = Vec::with_capacity(frames.len());
        let mut rest = &mut out_mmap[..total_uncomp];
        for span in &frames {
            let (chunk, next) = rest.split_at_mut(span.uncomp_len);
            work.push((*span, chunk));
            rest = next;
        }

        let decode_res: io::Result<()> = if let Some(dict_bytes) = dict {
            work.into_par_iter().try_for_each_init(
                || ZstdBulkDecompressor::with_dictionary(dict_bytes),
                |dec_res, (span, dst)| {
                    if span.uncomp_len == 0 {
                        return Ok(());
                    }
                    let dec = match dec_res {
                        Ok(d) => d,
                        Err(err) => {
                            return Err(io::Error::new(err.kind(), err.to_string()));
                        }
                    };
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let written = dec.decompress_to_buffer(src, dst)?;
                    if written != span.uncomp_len {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "ZSTD frame decompressed size mismatch: expected {}, got {written}",
                                span.uncomp_len
                            ),
                        ));
                    }
                    Ok(())
                },
            )
        } else {
            work.into_par_iter().try_for_each(|(span, dst)| {
                thread_local! {
                    static ZSTD_DECOMP: RefCell<Option<ZstdBulkDecompressor<'static>>> =
                        const { RefCell::new(None) };
                }
                if span.uncomp_len == 0 {
                    return Ok(());
                }
                ZSTD_DECOMP.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    let dec = match slot.as_mut() {
                        Some(d) => d,
                        None => {
                            let d = ZstdBulkDecompressor::new()?;
                            *slot = Some(d);
                            slot.as_mut().expect("decompressor initialized")
                        }
                    };
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let written = dec.decompress_to_buffer(src, dst)?;
                    if written != span.uncomp_len {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "ZSTD frame decompressed size mismatch: expected {}, got {written}",
                                span.uncomp_len
                            ),
                        ));
                    }
                    Ok(())
                })
            })
        };

        drop(out_mmap);
        drop(out_file);

        if let Err(err) = decode_res {
            let _ = std::fs::remove_file(destination);
            return Some(Err(err));
        }
        if should_cancel() {
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }
        Some(Ok(total_uncomp as u64))
    }
}

#[cfg(test)]
pub(crate) fn try_test_zstd_mmap_parallel(mmap: &[u8]) -> Option<io::Result<u64>> {
    try_test_zstd_mmap_parallel_with_dict(mmap, None)
}

pub(crate) fn try_test_zstd_mmap_parallel_with_dict(
    mmap: &[u8],
    dict: Option<&[u8]>,
) -> Option<io::Result<u64>> {
    let frames = parse_zstd_frame_spans(mmap)?;
    let total_res: io::Result<u64> = if let Some(dict_bytes) = dict {
        frames
            .par_iter()
            .map_init(
                || ZstdBulkDecompressor::with_dictionary(dict_bytes).map(|d| (d, Vec::new())),
                |slot_res, span| -> io::Result<u64> {
                    let (dec, buf) = match slot_res {
                        Ok(pair) => pair,
                        Err(err) => {
                            return Err(io::Error::new(err.kind(), err.to_string()));
                        }
                    };
                    buf.clear();
                    if buf.capacity() < span.uncomp_len {
                        buf.reserve(span.uncomp_len);
                    }
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let written = dec.decompress_to_buffer(src, buf)?;
                    if written != span.uncomp_len {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "ZSTD frame decompressed size mismatch: expected {}, got {written}",
                                span.uncomp_len
                            ),
                        ));
                    }
                    Ok(written as u64)
                },
            )
            .try_reduce(|| 0u64, |a, b| Ok(a + b))
    } else {
        frames
            .par_iter()
            .map(|span| -> io::Result<u64> {
                thread_local! {
                    static ZSTD_TEST_CTX: RefCell<Option<(ZstdBulkDecompressor<'static>, Vec<u8>)>> =
                        const { RefCell::new(None) };
                }
                ZSTD_TEST_CTX.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    if slot.is_none() {
                        *slot = Some((ZstdBulkDecompressor::new()?, Vec::new()));
                    }
                    let (dec, buf) = slot.as_mut().expect("zstd context initialized");
                    buf.clear();
                    if buf.capacity() < span.uncomp_len {
                        buf.reserve(span.uncomp_len);
                    }
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let written = dec.decompress_to_buffer(src, buf)?;
                    if written != span.uncomp_len {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "ZSTD frame decompressed size mismatch: expected {}, got {written}",
                                span.uncomp_len
                            ),
                        ));
                    }
                    Ok(written as u64)
                })
            })
            .try_reduce(|| 0u64, |a, b| Ok(a + b))
    };
    Some(total_res)
}

#[derive(Clone, Copy)]
struct Lz4MmapBlock {
    offset: usize,
    comp_len: usize,
    is_uncompressed: bool,
    expected_crc: Option<u32>,
}

struct Lz4MmapFrame {
    max_block_bytes: usize,
    content_size: Option<u64>,
    expected_content_crc: Option<u32>,
    blocks: Vec<Lz4MmapBlock>,
}

fn parse_lz4_single_frame_blocks(slice: &[u8]) -> Option<Lz4MmapFrame> {
    if slice.len() < 11 {
        return None;
    }
    if u32::from_le_bytes(slice[0..4].try_into().ok()?) != LZ4_FRAME_MAGIC {
        return None;
    }
    let flg = slice[4];
    let bd = slice[5];
    let version_ok = (flg & LZ4_FLG_VERSION_MASK) == LZ4_FLG_VERSION_BITS;
    let reserved_ok = (flg & LZ4_FLG_RESERVED_MASK) == 0;
    let indep = (flg & LZ4_FLG_INDEP_BLOCKS) != 0;
    let has_block_checksum = (flg & LZ4_FLG_BLOCK_CHECKSUM) != 0;
    let has_content_size = (flg & LZ4_FLG_CONTENT_SIZE) != 0;
    let has_content_checksum = (flg & LZ4_FLG_CONTENT_CHECKSUM) != 0;
    let has_dict_id = (flg & LZ4_FLG_DICT_ID) != 0;
    if !version_ok || !reserved_ok || !indep || has_dict_id {
        return None;
    }

    let max_block_bytes = match (bd >> 4) & 0x07 {
        4 => 64 * 1024,
        5 => 256 * 1024,
        6 => 1024 * 1024,
        7 => 4 * 1024 * 1024,
        8 => 8 * 1024 * 1024,
        _ => return None,
    };

    let mut pos = 6usize;
    let content_size = if has_content_size {
        let end = pos.checked_add(8)?;
        let cs = u64::from_le_bytes(slice.get(pos..end)?.try_into().ok()?);
        pos = end;
        Some(cs)
    } else {
        None
    };

    let hc = *slice.get(pos)?;
    let expected_hc = ((XxHash32::oneshot(0, &slice[4..pos]) >> 8) & 0xff) as u8;
    if hc != expected_hc {
        return None;
    }
    pos += 1;

    let mut blocks = Vec::new();
    loop {
        let hdr_end = pos.checked_add(4)?;
        let raw_hdr = u32::from_le_bytes(slice.get(pos..hdr_end)?.try_into().ok()?);
        pos = hdr_end;
        if raw_hdr == 0 {
            break;
        }
        let is_uncompressed = (raw_hdr & LZ4_UNCOMPRESSED_BIT) != 0;
        let comp_len = (raw_hdr & !LZ4_UNCOMPRESSED_BIT) as usize;
        if comp_len == 0 || comp_len > max_block_bytes {
            return None;
        }
        let data_end = pos.checked_add(comp_len)?;
        if data_end > slice.len() {
            return None;
        }
        let offset = pos;
        pos = data_end;

        let expected_crc = if has_block_checksum {
            let crc_end = pos.checked_add(4)?;
            let crc = u32::from_le_bytes(slice.get(pos..crc_end)?.try_into().ok()?);
            pos = crc_end;
            Some(crc)
        } else {
            None
        };

        blocks.push(Lz4MmapBlock {
            offset,
            comp_len,
            is_uncompressed,
            expected_crc,
        });
    }

    let expected_content_crc = if has_content_checksum {
        let crc_end = pos.checked_add(4)?;
        let crc = u32::from_le_bytes(slice.get(pos..crc_end)?.try_into().ok()?);
        pos = crc_end;
        Some(crc)
    } else {
        None
    };

    if pos != slice.len() || blocks.len() < 2 {
        return None;
    }

    Some(Lz4MmapFrame {
        max_block_bytes,
        content_size,
        expected_content_crc,
        blocks,
    })
}

enum Lz4MmapBlockError {
    ShortBlock,
    Corrupt(io::Error),
}

fn decode_lz4_block_into(
    slice: &[u8],
    block: Lz4MmapBlock,
    out: &mut [u8],
) -> std::result::Result<usize, io::Error> {
    let payload = &slice[block.offset..block.offset + block.comp_len];
    if let Some(expected_crc) = block.expected_crc {
        let actual = XxHash32::oneshot(0, payload);
        if actual != expected_crc {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "LZ4 block checksum mismatch",
            ));
        }
    }
    if block.is_uncompressed {
        if payload.len() > out.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Uncompressed LZ4 block exceeds frame block max",
            ));
        }
        out[..payload.len()].copy_from_slice(payload);
        return Ok(payload.len());
    }
    crate::archive::codecs::lz4_native::decompress_block_into_slice(payload, out).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("LZ4 block decode error: {e}"),
        )
    })
}

pub(crate) fn try_extract_lz4_mmap_parallel(
    mmap: &[u8],
    destination: &Path,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<io::Result<u64>> {
    let frame = parse_lz4_single_frame_blocks(mmap)?;
    let non_final_count = frame.blocks.len() - 1;
    let last_meta = frame.blocks[non_final_count];
    let mut last_buf = vec![0u8; frame.max_block_bytes];
    let last_len = match decode_lz4_block_into(mmap, last_meta, &mut last_buf) {
        Ok(n) => n,
        Err(err) => return Some(Err(err)),
    };
    let non_final_bytes = non_final_count.checked_mul(frame.max_block_bytes)?;
    let expected_total = non_final_bytes.checked_add(last_len)?;
    if expected_total == 0 || expected_total > isize::MAX as usize {
        return None;
    }
    if frame
        .content_size
        .is_some_and(|cs| cs != expected_total as u64)
    {
        return None;
    }
    if should_cancel() {
        return Some(Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Operation canceled",
        )));
    }

    #[cfg(unix)]
    {
        let sink = match super::platform::ParallelFileSink::open(destination, expected_total as u64)
        {
            Ok(s) => s,
            Err(_) => return None,
        };

        let non_final_blocks = &frame.blocks[..non_final_count];
        let res: std::result::Result<(), Lz4MmapBlockError> = non_final_blocks
            .par_iter()
            .enumerate()
            .try_for_each(|(idx, &block)| {
                super::platform::configure_worker_thread();
                thread_local! {
                    static LZ4_SINK_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
                }
                LZ4_SINK_BUF.with(|cell| {
                    let mut out = cell.borrow_mut();
                    if out.len() < frame.max_block_bytes {
                        out.resize(frame.max_block_bytes, 0);
                    }
                    let written =
                        decode_lz4_block_into(mmap, block, &mut out[..frame.max_block_bytes])
                            .map_err(Lz4MmapBlockError::Corrupt)?;
                    if written != frame.max_block_bytes {
                        return Err(Lz4MmapBlockError::ShortBlock);
                    }
                    let offset = (idx * frame.max_block_bytes) as u64;
                    sink.write_chunk(offset, &out[..written])
                        .map_err(Lz4MmapBlockError::Corrupt)
                })
            });

        match res {
            Ok(()) => {}
            Err(Lz4MmapBlockError::ShortBlock) => {
                drop(sink);
                let _ = std::fs::remove_file(destination);
                return None;
            }
            Err(Lz4MmapBlockError::Corrupt(err)) => {
                drop(sink);
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
        }

        if let Err(err) = sink.write_chunk(non_final_bytes as u64, &last_buf[..last_len]) {
            drop(sink);
            let _ = std::fs::remove_file(destination);
            return Some(Err(err));
        }

        drop(sink);

        if let Some(expected_crc) = frame.expected_content_crc {
            let mut verify_file = match super::platform::open_file_sequential(destination) {
                Ok(f) => f,
                Err(err) => {
                    let _ = std::fs::remove_file(destination);
                    return Some(Err(err));
                }
            };
            let mut hasher = XxHash32::with_seed(0);
            let mut buf = vec![0u8; 4 * 1024 * 1024];
            loop {
                let n = match verify_file.read(&mut buf) {
                    Ok(n) => n,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        drop(verify_file);
                        let _ = std::fs::remove_file(destination);
                        return Some(Err(err));
                    }
                };
                if n == 0 {
                    break;
                }
                hasher.write(&buf[..n]);
            }
            if hasher.finish_32() != expected_crc {
                drop(verify_file);
                let _ = std::fs::remove_file(destination);
                return Some(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "LZ4 frame content checksum mismatch",
                )));
            }
        }

        if should_cancel() {
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }
        Some(Ok(expected_total as u64))
    }

    #[cfg(not(unix))]
    {
        let out_file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(destination)
        {
            Ok(f) => f,
            Err(_) => return None,
        };
        if super::platform::preallocate_and_set_len(&out_file, expected_total as u64).is_err() {
            drop(out_file);
            let _ = std::fs::remove_file(destination);
            return None;
        }
        let mut out_mmap = match unsafe { MmapMut::map_mut(&out_file) } {
            Ok(m) => m,
            Err(_) => {
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return None;
            }
        };

        let non_final_blocks = &frame.blocks[..non_final_count];
        let res: std::result::Result<(), Lz4MmapBlockError> = out_mmap[..non_final_bytes]
            .par_chunks_mut(frame.max_block_bytes)
            .enumerate()
            .try_for_each(|(idx, out_chunk)| {
                let block = non_final_blocks[idx];
                match decode_lz4_block_into(mmap, block, out_chunk) {
                    Ok(written) if written == frame.max_block_bytes => Ok(()),
                    Ok(_) => Err(Lz4MmapBlockError::ShortBlock),
                    Err(err) => Err(Lz4MmapBlockError::Corrupt(err)),
                }
            });

        match res {
            Ok(()) => {}
            Err(Lz4MmapBlockError::ShortBlock) => {
                drop(out_mmap);
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return None;
            }
            Err(Lz4MmapBlockError::Corrupt(err)) => {
                drop(out_mmap);
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
        }

        out_mmap[non_final_bytes..expected_total].copy_from_slice(&last_buf[..last_len]);

        if let Some(expected_crc) = frame.expected_content_crc {
            let actual_crc = XxHash32::oneshot(0, &out_mmap[..expected_total]);
            if actual_crc != expected_crc {
                drop(out_mmap);
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return Some(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "LZ4 frame content checksum mismatch",
                )));
            }
        }

        drop(out_mmap);
        drop(out_file);
        if should_cancel() {
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }
        Some(Ok(expected_total as u64))
    }
}

pub(crate) fn try_test_lz4_mmap_parallel(mmap: &[u8]) -> Option<io::Result<u64>> {
    let frame = parse_lz4_single_frame_blocks(mmap)?;
    if frame.expected_content_crc.is_none() {
        let total: io::Result<u64> = frame
            .blocks
            .par_iter()
            .map(|&block| -> io::Result<u64> {
                thread_local! {
                    static LZ4_TEST_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
                }
                LZ4_TEST_BUF.with(|cell| {
                    let mut buf = cell.borrow_mut();
                    if buf.len() != frame.max_block_bytes {
                        buf.resize(frame.max_block_bytes, 0);
                    }
                    let n = decode_lz4_block_into(mmap, block, &mut buf)?;
                    Ok(n as u64)
                })
            })
            .try_reduce(|| 0u64, |a, b| Ok(a + b));
        return Some(total);
    }

    let threads = parallel_decode_threads();
    let batch_size = threads.saturating_mul(2).max(2);
    let mut content_hasher = XxHash32::with_seed(0);
    let mut total_bytes = 0u64;
    let mut buf_pool: Vec<Vec<u8>> = Vec::with_capacity(batch_size);

    for chunk in frame.blocks.chunks(batch_size) {
        while buf_pool.len() < chunk.len() {
            buf_pool.push(vec![0u8; frame.max_block_bytes]);
        }
        let mut batch_bufs: Vec<Vec<u8>> = buf_pool.drain(..chunk.len()).collect();
        let results: io::Result<Vec<(usize, Vec<u8>)>> = batch_bufs
            .par_iter_mut()
            .enumerate()
            .map(|(i, buf)| {
                if buf.len() != frame.max_block_bytes {
                    buf.resize(frame.max_block_bytes, 0);
                }
                let n = decode_lz4_block_into(mmap, chunk[i], buf)?;
                Ok((n, std::mem::take(buf)))
            })
            .collect();
        match results {
            Ok(decoded) => {
                for (n, buf) in decoded {
                    content_hasher.write(&buf[..n]);
                    total_bytes += n as u64;
                    buf_pool.push(buf);
                }
            }
            Err(err) => return Some(Err(err)),
        }
    }

    if let Some(expected_crc) = frame.expected_content_crc {
        let actual = content_hasher.finish_32();
        if actual != expected_crc {
            return Some(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "LZ4 frame content checksum mismatch",
            )));
        }
    }
    if let Some(expected_size) = frame.content_size
        && expected_size != total_bytes
    {
        return Some(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "LZ4 frame content size mismatch",
        )));
    }
    Some(Ok(total_bytes))
}

impl ParallelZstdReader {
    #[cfg(test)]
    pub(crate) fn try_from_mmap(mmap: Arc<Mmap>, threads: usize) -> Option<Self> {
        Self::try_from_mmap_with_dict(mmap, threads, None)
    }

    pub(crate) fn try_from_mmap_with_dict(
        mmap: Arc<Mmap>,
        threads: usize,
        dict: Option<Arc<Vec<u8>>>,
    ) -> Option<Self> {
        let frames = parse_zstd_frame_spans(&mmap[..])?;

        let worker_count = threads.clamp(1, 32).min(frames.len());
        let max_frame = frames
            .iter()
            .map(|f| f.uncomp_len)
            .max()
            .unwrap_or(1)
            .max(1);
        let max_inflight =
            (ZSTD_PAR_DECODE_BUDGET_BYTES / max_frame).clamp(worker_count, worker_count * 2);

        let frames = Arc::new(frames);
        let queue = Arc::new((
            Mutex::new(SharedZstdDecodeQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let mmap = Arc::clone(&mmap);
            let frames = Arc::clone(&frames);
            let queue = Arc::clone(&queue);
            let cancel = Arc::clone(&cancel);
            let result_tx = result_tx.clone();
            let dict = dict.clone();
            workers.push(thread::spawn(move || {
                zstd_decode_worker_loop(mmap, frames, dict, queue, cancel, result_tx);
            }));
        }

        let mut reader = Self {
            frames,
            queue,
            cancel,
            result_rx,
            workers,
            max_inflight,
            inflight: 0,
            next_submit: 0,
            next_consume: 0,
            pending_decoded: BTreeMap::new(),
            current_buf: Vec::new(),
            current_pos: 0,
            finished: false,
        };
        let _ = reader.pump_jobs();
        Some(reader)
    }

    #[cfg(test)]
    pub(crate) fn frame_count(&self) -> usize {
        self.frames.len()
    }

    fn pump_jobs(&mut self) -> io::Result<()> {
        let mut pushed = 0usize;
        if self.inflight < self.max_inflight && self.next_submit < self.frames.len() {
            let (lock, cvar) = &*self.queue;
            let mut guard = lock
                .lock()
                .map_err(|_| io::Error::other("Parallel ZSTD decode queue lock poisoned"))?;
            while self.inflight < self.max_inflight && self.next_submit < self.frames.len() {
                guard.jobs.push_back(self.next_submit);
                self.next_submit += 1;
                self.inflight += 1;
                pushed += 1;
            }
            if self.next_submit == self.frames.len() {
                guard.closed = true;
            }
            if pushed > 0 {
                cvar.notify_all();
            }
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            cvar.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
        self.finished = true;
    }

    fn fill_current_buf(&mut self) -> io::Result<bool> {
        self.current_buf.clear();
        self.current_pos = 0;

        loop {
            if let Some(buf) = self.pending_decoded.remove(&self.next_consume) {
                self.next_consume += 1;
                self.pump_jobs()?;
                self.current_buf = buf;
                return Ok(true);
            }
            if self.next_consume >= self.frames.len() {
                self.shutdown();
                return Ok(false);
            }

            while let Ok(res) = self.result_rx.try_recv() {
                self.inflight = self.inflight.saturating_sub(1);
                match res {
                    Ok((idx, buf)) => {
                        self.pending_decoded.insert(idx, buf);
                    }
                    Err(err) => {
                        self.shutdown();
                        return Err(err);
                    }
                }
            }
            if self.pending_decoded.contains_key(&self.next_consume) {
                continue;
            }
            self.pump_jobs()?;

            let res = self
                .result_rx
                .recv()
                .map_err(|_| io::Error::other("Parallel ZSTD decode worker stopped"))?;
            self.inflight = self.inflight.saturating_sub(1);
            match res {
                Ok((idx, buf)) => {
                    self.pending_decoded.insert(idx, buf);
                }
                Err(err) => {
                    self.shutdown();
                    return Err(err);
                }
            }
        }
    }
}

impl Read for ParallelZstdReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.finished {
            return Ok(0);
        }

        loop {
            if self.current_pos < self.current_buf.len() {
                let avail = &self.current_buf[self.current_pos..];
                let to_copy = avail.len().min(buf.len());
                buf[..to_copy].copy_from_slice(&avail[..to_copy]);
                self.current_pos += to_copy;
                return Ok(to_copy);
            }
            if !self.fill_current_buf()? {
                return Ok(0);
            }
        }
    }
}

impl Drop for ParallelZstdReader {
    fn drop(&mut self) {
        if !self.workers.is_empty() {
            self.shutdown();
        }
    }
}

fn zstd_decode_worker_loop(
    mmap: Arc<Mmap>,
    frames: Arc<Vec<ZstdFrameSpan>>,
    dict: Option<Arc<Vec<u8>>>,
    queue: Arc<(Mutex<SharedZstdDecodeQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_tx: mpsc::Sender<io::Result<(usize, Vec<u8>)>>,
) {
    let decompressor = match dict.as_deref() {
        Some(d) => ZstdBulkDecompressor::with_dictionary(d),
        None => ZstdBulkDecompressor::new(),
    };
    let mut decompressor = match decompressor {
        Ok(dec) => dec,
        Err(err) => {
            cancel.store(true, Ordering::Relaxed);
            let _ = result_tx.send(Err(err));
            return;
        }
    };

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let frame_idx = {
            let (lock, cvar) = &*queue;
            let Ok(mut guard) = lock.lock() else {
                break;
            };
            while guard.jobs.is_empty() && !guard.closed && !cancel.load(Ordering::Relaxed) {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match guard.jobs.pop_front() {
                Some(idx) => idx,
                None if guard.closed => break,
                None => continue,
            }
        };

        let span = frames[frame_idx];
        let src = &mmap[span.offset..span.offset + span.comp_len];
        let mut out = Vec::with_capacity(span.uncomp_len);
        let outcome = decompressor
            .decompress_to_buffer(src, &mut out)
            .and_then(|written| {
                if written != span.uncomp_len {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "ZSTD frame {frame_idx} decompressed size mismatch: expected {}, got {written}",
                            span.uncomp_len
                        ),
                    ))
                } else {
                    Ok((frame_idx, out))
                }
            });
        let failed = outcome.is_err();
        if result_tx.send(outcome).is_err() || failed {
            cancel.store(true, Ordering::Relaxed);
            break;
        }
    }
}

#[derive(Clone, Copy)]
struct GzipChunkSpan {
    offset: usize,
    comp_len: usize,
}

struct SharedGzipDecodeQueue {
    jobs: VecDeque<usize>,
    closed: bool,
}

/// Multi-threaded single-member GZIP reader (`FZ` RFC 1952 `FEXTRA` + independent DEFLATE chunks).
///
/// Validates RFC 1952 header flags, checks for concatenated multi-member `.gz` trailers/headers
/// by pre-decoding the final chunk, and falls back (`None`) to `MultiGzDecoder` for any
/// non-matching or multi-member stream.
pub(crate) struct ParallelGzipReader {
    chunks: Arc<Vec<GzipChunkSpan>>,
    queue: Arc<(Mutex<SharedGzipDecodeQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_rx: mpsc::Receiver<io::Result<(usize, Vec<u8>, Crc32Hasher)>>,
    workers: Vec<JoinHandle<()>>,

    max_inflight: usize,
    inflight: usize,
    next_submit: usize,
    next_consume: usize,
    pending_decoded: BTreeMap<usize, (Vec<u8>, Crc32Hasher)>,
    current_buf: Vec<u8>,
    current_pos: usize,
    combined_crc: Crc32Hasher,
    total_out: u64,
    expected_crc: u32,
    expected_isize: u32,
    trailer_verified: bool,
    finished: bool,
}

fn parse_fz_gzip_deflate_start(slice: &[u8]) -> Option<usize> {
    if slice.len() < GZIP_INDEP_FEXTRA_HEADER.len() + 8 {
        return None;
    }
    if slice[0] != 0x1f || slice[1] != 0x8b || slice[2] != 8 {
        return None;
    }
    let flg = slice[3];
    // Reject reserved flag bits or streams missing RFC 1952 FEXTRA (0x04).
    if flg & 0xE0 != 0 || flg & 0x04 == 0 {
        return None;
    }

    let mut pos = 10usize;
    let xlen = u16::from_le_bytes([*slice.get(pos)?, *slice.get(pos + 1)?]) as usize;
    pos += 2;
    let extra_end = pos.checked_add(xlen)?;
    if extra_end > slice.len() {
        return None;
    }
    let mut sub = pos;
    let mut has_fz_marker = false;
    while sub.checked_add(4)? <= extra_end {
        let si1 = slice[sub];
        let si2 = slice[sub + 1];
        let slen = u16::from_le_bytes([slice[sub + 2], slice[sub + 3]]) as usize;
        sub += 4;
        let sub_end = sub.checked_add(slen)?;
        if sub_end > extra_end {
            return None;
        }
        if si1 == b'F' && si2 == b'Z' && slen == 2 && slice[sub..sub_end] == [1, 0] {
            has_fz_marker = true;
        }
        sub = sub_end;
    }
    if !has_fz_marker || sub != extra_end {
        return None;
    }
    pos = extra_end;

    // Skip optional FNAME (0x08) and FCOMMENT (0x10) NUL-terminated strings.
    if flg & 0x08 != 0 {
        let nul = slice.get(pos..)?.iter().position(|&b| b == 0)?;
        pos = pos.checked_add(nul + 1)?;
    }
    if flg & 0x10 != 0 {
        let nul = slice.get(pos..)?.iter().position(|&b| b == 0)?;
        pos = pos.checked_add(nul + 1)?;
    }
    if flg & 0x02 != 0 {
        pos = pos.checked_add(2)?;
    }
    (pos + 8 <= slice.len()).then_some(pos)
}

fn contains_gzip_indep_header(haystack: &[u8]) -> bool {
    memchr::memmem::find(haystack, &GZIP_INDEP_FEXTRA_HEADER).is_some()
}

enum GzipMmapDecodeError {
    ShortChunk,
    Corrupt(io::Error),
}

fn decompress_gzip_chunk_into(
    src: &[u8],
    out: &mut [u8],
    is_last: bool,
    decompressor: &mut Decompress,
) -> std::result::Result<(usize, Crc32Hasher), GzipMmapDecodeError> {
    decompressor.reset(false);
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    let flush = if is_last {
        FlushDecompress::Finish
    } else {
        FlushDecompress::Sync
    };

    loop {
        let before_in = decompressor.total_in();
        let before_out = decompressor.total_out();
        let status = decompressor
            .decompress(&src[in_pos..], &mut out[out_pos..], flush)
            .map_err(|e| {
                GzipMmapDecodeError::Corrupt(io::Error::new(io::ErrorKind::InvalidData, e))
            })?;
        let consumed = (decompressor.total_in() - before_in) as usize;
        let produced = (decompressor.total_out() - before_out) as usize;
        in_pos += consumed;
        out_pos += produced;

        if is_last {
            if status == FlateStatus::StreamEnd {
                break;
            }
        } else {
            if status == FlateStatus::StreamEnd {
                return Err(GzipMmapDecodeError::Corrupt(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unexpected DEFLATE StreamEnd inside non-final GZIP chunk",
                )));
            }
            if in_pos == src.len() && out_pos < out.len() {
                break;
            }
        }

        if consumed == 0 && produced == 0 {
            if !is_last && in_pos == src.len() {
                break;
            }
            return Err(GzipMmapDecodeError::ShortChunk);
        }
    }

    if in_pos != src.len() {
        return Err(GzipMmapDecodeError::Corrupt(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Parallel GZIP chunk did not consume full compressed span ({in_pos}/{})",
                src.len()
            ),
        )));
    }

    let mut crc = Crc32Hasher::new();
    crc.update(&out[..out_pos]);
    Ok((out_pos, crc))
}

fn decompress_gzip_chunk_bytes_with(
    src: &[u8],
    is_last: bool,
    decompressor: &mut Decompress,
) -> io::Result<(Vec<u8>, Crc32Hasher)> {
    decompressor.reset(false);
    let initial_cap = if is_last {
        GZIP_CHUNK_BYTES / 2
    } else {
        GZIP_CHUNK_BYTES
    };
    let mut out = vec![0u8; initial_cap];
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    let flush = if is_last {
        FlushDecompress::Finish
    } else {
        FlushDecompress::Sync
    };

    loop {
        if out_pos == out.len() {
            out.resize(out.len().saturating_add(GZIP_CHUNK_BYTES / 2), 0);
        }
        let before_in = decompressor.total_in();
        let before_out = decompressor.total_out();
        let status = decompressor
            .decompress(&src[in_pos..], &mut out[out_pos..], flush)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let consumed = (decompressor.total_in() - before_in) as usize;
        let produced = (decompressor.total_out() - before_out) as usize;
        in_pos += consumed;
        out_pos += produced;

        if is_last {
            if status == FlateStatus::StreamEnd {
                break;
            }
        } else {
            if status == FlateStatus::StreamEnd {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unexpected DEFLATE StreamEnd inside non-final GZIP chunk",
                ));
            }
            if in_pos == src.len() && out_pos < out.len() {
                break;
            }
        }

        if consumed == 0 && produced == 0 {
            if !is_last && in_pos == src.len() {
                break;
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Parallel GZIP decompressor stalled",
            ));
        }
    }

    if in_pos != src.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Parallel GZIP chunk did not consume full compressed span ({in_pos}/{})",
                src.len()
            ),
        ));
    }

    out.truncate(out_pos);
    let mut crc = Crc32Hasher::new();
    crc.update(&out);
    Ok((out, crc))
}

fn decompress_gzip_chunk_bytes(src: &[u8], is_last: bool) -> io::Result<(Vec<u8>, Crc32Hasher)> {
    let mut decompressor = Decompress::new(false);
    decompress_gzip_chunk_bytes_with(src, is_last, &mut decompressor)
}

struct GzipMmapSpans {
    chunks: Vec<GzipChunkSpan>,
    expected_crc: u32,
    expected_isize: u32,
    last_decoded: (Vec<u8>, Crc32Hasher),
}

fn parse_fz_gzip_spans(slice: &[u8]) -> Option<GzipMmapSpans> {
    let deflate_start = parse_fz_gzip_deflate_start(slice)?;
    let trailer_start = slice.len().checked_sub(8)?;
    if deflate_start >= trailer_start {
        return None;
    }
    let deflate_body = &slice[deflate_start..trailer_start];
    let expected_crc = u32::from_le_bytes(slice[trailer_start..trailer_start + 4].try_into().ok()?);
    let expected_isize = u32::from_le_bytes(slice[trailer_start + 4..].try_into().ok()?);

    if contains_gzip_indep_header(deflate_body) {
        return None;
    }

    let finder = memchr::memmem::Finder::new(&GZIP_INDEP_MARKER);
    let mut chunks = Vec::new();
    let mut chunk_start = 0usize;
    while let Some(rel) = finder.find(&deflate_body[chunk_start..]) {
        let pos = chunk_start + rel;
        let chunk_end = pos + 4;
        let comp_len = chunk_end - chunk_start;
        if comp_len == 0 || comp_len > GZIP_PAR_MAX_CHUNK_COMP_BYTES {
            return None;
        }
        chunks.push(GzipChunkSpan {
            offset: deflate_start + chunk_start,
            comp_len,
        });
        chunk_start = pos + GZIP_INDEP_MARKER.len();
    }

    let last_len = deflate_body.len().checked_sub(chunk_start)?;
    if last_len == 0 || last_len > GZIP_PAR_MAX_CHUNK_COMP_BYTES {
        return None;
    }
    chunks.push(GzipChunkSpan {
        offset: deflate_start + chunk_start,
        comp_len: last_len,
    });

    if chunks.len() < 2 {
        return None;
    }

    let last_idx = chunks.len() - 1;
    let last_span = chunks[last_idx];
    let last_decoded = decompress_gzip_chunk_bytes(
        &slice[last_span.offset..last_span.offset + last_span.comp_len],
        true,
    )
    .ok()?;

    Some(GzipMmapSpans {
        chunks,
        expected_crc,
        expected_isize,
        last_decoded,
    })
}

pub(crate) fn try_extract_gzip_mmap_parallel(
    mmap: &[u8],
    destination: &Path,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<io::Result<u64>> {
    let Some(parsed) = parse_fz_gzip_spans(mmap) else {
        return crate::archive::codecs::deflate_rapid::try_extract_external_gzip_rapid(
            mmap,
            destination,
            should_cancel,
        );
    };
    let non_final_count = parsed.chunks.len() - 1;
    let non_final_bytes = non_final_count.checked_mul(GZIP_CHUNK_BYTES)?;
    let (last_buf, last_crc) = parsed.last_decoded;
    let expected_total = non_final_bytes.checked_add(last_buf.len())?;
    if expected_total == 0
        || expected_total > isize::MAX as usize
        || (expected_total as u64 & 0xffff_ffff) as u32 != parsed.expected_isize
    {
        return None;
    }
    if should_cancel() {
        return Some(Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Operation canceled",
        )));
    }

    #[cfg(unix)]
    {
        let sink = match super::platform::ParallelFileSink::open(destination, expected_total as u64)
        {
            Ok(s) => s,
            Err(_) => return None,
        };

        let non_final_chunks = &parsed.chunks[..non_final_count];
        let crcs_res: std::result::Result<Vec<Crc32Hasher>, GzipMmapDecodeError> = non_final_chunks
            .par_iter()
            .enumerate()
            .map(|(idx, &span)| {
                super::platform::configure_worker_thread();
                thread_local! {
                    static GZ_SINK_CTX: RefCell<Option<(Decompress, Vec<u8>)>> =
                        const { RefCell::new(None) };
                }
                GZ_SINK_CTX.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    let (dec, buf) = slot.get_or_insert_with(|| {
                        (Decompress::new(false), vec![0u8; GZIP_CHUNK_BYTES])
                    });
                    if buf.len() < GZIP_CHUNK_BYTES {
                        buf.resize(GZIP_CHUNK_BYTES, 0);
                    }
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let (written, crc) =
                        decompress_gzip_chunk_into(src, &mut buf[..GZIP_CHUNK_BYTES], false, dec)?;
                    if written != GZIP_CHUNK_BYTES {
                        return Err(GzipMmapDecodeError::ShortChunk);
                    }
                    let offset = (idx * GZIP_CHUNK_BYTES) as u64;
                    sink.write_chunk(offset, &buf[..written])
                        .map_err(GzipMmapDecodeError::Corrupt)?;
                    Ok(crc)
                })
            })
            .collect();

        let crcs = match crcs_res {
            Ok(c) => c,
            Err(GzipMmapDecodeError::ShortChunk) => {
                drop(sink);
                let _ = std::fs::remove_file(destination);
                return None;
            }
            Err(GzipMmapDecodeError::Corrupt(err)) => {
                drop(sink);
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
        };

        if let Err(err) = sink.write_chunk(non_final_bytes as u64, &last_buf) {
            drop(sink);
            let _ = std::fs::remove_file(destination);
            return Some(Err(err));
        }

        let mut combined_crc = Crc32Hasher::new();
        for crc in crcs {
            combined_crc.combine(&crc);
        }
        combined_crc.combine(&last_crc);
        let computed_crc = combined_crc.finalize();
        drop(sink);

        if computed_crc != parsed.expected_crc {
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "GZIP trailer mismatch (CRC {computed_crc:#010x} != {:#010x})",
                    parsed.expected_crc
                ),
            )));
        }

        if should_cancel() {
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }
        Some(Ok(expected_total as u64))
    }

    #[cfg(not(unix))]
    {
        let out_file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(destination)
        {
            Ok(f) => f,
            Err(_) => return None,
        };
        if super::platform::preallocate_and_set_len(&out_file, expected_total as u64).is_err() {
            drop(out_file);
            let _ = std::fs::remove_file(destination);
            return None;
        }
        let mut out_mmap = match unsafe { MmapMut::map_mut(&out_file) } {
            Ok(m) => m,
            Err(_) => {
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return None;
            }
        };

        let non_final_chunks = &parsed.chunks[..non_final_count];
        let crcs_res: std::result::Result<Vec<Crc32Hasher>, GzipMmapDecodeError> = out_mmap
            [..non_final_bytes]
            .par_chunks_mut(GZIP_CHUNK_BYTES)
            .enumerate()
            .map(|(idx, out_chunk)| {
                thread_local! {
                    static GZ_DECOMP: RefCell<Option<Decompress>> = const { RefCell::new(None) };
                }
                GZ_DECOMP.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    let dec = slot.get_or_insert_with(|| Decompress::new(false));
                    let span = non_final_chunks[idx];
                    let src = &mmap[span.offset..span.offset + span.comp_len];
                    let (written, crc) = decompress_gzip_chunk_into(src, out_chunk, false, dec)?;
                    if written != GZIP_CHUNK_BYTES {
                        return Err(GzipMmapDecodeError::ShortChunk);
                    }
                    Ok(crc)
                })
            })
            .collect();

        let crcs = match crcs_res {
            Ok(c) => c,
            Err(GzipMmapDecodeError::ShortChunk) => {
                drop(out_mmap);
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return None;
            }
            Err(GzipMmapDecodeError::Corrupt(err)) => {
                drop(out_mmap);
                drop(out_file);
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
        };

        out_mmap[non_final_bytes..expected_total].copy_from_slice(&last_buf);
        let mut combined_crc = Crc32Hasher::new();
        for crc in crcs {
            combined_crc.combine(&crc);
        }
        combined_crc.combine(&last_crc);
        let computed_crc = combined_crc.finalize();
        if computed_crc != parsed.expected_crc {
            drop(out_mmap);
            drop(out_file);
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "GZIP trailer mismatch (CRC {computed_crc:#010x} != {:#010x})",
                    parsed.expected_crc
                ),
            )));
        }

        drop(out_mmap);
        drop(out_file);
        if should_cancel() {
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }
        Some(Ok(expected_total as u64))
    }
}

pub(crate) fn try_test_gzip_mmap_parallel(mmap: &[u8]) -> Option<io::Result<u64>> {
    let Some(parsed) = parse_fz_gzip_spans(mmap) else {
        return crate::archive::codecs::deflate_rapid::try_test_external_gzip_rapid(mmap);
    };
    let non_final_count = parsed.chunks.len() - 1;
    let non_final_chunks = &parsed.chunks[..non_final_count];
    let (last_buf, last_crc) = parsed.last_decoded;

    let res: io::Result<Vec<(usize, Crc32Hasher)>> = non_final_chunks
        .par_iter()
        .map(|&span| -> io::Result<(usize, Crc32Hasher)> {
            thread_local! {
                static GZ_TEST_CTX: RefCell<Option<(Decompress, Vec<u8>)>> =
                    const { RefCell::new(None) };
            }
            GZ_TEST_CTX.with(|cell| {
                let mut slot = cell.borrow_mut();
                let (dec, buf) = slot
                    .get_or_insert_with(|| (Decompress::new(false), vec![0u8; GZIP_CHUNK_BYTES]));
                if buf.len() != GZIP_CHUNK_BYTES {
                    buf.resize(GZIP_CHUNK_BYTES, 0);
                }
                let src = &mmap[span.offset..span.offset + span.comp_len];
                match decompress_gzip_chunk_into(src, buf, false, dec) {
                    Ok((written, crc)) => Ok((written, crc)),
                    Err(GzipMmapDecodeError::ShortChunk) => {
                        let (out, crc) = decompress_gzip_chunk_bytes_with(src, false, dec)?;
                        Ok((out.len(), crc))
                    }
                    Err(GzipMmapDecodeError::Corrupt(err)) => Err(err),
                }
            })
        })
        .collect();

    let chunk_infos = match res {
        Ok(v) => v,
        Err(err) => return Some(Err(err)),
    };

    let mut combined_crc = Crc32Hasher::new();
    let mut total_out = 0u64;
    for (written, crc) in chunk_infos {
        combined_crc.combine(&crc);
        total_out = total_out.wrapping_add(written as u64);
    }
    combined_crc.combine(&last_crc);
    total_out = total_out.wrapping_add(last_buf.len() as u64);

    let computed_crc = combined_crc.finalize();
    let computed_isize = (total_out & 0xffff_ffff) as u32;
    if computed_crc != parsed.expected_crc || computed_isize != parsed.expected_isize {
        return Some(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "GZIP trailer mismatch (CRC {computed_crc:#010x} != {:#010x}, ISIZE {computed_isize} != {})",
                parsed.expected_crc, parsed.expected_isize
            ),
        )));
    }
    Some(Ok(total_out))
}

impl ParallelGzipReader {
    pub(crate) fn try_from_mmap(mmap: Arc<Mmap>, threads: usize) -> Option<Self> {
        let parsed = parse_fz_gzip_spans(&mmap[..])?;
        let chunks = parsed.chunks;
        let expected_crc = parsed.expected_crc;
        let expected_isize = parsed.expected_isize;
        let last_idx = chunks.len() - 1;
        let last_decoded = parsed.last_decoded;

        let non_final_count = chunks.len() - 1;
        let worker_count = threads.clamp(1, 32).min(non_final_count);
        let max_inflight =
            (GZIP_PAR_DECODE_BUDGET_BYTES / GZIP_CHUNK_BYTES).clamp(worker_count, worker_count * 2);

        let chunks = Arc::new(chunks);
        let queue = Arc::new((
            Mutex::new(SharedGzipDecodeQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(worker_count);

        for _ in 0..worker_count {
            let mmap = Arc::clone(&mmap);
            let chunks = Arc::clone(&chunks);
            let queue = Arc::clone(&queue);
            let cancel = Arc::clone(&cancel);
            let result_tx = result_tx.clone();
            workers.push(thread::spawn(move || {
                gzip_decode_worker_loop(mmap, chunks, queue, cancel, result_tx);
            }));
        }

        let mut pending_decoded = BTreeMap::new();
        pending_decoded.insert(last_idx, last_decoded);

        let mut reader = Self {
            chunks,
            queue,
            cancel,
            result_rx,
            workers,
            max_inflight,
            inflight: 0,
            next_submit: 0,
            next_consume: 0,
            pending_decoded,
            current_buf: Vec::new(),
            current_pos: 0,
            combined_crc: Crc32Hasher::new(),
            total_out: 0,
            expected_crc,
            expected_isize,
            trailer_verified: false,
            finished: false,
        };
        let _ = reader.pump_jobs();
        Some(reader)
    }

    #[cfg(test)]
    pub(crate) fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    fn pump_jobs(&mut self) -> io::Result<()> {
        let non_final_count = self.chunks.len().saturating_sub(1);
        let mut pushed = 0usize;
        if self.inflight < self.max_inflight && self.next_submit < non_final_count {
            let (lock, cvar) = &*self.queue;
            let mut guard = lock
                .lock()
                .map_err(|_| io::Error::other("Parallel GZIP decode queue lock poisoned"))?;
            while self.inflight < self.max_inflight && self.next_submit < non_final_count {
                guard.jobs.push_back(self.next_submit);
                self.next_submit += 1;
                self.inflight += 1;
                pushed += 1;
            }
            if self.next_submit == non_final_count {
                guard.closed = true;
            }
            if pushed > 0 {
                cvar.notify_all();
            }
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            cvar.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
        self.finished = true;
    }

    fn verify_trailer(&mut self) -> io::Result<()> {
        if self.trailer_verified {
            return Ok(());
        }
        self.trailer_verified = true;
        let computed_crc = self.combined_crc.clone().finalize();
        let computed_isize = (self.total_out & 0xffff_ffff) as u32;
        if computed_crc != self.expected_crc || computed_isize != self.expected_isize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "GZIP trailer mismatch (CRC {computed_crc:#010x} != {:#010x}, ISIZE {computed_isize} != {})",
                    self.expected_crc, self.expected_isize
                ),
            ));
        }
        Ok(())
    }

    fn fill_current_buf(&mut self) -> io::Result<bool> {
        self.current_buf.clear();
        self.current_pos = 0;

        loop {
            if let Some((buf, chunk_crc)) = self.pending_decoded.remove(&self.next_consume) {
                self.combined_crc.combine(&chunk_crc);
                self.total_out = self.total_out.wrapping_add(buf.len() as u64);
                self.next_consume += 1;
                self.pump_jobs()?;
                self.current_buf = buf;
                return Ok(true);
            }
            if self.next_consume >= self.chunks.len() {
                let verify = self.verify_trailer();
                self.shutdown();
                verify?;
                return Ok(false);
            }

            while let Ok(res) = self.result_rx.try_recv() {
                self.inflight = self.inflight.saturating_sub(1);
                match res {
                    Ok((idx, buf, crc)) => {
                        self.pending_decoded.insert(idx, (buf, crc));
                    }
                    Err(err) => {
                        self.shutdown();
                        return Err(err);
                    }
                }
            }
            if self.pending_decoded.contains_key(&self.next_consume) {
                continue;
            }
            self.pump_jobs()?;

            let res = self
                .result_rx
                .recv()
                .map_err(|_| io::Error::other("Parallel GZIP decode worker stopped"))?;
            self.inflight = self.inflight.saturating_sub(1);
            match res {
                Ok((idx, buf, crc)) => {
                    self.pending_decoded.insert(idx, (buf, crc));
                }
                Err(err) => {
                    self.shutdown();
                    return Err(err);
                }
            }
        }
    }
}

impl Read for ParallelGzipReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.finished {
            return Ok(0);
        }

        loop {
            if self.current_pos < self.current_buf.len() {
                let avail = &self.current_buf[self.current_pos..];
                let to_copy = avail.len().min(buf.len());
                buf[..to_copy].copy_from_slice(&avail[..to_copy]);
                self.current_pos += to_copy;
                return Ok(to_copy);
            }
            if !self.fill_current_buf()? {
                return Ok(0);
            }
        }
    }
}

impl Drop for ParallelGzipReader {
    fn drop(&mut self) {
        if !self.workers.is_empty() {
            self.shutdown();
        }
    }
}

fn gzip_decode_worker_loop(
    mmap: Arc<Mmap>,
    chunks: Arc<Vec<GzipChunkSpan>>,
    queue: Arc<(Mutex<SharedGzipDecodeQueue>, Condvar)>,
    cancel: Arc<AtomicBool>,
    result_tx: mpsc::Sender<io::Result<(usize, Vec<u8>, Crc32Hasher)>>,
) {
    let mut decompressor = Decompress::new(false);
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let chunk_idx = {
            let (lock, cvar) = &*queue;
            let Ok(mut guard) = lock.lock() else {
                break;
            };
            while guard.jobs.is_empty() && !guard.closed && !cancel.load(Ordering::Relaxed) {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match guard.jobs.pop_front() {
                Some(idx) => idx,
                None if guard.closed => break,
                None => continue,
            }
        };

        let span = chunks[chunk_idx];
        let src = &mmap[span.offset..span.offset + span.comp_len];
        let outcome = decompress_gzip_chunk_bytes_with(src, false, &mut decompressor)
            .map(|(out, crc)| (chunk_idx, out, crc));
        let failed = outcome.is_err();
        if result_tx.send(outcome).is_err() || failed {
            cancel.store(true, Ordering::Relaxed);
            break;
        }
    }
}
