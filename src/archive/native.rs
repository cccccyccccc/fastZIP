use std::env;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use flate2::read::MultiGzDecoder;
use zstd::stream::Decoder as ZstdDecoder;

pub(crate) use super::platform::DeferredFileCloser;

use super::parallel_stream::{
    ParallelGzipReader, ParallelLz4Reader, ParallelZstdReader, open_parallel_bzip2_reader,
    parallel_decode_threads, try_extract_gzip_mmap_parallel, try_extract_lz4_mmap_parallel,
    try_extract_zstd_mmap_parallel_with_dict,
};
use super::split_reader::SplitVolumeReader;
use super::{
    ArchiveEntry, ArchiveFormat, BackendKind, BackendStatus, CompressionOptions, CompressionReport,
    ExtractOptions, ExtractPathPlan, ExtractionReport, FilenameEncoding, OverwriteMode,
    collect_existing_split_volume_paths, create_archive_from_sources, extract_7z,
    extract_single_file, extract_tar, extract_zip, iso, list_7z, list_single_file, list_tar,
    list_zip, prepare_output_file, resolve_output_path, single_file_output_name,
    split_volume_base_path, try_mmap_file, wim,
};

pub(crate) const ARCHIVE_IO_BUF_BYTES: usize = 512 * 1024;

pub(crate) enum ArchiveInputReader {
    Single(BufReader<File>),
    Split(BufReader<SplitVolumeReader>),
}

impl Read for ArchiveInputReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Single(reader) => reader.read(buf),
            Self::Split(reader) => reader.read(buf),
        }
    }
}

impl Seek for ArchiveInputReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Single(reader) => reader.seek(pos),
            Self::Split(reader) => reader.seek(pos),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NativeBackend;

pub(crate) struct ResolvedArchiveInput {
    pub(crate) physical_path: PathBuf,
    temporary: bool,
}

impl ResolvedArchiveInput {
    pub(crate) fn cleanup(&self) {
        if self.temporary {
            let _ = fs::remove_file(&self.physical_path);
        }
    }
}

impl NativeBackend {
    pub(crate) fn status(&self) -> BackendStatus {
        BackendStatus {
            kind: BackendKind::Native,
            label: BackendKind::Native.label().to_string(),
            available: true,
            detail: "Ready. Using built-in Rust codecs.".to_string(),
            formats: vec![
                ".7z".to_string(),
                ".zip".to_string(),
                ".tar".to_string(),
                ".tar.gz".to_string(),
                ".tgz".to_string(),
                ".tar.bz2".to_string(),
                ".tbz2".to_string(),
                ".tar.xz".to_string(),
                ".txz".to_string(),
                ".gz".to_string(),
                ".bz2".to_string(),
                ".bzip2".to_string(),
                ".xz".to_string(),
                ".zst".to_string(),
                ".zstd".to_string(),
                ".tar.zst".to_string(),
                ".tzst".to_string(),
                ".lz4".to_string(),
                ".tar.lz4".to_string(),
                ".tlz4".to_string(),
            ],
        }
    }

    pub(crate) fn list_archive_with_password(
        &self,
        path: &Path,
        format: ArchiveFormat,
        password: Option<&str>,
        encoding: FilenameEncoding,
    ) -> Result<Vec<ArchiveEntry>> {
        match format {
            ArchiveFormat::SevenZip => list_7z(path, password),
            ArchiveFormat::Zip => list_zip(path, password, encoding),
            ArchiveFormat::Tar => list_tar(open_archive_input_reader(path)?.0),
            ArchiveFormat::TarGz => list_tar(open_parallel_gzip_reader_for_path(path)?.0),
            ArchiveFormat::TarBz2 => list_tar(open_parallel_bzip2_reader(
                open_archive_input_reader(path)?.0,
            )),
            ArchiveFormat::TarXz => list_tar(open_parallel_xz_reader_for_path(path)?.0),
            ArchiveFormat::Gz => {
                let logical_path = logical_archive_input_path(path)?;
                list_single_file(&logical_path, ".gz")
            }
            ArchiveFormat::Bz2 => {
                let logical_path = logical_archive_input_path(path)?;
                list_single_file(&logical_path, ".bz2")
            }
            ArchiveFormat::Xz => {
                let logical_path = logical_archive_input_path(path)?;
                list_single_file(&logical_path, ".xz")
            }
            ArchiveFormat::Zst => {
                let logical_path = logical_archive_input_path(path)?;
                list_single_file(&logical_path, ".zst")
            }
            ArchiveFormat::Lz4 => {
                let logical_path = logical_archive_input_path(path)?;
                list_single_file(&logical_path, ".lz4")
            }
            ArchiveFormat::TarZst => list_tar(open_parallel_zstd_reader_for_path(path)?.0),
            ArchiveFormat::TarLz4 => list_tar(ParallelLz4Reader::new(
                open_archive_input_reader(path)?.0,
                parallel_decode_threads(),
            )),
            ArchiveFormat::Rar => bail!("RAR archives are handled by the RAR adapter"),
            ArchiveFormat::Wim => {
                let resolved = resolve_archive_input(path)?;
                let res = wim::list_wim(&resolved.physical_path);
                resolved.cleanup();
                res
            }
            ArchiveFormat::Iso => {
                let resolved = resolve_archive_input(path)?;
                let res = iso::list_iso(&resolved.physical_path);
                resolved.cleanup();
                res
            }
        }
    }

