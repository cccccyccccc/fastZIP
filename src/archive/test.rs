use std::cell::RefCell;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use libdeflater::Decompressor as WholeBufferDeflateDecompressor;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sevenz_turbo::{
    ArchiveReader as SevenZReader, BlockDecoder as SevenZBlockDecoder, Password as SevenZPassword,
};
use tar::Archive as TarArchive;
use zip::{CompressionMethod, ZipArchive};

use super::codecs::bz2_parallel::try_test_bz2_mmap_parallel;
use super::codecs::tar_mmap::try_test_tar_mmap;
use super::codecs::xz_parallel::try_test_xz_mmap_parallel;
use super::native::{
    ARCHIVE_IO_BUF_BYTES, ArchiveInputReader, open_archive_buffered, open_archive_input_reader,
    open_file_sequential, open_parallel_gzip_reader_for_path, open_parallel_xz_reader_for_path,
    open_parallel_zstd_reader_for_path_with_dict,
};
use super::parallel_stream::{
    ParallelLz4Reader, open_parallel_bzip2_reader, parallel_decode_threads,
    try_test_gzip_mmap_parallel, try_test_lz4_mmap_parallel, try_test_zstd_mmap_parallel_with_dict,
};
use super::{
    ArchiveFormat, ZipChunkIndex, build_zip_chunk_spans, decompress_zip_chunk_raw,
    parse_zip_chunk_index_extra, rar::RarBackend, try_mmap_file,
};

const ZIP_TEST_SIMD_MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
const ZIP_TEST_PARALLEL_MIN_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestReport {
    pub archive_path: PathBuf,
    pub format: ArchiveFormat,
    pub entries_tested: u64,
    pub entries_failed: u64,
    pub bytes_read: u64,
    #[serde(with = "crate::serde_helpers::serde_duration")]
    pub elapsed: std::time::Duration,
    pub errors: Vec<String>,
}

pub(crate) fn test_archive(path: &Path, password: Option<&str>) -> Result<TestReport> {
    test_archive_with_dict(path, password, None, None)
}

pub(crate) fn test_archive_with_dict(
    path: &Path,
    password: Option<&str>,
    format_override: Option<ArchiveFormat>,
    zstd_dict: Option<&Path>,
) -> Result<TestReport> {
    let format = match format_override {
        Some(f) => f,
        None => ArchiveFormat::detect(path)?,
    };
    let started = Instant::now();

    match format {
        ArchiveFormat::Rar => test_rar(path, &format, started),
        ArchiveFormat::SevenZip => test_7z(path, password, &format, started),
        ArchiveFormat::Zip => test_zip(path, password, &format, started),
        ArchiveFormat::Tar => {
            if let Some(report) = try_test_tar_mmap(path, &format, started)? {
                return Ok(report);
            }
            test_tar(path, &format, started, || {
                open_archive_input_reader(path).map(|(r, _)| r)
            })
        }
        ArchiveFormat::TarGz => {
            let reader = open_parallel_gzip_reader_for_path(path)?.0;
            test_tar(path, &format, started, || Ok(reader))
        }
        ArchiveFormat::TarBz2 => {
            let reader = open_parallel_bzip2_reader(open_archive_input_reader(path)?.0);
            test_tar(path, &format, started, || Ok(reader))
        }
        ArchiveFormat::TarXz => {
            let reader = open_parallel_xz_reader_for_path(path)?.0;
            test_tar(path, &format, started, || Ok(reader))
        }
        ArchiveFormat::TarZst => {
            let reader = open_parallel_zstd_reader_for_path_with_dict(path, zstd_dict)?.0;
            test_tar(path, &format, started, || Ok(reader))
        }
        ArchiveFormat::TarLz4 => {
            let reader = ParallelLz4Reader::new(
                open_archive_input_reader(path)?.0,
                parallel_decode_threads(),
            );
            test_tar(path, &format, started, || Ok(reader))
        }
        ArchiveFormat::Gz => {
            if let Some(report) = try_test_stream_mmap(path, &format, started, |mmap| {
                try_test_gzip_mmap_parallel(mmap)
            })? {
                return Ok(report);
            }
            test_stream(path, &format, started, || {
                open_parallel_gzip_reader_for_path(path).map(|(r, _)| r)
            })
        }
        ArchiveFormat::Bz2 => {
            if let Some(report) = try_test_stream_mmap(path, &format, started, |mmap| {
                try_test_bz2_mmap_parallel(mmap)
            })? {
                return Ok(report);
            }
            test_stream(path, &format, started, || {
                Ok(open_parallel_bzip2_reader(
                    open_archive_input_reader(path)?.0,
                ))
            })
        }
        ArchiveFormat::Xz => {
            if let Some(report) = try_test_stream_mmap(path, &format, started, |mmap| {
                try_test_xz_mmap_parallel(mmap)
            })? {
                return Ok(report);
            }
            test_stream(path, &format, started, || {
                open_parallel_xz_reader_for_path(path).map(|(r, _)| r)
            })
        }
        ArchiveFormat::Zst => {
            let dict = super::codecs::zstd_dict::load_optional_zstd_dict(zstd_dict)?;
            if let Some(report) = try_test_stream_mmap(path, &format, started, |mmap| {
                try_test_zstd_mmap_parallel_with_dict(mmap, dict.as_deref().map(|v| v.as_slice()))
            })? {
                return Ok(report);
            }
            test_stream(path, &format, started, || {
                open_parallel_zstd_reader_for_path_with_dict(path, zstd_dict).map(|(r, _)| r)
            })
        }
        ArchiveFormat::Lz4 => {
            if let Some(report) = try_test_stream_mmap(path, &format, started, |mmap| {
                try_test_lz4_mmap_parallel(mmap)
            })? {
                return Ok(report);
            }
            test_stream(path, &format, started, || {
                Ok(ParallelLz4Reader::new(
                    open_archive_input_reader(path)?.0,
                    parallel_decode_threads(),
                ))
            })
        }
        ArchiveFormat::Wim | ArchiveFormat::Iso => {
            bail!("Integrity testing is not supported for WIM/ISO archives")
        }
    }
}

