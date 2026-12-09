pub(crate) mod bz2_parallel;
pub(crate) mod deflate_optimal;
pub(crate) mod deflate_rapid;
pub(crate) mod deflate_turbo;
pub(crate) mod lz4_native;
pub(crate) mod solid_cluster;
pub(crate) mod tar_mmap;
pub(crate) mod xz_parallel;
pub(crate) mod zopfli_zip;
pub(crate) mod zstd_dict;

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};

#[cfg(target_os = "linux")]
use super::platform::SmallFileBatchWriter;
use super::platform::{self, DeferredFileCloser, DirFdCache, HardwareTopology};
use super::{
    ExtractOptions, ExtractionReport, OverwriteMode, amsi_scan_data, ensure_directory_cached,
    write_extracted_bytes_to_path,
};

#[derive(Debug, Clone)]
pub(crate) struct MmapWriteItem {
    pub destination: PathBuf,
    pub data_start: usize,
    pub data_len: usize,
    pub atomic_replace: bool,
    pub scan_name: String,
}

/// Checks overwrite policy against an existing destination path.
/// Returns `Ok(None)` when the entry should be skipped, or `Ok(Some(atomic_replace))`.
pub(crate) fn check_destination_overwrite(
    destination: &Path,
    overwrite_mode: OverwriteMode,
) -> Result<Option<bool>> {
    if !destination.exists() {
        return Ok(Some(false));
    }
    match overwrite_mode {
        OverwriteMode::Overwrite => {
            if destination.is_dir() {
                bail!(
                    "Cannot overwrite directory with file: {}",
                    destination.display()
                );
            }
            Ok(Some(true))
        }
        OverwriteMode::Skip => Ok(None),
        OverwriteMode::Error => bail!(
            "Refusing to overwrite existing file {}",
            destination.display()
        ),
    }
}

/// Deduplicates colliding output destinations according to `overwrite_mode`.
pub(crate) fn push_dedup_mmap_item(
    items: &mut Vec<MmapWriteItem>,
    seen_pos: &mut BTreeMap<PathBuf, usize>,
    item: MmapWriteItem,
    overwrite_mode: OverwriteMode,
) -> Result<()> {
    if let Some(&prev_idx) = seen_pos.get(&item.destination) {
        match overwrite_mode {
            OverwriteMode::Overwrite => {
                items[prev_idx] = item;
            }
            OverwriteMode::Skip => {}
            OverwriteMode::Error => {
                bail!(
                    "Duplicate destination file path in archive: {}",
                    item.destination.display()
                );
            }
        }
    } else {
        let pos = items.len();
        seen_pos.insert(item.destination.clone(), pos);
        items.push(item);
    }
    Ok(())
}

/// Ensures parent directories exist for all planned output items upfront.
pub(crate) fn create_parent_dirs_for_items(
    items: &[MmapWriteItem],
    report: &mut ExtractionReport,
    known_dirs: &mut HashSet<PathBuf>,
) -> Result<()> {
    for item in items {
        if let Some(parent) = item.destination.parent() {
            ensure_directory_cached(parent, report, known_dirs)?;
        }
    }
    Ok(())
}