    pub(crate) fn extract_archive_with_progress_and_cancel<F, C>(
        &self,
        path: &Path,
        format: ArchiveFormat,
        options: &ExtractOptions,
        plan: &ExtractPathPlan,
        progress: &mut F,
        should_cancel: &mut C,
    ) -> Result<ExtractionReport>
    where
        F: FnMut(u64),
        C: FnMut() -> bool,
    {
        match format {
            ArchiveFormat::SevenZip => extract_7z(path, options, plan, progress, should_cancel),
            ArchiveFormat::Zip => extract_zip(path, options, plan, progress, should_cancel),
            ArchiveFormat::Tar => {
                if let Some(report) = super::codecs::tar_mmap::try_extract_tar_mmap_parallel(
                    path,
                    options,
                    plan,
                    progress,
                    should_cancel,
                )? {
                    return Ok(report);
                }
                extract_tar(
                    open_archive_input_reader(path)?.0,
                    options,
                    plan,
                    progress,
                    should_cancel,
                )
            }
            ArchiveFormat::TarGz => extract_tar(
                open_parallel_gzip_reader_for_path(path)?.0,
                options,
                plan,
                progress,
                should_cancel,
            ),
            ArchiveFormat::TarBz2 => extract_tar(
                open_parallel_bzip2_reader(open_archive_input_reader(path)?.0),
                options,
                plan,
                progress,
                should_cancel,
            ),
            ArchiveFormat::TarXz => extract_tar(
                open_parallel_xz_reader_for_path(path)?.0,
                options,
                plan,
                progress,
                should_cancel,
            ),
            ArchiveFormat::Gz => {
                if let Some(report) = try_extract_single_file_mmap(
                    path,
                    ".gz",
                    options,
                    plan,
                    progress,
                    should_cancel,
                    |mmap, dest, cancel| try_extract_gzip_mmap_parallel(mmap, dest, cancel),
                )? {
                    return Ok(report);
                }
                let (reader, logical_path) = open_parallel_gzip_reader_for_path(path)?;
                extract_single_file(
                    reader,
                    &logical_path,
                    ".gz",
                    options,
                    plan,
                    progress,
                    should_cancel,
                )
            }
            ArchiveFormat::Bz2 => {
                if let Some(report) = try_extract_single_file_mmap(
                    path,
                    ".bz2",
                    options,
                    plan,
                    progress,
                    should_cancel,
                    |mmap, dest, cancel| {
                        super::codecs::bz2_parallel::try_extract_bz2_mmap_parallel(
                            mmap, dest, cancel,
                        )
                    },
                )? {
                    return Ok(report);
                }
                let (reader, logical_path) = open_archive_input_reader(path)?;
                extract_single_file(
                    open_parallel_bzip2_reader(reader),
                    &logical_path,
                    ".bz2",
                    options,
                    plan,
                    progress,
                    should_cancel,
                )
            }
            ArchiveFormat::Xz => {
                if let Some(report) = try_extract_single_file_mmap(
                    path,
                    ".xz",
                    options,
                    plan,
                    progress,
                    should_cancel,
                    |mmap, dest, cancel| {
                        super::codecs::xz_parallel::try_extract_xz_mmap_parallel(mmap, dest, cancel)
                    },
                )? {
                    return Ok(report);
                }
                let (reader, logical_path) = open_parallel_xz_reader_for_path(path)?;
                extract_single_file(
                    reader,
                    &logical_path,
                    ".xz",
                    options,
                    plan,
                    progress,
                    should_cancel,
                )
            }
            ArchiveFormat::Zst => {
                let dict = super::codecs::zstd_dict::load_optional_zstd_dict(
                    options.zstd_dict.as_deref(),
                )?;
                if let Some(report) = try_extract_single_file_mmap(
                    path,
                    ".zst",
                    options,
                    plan,
                    progress,
                    should_cancel,
                    |mmap, dest, cancel| {
                        try_extract_zstd_mmap_parallel_with_dict(
                            mmap,
                            dest,
                            dict.as_deref().map(|v| v.as_slice()),
                            cancel,
                        )
                    },
                )? {
                    return Ok(report);
                }
                let (reader, logical_path) = open_parallel_zstd_reader_for_path_with_dict(
                    path,
                    options.zstd_dict.as_deref(),
                )?;
                extract_single_file(
                    reader,
                    &logical_path,
                    ".zst",
                    options,
                    plan,
                    progress,
                    should_cancel,
                )
            }
            ArchiveFormat::Lz4 => {
                if let Some(report) = try_extract_single_file_mmap(
                    path,
                    ".lz4",
                    options,
                    plan,
                    progress,
                    should_cancel,
                    |mmap, dest, cancel| try_extract_lz4_mmap_parallel(mmap, dest, cancel),
                )? {
                    return Ok(report);
                }
                let (reader, logical_path) = open_archive_input_reader(path)?;
                extract_single_file(
                    ParallelLz4Reader::new(reader, parallel_decode_threads()),
                    &logical_path,
                    ".lz4",
                    options,
                    plan,
                    progress,
                    should_cancel,
                )
            }
            ArchiveFormat::TarZst => extract_tar(
                open_parallel_zstd_reader_for_path_with_dict(path, options.zstd_dict.as_deref())?.0,
                options,
                plan,
                progress,
                should_cancel,
            ),
            ArchiveFormat::TarLz4 => extract_tar(
                ParallelLz4Reader::new(
                    open_archive_input_reader(path)?.0,
                    parallel_decode_threads(),
                ),
                options,
                plan,
                progress,
                should_cancel,
            ),
            ArchiveFormat::Rar => bail!("RAR archives are handled by the RAR adapter"),
            ArchiveFormat::Wim => {
                let resolved = resolve_archive_input(path)?;
                let res = wim::extract_wim(
                    &resolved.physical_path,
                    options,
                    plan,
                    progress,
                    should_cancel,
                );
                resolved.cleanup();
                res
            }
            ArchiveFormat::Iso => {
                let resolved = resolve_archive_input(path)?;
                let res = iso::extract_iso(
                    &resolved.physical_path,
                    options,
                    plan,
                    progress,
                    should_cancel,
                );
                resolved.cleanup();
                res
            }
        }
    }

    pub(crate) fn compress_with_options_and_exclusions_and_progress_and_cancel<F, C>(
        &self,
        sources: &[PathBuf],
        excluded_paths: &[PathBuf],
        output_path: &Path,
        options: CompressionOptions,
        progress: &mut F,
        should_cancel: &mut C,
    ) -> Result<CompressionReport>
    where
        F: FnMut(u64),
        C: FnMut() -> bool,
    {
        create_archive_from_sources(
            sources,
            excluded_paths,
            output_path,
            options,
            progress,
            should_cancel,
        )
    }
}

pub(crate) fn open_file_sequential(path: &Path) -> io::Result<File> {
    super::platform::open_file_sequential(path)
}

pub(crate) fn preallocate_file(file: &File, expected_size: u64) {
    super::platform::preallocate_file(file, expected_size);
}

pub(crate) fn open_archive(path: &Path) -> Result<File> {
    open_file_sequential(path).with_context(|| format!("Failed to open {}", path.display()))
}

pub(crate) fn open_archive_buffered(path: &Path) -> Result<BufReader<File>> {
    Ok(BufReader::with_capacity(
        ARCHIVE_IO_BUF_BYTES,
        open_archive(path)?,
    ))
}

fn try_extract_single_file_mmap<F, C, E>(
    path: &Path,
    suffix: &str,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut C,
    mut extractor: E,
) -> Result<Option<ExtractionReport>>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
    E: FnMut(&[u8], &Path, &mut C) -> Option<io::Result<u64>>,
{
    if options.scan_files || parallel_decode_threads() <= 1 {
        return Ok(None);
    }

    let (input_reader, logical_path) = open_archive_input_reader(path)?;
    let ArchiveInputReader::Single(buf_reader) = input_reader else {
        return Ok(None);
    };
    let file = buf_reader.into_inner();
    let Some(mmap) = try_mmap_file(&file) else {
        return Ok(None);
    };

    let output_name = single_file_output_name(&logical_path, suffix)?;
    let relative = PathBuf::from(output_name);
    let mut report = ExtractionReport::new(options.output_dir.clone());
    if plan.should_skip(&relative) {
        return Ok(Some(report));
    }
    let destination = resolve_output_path(&relative, options, plan)?;
    if !prepare_output_file(&destination, options.overwrite_mode, &mut report)? {
        return Ok(Some(report));
    }
    if matches!(options.overwrite_mode, OverwriteMode::Overwrite) && destination.exists() {
        return Ok(None);
    }

    match extractor(&mmap[..], &destination, should_cancel) {
        Some(Ok(bytes)) => {
            report.files_written += 1;
            if bytes > 0 {
                progress(bytes);
            }
            Ok(Some(report))
        }
        Some(Err(err)) => Err(err.into()),
        None => Ok(None),
    }
}