struct PreparedZipTestEntry {
    index: usize,
    encrypted: bool,
    method: CompressionMethod,
    data_start: u64,
    compressed_size: u64,
    uncompressed_size: u64,
    crc32: u32,
    chunk_index: Option<ZipChunkIndex>,
}

fn test_zip(
    path: &Path,
    password: Option<&str>,
    format: &ArchiveFormat,
    started: Instant,
) -> Result<TestReport> {
    let (input_reader, _) = open_archive_input_reader(path)?;
    if let ArchiveInputReader::Single(buf_reader) = input_reader {
        let file = buf_reader.into_inner();
        if let Some(mmap) = try_mmap_file(&file) {
            return test_zip_parallel_mmap(&mmap[..], path, password, format, started);
        }
        let reopened = std::io::BufReader::with_capacity(ARCHIVE_IO_BUF_BYTES, file);
        return test_zip_serial_reader(reopened, path, password, format, started);
    }

    test_zip_serial_reader(input_reader, path, password, format, started)
}

fn test_zip_serial_reader<R: Read + std::io::Seek>(
    reader: R,
    path: &Path,
    password: Option<&str>,
    format: &ArchiveFormat,
    started: Instant,
) -> Result<TestReport> {
    let mut archive = ZipArchive::new(reader)
        .with_context(|| format!("Failed to read ZIP archive {}", path.display()))?;
    let mut report = TestReport::new_empty(path, *format, started);
    let mut buffer = vec![0u8; ARCHIVE_IO_BUF_BYTES];

    for index in 0..archive.len() {
        let password_ref = password.filter(|v| !v.is_empty());
        let mut entry = match password_ref {
            Some(pw) => archive.by_index_decrypt(index, pw.as_bytes()),
            None => archive.by_index(index),
        }
        .map_err(|e| anyhow!("Failed to open entry {}: {e}", index))?;

        if entry.is_dir() {
            continue;
        }

        report.entries_tested += 1;
        match read_all(&mut entry, &mut buffer) {
            Ok(bytes) => report.bytes_read += bytes,
            Err(e) => {
                report.entries_failed += 1;
                report.errors.push(format!("{}: {e:#}", entry.name()));
            }
        }
    }

    report.elapsed = started.elapsed();
    Ok(report)
}