fn write_slice_to_item(
    src_file: Option<&File>,
    mmap: &[u8],
    item: &MmapWriteItem,
    dir_cache: &mut DirFdCache,
    closer: &DeferredFileCloser,
    options: &ExtractOptions,
    cancel: &AtomicBool,
    progress_acc: &AtomicU64,
) -> Result<()> {
    const CHUNK_BYTES: usize = 4 * 1024 * 1024;
    const COPY_FILE_RANGE_MIN_BYTES: usize = 1024 * 1024;

    if cancel.load(Ordering::Relaxed) {
        bail!("Operation canceled");
    }

    let end = item
        .data_start
        .checked_add(item.data_len)
        .ok_or_else(|| anyhow!("Archive entry slice offset overflow"))?;
    let data = mmap
        .get(item.data_start..end)
        .ok_or_else(|| anyhow!("Archive entry data extends beyond EOF"))?;

    if options.scan_files {
        amsi_scan_data(&item.scan_name, data, options)?;
    }

    if item.atomic_replace {
        let mut local_prog = |delta: u64| {
            progress_acc.fetch_add(delta, Ordering::Relaxed);
        };
        write_extracted_bytes_to_path(&item.destination, data, true, &mut local_prog, &mut || {
            cancel.load(Ordering::Relaxed)
        })?;
        return Ok(());
    }

    let write_res = (|| -> Result<File> {
        let mut out = dir_cache.create_file(&item.destination, data.len() as u64)?;
        if !options.scan_files
            && data.len() >= COPY_FILE_RANGE_MIN_BYTES
            && let Some(src) = src_file
            && platform::copy_file_range_exact(
                src,
                item.data_start as u64,
                &out,
                0,
                data.len() as u64,
            )?
        {
            progress_acc.fetch_add(data.len() as u64, Ordering::Relaxed);
            return Ok(out);
        }

        if data.len() <= CHUNK_BYTES {
            out.write_all(data)?;
            if !data.is_empty() {
                progress_acc.fetch_add(data.len() as u64, Ordering::Relaxed);
            }
        } else {
            for chunk in data.chunks(CHUNK_BYTES) {
                if cancel.load(Ordering::Relaxed) {
                    bail!("Operation canceled");
                }
                out.write_all(chunk)?;
                progress_acc.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            }
        }
        Ok(out)
    })();

    match write_res {
        Ok(out) => {
            closer.close(out);
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&item.destination);
            Err(err)
        }
    }
}