pub(crate) fn open_parallel_gzip_reader_for_path(path: &Path) -> Result<(Box<dyn Read>, PathBuf)> {
    let (reader, logical_path) = open_archive_input_reader(path)?;
    let threads = parallel_decode_threads();
    if let ArchiveInputReader::Single(buf_reader) = reader {
        let file = buf_reader.into_inner();
        if threads > 1
            && let Some(mmap) = try_mmap_file(&file)
        {
            let mmap = Arc::new(mmap);
            if let Some(par) = ParallelGzipReader::try_from_mmap(Arc::clone(&mmap), threads) {
                return Ok((Box::new(par), logical_path));
            }
            if let Some(rapid) =
                crate::archive::codecs::deflate_rapid::RapidGzipReader::try_from_mmap(mmap, threads)
            {
                return Ok((Box::new(rapid), logical_path));
            }
        }
        let reopened = BufReader::with_capacity(ARCHIVE_IO_BUF_BYTES, file);
        return Ok((Box::new(MultiGzDecoder::new(reopened)), logical_path));
    }
    Ok((Box::new(MultiGzDecoder::new(reader)), logical_path))
}

pub(crate) fn open_parallel_zstd_reader_for_path(path: &Path) -> Result<(Box<dyn Read>, PathBuf)> {
    open_parallel_zstd_reader_for_path_with_dict(path, None)
}

pub(crate) fn open_parallel_zstd_reader_for_path_with_dict(
    path: &Path,
    zstd_dict: Option<&Path>,
) -> Result<(Box<dyn Read>, PathBuf)> {
    let dict = super::codecs::zstd_dict::load_optional_zstd_dict(zstd_dict)?;
    let (reader, logical_path) = open_archive_input_reader(path)?;
    let threads = parallel_decode_threads();
    if let ArchiveInputReader::Single(buf_reader) = reader {
        let file = buf_reader.into_inner();
        if threads > 1
            && let Some(mmap) = try_mmap_file(&file)
            && let Some(par) =
                ParallelZstdReader::try_from_mmap_with_dict(Arc::new(mmap), threads, dict.clone())
        {
            return Ok((Box::new(par), logical_path));
        }
        let reopened = BufReader::with_capacity(ARCHIVE_IO_BUF_BYTES, file);
        return match dict.as_deref() {
            Some(d) => Ok((
                Box::new(ZstdDecoder::with_dictionary(reopened, d)?),
                logical_path,
            )),
            None => Ok((Box::new(ZstdDecoder::new(reopened)?), logical_path)),
        };
    }
    match dict.as_deref() {
        Some(d) => Ok((
            Box::new(ZstdDecoder::with_dictionary(
                BufReader::with_capacity(ARCHIVE_IO_BUF_BYTES, reader),
                d,
            )?),
            logical_path,
        )),
        None => Ok((Box::new(ZstdDecoder::new(reader)?), logical_path)),
    }
}

pub(crate) fn open_parallel_xz_reader_for_path(path: &Path) -> Result<(Box<dyn Read>, PathBuf)> {
    let (reader, logical_path) = open_archive_input_reader(path)?;
    let threads = parallel_decode_threads();
    if threads > 1 {
        let opts = lzma_turbo::xz::XzOptions::default().with_threads(threads);
        if let Ok(par) = lzma_turbo::xz::XzParallelReader::with_options(reader, opts) {
            return Ok((Box::new(par), logical_path));
        }
        let (fallback_reader, fallback_logical) = open_archive_input_reader(path)?;
        return Ok((
            Box::new(lzma_turbo::xz::XzReader::new(fallback_reader)),
            fallback_logical,
        ));
    }
    Ok((
        Box::new(lzma_turbo::xz::XzReader::new(reader)),
        logical_path,
    ))
}

pub(crate) fn logical_archive_input_path(path: &Path) -> Result<PathBuf> {
    let Some((base_path, part_index, _width)) = split_volume_base_path(path) else {
        return Ok(path.to_path_buf());
    };
    if part_index != 1 {
        bail!(
            "Open the first split volume (*.001) instead of {}",
            path.display()
        );
    }
    Ok(base_path)
}

pub(crate) fn open_archive_input_reader(path: &Path) -> Result<(ArchiveInputReader, PathBuf)> {
    let Some((base_path, part_index, _width)) = split_volume_base_path(path) else {
        return Ok((
            ArchiveInputReader::Single(open_archive_buffered(path)?),
            path.to_path_buf(),
        ));
    };

    if part_index != 1 {
        bail!(
            "Open the first split volume (*.001) instead of {}",
            path.display()
        );
    }

    let volume_paths = collect_existing_split_volume_paths(&base_path)?;
    if volume_paths.is_empty() {
        bail!("No split archive volumes were found for {}", path.display());
    }

    let split_reader = SplitVolumeReader::open(volume_paths)?;
    Ok((
        ArchiveInputReader::Split(BufReader::with_capacity(ARCHIVE_IO_BUF_BYTES, split_reader)),
        base_path,
    ))
}