fn test_zip_parallel_mmap(
    mmap: &[u8],
    path: &Path,
    password: Option<&str>,
    format: &ArchiveFormat,
    started: Instant,
) -> Result<TestReport> {
    let mut archive = ZipArchive::new(Cursor::new(mmap))
        .with_context(|| format!("Failed to read ZIP archive {}", path.display()))?;
    let mut entries = Vec::with_capacity(archive.len());
    let mut total_uncompressed = 0u64;
    let password_ref = password.filter(|v| !v.is_empty());

    for index in 0..archive.len() {
        let raw = archive
            .by_index_raw(index)
            .map_err(|e| anyhow!("Failed to open entry {}: {e}", index))?;
        if raw.is_dir() {
            continue;
        }
        let uncompressed_size = raw.size();
        total_uncompressed = total_uncompressed.saturating_add(uncompressed_size);
        let chunk_index = (!raw.encrypted() && raw.compression() == CompressionMethod::Deflated)
            .then(|| {
                raw.extra_data().and_then(|extra| {
                    parse_zip_chunk_index_extra(extra, raw.compressed_size(), uncompressed_size)
                })
            })
            .flatten();
        entries.push(PreparedZipTestEntry {
            index,
            encrypted: raw.encrypted(),
            method: raw.compression(),
            data_start: raw.data_start(),
            compressed_size: raw.compressed_size(),
            uncompressed_size,
            crc32: raw.crc32(),
            chunk_index,
        });
    }

    let mut report = TestReport::new_empty(path, *format, started);
    let entry_count = entries.len();
    if total_uncompressed <= ZIP_TEST_PARALLEL_MIN_BYTES || entry_count <= 1 {
        let mut cached_archive = None::<ZipArchive<Cursor<&[u8]>>>;
        for entry in &entries {
            report.entries_tested += 1;
            let allow_rapid = entry_count <= 2
                || (entry_count <= 4 && entry.uncompressed_size >= 64 * 1024 * 1024);
            match test_single_mmap_zip_entry(
                mmap,
                entry,
                password_ref,
                &mut cached_archive,
                allow_rapid,
            ) {
                Ok(bytes) => report.bytes_read += bytes,
                Err((idx, reason)) => {
                    report.entries_failed += 1;
                    let name = archive
                        .by_index_raw(idx)
                        .map(|raw| raw.name().to_string())
                        .unwrap_or_else(|_| format!("entry #{idx}"));
                    report.errors.push(format!("{name}: {reason}"));
                }
            }
        }
        report.elapsed = started.elapsed();
        return Ok(report);
    }

    let outcomes: Vec<std::result::Result<u64, (usize, String)>> = entries
        .into_par_iter()
        .map_init(
            || None::<ZipArchive<Cursor<&[u8]>>>,
            |cached_archive, entry| {
                let allow_rapid = entry_count <= 2
                    || (entry_count <= 4 && entry.uncompressed_size >= 64 * 1024 * 1024);
                test_single_mmap_zip_entry(mmap, &entry, password_ref, cached_archive, allow_rapid)
            },
        )
        .collect();

    for outcome in outcomes {
        report.entries_tested += 1;
        match outcome {
            Ok(bytes) => report.bytes_read += bytes,
            Err((idx, reason)) => {
                report.entries_failed += 1;
                let name = archive
                    .by_index_raw(idx)
                    .map(|raw| raw.name().to_string())
                    .unwrap_or_else(|_| format!("entry #{idx}"));
                report.errors.push(format!("{name}: {reason}"));
            }
        }
    }

    report.elapsed = started.elapsed();
    Ok(report)
}