/// Extracts `items` from a zero-copy `mmap` slice in parallel using platform-tuned I/O workers.
pub(crate) fn extract_mmap_items_parallel<F>(
    src_file: Option<&File>,
    mmap: &[u8],
    items: &[MmapWriteItem],
    options: &ExtractOptions,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    F: FnMut(u64),
{
    if items.is_empty() {
        return Ok(());
    }
    if should_cancel() {
        bail!("Operation canceled");
    }

    let io_threads = HardwareTopology::current()
        .small_file_io_threads()
        .min(items.len());
    let progress_acc = AtomicU64::new(0);
    let cancel_flag = AtomicBool::new(false);
    let closer = Arc::new(DeferredFileCloser::new(io_threads));

    if io_threads <= 1 || items.len() == 1 {
        let mut dir_cache = DirFdCache::new();
        for item in items {
            if should_cancel() {
                cancel_flag.store(true, Ordering::Relaxed);
                bail!("Operation canceled");
            }
            write_slice_to_item(
                src_file,
                mmap,
                item,
                &mut dir_cache,
                &closer,
                options,
                &cancel_flag,
                &progress_acc,
            )?;
            let delta = progress_acc.swap(0, Ordering::Relaxed);
            if delta > 0 {
                progress(delta);
            }
        }
        drop(closer);
        return Ok(());
    }

    let next_idx = AtomicUsize::new(0);
    let active_workers = AtomicUsize::new(io_threads);
    let first_error = Mutex::new(Option::<String>::None);

    std::thread::scope(|scope| -> Result<()> {
        for _ in 0..io_threads {
            let next_ref = &next_idx;
            let active_ref = &active_workers;
            let cancel_ref = &cancel_flag;
            let prog_ref = &progress_acc;
            let err_ref = &first_error;
            let closer_ref = Arc::clone(&closer);
            scope.spawn(move || {
                platform::configure_worker_thread();
                #[cfg(target_os = "linux")]
                {
                    const BATCH_SMALL_LIMIT: usize = 128 * 1024;
                    let mut batch_writer = SmallFileBatchWriter::new();
                    let mut batch_items: Vec<(&Path, &[u8])> = Vec::with_capacity(32);
                    let mut batch_bytes = 0u64;
                    loop {
                        if cancel_ref.load(Ordering::Relaxed) {
                            break;
                        }
                        let start = next_ref.fetch_add(32, Ordering::Relaxed);
                        if start >= items.len() {
                            break;
                        }
                        let end = (start + 32).min(items.len());
                        batch_items.clear();
                        batch_bytes = 0;

                        for item in &items[start..end] {
                            if !item.atomic_replace
                                && !options.scan_files
                                && item.data_len <= BATCH_SMALL_LIMIT
                            {
                                if let Some(slice_end) = item.data_start.checked_add(item.data_len)
                                    && let Some(data) = mmap.get(item.data_start..slice_end)
                                {
                                    batch_items.push((item.destination.as_path(), data));
                                    batch_bytes += data.len() as u64;
                                    continue;
                                }
                            }
                            if !batch_items.is_empty() {
                                if let Err(err) = batch_writer.write_batch(&batch_items) {
                                    cancel_ref.store(true, Ordering::Relaxed);
                                    if let Ok(mut slot) = err_ref.lock()
                                        && slot.is_none()
                                    {
                                        *slot = Some(format!("{err:#}"));
                                    }
                                    break;
                                }
                                if batch_bytes > 0 {
                                    prog_ref.fetch_add(batch_bytes, Ordering::Relaxed);
                                }
                                batch_items.clear();
                                batch_bytes = 0;
                            }
                            if let Err(err) = write_slice_to_item(
                                src_file,
                                mmap,
                                item,
                                batch_writer.dir_cache_mut(),
                                &closer_ref,
                                options,
                                cancel_ref,
                                prog_ref,
                            ) {
                                cancel_ref.store(true, Ordering::Relaxed);
                                if let Ok(mut slot) = err_ref.lock()
                                    && slot.is_none()
                                {
                                    *slot = Some(format!("{err:#}"));
                                }
                                break;
                            }
                        }

                        if !batch_items.is_empty() && !cancel_ref.load(Ordering::Relaxed) {
                            if let Err(err) = batch_writer.write_batch(&batch_items) {
                                cancel_ref.store(true, Ordering::Relaxed);
                                if let Ok(mut slot) = err_ref.lock()
                                    && slot.is_none()
                                {
                                    *slot = Some(format!("{err:#}"));
                                }
                                break;
                            }
                            if batch_bytes > 0 {
                                prog_ref.fetch_add(batch_bytes, Ordering::Relaxed);
                            }
                        }
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let mut dir_cache = DirFdCache::new();
                    loop {
                        if cancel_ref.load(Ordering::Relaxed) {
                            break;
                        }
                        let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(idx) else {
                            break;
                        };
                        if let Err(err) = write_slice_to_item(
                            src_file,
                            mmap,
                            item,
                            &mut dir_cache,
                            &closer_ref,
                            options,
                            cancel_ref,
                            prog_ref,
                        ) {
                            cancel_ref.store(true, Ordering::Relaxed);
                            if let Ok(mut slot) = err_ref.lock()
                                && slot.is_none()
                            {
                                *slot = Some(format!("{err:#}"));
                            }
                            break;
                        }
                    }
                }
                active_ref.fetch_sub(1, Ordering::Release);
            });
        }

        while active_workers.load(Ordering::Acquire) > 0 {
            let delta = progress_acc.swap(0, Ordering::Relaxed);
            if delta > 0 {
                progress(delta);
            }
            if should_cancel() {
                cancel_flag.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        Ok(())
    })?;

    drop(closer);
    let rem = progress_acc.swap(0, Ordering::Relaxed);
    if rem > 0 {
        progress(rem);
    }

    if let Ok(mut slot) = first_error.lock()
        && let Some(msg) = slot.take()
    {
        bail!("{msg}");
    }
    if cancel_flag.load(Ordering::Relaxed) || should_cancel() {
        bail!("Operation canceled");
    }
    Ok(())
}