pub(crate) fn resolve_archive_input(path: &Path) -> Result<ResolvedArchiveInput> {
    let Some((base_path, part_index, _width)) = split_volume_base_path(path) else {
        return Ok(ResolvedArchiveInput {
            physical_path: path.to_path_buf(),
            temporary: false,
        });
    };

    if part_index != 1 {
        bail!(
            "Open the first split volume (*.001) instead of {}",
            path.display()
        );
    }

    let volume_paths = collect_existing_split_volume_paths(&base_path)?;
    if volume_paths.is_empty() {
        bail!("No split archive volumes were found for {}", path.display());
    }

    let temp_path = env::temp_dir().join(format!(
        "fastzip-joined-{}-{}.tmp",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let result = (|| -> Result<()> {
        let temp_file = File::create(&temp_path)
            .with_context(|| format!("Failed to create {}", temp_path.display()))?;
        let mut output = BufWriter::with_capacity(4 * 1024 * 1024, temp_file);

        for (expected_index, volume_path) in volume_paths.iter().enumerate() {
            let expected_part = expected_index as u32 + 1;
            let (_, actual_part, _) = split_volume_base_path(volume_path)
                .ok_or_else(|| anyhow!("Invalid split volume name: {}", volume_path.display()))?;
            if actual_part != expected_part {
                bail!(
                    "Split archive volume set is incomplete. Missing part {:03}.",
                    expected_part
                );
            }

            let mut input = File::open(volume_path)
                .with_context(|| format!("Failed to open {}", volume_path.display()))?;
            std::io::copy(&mut input, &mut output)
                .with_context(|| format!("Failed to read {}", volume_path.display()))?;
        }

        output
            .flush()
            .with_context(|| format!("Failed to flush {}", temp_path.display()))?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result?;

    Ok(ResolvedArchiveInput {
        physical_path: temp_path,
        temporary: true,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::fs::File;
    use std::io::Write;
    use std::path::{Path, PathBuf};

    use bzip2_turbo::Compression as BzCompression;
    use bzip2_turbo::write::BzEncoder;
    use flate2::Compression as GzCompression;
    use flate2::write::GzEncoder;
    use tar::Builder;
    use tempfile::tempdir;
    use xz2::write::XzEncoder;
    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::archive::{
        CompressionFormat, CompressionLevel, ExtractOptions, OverwriteMode, ZipCompressionMethod,
    };

    #[test]
    fn detects_common_archive_kinds() {
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.7z")).unwrap(),
            ArchiveFormat::SevenZip
        );
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.tar.gz")).unwrap(),
            ArchiveFormat::TarGz
        );
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.tbz2")).unwrap(),
            ArchiveFormat::TarBz2
        );
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.txz")).unwrap(),
            ArchiveFormat::TarXz
        );
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.zip")).unwrap(),
            ArchiveFormat::Zip
        );
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.zip.001")).unwrap(),
            ArchiveFormat::Zip
        );
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.7z.001")).unwrap(),
            ArchiveFormat::SevenZip
        );
        assert_eq!(
            ArchiveFormat::detect(Path::new("bundle.gz")).unwrap(),
            ArchiveFormat::Gz
        );
    }

    #[test]
    fn lists_and_extracts_zip_archives() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let archive_path = temp.path().join("sample.zip");
        let source_name = "folder/hello.txt";
        let source_bytes = b"hello from zip";

        create_zip_archive(&archive_path, source_name, source_bytes);

        let entries = backend
            .list_archive_with_password(
                &archive_path,
                ArchiveFormat::Zip,
                None,
                FilenameEncoding::Utf8,
            )
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, PathBuf::from(source_name));

        let output_dir = temp.path().join("zip-out");
        let report = backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::Zip,
                &ExtractOptions {
                    output_dir: output_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Utf8,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(report.files_written, 1);
        assert_eq!(
            fs::read(output_dir.join(source_name)).unwrap(),
            source_bytes
        );
    }

    #[test]
    fn compresses_files_and_directories_into_zip_archives() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let folder = temp.path().join("project");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("nested").join("hello.txt"), b"hello zip").unwrap();
        fs::write(temp.path().join("readme.md"), b"top level").unwrap();

        let archive_path = temp.path().join("bundle.zip");
        let report = backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                &[folder.clone(), temp.path().join("readme.md")],
                &[],
                &archive_path,
                CompressionOptions::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();

        assert_eq!(report.files_added, 2);

        let entries = backend
            .list_archive_with_password(
                &archive_path,
                ArchiveFormat::Zip,
                None,
                FilenameEncoding::Utf8,
            )
            .unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("project/nested/hello.txt"))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("readme.md"))
        );
    }

    #[test]
    fn compresses_zip_archives_with_password_and_requires_it_for_listing_and_extracting() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let folder = temp.path().join("secret");
        let password = "zip-secret";
        fs::create_dir_all(&folder).unwrap();
        for index in 0..4 {
            let name = format!("note-{index:02}.txt");
            let payload = vec![b'A' + index as u8; 384 * 1024];
            fs::write(folder.join(name), payload).unwrap();
        }

        let archive_path = temp.path().join("secret.zip");
        let report = backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                std::slice::from_ref(&folder),
                &[],
                &archive_path,
                CompressionOptions {
                    format: CompressionFormat::Zip,
                    level: CompressionLevel::Normal,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 4,
                    password: Some(password.to_string()),
                    encrypt_file_names: false,
                    ..CompressionOptions::default()
                },
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(report.files_added, 4);

        let missing_password = backend.list_archive_with_password(
            &archive_path,
            ArchiveFormat::Zip,
            None,
            FilenameEncoding::Utf8,
        );
        assert!(missing_password.is_err());

        let wrong_password = backend.list_archive_with_password(
            &archive_path,
            ArchiveFormat::Zip,
            Some("wrong"),
            FilenameEncoding::Utf8,
        );
        assert!(wrong_password.is_err());

        let entries = backend
            .list_archive_with_password(
                &archive_path,
                ArchiveFormat::Zip,
                Some(password),
                FilenameEncoding::Utf8,
            )
            .unwrap();
        for index in 0..4 {
            assert!(entries
                .iter()
                .any(|entry| entry.path == PathBuf::from(format!("secret/note-{index:02}.txt"))));
        }

        let extract_without_password = backend.extract_archive_with_progress_and_cancel(
            &archive_path,
            ArchiveFormat::Zip,
            &ExtractOptions {
                output_dir: temp.path().join("zip-no-password"),
                overwrite_mode: OverwriteMode::Overwrite,
                keep_paths: true,
                password: None,
                filename_encoding: FilenameEncoding::Utf8,
                scan_files: false,
                zstd_dict: None,
            },
            &ExtractPathPlan::default(),
            &mut |_delta| {},
            &mut || false,
        );
        assert!(extract_without_password.is_err());

        let output_dir = temp.path().join("zip-secret-out");
        let extraction = backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::Zip,
                &ExtractOptions {
                    output_dir: output_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: Some(password.to_string()),
                    filename_encoding: FilenameEncoding::Utf8,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(extraction.files_written, 4);
        for index in 0..4 {
            assert_eq!(
                fs::read(
                    output_dir
                        .join("secret")
                        .join(format!("note-{index:02}.txt"))
                )
                .unwrap(),
                vec![b'A' + index as u8; 384 * 1024]
            );
        }
    }

    #[test]
    fn compresses_and_extracts_7z_archives_with_native_backend() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let folder = temp.path().join("project");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("keep.txt"), b"keep sevenzip").unwrap();
        fs::write(folder.join("photo.jpg"), b"fake-jpeg-payload").unwrap();
        fs::write(folder.join("nested").join("skip.txt"), b"skip sevenzip").unwrap();

        let archive_path = temp.path().join("bundle.7z");
        let report = backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                std::slice::from_ref(&folder),
                &[folder.join("nested").join("skip.txt")],
                &archive_path,
                CompressionOptions {
                    format: CompressionFormat::SevenZip,
                    level: CompressionLevel::Maximum,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 2,
                    ..CompressionOptions::default()
                },
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();

        assert_eq!(report.files_added, 2);
        let entries = backend
            .list_archive_with_password(
                &archive_path,
                ArchiveFormat::SevenZip,
                None,
                FilenameEncoding::Utf8,
            )
            .unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("project/keep.txt"))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("project/photo.jpg"))
        );
        assert!(
            !entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("project/nested/skip.txt"))
        );

        let output_dir = temp.path().join("sevenzip-out");
        let extraction = backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::SevenZip,
                &ExtractOptions {
                    output_dir: output_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Utf8,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(extraction.files_written, 2);
        assert_eq!(
            fs::read(output_dir.join("project").join("keep.txt")).unwrap(),
            b"keep sevenzip"
        );
        assert_eq!(
            fs::read(output_dir.join("project").join("photo.jpg")).unwrap(),
            b"fake-jpeg-payload"
        );
    }

    #[test]
    fn compresses_split_zip_archives_and_reads_them_from_the_first_volume() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let folder = temp.path().join("split-project");
        fs::create_dir_all(&folder).unwrap();

        for index in 0..3 {
            let payload = (0..(96 * 1024))
                .map(|offset| ((offset + index * 31) % 251) as u8)
                .collect::<Vec<_>>();
            fs::write(folder.join(format!("chunk-{index:02}.bin")), payload).unwrap();
        }

        let archive_path = temp.path().join("bundle.zip");
        let report = backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                std::slice::from_ref(&folder),
                &[],
                &archive_path,
                CompressionOptions {
                    format: CompressionFormat::Zip,
                    level: CompressionLevel::Fastest,
                    zip_method: ZipCompressionMethod::Stored,
                    thread_count: 2,
                    split_volume_size: Some(64 * 1024),
                    ..CompressionOptions::default()
                },
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();

        let first_volume = temp.path().join("bundle.zip.001");
        let second_volume = temp.path().join("bundle.zip.002");
        assert_eq!(report.archive_path, first_volume);
        assert!(!archive_path.exists());
        assert!(first_volume.exists());
        assert!(second_volume.exists());

        let entries = backend
            .list_archive_with_password(
                &first_volume,
                ArchiveFormat::Zip,
                None,
                FilenameEncoding::Utf8,
            )
            .unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("split-project/chunk-00.bin"))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("split-project/chunk-01.bin"))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("split-project/chunk-02.bin"))
        );

        let output_dir = temp.path().join("split-zip-out");
        let extraction = backend
            .extract_archive_with_progress_and_cancel(
                &first_volume,
                ArchiveFormat::Zip,
                &ExtractOptions {
                    output_dir: output_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Utf8,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(extraction.files_written, 3);

        for index in 0..3 {
            let expected = (0..(96 * 1024))
                .map(|offset| ((offset + index * 31) % 251) as u8)
                .collect::<Vec<_>>();
            assert_eq!(
                fs::read(
                    output_dir
                        .join("split-project")
                        .join(format!("chunk-{index:02}.bin"))
                )
                .unwrap(),
                expected
            );
        }
    }

    #[test]
    fn compresses_split_7z_archives_and_reads_them_from_the_first_volume() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let folder = temp.path().join("split-vault");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("alpha.txt"), b"alpha split sevenzip payload").unwrap();
        let beta_payload = (0..(160 * 1024))
            .scan(0x1234_5678u32, |state, _| {
                *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                Some((*state >> 16) as u8)
            })
            .collect::<Vec<_>>();
        fs::write(folder.join("nested").join("beta.bin"), &beta_payload).unwrap();

        let archive_path = temp.path().join("vault.7z");
        let report = backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                std::slice::from_ref(&folder),
                &[],
                &archive_path,
                CompressionOptions {
                    format: CompressionFormat::SevenZip,
                    level: CompressionLevel::Fast,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 2,
                    split_volume_size: Some(48 * 1024),
                    ..CompressionOptions::default()
                },
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();

        let first_volume = temp.path().join("vault.7z.001");
        assert_eq!(report.archive_path, first_volume);
        assert!(!archive_path.exists());
        assert!(first_volume.exists());
        assert!(temp.path().join("vault.7z.002").exists());

        let entries = backend
            .list_archive_with_password(
                &first_volume,
                ArchiveFormat::SevenZip,
                None,
                FilenameEncoding::Utf8,
            )
            .unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("split-vault/alpha.txt"))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("split-vault/nested/beta.bin"))
        );

        let output_dir = temp.path().join("split-7z-out");
        let extraction = backend
            .extract_archive_with_progress_and_cancel(
                &first_volume,
                ArchiveFormat::SevenZip,
                &ExtractOptions {
                    output_dir: output_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Utf8,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(extraction.files_written, 2);
        assert_eq!(
            fs::read(output_dir.join("split-vault").join("alpha.txt")).unwrap(),
            b"alpha split sevenzip payload"
        );
        assert_eq!(
            fs::read(
                output_dir
                    .join("split-vault")
                    .join("nested")
                    .join("beta.bin")
            )
            .unwrap(),
            beta_payload
        );
    }

    #[test]
    fn compresses_7z_archives_with_password_and_encrypted_headers() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let folder = temp.path().join("vault");
        let password = "7z-secret";
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("hidden.txt"), b"hidden sevenzip payload").unwrap();

        let archive_path = temp.path().join("vault.7z");
        let report = backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                std::slice::from_ref(&folder),
                &[],
                &archive_path,
                CompressionOptions {
                    format: CompressionFormat::SevenZip,
                    level: CompressionLevel::Maximum,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 2,
                    password: Some(password.to_string()),
                    encrypt_file_names: true,
                    ..CompressionOptions::default()
                },
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(report.files_added, 1);

        assert!(
            backend
                .list_archive_with_password(
                    &archive_path,
                    ArchiveFormat::SevenZip,
                    None,
                    FilenameEncoding::Utf8
                )
                .is_err()
        );
        assert!(
            backend
                .list_archive_with_password(
                    &archive_path,
                    ArchiveFormat::SevenZip,
                    Some("wrong"),
                    FilenameEncoding::Utf8
                )
                .is_err()
        );

        let entries = backend
            .list_archive_with_password(
                &archive_path,
                ArchiveFormat::SevenZip,
                Some(password),
                FilenameEncoding::Utf8,
            )
            .unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| entry.path == PathBuf::from("vault/hidden.txt"))
        );

        assert!(
            backend
                .extract_archive_with_progress_and_cancel(
                    &archive_path,
                    ArchiveFormat::SevenZip,
                    &ExtractOptions {
                        output_dir: temp.path().join("sevenzip-no-password"),
                        overwrite_mode: OverwriteMode::Overwrite,
                        keep_paths: true,
                        password: None,
                        filename_encoding: FilenameEncoding::Utf8,
                        scan_files: false,
                        zstd_dict: None,
                    },
                    &ExtractPathPlan::default(),
                    &mut |_delta| {},
                    &mut || false,
                )
                .is_err()
        );

        let output_dir = temp.path().join("sevenzip-secret-out");
        let extraction = backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::SevenZip,
                &ExtractOptions {
                    output_dir: output_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: Some(password.to_string()),
                    filename_encoding: FilenameEncoding::Utf8,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(extraction.files_written, 1);
        assert_eq!(
            fs::read(output_dir.join("vault").join("hidden.txt")).unwrap(),
            b"hidden sevenzip payload"
        );
    }

    #[test]
    fn compresses_single_files_into_native_stream_archives() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let source_path = temp.path().join("notes.txt");
        fs::write(&source_path, b"native stream payload").unwrap();

        for (archive_name, compression_format, archive_format, thread_count) in [
            ("notes.txt.gz", CompressionFormat::Gz, ArchiveFormat::Gz, 1),
            (
                "notes.txt.bz2",
                CompressionFormat::Bz2,
                ArchiveFormat::Bz2,
                1,
            ),
            ("notes.txt.xz", CompressionFormat::Xz, ArchiveFormat::Xz, 2),
        ] {
            let archive_path = temp.path().join(archive_name);
            let report = backend
                .compress_with_options_and_exclusions_and_progress_and_cancel(
                    std::slice::from_ref(&source_path),
                    &[],
                    &archive_path,
                    CompressionOptions {
                        format: compression_format,
                        level: CompressionLevel::Maximum,
                        zip_method: ZipCompressionMethod::Deflate,
                        thread_count,
                        ..CompressionOptions::default()
                    },
                    &mut |_delta| {},
                    &mut || false,
                )
                .unwrap();

            assert_eq!(report.files_added, 1);
            let output_dir = temp
                .path()
                .join(format!("extract-{}", archive_name.replace('.', "-")));
            let extraction = backend
                .extract_archive_with_progress_and_cancel(
                    &archive_path,
                    archive_format,
                    &ExtractOptions {
                        output_dir: output_dir.clone(),
                        overwrite_mode: OverwriteMode::Overwrite,
                        keep_paths: true,
                        password: None,
                        filename_encoding: FilenameEncoding::Utf8,
                        scan_files: false,
                        zstd_dict: None,
                    },
                    &ExtractPathPlan::default(),
                    &mut |_delta| {},
                    &mut || false,
                )
                .unwrap();
            assert_eq!(extraction.files_written, 1);
            assert_eq!(
                fs::read(output_dir.join("notes.txt")).unwrap(),
                b"native stream payload"
            );
        }
    }

    #[test]
    fn extracts_tar_gz_archives() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let archive_path = temp.path().join("sample.tar.gz");
        let source_name = "nested/readme.txt";
        let source_bytes = b"hello from tar.gz";

        create_tar_gz_archive(&archive_path, source_name, source_bytes);

        let entries = backend
            .list_archive_with_password(
                &archive_path,
                ArchiveFormat::TarGz,
                None,
                FilenameEncoding::Utf8,
            )
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, PathBuf::from(source_name));

        let output_dir = temp.path().join("tar-out");
        backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::TarGz,
                &ExtractOptions {
                    output_dir: output_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Utf8,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_delta| {},
                &mut || false,
            )
            .unwrap();

        assert_eq!(
            fs::read(output_dir.join(source_name)).unwrap(),
            source_bytes
        );
    }

    #[test]
    fn extracts_gz_bz2_and_xz_single_files() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let source_name = "notes.txt";
        let source_bytes = b"single file payload";

        let gz_path = temp.path().join("notes.txt.gz");
        let bz2_path = temp.path().join("notes.txt.bz2");
        let xz_path = temp.path().join("notes.txt.xz");

        create_gz_file(&gz_path, source_bytes);
        create_bz2_file(&bz2_path, source_bytes);
        create_xz_file(&xz_path, source_bytes);

        for (archive_path, format) in [
            (&gz_path, ArchiveFormat::Gz),
            (&bz2_path, ArchiveFormat::Bz2),
            (&xz_path, ArchiveFormat::Xz),
        ] {
            let output_dir = temp.path().join(
                archive_path
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
            );
            let report = backend
                .extract_archive_with_progress_and_cancel(
                    archive_path,
                    format,
                    &ExtractOptions {
                        output_dir: output_dir.clone(),
                        overwrite_mode: OverwriteMode::Overwrite,
                        keep_paths: true,
                        password: None,
                        filename_encoding: FilenameEncoding::Utf8,
                        scan_files: false,
                        zstd_dict: None,
                    },
                    &ExtractPathPlan::default(),
                    &mut |_delta| {},
                    &mut || false,
                )
                .unwrap();
            assert_eq!(report.files_written, 1);
            assert_eq!(
                fs::read(output_dir.join(source_name)).unwrap(),
                source_bytes
            );
        }
    }

    #[test]
    fn canceled_compression_removes_partial_archive_and_preserves_existing_output() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let source_path = temp.path().join("payload.bin");
        fs::write(&source_path, vec![42u8; 512 * 1024]).unwrap();

        let archive_path = temp.path().join("bundle.zip");
        let existing_bytes = b"existing archive bytes".to_vec();
        fs::write(&archive_path, &existing_bytes).unwrap();

        let processed = std::cell::Cell::new(0u64);
        let result = backend.compress_with_options_and_exclusions_and_progress_and_cancel(
            &[source_path],
            &[],
            &archive_path,
            CompressionOptions::default(),
            &mut |delta| processed.set(processed.get().saturating_add(delta)),
            &mut || processed.get() >= 64 * 1024,
        );

        assert!(result.is_err());
        assert_eq!(fs::read(&archive_path).unwrap(), existing_bytes);
        assert!(
            fs::read_dir(temp.path())
                .unwrap()
                .filter_map(|entry| entry.ok())
                .all(|entry| {
                    !entry
                        .file_name()
                        .to_string_lossy()
                        .contains(".fastzip-part-")
                })
        );
    }

    #[test]
    fn canceled_extraction_preserves_existing_destination_file() {
        let backend = NativeBackend;
        let temp = tempdir().unwrap();
        let archive_path = temp.path().join("sample.zip");
        let entry_name = "folder/hello.txt";
        create_zip_archive(&archive_path, entry_name, &vec![7u8; 512 * 1024]);

        let output_dir = temp.path().join("zip-out");
        fs::create_dir_all(output_dir.join("folder")).unwrap();
        let destination = output_dir.join(entry_name);
        let existing_bytes = b"keep me".to_vec();
        fs::write(&destination, &existing_bytes).unwrap();

        let processed = std::cell::Cell::new(0u64);
        let plan = ExtractPathPlan::default();
        let result = backend.extract_archive_with_progress_and_cancel(
            &archive_path,
            ArchiveFormat::Zip,
            &ExtractOptions {
                output_dir: output_dir.clone(),
                overwrite_mode: OverwriteMode::Overwrite,
                keep_paths: true,
                password: None,
                filename_encoding: FilenameEncoding::Utf8,
                scan_files: false,
                zstd_dict: None,
            },
            &plan,
            &mut |delta| processed.set(processed.get().saturating_add(delta)),
            &mut || processed.get() >= 64 * 1024,
        );

        assert!(result.is_err());
        assert_eq!(fs::read(&destination).unwrap(), existing_bytes);
        assert!(
            fs::read_dir(destination.parent().unwrap())
                .unwrap()
                .filter_map(|entry| entry.ok())
                .all(|entry| {
                    !entry
                        .file_name()
                        .to_string_lossy()
                        .contains(".fastzip-part-")
                })
        );
    }

    fn create_zip_archive(path: &Path, entry_name: &str, bytes: &[u8]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file(entry_name, options).unwrap();
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap();
    }

    fn create_tar_gz_archive(path: &Path, entry_name: &str, bytes: &[u8]) {
        let file = File::create(path).unwrap();
        let encoder = GzEncoder::new(file, GzCompression::default());
        let mut builder = Builder::new(encoder);

        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, entry_name, bytes).unwrap();
        builder.finish().unwrap();
    }

    fn create_gz_file(path: &Path, bytes: &[u8]) {
        let file = File::create(path).unwrap();
        let mut encoder = GzEncoder::new(file, GzCompression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap();
    }

    fn create_bz2_file(path: &Path, bytes: &[u8]) {
        let file = File::create(path).unwrap();
        let mut encoder = BzEncoder::new(file, BzCompression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap();
    }

    fn create_xz_file(path: &Path, bytes: &[u8]) {
        let file = File::create(path).unwrap();
        let mut encoder = XzEncoder::new(file, 6);
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap();
    }

    #[test]
    fn decodes_gbk_filenames_in_zip_archives() {
        let dir = tempdir().unwrap();
        let archive_path = dir.path().join("gbk.zip");
        // "文档/测试.txt" encoded in GBK (non-UTF-8 raw bytes inside a legacy ZIP header)
        let gbk_bytes = encoding_rs::GBK.encode("文档/测试.txt").0;
        let placeholder = b"AAAA/BBBB.txt";
        assert_eq!(gbk_bytes.len(), placeholder.len());

        {
            let file = File::create(&archive_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer
                .start_file(std::str::from_utf8(placeholder).unwrap(), options)
                .unwrap();
            writer.write_all(b"gbk payload").unwrap();
            writer.finish().unwrap();
        }

        // Patch the local file header and central directory filename bytes to raw GBK
        let mut raw_zip = fs::read(&archive_path).unwrap();
        let mut replaced = 0usize;
        let mut i = 0usize;
        while i + placeholder.len() <= raw_zip.len() {
            if &raw_zip[i..i + placeholder.len()] == placeholder {
                raw_zip[i..i + placeholder.len()].copy_from_slice(&gbk_bytes);
                replaced += 1;
                i += placeholder.len();
            } else {
                i += 1;
            }
        }
        assert_eq!(replaced, 2);
        fs::write(&archive_path, raw_zip).unwrap();

        let backend = NativeBackend;
        let entries = backend
            .list_archive_with_password(
                &archive_path,
                ArchiveFormat::Zip,
                None,
                FilenameEncoding::Gbk,
            )
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, PathBuf::from("文档/测试.txt"));

        let out_dir = dir.path().join("out");
        let report = backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::Zip,
                &ExtractOptions {
                    output_dir: out_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Gbk,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(report.files_written, 1);
        assert_eq!(
            fs::read(out_dir.join("文档").join("测试.txt")).unwrap(),
            b"gbk payload"
        );
    }

    #[test]
    fn parallel_xz_decodes_multi_block_stream() {
        use std::io::Read;
        use xz2::stream::{Check, MtStreamBuilder};
        use xz2::write::XzEncoder;

        let dir = tempdir().unwrap();
        let xz_path = dir.path().join("multi-block.xz");
        let payload: Vec<u8> = (0..(1024 * 1024 + 333))
            .map(|i| b"fastzip-parallel-xz-multi-block-stream\n"[i % 39])
            .collect();

        {
            let file = File::create(&xz_path).unwrap();
            let mut builder = MtStreamBuilder::new();
            builder
                .threads(2)
                .block_size(256 * 1024)
                .preset(3)
                .check(Check::Crc64);
            let stream = builder.encoder().unwrap();
            let mut encoder = XzEncoder::new_stream(file, stream);
            encoder.write_all(&payload).unwrap();
            encoder.finish().unwrap();
        }

        let (mut par_reader, _) = open_parallel_xz_reader_for_path(&xz_path).unwrap();
        let mut decoded = Vec::new();
        par_reader.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, payload);

        let backend = NativeBackend;
        let out_dir = dir.path().join("out");
        let report = backend
            .extract_archive_with_progress_and_cancel(
                &xz_path,
                ArchiveFormat::Xz,
                &ExtractOptions {
                    output_dir: out_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(report.files_written, 1);
        assert_eq!(fs::read(out_dir.join("multi-block")).unwrap(), payload);
    }

    #[test]
    fn compresses_7z_with_bcj2_for_executables_and_extracts_cleanly() {
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("pkg");
        fs::create_dir_all(&src_dir).unwrap();

        // Build pseudo-x86 machine code containing 0xE8/0xE9 relative call/jmp offsets
        let mut state: u64 = 0x1234_5678_9abc_def1;
        let mut exe_data: Vec<u8> = (0..(128 * 1024))
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        let mut idx = 0;
        while idx + 5 <= exe_data.len() {
            exe_data[idx] = if idx % 3 == 0 { 0xE9 } else { 0xE8 };
            exe_data[idx + 1..idx + 5].copy_from_slice(&((idx as u32 * 3) % 0x4000).to_le_bytes());
            idx += 11;
        }
        let text_data = b"fastzip-7z-bcj2-companion-text\n".repeat(400);
        fs::write(src_dir.join("tool.exe"), &exe_data).unwrap();
        fs::write(src_dir.join("notes.txt"), &text_data).unwrap();

        let backend = NativeBackend;
        let archive_path = dir.path().join("bcj2.7z");
        let comp_report = backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                &[src_dir.clone()],
                &[],
                &archive_path,
                crate::archive::CompressionOptions {
                    format: CompressionFormat::SevenZip,
                    level: CompressionLevel::Normal,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 4,
                    password: None,
                    encrypt_file_names: false,
                    split_volume_size: None,
                    sfx: false,
                    modern_7z: false,
                    zstd_dict: None,
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(comp_report.files_added, 2);

        let out_dir = dir.path().join("extracted");
        let ext_report = backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::SevenZip,
                &ExtractOptions {
                    output_dir: out_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(ext_report.files_written, 2);
        assert_eq!(
            fs::read(out_dir.join("pkg").join("tool.exe")).unwrap(),
            exe_data
        );
        assert_eq!(
            fs::read(out_dir.join("pkg").join("notes.txt")).unwrap(),
            text_data
        );

        // Verify encrypted 7Z safely disables BCJ2 (AES + LZMA2 only)
        let enc_archive_path = dir.path().join("encrypted.7z");
        backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                &[src_dir],
                &[],
                &enc_archive_path,
                crate::archive::CompressionOptions {
                    format: CompressionFormat::SevenZip,
                    level: CompressionLevel::Fast,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 2,
                    password: Some("secret123".to_string()),
                    encrypt_file_names: true,
                    split_volume_size: None,
                    sfx: false,
                    modern_7z: false,
                    zstd_dict: None,
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        let enc_out_dir = dir.path().join("enc-extracted");
        backend
            .extract_archive_with_progress_and_cancel(
                &enc_archive_path,
                ArchiveFormat::SevenZip,
                &ExtractOptions {
                    output_dir: enc_out_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: Some("secret123".to_string()),
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(
            fs::read(enc_out_dir.join("pkg").join("tool.exe")).unwrap(),
            exe_data
        );
    }

    #[test]
    fn extract_tar_pipelined_handles_many_files_and_duplicate_overwrites() {
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("many");
        fs::create_dir_all(&src_dir).unwrap();
        for i in 0..160usize {
            let body = format!("pipelined-tar-entry-{i:04}-payload\n").repeat(64);
            fs::write(src_dir.join(format!("item_{i:03}.txt")), body).unwrap();
        }

        let backend = NativeBackend;
        for (ext, fmt, comp_fmt) in [
            ("tar.lz4", ArchiveFormat::TarLz4, CompressionFormat::TarLz4),
            ("tar.bz2", ArchiveFormat::TarBz2, CompressionFormat::TarBz2),
        ] {
            let arc_path = dir.path().join(format!("many.{ext}"));
            backend
                .compress_with_options_and_exclusions_and_progress_and_cancel(
                    &[src_dir.clone()],
                    &[],
                    &arc_path,
                    crate::archive::CompressionOptions {
                        format: comp_fmt,
                        level: CompressionLevel::Normal,
                        zip_method: ZipCompressionMethod::Deflate,
                        thread_count: 4,
                        password: None,
                        encrypt_file_names: false,
                        split_volume_size: None,
                        sfx: false,
                        modern_7z: false,
                        zstd_dict: None,
                    },
                    &mut |_| {},
                    &mut || false,
                )
                .unwrap();

            let out_dir = dir.path().join(format!("out-{ext}"));
            let report = backend
                .extract_archive_with_progress_and_cancel(
                    &arc_path,
                    fmt,
                    &ExtractOptions {
                        output_dir: out_dir.clone(),
                        overwrite_mode: OverwriteMode::Overwrite,
                        keep_paths: true,
                        password: None,
                        filename_encoding: FilenameEncoding::Auto,
                        scan_files: false,
                        zstd_dict: None,
                    },
                    &ExtractPathPlan::default(),
                    &mut |_| {},
                    &mut || false,
                )
                .unwrap();
            assert_eq!(report.files_written, 160);
            for i in [0usize, 79, 159] {
                let expected = format!("pipelined-tar-entry-{i:04}-payload\n").repeat(64);
                assert_eq!(
                    fs::read_to_string(out_dir.join("many").join(format!("item_{i:03}.txt")))
                        .unwrap(),
                    expected
                );
            }
        }

        // Duplicate entry path inside same TAR must preserve deterministic last-writer-wins
        let dup_tar = dir.path().join("dup.tar");
        {
            let file = File::create(&dup_tar).unwrap();
            let mut builder = Builder::new(file);
            for data in [
                &b"first-version-payload"[..],
                &b"second-version-payload"[..],
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, "dup.txt", data).unwrap();
            }
            builder.finish().unwrap();
        }

        let dup_out = dir.path().join("dup-out");
        backend
            .extract_archive_with_progress_and_cancel(
                &dup_tar,
                ArchiveFormat::Tar,
                &ExtractOptions {
                    output_dir: dup_out.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(
            fs::read(dup_out.join("dup.txt")).unwrap(),
            b"second-version-payload"
        );
    }

    #[test]
    fn extract_and_test_many_small_files_zip_and_encrypted_zip() {
        let dir = tempdir().unwrap();
        let src_dir = dir.path().join("zip_many");
        fs::create_dir_all(&src_dir).unwrap();
        for i in 0..160usize {
            let body = format!("small-zip-pool-file-{i:04}-line\n").repeat(80);
            fs::write(src_dir.join(format!("f_{i:03}.txt")), body).unwrap();
        }

        let backend = NativeBackend;
        let zip_path = dir.path().join("many.zip");
        backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                &[src_dir],
                &[],
                &zip_path,
                crate::archive::CompressionOptions {
                    format: CompressionFormat::Zip,
                    level: CompressionLevel::Normal,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 4,
                    password: None,
                    encrypt_file_names: false,
                    split_volume_size: None,
                    sfx: false,
                    modern_7z: false,
                    zstd_dict: None,
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();

        let out_dir = dir.path().join("zip_many_out");
        let ext_report = backend
            .extract_archive_with_progress_and_cancel(
                &zip_path,
                ArchiveFormat::Zip,
                &ExtractOptions {
                    output_dir: out_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(ext_report.files_written, 160);
        for i in [0usize, 127, 159] {
            let expected = format!("small-zip-pool-file-{i:04}-line\n").repeat(80);
            assert_eq!(
                fs::read_to_string(out_dir.join("zip_many").join(format!("f_{i:03}.txt"))).unwrap(),
                expected
            );
        }
        let test_rep = crate::archive::test::test_archive(&zip_path, None).unwrap();
        assert_eq!(test_rep.entries_tested, 160);
        assert_eq!(test_rep.entries_failed, 0);

        // Encrypted multi-file ZIP (exercises cached per-thread ZipArchive fallback)
        let enc_src = dir.path().join("enc_many");
        fs::create_dir_all(&enc_src).unwrap();
        for i in 0..20usize {
            let body = format!("encrypted-zip-entry-{i:02}\n").repeat(600);
            fs::write(enc_src.join(format!("sec_{i:02}.txt")), body).unwrap();
        }
        let enc_zip = dir.path().join("enc_many.zip");
        backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                &[enc_src],
                &[],
                &enc_zip,
                crate::archive::CompressionOptions {
                    format: CompressionFormat::Zip,
                    level: CompressionLevel::Fast,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 4,
                    password: Some("pw-test".to_string()),
                    encrypt_file_names: false,
                    split_volume_size: None,
                    sfx: false,
                    modern_7z: false,
                    zstd_dict: None,
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();

        let enc_out = dir.path().join("enc_out");
        let enc_ext = backend
            .extract_archive_with_progress_and_cancel(
                &enc_zip,
                ArchiveFormat::Zip,
                &ExtractOptions {
                    output_dir: enc_out.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: Some("pw-test".to_string()),
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(enc_ext.files_written, 20);
        for i in [0usize, 10, 19] {
            let expected = format!("encrypted-zip-entry-{i:02}\n").repeat(600);
            assert_eq!(
                fs::read_to_string(enc_out.join("enc_many").join(format!("sec_{i:02}.txt")))
                    .unwrap(),
                expected
            );
        }
        let enc_test = crate::archive::test::test_archive(&enc_zip, Some("pw-test")).unwrap();
        assert_eq!(enc_test.entries_tested, 20);
        assert_eq!(enc_test.entries_failed, 0);
    }

    #[test]
    fn preallocate_and_sequential_open_roundtrip() {
        let dir = tempdir().unwrap();
        let file_path = dir.path().join("prealloc_seq.bin");
        let payload: Vec<u8> = (0..(2 * 1024 * 1024))
            .map(|i| ((i * 31 + 7) & 0xFF) as u8)
            .collect();

        {
            let mut out = File::create(&file_path).unwrap();
            super::preallocate_file(&out, payload.len() as u64);
            out.write_all(&payload).unwrap();
            out.flush().unwrap();
        }

        let mut reader = super::open_file_sequential(&file_path).unwrap();
        let mut read_back = Vec::new();
        reader.read_to_end(&mut read_back).unwrap();
        assert_eq!(read_back.len(), payload.len());
        assert_eq!(read_back, payload);
    }

    #[test]
    fn extract_7z_pipelined_handles_many_small_files() {
        let dir = tempdir().unwrap();
        let src_root = dir.path().join("many_7z_src");
        for i in 0..200usize {
            let sub = src_root.join(format!("d_{:02}", i / 25));
            fs::create_dir_all(&sub).unwrap();
            let content = format!("7z-pipelined-entry-{i:04}-payload\n").repeat(30);
            fs::write(sub.join(format!("f_{i:04}.txt")), content).unwrap();
        }

        let archive_path = dir.path().join("many_solid.7z");
        let backend = NativeBackend;
        backend
            .compress_with_options_and_exclusions_and_progress_and_cancel(
                std::slice::from_ref(&src_root),
                &[],
                &archive_path,
                CompressionOptions {
                    format: CompressionFormat::SevenZip,
                    level: CompressionLevel::Normal,
                    zip_method: ZipCompressionMethod::Deflate,
                    thread_count: 4,
                    password: None,
                    encrypt_file_names: false,
                    split_volume_size: None,
                    sfx: false,
                    modern_7z: false,
                    zstd_dict: None,
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();

        let out_dir = dir.path().join("out_7z");
        let report = backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::SevenZip,
                &ExtractOptions {
                    output_dir: out_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(report.files_written, 200);
        for i in [0usize, 77, 199] {
            let expected = format!("7z-pipelined-entry-{i:04}-payload\n").repeat(30);
            let extracted = out_dir
                .join("many_7z_src")
                .join(format!("d_{:02}", i / 25))
                .join(format!("f_{i:04}.txt"));
            assert_eq!(fs::read_to_string(extracted).unwrap(), expected);
        }

        // Verify OverwriteMode::Skip preserves modified files cleanly without racing.
        let sentinel = out_dir.join("many_7z_src").join("d_00").join("f_0000.txt");
        fs::write(&sentinel, b"custom-keep").unwrap();
        backend
            .extract_archive_with_progress_and_cancel(
                &archive_path,
                ArchiveFormat::SevenZip,
                &ExtractOptions {
                    output_dir: out_dir.clone(),
                    overwrite_mode: OverwriteMode::Skip,
                    keep_paths: true,
                    password: None,
                    filename_encoding: FilenameEncoding::Auto,
                    scan_files: false,
                    zstd_dict: None,
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "custom-keep");
    }
}