fn test_single_mmap_zip_entry<'a>(
    mmap: &'a [u8],
    entry: &PreparedZipTestEntry,
    password: Option<&str>,
    cached_archive: &mut Option<ZipArchive<Cursor<&'a [u8]>>>,
    allow_rapid: bool,
) -> std::result::Result<u64, (usize, String)> {
    thread_local! {
        static TEST_DECOMP: RefCell<(WholeBufferDeflateDecompressor, Vec<u8>, Vec<u8>)> =
            RefCell::new((
                WholeBufferDeflateDecompressor::new(),
                Vec::new(),
                Vec::new(),
            ));
    }

    if !entry.encrypted
        && entry.method == CompressionMethod::Deflated
        && entry.uncompressed_size > 0
        && let Some(chunk_index) = entry.chunk_index.as_ref()
    {
        let start = entry.data_start as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| (entry.index, "entry offset overflow".to_string()))?;
        let slice = mmap.get(start..end).ok_or_else(|| {
            (
                entry.index,
                "ZIP data extends beyond archive EOF".to_string(),
            )
        })?;
        if let Some(spans) = build_zip_chunk_spans(slice.len(), &chunk_index.compressed_sizes)
            && let Ok(chunk_uncomp) = usize::try_from(chunk_index.chunk_uncompressed_bytes)
        {
            let chunk_count = spans.len();
            let last_idx = chunk_count - 1;
            let last_uncomp_u64 = entry
                .uncompressed_size
                .saturating_sub((last_idx as u64).saturating_mul(chunk_uncomp as u64));
            if let Ok(last_uncomp) = usize::try_from(last_uncomp_u64)
                && last_uncomp > 0
                && last_uncomp <= chunk_uncomp
            {
                let crc_res = (0..chunk_count)
                    .into_par_iter()
                    .map_init(
                        || vec![0u8; chunk_uncomp],
                        |scratch, idx| -> Result<crc32fast::Hasher> {
                            let (cs, ce) = spans[idx];
                            let u_len = if idx == last_idx {
                                last_uncomp
                            } else {
                                chunk_uncomp
                            };
                            decompress_zip_chunk_raw(
                                &slice[cs..ce],
                                &mut scratch[..u_len],
                                idx == last_idx,
                            )?;
                            let mut crc = crc32fast::Hasher::new();
                            crc.update(&scratch[..u_len]);
                            Ok(crc)
                        },
                    )
                    .collect::<Result<Vec<crc32fast::Hasher>>>()
                    .map(|crcs| {
                        let mut acc = crc32fast::Hasher::new();
                        for crc in crcs {
                            acc.combine(&crc);
                        }
                        acc.finalize()
                    });
                if let Ok(computed_crc) = crc_res
                    && computed_crc == entry.crc32
                {
                    return Ok(entry.uncompressed_size);
                }
            }
        }
    }

    if allow_rapid
        && !entry.encrypted
        && entry.method == CompressionMethod::Deflated
        && entry.chunk_index.is_none()
        && entry.compressed_size >= 1024 * 1024
        && entry.uncompressed_size > 0
        && parallel_decode_threads() > 1
    {
        let start = entry.data_start as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| (entry.index, "entry offset overflow".to_string()))?;
        let slice = mmap.get(start..end).ok_or_else(|| {
            (
                entry.index,
                "ZIP data extends beyond archive EOF".to_string(),
            )
        })?;
        if let Some(res) = crate::archive::codecs::deflate_rapid::try_test_zip_deflate_rapid(
            slice,
            entry.uncompressed_size,
            entry.crc32,
        ) {
            return match res {
                Ok(()) => Ok(entry.uncompressed_size),
                Err(err) => Err((entry.index, format!("{err}"))),
            };
        }
    }

    if !entry.encrypted
        && matches!(
            entry.method,
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
        && entry.uncompressed_size <= ZIP_TEST_SIMD_MAX_ENTRY_BYTES
    {
        let start = entry.data_start as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| (entry.index, "entry offset overflow".to_string()))?;
        let slice = mmap.get(start..end).ok_or_else(|| {
            (
                entry.index,
                "ZIP data extends beyond archive EOF".to_string(),
            )
        })?;

        if entry.method == CompressionMethod::Stored {
            if slice.len() as u64 != entry.uncompressed_size {
                return Err((entry.index, "stored entry size mismatch".to_string()));
            }
            if crc32fast::hash(slice) != entry.crc32 {
                return Err((entry.index, "CRC32 checksum mismatch".to_string()));
            }
            return Ok(entry.uncompressed_size);
        }

        let target_len = entry.uncompressed_size as usize;
        return TEST_DECOMP.with(|cell| {
            let (decompressor, out_buf, _) = &mut *cell.borrow_mut();
            let required = target_len.max(1);
            if out_buf.len() < required {
                out_buf.resize(required, 0);
            }
            let written = decompressor
                .deflate_decompress(slice, &mut out_buf[..required])
                .map_err(|e| (entry.index, format!("deflate error ({e:?})")))?;
            if written != target_len {
                return Err((entry.index, "decompressed size mismatch".to_string()));
            }
            if crc32fast::hash(&out_buf[..written]) != entry.crc32 {
                return Err((entry.index, "CRC32 checksum mismatch".to_string()));
            }
            Ok(written as u64)
        });
    }

    let local_archive = match cached_archive {
        Some(archive) => archive,
        None => {
            let parsed = ZipArchive::new(Cursor::new(mmap))
                .map_err(|e| (entry.index, format!("failed to read ZIP archive: {e}")))?;
            cached_archive.insert(parsed)
        }
    };
    let mut file = match password {
        Some(pw) => local_archive.by_index_decrypt(entry.index, pw.as_bytes()),
        None => local_archive.by_index(entry.index),
    }
    .map_err(|e| (entry.index, e.to_string()))?;

    TEST_DECOMP.with(|cell| {
        let (_, _, io_buf) = &mut *cell.borrow_mut();
        if io_buf.len() < ARCHIVE_IO_BUF_BYTES {
            io_buf.resize(ARCHIVE_IO_BUF_BYTES, 0);
        }
        read_all(&mut file, io_buf).map_err(|e| (entry.index, format!("{e:#}")))
    })
}

fn test_7z(
    path: &Path,
    password: Option<&str>,
    format: &ArchiveFormat,
    started: Instant,
) -> Result<TestReport> {
    let sevenz_password = password
        .filter(|v| !v.is_empty())
        .map(SevenZPassword::new)
        .unwrap_or_else(SevenZPassword::empty);

    let (input_reader, _) = open_archive_input_reader(path)?;
    let is_single_file = matches!(input_reader, ArchiveInputReader::Single(_));
    let mut archive = SevenZReader::new(input_reader, sevenz_password.clone())
        .map_err(|e| anyhow!("Failed to open 7z archive {}: {e}", path.display()))?;
    let threads = parallel_decode_threads().clamp(1, 16) as u32;
    archive.set_thread_count(threads);
    if is_single_file {
        archive.set_input_complete(true);
        if let Ok(pos_file) = open_file_sequential(path) {
            archive.set_positional_source(pos_file);
        }
    }

    let mut report = TestReport::new_empty(path, *format, started);

    if is_single_file && archive.archive().blocks.len() > 1 {
        let parsed = archive.archive().clone();
        drop(archive);

        let block_count = parsed.blocks.len();
        let threads_per_block = (threads as usize / block_count.max(1)).clamp(1, 8) as u32;
        let entries_tested = AtomicU64::new(0);
        let entries_failed = AtomicU64::new(0);
        let bytes_read = AtomicU64::new(0);
        let errors = Mutex::new(Vec::<String>::new());

        for file in &parsed.files {
            if !file.is_directory() && !file.has_stream {
                entries_tested.fetch_add(1, Ordering::Relaxed);
            }
        }

        (0..block_count)
            .into_par_iter()
            .try_for_each(|block_index| -> Result<()> {
                let mut source = open_archive_buffered(path)?;
                let mut decoder = SevenZBlockDecoder::new(
                    threads_per_block,
                    block_index,
                    &parsed,
                    &sevenz_password,
                    &mut source,
                );
                decoder.set_input_complete(true);
                decoder
                    .for_each_entries_direct(&mut |entry, reader| {
                        if entry.is_directory() {
                            return Ok(true);
                        }
                        entries_tested.fetch_add(1, Ordering::Relaxed);
                        if !entry.has_stream || entry.size == 0 {
                            return Ok(true);
                        }
                        match reader.write_rest(&mut io::sink()) {
                            Ok(bytes) => {
                                bytes_read.fetch_add(bytes, Ordering::Relaxed);
                            }
                            Err(e) => {
                                entries_failed.fetch_add(1, Ordering::Relaxed);
                                if let Ok(mut errs) = errors.lock() {
                                    errs.push(format!("{}: {e:#}", entry.name()));
                                }
                            }
                        }
                        Ok(true)
                    })
                    .map_err(|e| {
                        anyhow!("7z integrity check failed for {}: {e}", path.display())
                    })?;
                Ok(())
            })?;

        report.entries_tested = entries_tested.load(Ordering::Relaxed);
        report.entries_failed = entries_failed.load(Ordering::Relaxed);
        report.bytes_read = bytes_read.load(Ordering::Relaxed);
        if let Ok(mut errs) = errors.lock() {
            report.errors = std::mem::take(&mut *errs);
        }
        report.elapsed = started.elapsed();
        return Ok(report);
    }

    archive
        .for_each_entries_direct(|entry, reader| {
            if entry.is_directory() {
                return Ok(true);
            }
            report.entries_tested += 1;
            match reader.write_rest(&mut io::sink()) {
                Ok(bytes) => report.bytes_read += bytes,
                Err(e) => {
                    report.entries_failed += 1;
                    report.errors.push(format!("{}: {e:#}", entry.name()));
                }
            }
            Ok(true)
        })
        .map_err(|e| anyhow!("7z integrity check failed for {}: {e}", path.display()))?;

    report.elapsed = started.elapsed();
    Ok(report)
}

fn test_tar<R: Read>(
    path: &Path,
    format: &ArchiveFormat,
    started: Instant,
    reader_fn: impl FnOnce() -> Result<R>,
) -> Result<TestReport> {
    let reader = reader_fn()?;
    let mut archive = TarArchive::new(reader);
    let mut report = TestReport::new_empty(path, *format, started);
    let mut buffer = vec![0u8; ARCHIVE_IO_BUF_BYTES];

    for entry_result in archive.entries()? {
        let mut entry = entry_result.map_err(|e| anyhow!("Tar entry error: {e}"))?;
        let entry_path = entry.path()?.display().to_string();
        if entry.header().entry_type().is_dir() {
            continue;
        }
        report.entries_tested += 1;
        match read_all(&mut entry, &mut buffer) {
            Ok(bytes) => report.bytes_read += bytes,
            Err(e) => {
                report.entries_failed += 1;
                report.errors.push(format!("{entry_path}: {e:#}"));
            }
        }
    }

    let mut inner = archive.into_inner();
    if let Err(e) = read_all(&mut inner, &mut buffer) {
        report.entries_failed += 1;
        report
            .errors
            .push(format!("Outer archive stream trailer: {e:#}"));
    }

    report.elapsed = started.elapsed();
    Ok(report)
}

fn try_test_stream_mmap<F>(
    path: &Path,
    format: &ArchiveFormat,
    started: Instant,
    tester: F,
) -> Result<Option<TestReport>>
where
    F: FnOnce(&[u8]) -> Option<std::io::Result<u64>>,
{
    if parallel_decode_threads() <= 1 {
        return Ok(None);
    }
    let (input_reader, _) = open_archive_input_reader(path)?;
    let ArchiveInputReader::Single(buf_reader) = input_reader else {
        return Ok(None);
    };
    let file = buf_reader.into_inner();
    let Some(mmap) = try_mmap_file(&file) else {
        return Ok(None);
    };
    let Some(res) = tester(&mmap[..]) else {
        return Ok(None);
    };
    let mut report = TestReport::new_empty(path, *format, started);
    report.entries_tested = 1;
    match res {
        Ok(bytes) => report.bytes_read = bytes,
        Err(e) => {
            report.entries_failed = 1;
            report.errors.push(format!("{e:#}"));
        }
    }
    report.elapsed = started.elapsed();
    Ok(Some(report))
}

fn test_stream<R: Read>(
    path: &Path,
    format: &ArchiveFormat,
    started: Instant,
    reader_fn: impl FnOnce() -> Result<R>,
) -> Result<TestReport> {
    let mut reader = reader_fn()?;
    let mut report = TestReport::new_empty(path, *format, started);
    let mut buffer = vec![0u8; ARCHIVE_IO_BUF_BYTES];

    report.entries_tested = 1;
    match read_all(&mut reader, &mut buffer) {
        Ok(bytes) => report.bytes_read = bytes,
        Err(e) => {
            report.entries_failed = 1;
            report.errors.push(format!("{e:#}"));
        }
    }

    report.elapsed = started.elapsed();
    Ok(report)
}

fn test_rar(path: &Path, format: &ArchiveFormat, started: Instant) -> Result<TestReport> {
    let backend = RarBackend::new();
    let executable = match backend.require_executable() {
        Ok(exe) => exe.to_path_buf(),
        Err(e) => bail!("{e:#}"),
    };

    let output = std::process::Command::new(executable)
        .arg("t")
        .arg("-idq")
        .arg(path.as_os_str())
        .output()
        .with_context(|| format!("Failed to invoke RAR adapter for {}", path.display()))?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "RAR test failed for {}.\n{}{}",
            path.display(),
            stdout.trim(),
            stderr.trim(),
        );
    }

    Ok(TestReport {
        archive_path: path.to_path_buf(),
        format: *format,
        entries_tested: 0,
        entries_failed: 0,
        bytes_read: 0,
        elapsed: started.elapsed(),
        errors: Vec::new(),
    })
}

fn read_all(reader: &mut (impl Read + ?Sized), buffer: &mut [u8]) -> Result<u64> {
    let mut total: u64 = 0;
    loop {
        let n = reader.read(buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
    }
    Ok(total)
}

impl TestReport {
    pub(crate) fn new_empty(path: &Path, format: ArchiveFormat, started: Instant) -> Self {
        Self {
            archive_path: path.to_path_buf(),
            format,
            entries_tested: 0,
            entries_failed: 0,
            bytes_read: 0,
            elapsed: started.elapsed(),
            errors: Vec::new(),
        }
    }

    pub fn is_healthy(&self) -> bool {
        self.entries_failed == 0 && self.errors.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::fs;
    use std::io::Write;
    use tempfile::tempdir;

    use crate::archive::{ArchiveService, ExtractOptions, OverwriteMode};

    fn build_tar_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar_buf = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_buf);
            for &(name, data) in files {
                let mut hdr = tar::Header::new_gnu();
                hdr.set_size(data.len() as u64);
                hdr.set_mode(0o644);
                hdr.set_cksum();
                builder.append_data(&mut hdr, name, data).unwrap();
            }
            builder.finish().unwrap();
        }
        tar_buf
    }

    #[test]
    fn compressed_tar_corrupted_trailer_is_rejected_by_test_and_extract() {
        let dir = tempdir().unwrap();
        let service = ArchiveService::new();
        let tar_bytes = build_tar_bytes(&[("hello.txt", b"hello tar outer trailer check\n")]);

        // 1. Corrupt last 4 bytes (ISIZE) of .tar.gz after valid TAR zero blocks.
        let tgz_path = dir.path().join("corrupt.tar.gz");
        let mut gz_enc = GzEncoder::new(Vec::new(), Compression::default());
        gz_enc.write_all(&tar_bytes).unwrap();
        let mut gz_bytes = gz_enc.finish().unwrap();
        let len = gz_bytes.len();
        gz_bytes[len - 1] ^= 0xFF;
        gz_bytes[len - 2] ^= 0x55;
        fs::write(&tgz_path, &gz_bytes).unwrap();

        let tgz_report = super::test_archive(&tgz_path, None);
        assert!(
            tgz_report.as_ref().is_err() || !tgz_report.as_ref().unwrap().is_healthy(),
            "corrupted .tar.gz trailer unexpectedly passed test_archive"
        );
        let tgz_extract = service.extract_archive(
            &tgz_path,
            &ExtractOptions {
                output_dir: dir.path().join("out_tgz"),
                overwrite_mode: OverwriteMode::Overwrite,
                ..ExtractOptions::default()
            },
        );
        assert!(
            tgz_extract.is_err(),
            "corrupted .tar.gz trailer unexpectedly succeeded in extract_archive"
        );

        // 2. Corrupt last 4 bytes (xxHash32 content checksum) of .tar.zst after valid TAR zero blocks.
        let tzst_path = dir.path().join("corrupt.tar.zst");
        let mut zst_enc = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
        zst_enc.include_checksum(true).unwrap();
        zst_enc.write_all(&tar_bytes).unwrap();
        let mut zst_bytes = zst_enc.finish().unwrap();
        let zlen = zst_bytes.len();
        zst_bytes[zlen - 1] ^= 0xFF;
        fs::write(&tzst_path, &zst_bytes).unwrap();

        let tzst_report = super::test_archive(&tzst_path, None);
        assert!(
            tzst_report.as_ref().is_err() || !tzst_report.as_ref().unwrap().is_healthy(),
            "corrupted .tar.zst trailer unexpectedly passed test_archive"
        );
        let tzst_extract = service.extract_archive(
            &tzst_path,
            &ExtractOptions {
                output_dir: dir.path().join("out_tzst"),
                overwrite_mode: OverwriteMode::Overwrite,
                ..ExtractOptions::default()
            },
        );
        assert!(
            tzst_extract.is_err(),
            "corrupted .tar.zst trailer unexpectedly succeeded in extract_archive"
        );
    }
}
