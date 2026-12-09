pub(crate) mod codecs;
pub mod diff;
mod iso;
pub(crate) mod native;
mod parallel_stream;
pub(crate) mod platform;
pub mod preview;
mod rar;
pub mod service;
mod sfx;
mod split_reader;
pub mod test;
mod wim;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::ffi::OsString;
use std::fmt;
#[cfg(not(unix))]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use lzma_turbo::xz::{
    CheckType as TurboXzCheck, FILTER_DELTA as TURBO_XZ_FILTER_DELTA,
    FilterFlags as TurboXzFilterFlags,
};
use lzma_turbo::{
    DEFAULT_BLOCK_SIZE as LZMA_TURBO_DEFAULT_BLOCK_SIZE, LzmaEncProps, XzWriter as TurboXzWriter,
    encode_xz as turbo_encode_xz,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::encoding::{FilenameEncoding, decode_zip_filename};
use bzip2_turbo::Compression as BzCompression;
use bzip2_turbo::write::BzEncoder;
use crc32fast::Hasher as Crc32Hasher;
use flate2::Compress as RawDeflateCompressor;
use flate2::Compression as GzCompression;
use flate2::Decompress as RawDeflateDecompressor;
use flate2::FlushCompress;
use flate2::FlushDecompress;
use flate2::Status as FlateStatus;
use flate2::write::GzEncoder;
use libdeflater::CompressionLvl as WholeBufferDeflateLevel;
use libdeflater::Compressor as WholeBufferDeflateCompressor;
use libdeflater::Decompressor as WholeBufferDeflateDecompressor;
use native::{ArchiveInputReader, open_archive_input_reader};
use parallel_stream::{
    ParallelBzip2Writer, ParallelGzipWriter, ParallelLz4Writer, ParallelZstdWriter,
    compress_bzip2_mmap_parallel, compress_gzip_mmap_parallel, compress_lz4_mmap_parallel,
    compress_zstd_mmap_parallel_with_dict,
};
use sevenz_turbo::encoder_options::{
    AesEncoderOptions as SevenZAesEncoderOptions, DeltaOptions as SevenZDeltaOptions,
    Lzma2Options as SevenZLzma2Options, PpmdOptions as SevenZPpmdOptions,
};
use sevenz_turbo::{
    Archive as SevenZArchive, ArchiveEntry as SevenZArchiveEntry, ArchiveReader as SevenZReader,
    ArchiveWriter as SevenZWriter, BlockDecoder as SevenZBlockDecoder,
    BlockErrorKind as SevenZBlockErrorKind, EncoderConfiguration as SevenZEncoderConfiguration,
    EncoderMethod as SevenZEncoderMethod, Password as SevenZPassword,
    SourceReader as SevenZSourceReader,
};
use tar::Archive as TarArchive;
use tar::{Builder as TarBuilder, Header as TarHeader, HeaderMode as TarHeaderMode};
use zip::AesMode as ZipAesMode;
use zip::CompressionMethod;
use zip::DateTime;
use zip::ZipArchive;
use zip::write::{FileOptions as ZipFileOptions, SimpleFileOptions};
use zstd::stream::Encoder as ZstdEncoder;

pub use codecs::zstd_dict::{DEFAULT_ZSTD_DICT_BYTES, train_zstd_dictionary_from_paths};
pub use diff::{ArchiveDiffEntry, ArchiveDiffKind, ArchiveDiffReport};
pub use preview::{EntryPreview, PreviewKind};
pub use service::{ArchiveInspection, ArchiveService, BackendStatus};
pub use test::TestReport;

pub(crate) fn try_mmap_file(file: &File) -> Option<memmap2::Mmap> {
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    // SAFETY: Caller holds the opened read-only handle and restricts slices to this scope.
    let mmap = unsafe { memmap2::Mmap::map(file).ok()? };
    platform::advise_mmap_sequential(&mmap);
    Some(mmap)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    SevenZip,
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    Gz,
    Bz2,
    Xz,
    Zst,
    TarZst,
    Lz4,
    TarLz4,
    Rar,
    Wim,
    Iso,
}

impl ArchiveFormat {
    pub fn detect(path: &Path) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .ok_or_else(|| anyhow!("Archive path is missing a valid file name"))?;
        let name = split_volume_base_name(&name)
            .map(|(base_name, _, _)| base_name.to_string())
            .unwrap_or(name);

        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            return Ok(Self::TarGz);
        }
        if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
            return Ok(Self::TarBz2);
        }
        if name.ends_with(".tar.xz") || name.ends_with(".txz") {
            return Ok(Self::TarXz);
        }
        if name.ends_with(".tar.zst") || name.ends_with(".tzst") {
            return Ok(Self::TarZst);
        }
        if name.ends_with(".tar.lz4") || name.ends_with(".tlz4") {
            return Ok(Self::TarLz4);
        }
        if name.ends_with(".7z") {
            return Ok(Self::SevenZip);
        }
        if name.ends_with(".zip") {
            return Ok(Self::Zip);
        }
        if name.ends_with(".tar") {
            return Ok(Self::Tar);
        }
        if name.ends_with(".rar") {
            return Ok(Self::Rar);
        }
        if name.ends_with(".wim") {
            return Ok(Self::Wim);
        }
        if name.ends_with(".iso") {
            return Ok(Self::Iso);
        }
        if name.ends_with(".zst") || name.ends_with(".zstd") {
            return Ok(Self::Zst);
        }
        if name.ends_with(".lz4") {
            return Ok(Self::Lz4);
        }
        if name.ends_with(".gz") {
            return Ok(Self::Gz);
        }
        if name.ends_with(".bz2") {
            return Ok(Self::Bz2);
        }
        if name.ends_with(".xz") {
            return Ok(Self::Xz);
        }

        bail!(
            "Unsupported archive format for {}. Supported formats: {}",
            path.display(),
            all_supported_formats().join(", ")
        )
    }

    pub fn default_extension(self) -> &'static str {
        match self {
            Self::SevenZip => ".7z",
            Self::Zip => ".zip",
            Self::Tar => ".tar",
            Self::TarGz => ".tar.gz",
            Self::TarBz2 => ".tar.bz2",
            Self::TarXz => ".tar.xz",
            Self::Gz => ".gz",
            Self::Bz2 => ".bz2",
            Self::Xz => ".xz",
            Self::Zst => ".zst",
            Self::TarZst => ".tar.zst",
            Self::Lz4 => ".lz4",
            Self::TarLz4 => ".tar.lz4",
            Self::Rar => ".rar",
            Self::Wim => ".wim",
            Self::Iso => ".iso",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SevenZip => "7Z",
            Self::Zip => "ZIP",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
            Self::TarBz2 => "TAR.BZ2",
            Self::TarXz => "TAR.XZ",
            Self::Gz => "GZ",
            Self::Bz2 => "BZ2",
            Self::Xz => "XZ",
            Self::Zst => "ZST",
            Self::TarZst => "TAR.ZST",
            Self::Lz4 => "LZ4",
            Self::TarLz4 => "TAR.LZ4",
            Self::Rar => "RAR",
            Self::Wim => "WIM",
            Self::Iso => "ISO",
        }
    }
}

impl fmt::Display for ArchiveFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Native,
    RarAdapter,
}

impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Native Rust core",
            Self::RarAdapter => "RAR adapter",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveEntry {
    pub path: PathBuf,
    pub is_dir: bool,
    pub uncompressed_size: Option<u64>,
    pub compressed_size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverwriteMode {
    Overwrite,
    Skip,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractPathPlan {
    pub skipped_paths: BTreeSet<PathBuf>,
    pub renamed_paths: BTreeMap<PathBuf, PathBuf>,
}

impl ExtractPathPlan {
    pub fn is_empty(&self) -> bool {
        self.skipped_paths.is_empty() && self.renamed_paths.is_empty()
    }

    pub fn should_skip(&self, relative: &Path) -> bool {
        self.skipped_paths.contains(relative)
    }

    pub fn renamed_path(&self, relative: &Path) -> Option<&PathBuf> {
        self.renamed_paths.get(relative)
    }

    /// Build a selective extraction plan from all archive entries and user-selected paths.
    /// Any entry not matching a selected file or falling inside a selected directory is skipped.
    pub fn from_selected_entries(all_entries: &[ArchiveEntry], selected: &[PathBuf]) -> Self {
        let mut plan = Self::default();
        if selected.is_empty() {
            return plan;
        }

        let normalized_selected: Vec<String> = selected
            .iter()
            .map(|p| normalize_archive_rel_path(p))
            .filter(|s| !s.is_empty())
            .collect();

        if normalized_selected.is_empty() {
            return plan;
        }

        for entry in all_entries {
            let entry_norm = normalize_archive_rel_path(&entry.path);
            let keep = normalized_selected.iter().any(|sel| {
                entry_norm == *sel
                    || entry_norm
                        .strip_prefix(sel.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            });
            if !keep {
                plan.skipped_paths.insert(entry.path.clone());
            }
        }

        plan
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractOptions {
    pub output_dir: PathBuf,
    pub overwrite_mode: OverwriteMode,
    pub keep_paths: bool,
    pub password: Option<String>,
    pub filename_encoding: FilenameEncoding,
    pub scan_files: bool,
    #[serde(default)]
    pub zstd_dict: Option<PathBuf>,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            output_dir: PathBuf::from("."),
            overwrite_mode: OverwriteMode::Overwrite,
            keep_paths: true,
            password: None,
            filename_encoding: FilenameEncoding::Utf8,
            scan_files: false,
            zstd_dict: None,
        }
    }
}

impl ExtractOptions {
    pub fn password(&self) -> Option<&str> {
        self.password.as_deref().filter(|value| !value.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionReport {
    pub output_dir: PathBuf,
    pub files_written: usize,
    pub directories_created: usize,
}

impl ExtractionReport {
    pub(crate) fn new(output_dir: PathBuf) -> Self {
        Self {
            output_dir,
            files_written: 0,
            directories_created: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompressionReport {
    pub archive_path: PathBuf,
    pub files_added: usize,
    pub directories_added: usize,
    pub input_bytes: u64,
    pub output_bytes: u64,
}

impl CompressionReport {
    pub(crate) fn new(archive_path: PathBuf) -> Self {
        Self {
            archive_path,
            files_added: 0,
            directories_added: 0,
            input_bytes: 0,
            output_bytes: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompressionFormat {
    SevenZip,
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    Gz,
    Bz2,
    Xz,
    Zst,
    TarZst,
    Lz4,
    TarLz4,
}

impl CompressionFormat {
    pub fn default_extension(self) -> &'static str {
        match self {
            Self::SevenZip => ".7z",
            Self::Zip => ".zip",
            Self::Tar => ".tar",
            Self::TarGz => ".tar.gz",
            Self::TarBz2 => ".tar.bz2",
            Self::TarXz => ".tar.xz",
            Self::Gz => ".gz",
            Self::Bz2 => ".bz2",
            Self::Xz => ".xz",
            Self::Zst => ".zst",
            Self::TarZst => ".tar.zst",
            Self::Lz4 => ".lz4",
            Self::TarLz4 => ".tar.lz4",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SevenZip => "7Z",
            Self::Zip => "ZIP",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
            Self::TarBz2 => "TAR.BZ2",
            Self::TarXz => "TAR.XZ",
            Self::Gz => "GZ",
            Self::Bz2 => "BZ2",
            Self::Xz => "XZ",
            Self::Zst => "ZST",
            Self::TarZst => "TAR.ZST",
            Self::Lz4 => "LZ4",
            Self::TarLz4 => "TAR.LZ4",
        }
    }

    pub fn primary_suffix(self) -> &'static str {
        match self {
            Self::SevenZip => ".7z",
            Self::Zip => ".zip",
            Self::Tar => ".tar",
            Self::TarGz => ".tar.gz",
            Self::TarBz2 => ".tar.bz2",
            Self::TarXz => ".tar.xz",
            Self::Gz => ".gz",
            Self::Bz2 => ".bz2",
            Self::Xz => ".xz",
            Self::Zst => ".zst",
            Self::TarZst => ".tar.zst",
            Self::Lz4 => ".lz4",
            Self::TarLz4 => ".tar.lz4",
        }
    }

    pub fn matches_file_name(self, file_name: &str) -> bool {
        let lower = file_name.to_ascii_lowercase();
        self.suffixes().iter().any(|suffix| lower.ends_with(suffix))
    }

    pub fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::SevenZip => &[".7z"],
            Self::Zip => &[".zip"],
            Self::Tar => &[".tar"],
            Self::TarGz => &[".tar.gz", ".tgz"],
            Self::TarBz2 => &[".tar.bz2", ".tbz2"],
            Self::TarXz => &[".tar.xz", ".txz"],
            Self::Gz => &[".gz"],
            Self::Bz2 => &[".bz2", ".bzip2"],
            Self::Xz => &[".xz"],
            Self::Zst => &[".zst", ".zstd"],
            Self::TarZst => &[".tar.zst", ".tzst"],
            Self::Lz4 => &[".lz4"],
            Self::TarLz4 => &[".tar.lz4", ".tlz4"],
        }
    }

    pub fn supports_zip_method(self) -> bool {
        matches!(self, Self::Zip)
    }

    pub fn supports_thread_count(self) -> bool {
        matches!(
            self,
            Self::SevenZip
                | Self::Zip
                | Self::TarGz
                | Self::Gz
                | Self::TarBz2
                | Self::Bz2
                | Self::TarXz
                | Self::Xz
                | Self::Zst
                | Self::TarZst
        )
    }

    pub fn supports_password_encryption(self) -> bool {
        matches!(self, Self::SevenZip | Self::Zip)
    }

    pub fn supports_encrypt_file_names(self) -> bool {
        matches!(self, Self::SevenZip)
    }

    pub fn is_single_file_stream(self) -> bool {
        matches!(
            self,
            Self::Gz | Self::Bz2 | Self::Xz | Self::Zst | Self::Lz4
        )
    }

    pub fn detect(path: &Path) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .ok_or_else(|| anyhow!("Output path is missing a valid file name"))?;

        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            return Ok(Self::TarGz);
        }
        if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
            return Ok(Self::TarBz2);
        }
        if name.ends_with(".tar.xz") || name.ends_with(".txz") {
            return Ok(Self::TarXz);
        }
        if name.ends_with(".tar.zst") || name.ends_with(".tzst") {
            return Ok(Self::TarZst);
        }
        if name.ends_with(".tar.lz4") || name.ends_with(".tlz4") {
            return Ok(Self::TarLz4);
        }
        if name.ends_with(".7z") {
            return Ok(Self::SevenZip);
        }
        if name.ends_with(".zip") {
            return Ok(Self::Zip);
        }
        if name.ends_with(".tar") {
            return Ok(Self::Tar);
        }
        if name.ends_with(".zst") || name.ends_with(".zstd") {
            return Ok(Self::Zst);
        }
        if name.ends_with(".lz4") {
            return Ok(Self::Lz4);
        }
        if name.ends_with(".gz") {
            return Ok(Self::Gz);
        }
        if name.ends_with(".bz2") {
            return Ok(Self::Bz2);
        }
        if name.ends_with(".xz") {
            return Ok(Self::Xz);
        }

        bail!(
            "Cannot detect compression format from {}. Use an extension like .7z, .zip, .tar.gz, .zst, .lz4, etc.",
            path.display()
        )
    }
}

impl fmt::Display for CompressionFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompressionLevel {
    Fastest,
    Fast,
    Normal,
    Maximum,
    Ultra,
}

impl CompressionLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fastest => "Fastest",
            Self::Fast => "Fast",
            Self::Normal => "Normal",
            Self::Maximum => "Maximum",
            Self::Ultra => "Ultra",
        }
    }

    pub fn zip_level(self) -> Option<i64> {
        Some(match self {
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 8,
            Self::Ultra => 9,
        })
    }

    pub fn zip_deflate_level(self) -> u32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 4,
            Self::Normal => 6,
            Self::Maximum => 8,
            Self::Ultra => 9,
        }
    }

    pub fn zip_libdeflate_level(self) -> i32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 4,
            Self::Normal => 6,
            Self::Maximum => 9,
            Self::Ultra => 12,
        }
    }

    pub fn gzip_level(self) -> u32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 8,
            Self::Ultra => 9,
        }
    }

    pub fn gzip_libdeflate_level(self) -> i32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 4,
            Self::Normal => 6,
            Self::Maximum => 9,
            Self::Ultra => 12,
        }
    }

    pub fn bzip2_level(self) -> u32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 8,
            Self::Ultra => 9,
        }
    }

    pub fn xz_level(self) -> u32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 8,
            Self::Ultra => 9,
        }
    }

    pub fn lz4_level(self) -> u32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 9,
            Self::Ultra => 12,
        }
    }

    pub fn zstd_level(self) -> i64 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Maximum => 12,
            Self::Ultra => 19,
        }
    }

    pub fn sevenz_level(self) -> u32 {
        match self {
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 5,
            Self::Maximum => 7,
            Self::Ultra => 9,
        }
    }

    pub fn sevenz_dictionary_size(self) -> u32 {
        match self {
            Self::Fastest => 1 * 1024 * 1024,
            Self::Fast => 4 * 1024 * 1024,
            Self::Normal => 16 * 1024 * 1024,
            Self::Maximum => 32 * 1024 * 1024,
            Self::Ultra => 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZipCompressionMethod {
    Deflate,
    Stored,
    Bzip2,
    Zstd,
    Xz,
}

impl ZipCompressionMethod {
    pub fn label(self) -> &'static str {
        match self {
            Self::Deflate => "Deflate",
            Self::Stored => "Store",
            Self::Bzip2 => "BZip2",
            Self::Zstd => "Zstandard",
            Self::Xz => "XZ",
        }
    }

    pub fn to_zip_method(self) -> CompressionMethod {
        match self {
            Self::Deflate => CompressionMethod::Deflated,
            Self::Stored => CompressionMethod::Stored,
            Self::Bzip2 => CompressionMethod::Bzip2,
            Self::Zstd => CompressionMethod::Zstd,
            Self::Xz => CompressionMethod::Xz,
        }
    }

    pub fn supports_level(self) -> bool {
        !matches!(self, Self::Stored)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompressionOptions {
    pub format: CompressionFormat,
    pub level: CompressionLevel,
    pub zip_method: ZipCompressionMethod,
    pub thread_count: u32,
    pub password: Option<String>,
    pub encrypt_file_names: bool,
    pub split_volume_size: Option<u64>,
    pub sfx: bool,
    #[serde(default)]
    pub modern_7z: bool,
    #[serde(default)]
    pub zstd_dict: Option<PathBuf>,
}

impl Default for CompressionOptions {
    fn default() -> Self {
        Self {
            format: CompressionFormat::Zip,
            level: CompressionLevel::Normal,
            zip_method: ZipCompressionMethod::Deflate,
            thread_count: 1,
            password: None,
            encrypt_file_names: false,
            split_volume_size: None,
            sfx: false,
            modern_7z: false,
            zstd_dict: None,
        }
    }
}

impl CompressionOptions {
    pub fn password(&self) -> Option<&str> {
        self.password.as_deref().filter(|value| !value.is_empty())
    }

    pub fn split_volume_size(&self) -> Option<u64> {
        self.split_volume_size.filter(|value| *value > 0)
    }
}

fn split_volume_name_parts(file_name: &str) -> Option<(&str, u32, usize)> {
    let split_at = file_name.rfind('.')?;
    let suffix = &file_name[split_at + 1..];
    if suffix.len() < 3 || !suffix.chars().all(|value| value.is_ascii_digit()) {
        return None;
    }

    let part_index = suffix.parse::<u32>().ok()?;
    if part_index == 0 {
        return None;
    }

    Some((&file_name[..split_at], part_index, suffix.len()))
}

fn supported_archive_suffixes() -> &'static [&'static str] {
    &[
        ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4", ".tgz", ".tbz2", ".txz", ".tzst",
        ".tlz4", ".7z", ".zip", ".tar", ".rar", ".bzip2", ".gz", ".bz2", ".xz", ".zst", ".zstd",
        ".lz4",
    ]
}

fn split_volume_base_name(file_name: &str) -> Option<(&str, u32, usize)> {
    let (base_name, part_index, width) = split_volume_name_parts(file_name)?;
    let lower = base_name.to_ascii_lowercase();
    supported_archive_suffixes()
        .iter()
        .any(|suffix| lower.ends_with(suffix))
        .then_some((base_name, part_index, width))
}

pub(crate) fn split_volume_base_path(path: &Path) -> Option<(PathBuf, u32, usize)> {
    let file_name = path.file_name()?.to_str()?;
    let (base_name, part_index, width) = split_volume_base_name(file_name)?;
    Some((path.with_file_name(base_name), part_index, width))
}

fn split_volume_prefix(file_name: &str) -> String {
    format!("{file_name}.")
}

pub(crate) fn split_volume_output_path(
    destination: &Path,
    part_index: u32,
    width: usize,
) -> Result<PathBuf> {
    let file_name = destination
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "Invalid archive destination file name: {}",
                destination.display()
            )
        })?;
    Ok(destination.with_file_name(format!("{file_name}.{part_index:0width$}", width = width)))
}

pub(crate) fn collect_existing_split_volume_paths(destination: &Path) -> Result<Vec<PathBuf>> {
    let parent = destination.parent().ok_or_else(|| {
        anyhow!(
            "Cannot determine the parent folder for {}",
            destination.display()
        )
    })?;
    let file_name = destination
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "Invalid archive destination file name: {}",
                destination.display()
            )
        })?;
    let prefix = split_volume_prefix(file_name);
    let mut matches = fs::read_dir(parent)
        .with_context(|| format!("Failed to enumerate {}", parent.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .and_then(|candidate| candidate.strip_prefix(&prefix))
                .is_some_and(|suffix| {
                    suffix.len() >= 3 && suffix.chars().all(|value| value.is_ascii_digit())
                })
        })
        .collect::<Vec<_>>();
    matches.sort();
    Ok(matches)
}

pub fn parse_volume_size_spec(spec: &str) -> Result<u64> {
    let normalized = spec.trim().replace(' ', "");
    if normalized.is_empty() {
        bail!("Split volume size is empty");
    }

    let digit_count = normalized
        .chars()
        .take_while(|value| value.is_ascii_digit())
        .count();
    if digit_count == 0 {
        bail!("Split volume size must start with a number");
    }

    let value = normalized[..digit_count]
        .parse::<u64>()
        .context("Invalid split volume size number")?;
    if value == 0 {
        bail!("Split volume size must be greater than zero");
    }

    let unit = normalized[digit_count..].to_ascii_lowercase();
    let multiplier = match unit.as_str() {
        "" | "b" => 1u64,
        "k" | "kb" => 1024u64,
        "m" | "mb" => 1024u64.pow(2),
        "g" | "gb" => 1024u64.pow(3),
        "t" | "tb" => 1024u64.pow(4),
        _ => bail!(
            "Unsupported split volume unit `{}`. Use B, K, M, G, or T.",
            unit
        ),
    };

    value
        .checked_mul(multiplier)
        .ok_or_else(|| anyhow!("Split volume size is too large"))
}

pub fn all_supported_formats() -> &'static [&'static str] {
    &[
        ".7z", ".zip", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz",
        ".tar.zst", ".tzst", ".tar.lz4", ".tlz4", ".gz", ".bz2", ".bzip2", ".xz", ".zst", ".zstd",
        ".lz4", ".rar", ".wim", ".iso",
    ]
}

pub fn file_dialog_extensions() -> &'static [&'static str] {
    &[
        "7z", "zip", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "tzst", "lz4", "tlz4",
        "rar",
    ]
}

pub fn default_output_dir(archive: &Path) -> PathBuf {
    let file_name = archive
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "output".to_string());
    let file_name = split_volume_base_name(&file_name)
        .map(|(base_name, _, _)| base_name.to_string())
        .unwrap_or(file_name);
    let lower = file_name.to_ascii_lowercase();

    let stripped = [
        ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4", ".tgz", ".tbz2", ".txz", ".tzst",
        ".tlz4", ".7z", ".zip", ".tar", ".rar", ".bzip2", ".gz", ".bz2", ".xz", ".zst", ".zstd",
        ".lz4",
    ]
    .iter()
    .find_map(|suffix| lower.ends_with(suffix).then_some(*suffix))
    .map(|suffix| file_name[..file_name.len() - suffix.len()].to_string())
    .filter(|value| !value.is_empty())
    .unwrap_or(file_name);

    archive.with_file_name(stripped)
}

pub fn suggested_extract_output_dir(
    archive: &Path,
    entries: &[ArchiveEntry],
    keep_paths: bool,
) -> PathBuf {
    let default_output = default_output_dir(archive);
    if !keep_paths {
        return default_output;
    }

    let Some(default_name) = default_output
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
    else {
        return default_output;
    };

    let mut common_root_name: Option<String> = None;
    let mut wrapped_by_root_directory = false;

    for entry in entries {
        let components = entry
            .path
            .components()
            .filter_map(|component| match component {
                Component::Normal(value) => Some(value.to_string_lossy().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>();

        let Some(first_component) = components.first() else {
            continue;
        };

        if let Some(existing_root_name) = &common_root_name {
            if !path_name_eq(existing_root_name, first_component) {
                return default_output;
            }
        } else {
            common_root_name = Some(first_component.clone());
        }

        if components.len() > 1 || (entry.is_dir && components.len() == 1) {
            wrapped_by_root_directory = true;
        }
    }

    let Some(root_name) = common_root_name else {
        return default_output;
    };

    if wrapped_by_root_directory && path_name_eq(&root_name, &default_name) {
        return default_output
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
    }

    default_output
}

fn path_name_eq(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

pub(crate) fn list_tar<R>(reader: R) -> Result<Vec<ArchiveEntry>>
where
    R: Read,
{
    let mut archive = TarArchive::new(reader);
    let mut entries = Vec::new();

    for entry in archive
        .entries()
        .context("Failed to enumerate TAR entries")?
    {
        let entry = entry.context("Failed to read TAR entry")?;
        let safe_path = sanitize_relative_path(&entry.path().context("Invalid TAR path")?);
        if safe_path.as_os_str().is_empty() {
            continue;
        }

        let size = if entry.header().entry_type().is_dir() {
            None
        } else {
            Some(entry.header().size().context("Invalid TAR entry size")?)
        };

        entries.push(ArchiveEntry {
            path: safe_path,
            is_dir: entry.header().entry_type().is_dir(),
            uncompressed_size: size,
            compressed_size: None,
        });
    }

    Ok(entries)
}

fn ensure_dir_track_fresh(
    path: &Path,
    report: &mut ExtractionReport,
    known_dirs: &mut HashSet<PathBuf>,
    fresh_dirs: &mut HashSet<PathBuf>,
) -> Result<()> {
    if path.as_os_str().is_empty() || known_dirs.contains(path) {
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !known_dirs.contains(parent)
    {
        ensure_dir_track_fresh(parent, report, known_dirs, fresh_dirs)?;
    }
    let existed = !path.parent().is_some_and(|p| fresh_dirs.contains(p)) && path.exists();
    create_directory(path, report)?;
    known_dirs.insert(path.to_path_buf());
    if !existed {
        fresh_dirs.insert(path.to_path_buf());
    }
    Ok(())
}

pub(crate) fn extract_tar<R, F>(
    reader: R,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<ExtractionReport>
where
    R: Read,
    F: FnMut(u64),
{
    const TAR_PIPELINE_INLINE_MAX_BYTES: u64 = 2 * 1024 * 1024;
    const TAR_PIPELINE_MAX_QUEUED_BYTES: usize = 64 * 1024 * 1024;
    const TAR_BUFFER_RECYCLE_CAP: usize = 128;

    struct TarWriteJob {
        destination: PathBuf,
        data: Vec<u8>,
    }

    struct TarWriteQueue {
        jobs: VecDeque<TarWriteJob>,
        queued_bytes: usize,
        waiting_producer: bool,
        closed: bool,
        inflight: usize,
    }

    let mut archive = TarArchive::new(reader);
    let mut report = ExtractionReport::new(options.output_dir.clone());
    let mut known_dirs: HashSet<PathBuf> = HashSet::new();
    let mut fresh_dirs: HashSet<PathBuf> = HashSet::new();
    let mut seen_destinations: HashSet<PathBuf> = HashSet::new();

    if !options.output_dir.exists() {
        create_directory(&options.output_dir, &mut report)?;
        known_dirs.insert(options.output_dir.clone());
        fresh_dirs.insert(options.output_dir.clone());
    } else if fs::read_dir(&options.output_dir)
        .ok()
        .and_then(|mut it| it.next())
        .is_none()
    {
        known_dirs.insert(options.output_dir.clone());
        fresh_dirs.insert(options.output_dir.clone());
    }

    let io_threads = platform::HardwareTopology::current().small_file_io_threads();
    let max_queued = (io_threads.saturating_mul(32)).clamp(128, 512);
    let closer = Arc::new(native::DeferredFileCloser::new(io_threads));

    let queue = Arc::new((
        Mutex::new(TarWriteQueue {
            jobs: VecDeque::new(),
            queued_bytes: 0,
            waiting_producer: false,
            closed: false,
            inflight: 0,
        }),
        Condvar::new(),
        Condvar::new(),
    ));
    let recycled_bufs = Arc::new(Mutex::new(Vec::<Vec<u8>>::with_capacity(
        TAR_BUFFER_RECYCLE_CAP,
    )));
    let progress_acc = Arc::new(AtomicU64::new(0));
    let files_written_acc = Arc::new(AtomicU64::new(0));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let first_error = Arc::new(Mutex::new(Option::<String>::None));

    let scope_res = std::thread::scope(|scope| -> Result<()> {
        let mut handles = Vec::with_capacity(io_threads);
        for _ in 0..io_threads {
            let q = Arc::clone(&queue);
            let recycle = Arc::clone(&recycled_bufs);
            let prog = Arc::clone(&progress_acc);
            let fw = Arc::clone(&files_written_acc);
            let cancel = Arc::clone(&cancel_flag);
            let err_slot = Arc::clone(&first_error);
            let closer = Arc::clone(&closer);
            handles.push(scope.spawn(move || {
                platform::configure_worker_thread();
                let mut dir_cache = platform::DirFdCache::new();
                loop {
                    let mut job = {
                        let (lock, work_cvar, space_cvar) = &*q;
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        while guard.jobs.is_empty() && !guard.closed {
                            guard = match work_cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        match guard.jobs.pop_front() {
                            Some(j) => {
                                guard.queued_bytes =
                                    guard.queued_bytes.saturating_sub(j.data.len());
                                if guard.waiting_producer
                                    && guard.jobs.len() < max_queued
                                    && guard.queued_bytes < TAR_PIPELINE_MAX_QUEUED_BYTES
                                {
                                    guard.waiting_producer = false;
                                    space_cvar.notify_one();
                                }
                                j
                            }
                            None => break,
                        }
                    };

                    if !cancel.load(Ordering::Relaxed) {
                        let write_res = (|| -> io::Result<File> {
                            let mut out =
                                dir_cache.create_file(&job.destination, job.data.len() as u64)?;
                            out.write_all(&job.data)?;
                            Ok(out)
                        })();

                        match write_res {
                            Ok(out) => {
                                closer.close(out);
                                if !job.data.is_empty() {
                                    prog.fetch_add(job.data.len() as u64, Ordering::Relaxed);
                                }
                                fw.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(err) => {
                                let _ = fs::remove_file(&job.destination);
                                cancel.store(true, Ordering::Relaxed);
                                if let Ok(mut slot) = err_slot.lock()
                                    && slot.is_none()
                                {
                                    *slot = Some(format!(
                                        "Failed to write {}: {err}",
                                        job.destination.display()
                                    ));
                                }
                            }
                        }
                    }

                    if job.data.capacity() <= TAR_PIPELINE_INLINE_MAX_BYTES as usize
                        && let Ok(mut pool) = recycle.lock()
                        && pool.len() < TAR_BUFFER_RECYCLE_CAP
                    {
                        job.data.clear();
                        pool.push(job.data);
                    }

                    let (lock, _, space_cvar) = &*q;
                    if let Ok(mut guard) = lock.lock() {
                        guard.inflight = guard.inflight.saturating_sub(1);
                        if guard.inflight == 0 {
                            space_cvar.notify_one();
                        }
                    }
                }
            }));
        }

        let read_res = (|| -> Result<()> {
            for entry in archive
                .entries()
                .context("Failed to enumerate TAR entries")?
            {
                let delta = progress_acc.swap(0, Ordering::Relaxed);
                if delta > 0 {
                    progress(delta);
                }
                if should_cancel() || cancel_flag.load(Ordering::Relaxed) {
                    cancel_flag.store(true, Ordering::Relaxed);
                    bail!("Operation canceled");
                }

                let mut entry = entry.context("Failed to read TAR entry")?;
                let safe_path = sanitize_relative_path(&entry.path().context("Invalid TAR path")?);
                if safe_path.as_os_str().is_empty() {
                    continue;
                }
                if plan.should_skip(&safe_path) {
                    continue;
                }

                let destination = resolve_output_path(&safe_path, options, plan)?;
                let is_dir = entry.header().entry_type().is_dir();
                if is_dir {
                    ensure_dir_track_fresh(
                        &destination,
                        &mut report,
                        &mut known_dirs,
                        &mut fresh_dirs,
                    )?;
                    continue;
                }

                if let Some(parent) = destination.parent() {
                    ensure_dir_track_fresh(parent, &mut report, &mut known_dirs, &mut fresh_dirs)?;
                }

                let entry_size = entry.header().size().ok();
                let parent_is_fresh = destination
                    .parent()
                    .is_some_and(|parent| fresh_dirs.contains(parent));
                let can_pipeline = !options.scan_files
                    && entry_size.is_some_and(|s| s <= TAR_PIPELINE_INLINE_MAX_BYTES)
                    && !seen_destinations.contains(&destination)
                    && (parent_is_fresh || !destination.exists())
                    && seen_destinations.insert(destination.clone());

                if can_pipeline {
                    let expected = entry_size.unwrap_or(0) as usize;
                    let mut buf = recycled_bufs
                        .lock()
                        .ok()
                        .and_then(|mut pool| pool.pop())
                        .unwrap_or_default();
                    buf.clear();
                    if buf.capacity() <= expected {
                        buf.reserve(expected.saturating_add(1).saturating_sub(buf.len()));
                    }
                    entry
                        .read_to_end(&mut buf)
                        .with_context(|| format!("Failed to extract {}", destination.display()))?;

                    let job_bytes = buf.len();
                    let (lock, work_cvar, space_cvar) = &*queue;
                    let mut guard = lock.lock().map_err(|_| anyhow!("TAR I/O lock poisoned"))?;
                    while !guard.jobs.is_empty()
                        && (guard.jobs.len() >= max_queued
                            || guard.queued_bytes >= TAR_PIPELINE_MAX_QUEUED_BYTES)
                        && !guard.closed
                    {
                        if should_cancel() || cancel_flag.load(Ordering::Relaxed) {
                            cancel_flag.store(true, Ordering::Relaxed);
                            bail!("Operation canceled");
                        }
                        guard.waiting_producer = true;
                        let (next_g, _) = space_cvar
                            .wait_timeout(guard, Duration::from_millis(12))
                            .map_err(|_| anyhow!("TAR I/O wait poisoned"))?;
                        guard = next_g;
                    }
                    if cancel_flag.load(Ordering::Relaxed) || guard.closed {
                        bail!("Operation canceled");
                    }
                    guard.waiting_producer = false;
                    guard.inflight += 1;
                    guard.queued_bytes = guard.queued_bytes.saturating_add(job_bytes);
                    guard.jobs.push_back(TarWriteJob {
                        destination,
                        data: buf,
                    });
                    work_cvar.notify_one();
                } else {
                    {
                        let (lock, work_cvar, space_cvar) = &*queue;
                        let mut guard =
                            lock.lock().map_err(|_| anyhow!("TAR I/O lock poisoned"))?;
                        while guard.inflight > 0 {
                            let delta = progress_acc.swap(0, Ordering::Relaxed);
                            if delta > 0 {
                                progress(delta);
                            }
                            if should_cancel() {
                                cancel_flag.store(true, Ordering::Relaxed);
                                guard.jobs.clear();
                                guard.queued_bytes = 0;
                                guard.closed = true;
                                work_cvar.notify_all();
                                space_cvar.notify_all();
                                bail!("Operation canceled");
                            }
                            if cancel_flag.load(Ordering::Relaxed) {
                                guard.jobs.clear();
                                guard.queued_bytes = 0;
                                guard.closed = true;
                                work_cvar.notify_all();
                                space_cvar.notify_all();
                                break;
                            }
                            let (next_g, _) = space_cvar
                                .wait_timeout(guard, Duration::from_millis(12))
                                .map_err(|_| anyhow!("TAR I/O wait poisoned"))?;
                            guard = next_g;
                        }
                    }
                    seen_destinations.insert(destination.clone());
                    if !prepare_output_file_cached(
                        &destination,
                        options.overwrite_mode,
                        &mut report,
                        &mut known_dirs,
                    )? {
                        continue;
                    }
                    extract_stream_to_destination(
                        &mut entry,
                        &destination,
                        &mut report,
                        progress,
                        should_cancel,
                        options.scan_files,
                        entry_size,
                    )?;
                }
            }
            let mut inner = archive.into_inner();
            let mut drain_buf = [0u8; 64 * 1024];
            loop {
                if should_cancel() || cancel_flag.load(Ordering::Relaxed) {
                    cancel_flag.store(true, Ordering::Relaxed);
                    bail!("Operation canceled");
                }
                let n = inner.read(&mut drain_buf).context(
                    "Outer archive stream verification failed after TAR end-of-archive marker",
                )?;
                if n == 0 {
                    break;
                }
            }
            Ok(())
        })();

        {
            let (lock, work_cvar, space_cvar) = &*queue;
            if let Ok(mut guard) = lock.lock() {
                if read_res.is_err() {
                    cancel_flag.store(true, Ordering::Relaxed);
                    guard.jobs.clear();
                    guard.queued_bytes = 0;
                }
                guard.closed = true;
                work_cvar.notify_all();
                space_cvar.notify_all();
            }
        }
        for handle in handles {
            let _ = handle.join();
        }

        let delta = progress_acc.swap(0, Ordering::Relaxed);
        if delta > 0 {
            progress(delta);
        }

        if let Ok(mut slot) = first_error.lock()
            && let Some(err_msg) = slot.take()
        {
            bail!("{err_msg}");
        }
        read_res
    });

    scope_res?;
    report.files_written += files_written_acc.load(Ordering::Relaxed) as usize;
    Ok(report)
}

fn sevenz_password_from_option(password: Option<&str>) -> SevenZPassword {
    password
        .filter(|value| !value.is_empty())
        .map(SevenZPassword::new)
        .unwrap_or_else(SevenZPassword::empty)
}

fn map_sevenz_password_error(
    path: &Path,
    error: sevenz_turbo::Error,
    action: &str,
) -> anyhow::Error {
    if error.is_password_required() {
        anyhow!(
            "Failed to {action} 7Z archive {}: a password is required",
            path.display()
        )
    } else if matches!(
        error,
        sevenz_turbo::Error::MaybeBadPassword(_)
            | sevenz_turbo::Error::BlockDecode {
                kind: SevenZBlockErrorKind::Password,
                ..
            }
    ) {
        anyhow!(
            "Failed to {action} 7Z archive {}: the password is incorrect",
            path.display()
        )
    } else {
        anyhow!("Failed to {action} 7Z archive {}: {error}", path.display())
    }
}

fn map_zip_password_error(
    path: &Path,
    error: zip::result::ZipError,
    action: &str,
) -> anyhow::Error {
    match error {
        zip::result::ZipError::UnsupportedArchive(message)
            if message == zip::result::ZipError::PASSWORD_REQUIRED =>
        {
            anyhow!(
                "Failed to {action} ZIP archive {}: a password is required",
                path.display()
            )
        }
        zip::result::ZipError::InvalidPassword => anyhow!(
            "Failed to {action} ZIP archive {}: the password is incorrect",
            path.display()
        ),
        other => anyhow!("Failed to {action} ZIP archive {}: {other}", path.display()),
    }
}

const ZIP_EXTRACT_SIMD_MAX_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
const ZIP_EXTRACT_PAR_MIN_TOTAL_BYTES: u64 = 256 * 1024;
const ZIP_CHUNK_INDEX_EXTRA_ID: u16 = 0x5A46;
const ZIP_BLAZE_CHUNK_INDEX_EXTRA_ID: u16 = 0x7A42;
const ZIP_CHUNK_INDEX_VERSION: u8 = 1;
const ZIP_CHUNK_INDEX_MAX_CHUNKS: usize = 16_300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipChunkIndex {
    pub(crate) chunk_uncompressed_bytes: u32,
    pub(crate) compressed_sizes: Vec<u32>,
}

fn encode_zip_chunk_index_extra(index: &ZipChunkIndex) -> Option<Vec<u8>> {
    if index.chunk_uncompressed_bytes == 0
        || !(2..=ZIP_CHUNK_INDEX_MAX_CHUNKS).contains(&index.compressed_sizes.len())
    {
        return None;
    }
    let payload_len = 5usize.checked_add(index.compressed_sizes.len().checked_mul(4)?)?;
    let payload_len_u16 = u16::try_from(payload_len).ok()?;
    let mut out = Vec::with_capacity(4 + payload_len);
    out.extend_from_slice(&ZIP_CHUNK_INDEX_EXTRA_ID.to_le_bytes());
    out.extend_from_slice(&payload_len_u16.to_le_bytes());
    out.push(ZIP_CHUNK_INDEX_VERSION);
    out.extend_from_slice(&index.chunk_uncompressed_bytes.to_le_bytes());
    for &sz in &index.compressed_sizes {
        out.extend_from_slice(&sz.to_le_bytes());
    }
    Some(out)
}

pub(crate) fn parse_zip_chunk_index_extra(
    extra: &[u8],
    expected_compressed: u64,
    expected_uncompressed: u64,
) -> Option<ZipChunkIndex> {
    if expected_uncompressed == 0 {
        return None;
    }
    let mut pos = 0usize;
    while pos.checked_add(4)? <= extra.len() {
        let id = u16::from_le_bytes([extra[pos], extra[pos + 1]]);
        let len = u16::from_le_bytes([extra[pos + 2], extra[pos + 3]]) as usize;
        pos += 4;
        let end = pos.checked_add(len)?;
        if end > extra.len() {
            return None;
        }
        let body = &extra[pos..end];
        pos = end;

        if (id == ZIP_CHUNK_INDEX_EXTRA_ID || id == ZIP_BLAZE_CHUNK_INDEX_EXTRA_ID)
            && body.len() >= 9
            && (body.len() - 5) % 4 == 0
            && body[0] == ZIP_CHUNK_INDEX_VERSION
        {
            let chunk_uncompressed_bytes = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
            if chunk_uncompressed_bytes == 0 {
                return None;
            }
            let chunk_count = (body.len() - 5) / 4;
            if chunk_count < 2 || chunk_count > ZIP_CHUNK_INDEX_MAX_CHUNKS {
                return None;
            }
            if ceil_div_u64(expected_uncompressed, chunk_uncompressed_bytes as u64)
                != chunk_count as u64
            {
                return None;
            }
            let mut compressed_sizes = Vec::with_capacity(chunk_count);
            let mut total_comp = 0u64;
            for chunk in body[5..].chunks_exact(4) {
                let sz = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                total_comp = total_comp.checked_add(sz as u64)?;
                compressed_sizes.push(sz);
            }
            if total_comp != expected_compressed {
                return None;
            }
            return Some(ZipChunkIndex {
                chunk_uncompressed_bytes,
                compressed_sizes,
            });
        }
    }
    None
}

pub(crate) fn decompress_zip_chunk_raw(
    compressed: &[u8],
    out: &mut [u8],
    is_last: bool,
) -> Result<()> {
    thread_local! {
        static ZIP_CHUNK_DECOMP: RefCell<RawDeflateDecompressor> =
            RefCell::new(RawDeflateDecompressor::new(false));
    }
    ZIP_CHUNK_DECOMP.with(|cell| {
        let mut decompressor = cell.borrow_mut();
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
                .decompress(&compressed[in_pos..], &mut out[out_pos..], flush)
                .map_err(|e| anyhow!("Deflate chunk decompress failed: {e}"))?;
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
                    bail!("Unexpected early DEFLATE StreamEnd in non-final chunk");
                }
                if in_pos == compressed.len() && out_pos == out.len() {
                    break;
                }
            }

            if consumed == 0 && produced == 0 {
                if !is_last && in_pos == compressed.len() && out_pos == out.len() {
                    break;
                }
                bail!("Deflate chunk decompress stalled");
            }
        }

        if in_pos != compressed.len() || out_pos != out.len() {
            bail!(
                "Deflate chunk length mismatch (in {in_pos}/{}, out {out_pos}/{})",
                compressed.len(),
                out.len()
            );
        }
        Ok(())
    })
}

pub(crate) fn build_zip_chunk_spans(
    total_comp_len: usize,
    sizes: &[u32],
) -> Option<Vec<(usize, usize)>> {
    let mut spans = Vec::with_capacity(sizes.len());
    let mut pos = 0usize;
    for &sz in sizes {
        let end = pos.checked_add(sz as usize)?;
        if end > total_comp_len {
            return None;
        }
        spans.push((pos, end));
        pos = end;
    }
    (pos == total_comp_len).then_some(spans)
}

pub(crate) fn open_zip_entry_by_index_seek<'a, R: Read + Seek>(
    archive: &'a mut ZipArchive<R>,
    file_number: usize,
    password: Option<&str>,
    path: &Path,
    action: &str,
) -> Result<zip::read::ZipFile<'a>> {
    let password = password.filter(|value| !value.is_empty());
    let entry = match password {
        Some(password) => archive.by_index_decrypt(file_number, password.as_bytes()),
        None => archive.by_index(file_number),
    }
    .map_err(|error| map_zip_password_error(path, error, action))?;
    Ok(entry)
}

pub(crate) fn list_zip(
    path: &Path,
    password: Option<&str>,
    encoding: FilenameEncoding,
) -> Result<Vec<ArchiveEntry>> {
    let (input_reader, _) = open_archive_input_reader(path)?;
    if let ArchiveInputReader::Single(buf_reader) = input_reader {
        let file = buf_reader.into_inner();
        if let Some(mmap) = try_mmap_file(&file) {
            return list_zip_from_reader(Cursor::new(&mmap[..]), path, password, encoding);
        }
        return list_zip_from_reader(
            BufReader::with_capacity(native::ARCHIVE_IO_BUF_BYTES, file),
            path,
            password,
            encoding,
        );
    }

    list_zip_from_reader(input_reader, path, password, encoding)
}

fn list_zip_from_reader<R: Read + Seek>(
    reader: R,
    path: &Path,
    password: Option<&str>,
    encoding: FilenameEncoding,
) -> Result<Vec<ArchiveEntry>> {
    let mut archive = ZipArchive::new(reader)
        .with_context(|| format!("Failed to read ZIP archive {}", path.display()))?;
    let total_entries = archive.len();
    let mut entries = Vec::with_capacity(total_entries);
    let mut first_encrypted_index: Option<usize> = None;

    for index in 0..total_entries {
        let entry = archive
            .by_index_raw(index)
            .map_err(|error| map_zip_password_error(path, error, "inspect"))?;
        if entry.encrypted() && first_encrypted_index.is_none() {
            first_encrypted_index = Some(index);
        }

        let decoded_name = decode_zip_filename(entry.name_raw(), encoding);
        if contains_unsafe_components(Path::new(&decoded_name)) {
            continue;
        }
        let safe_path = sanitize_relative_path(Path::new(&decoded_name));
        if safe_path.as_os_str().is_empty() {
            continue;
        }

        entries.push(ArchiveEntry {
            path: safe_path,
            is_dir: entry.is_dir(),
            uncompressed_size: Some(entry.size()),
            compressed_size: Some(entry.compressed_size()),
        });
    }

    if let Some(enc_idx) = first_encrypted_index {
        let _ = open_zip_entry_by_index_seek(&mut archive, enc_idx, password, path, "inspect")?;
    }

    Ok(entries)
}

#[derive(Debug, Clone)]
struct PreparedZipExtractEntry {
    index: usize,
    destination: PathBuf,
    encrypted: bool,
    method: CompressionMethod,
    data_start: u64,
    compressed_size: u64,
    uncompressed_size: u64,
    crc32: u32,
    atomic_replace: bool,
    chunk_index: Option<ZipChunkIndex>,
}

pub(crate) fn extract_zip<F>(
    path: &Path,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<ExtractionReport>
where
    F: FnMut(u64),
{
    let (input_reader, _) = open_archive_input_reader(path)?;
    if let ArchiveInputReader::Single(buf_reader) = input_reader {
        let file = buf_reader.into_inner();
        if let Some(mmap) = try_mmap_file(&file) {
            return extract_zip_parallel_mmap(
                Some(&file),
                &mmap[..],
                path,
                options,
                plan,
                progress,
                should_cancel,
            );
        }
        return extract_zip_from_reader(
            BufReader::with_capacity(native::ARCHIVE_IO_BUF_BYTES, file),
            path,
            options,
            plan,
            progress,
            should_cancel,
        );
    }

    extract_zip_from_reader(input_reader, path, options, plan, progress, should_cancel)
}

fn extract_zip_from_reader<R, F>(
    reader: R,
    path: &Path,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<ExtractionReport>
where
    R: Read + Seek,
    F: FnMut(u64),
{
    let mut archive = ZipArchive::new(reader)
        .with_context(|| format!("Failed to read ZIP archive {}", path.display()))?;
    let mut report = ExtractionReport::new(options.output_dir.clone());
    let mut known_dirs: HashSet<PathBuf> = HashSet::new();

    for index in 0..archive.len() {
        ensure_not_canceled(should_cancel)?;
        let mut entry =
            open_zip_entry_by_index_seek(&mut archive, index, options.password(), path, "extract")?;
        let decoded_name = decode_zip_filename(entry.name_raw(), options.filename_encoding);
        if contains_unsafe_components(Path::new(&decoded_name)) {
            continue;
        }
        let safe_path = sanitize_relative_path(Path::new(&decoded_name));
        if safe_path.as_os_str().is_empty() {
            continue;
        }

        if plan.should_skip(&safe_path) {
            continue;
        }

        let destination = resolve_output_path(&safe_path, options, plan)?;
        if entry.is_dir() {
            ensure_directory_cached(&destination, &mut report, &mut known_dirs)?;
            continue;
        }

        if !prepare_output_file_cached(
            &destination,
            options.overwrite_mode,
            &mut report,
            &mut known_dirs,
        )? {
            continue;
        }

        let entry_expected_size = Some(entry.size());
        extract_stream_to_destination(
            &mut entry,
            &destination,
            &mut report,
            progress,
            should_cancel,
            options.scan_files,
            entry_expected_size,
        )?;
    }

    Ok(report)
}

fn extract_zip_parallel_mmap<F>(
    src_file: Option<&File>,
    mmap: &[u8],
    path: &Path,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<ExtractionReport>
where
    F: FnMut(u64),
{
    let mut archive = ZipArchive::new(Cursor::new(mmap))
        .with_context(|| format!("Failed to read ZIP archive {}", path.display()))?;
    let total_entries = archive.len();
    let mut report = ExtractionReport::new(options.output_dir.clone());
    let mut known_dirs: HashSet<PathBuf> = HashSet::new();
    let mut candidate_files: Vec<PreparedZipExtractEntry> = Vec::with_capacity(total_entries);
    let mut first_encrypted_index: Option<usize> = None;

    for index in 0..total_entries {
        ensure_not_canceled(should_cancel)?;
        let raw = archive
            .by_index_raw(index)
            .map_err(|error| map_zip_password_error(path, error, "extract"))?;
        if raw.encrypted() && first_encrypted_index.is_none() {
            first_encrypted_index = Some(index);
        }

        let decoded_name = decode_zip_filename(raw.name_raw(), options.filename_encoding);
        if contains_unsafe_components(Path::new(&decoded_name)) {
            continue;
        }
        let safe_path = sanitize_relative_path(Path::new(&decoded_name));
        if safe_path.as_os_str().is_empty() {
            continue;
        }
        if plan.should_skip(&safe_path) {
            continue;
        }

        let destination = resolve_output_path(&safe_path, options, plan)?;
        if raw.is_dir() {
            ensure_directory_cached(&destination, &mut report, &mut known_dirs)?;
            continue;
        }

        if let Some(parent) = destination.parent() {
            ensure_directory_cached(parent, &mut report, &mut known_dirs)?;
        }

        let atomic_replace = if destination.exists() {
            match options.overwrite_mode {
                OverwriteMode::Overwrite => {
                    if destination.is_dir() {
                        bail!(
                            "Cannot overwrite directory with file: {}",
                            destination.display()
                        );
                    }
                    true
                }
                OverwriteMode::Skip => continue,
                OverwriteMode::Error => bail!(
                    "Refusing to overwrite existing file {}",
                    destination.display()
                ),
            }
        } else {
            false
        };

        let chunk_index = (!raw.encrypted() && raw.compression() == CompressionMethod::Deflated)
            .then(|| {
                raw.extra_data().and_then(|extra| {
                    parse_zip_chunk_index_extra(extra, raw.compressed_size(), raw.size())
                })
            })
            .flatten();

        candidate_files.push(PreparedZipExtractEntry {
            index,
            destination,
            encrypted: raw.encrypted(),
            method: raw.compression(),
            data_start: raw.data_start(),
            compressed_size: raw.compressed_size(),
            uncompressed_size: raw.size(),
            crc32: raw.crc32(),
            atomic_replace,
            chunk_index,
        });
    }

    if let Some(enc_idx) = first_encrypted_index {
        let _ = open_zip_entry_by_index_seek(
            &mut archive,
            enc_idx,
            options.password(),
            path,
            "extract",
        )?;
    }

    if candidate_files.is_empty() {
        return Ok(report);
    }

    // Deduplicate colliding output paths so parallel workers never race on the same path.
    let mut chosen_pos_by_dest: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut prepared_files: Vec<PreparedZipExtractEntry> =
        Vec::with_capacity(candidate_files.len());
    for item in candidate_files {
        let dest = item.destination.clone();
        if let Some(&prev_idx) = chosen_pos_by_dest.get(&dest) {
            match options.overwrite_mode {
                OverwriteMode::Overwrite => {
                    prepared_files[prev_idx] = item;
                }
                OverwriteMode::Skip => {}
                OverwriteMode::Error => {
                    bail!(
                        "Duplicate destination file path in archive: {}",
                        dest.display()
                    );
                }
            }
        } else {
            let pos = prepared_files.len();
            chosen_pos_by_dest.insert(dest, pos);
            prepared_files.push(item);
        }
    }

    // Sort deduplicated entries by physical archive offset so mmap page-in stays sequential.
    prepared_files.sort_unstable_by_key(|entry| entry.data_start);

    const ZIP_WRITE_POOL_MIN_FILES: usize = 128;
    const ZIP_WRITE_POOL_INLINE_MAX_BYTES: usize = 2 * 1024 * 1024;
    const ZIP_WRITE_POOL_RECYCLE_CAP: usize = 32;

    struct ZipWriteJob {
        destination: PathBuf,
        data: Vec<u8>,
    }

    struct ZipWriteQueue {
        jobs: VecDeque<ZipWriteJob>,
        closed: bool,
    }

    struct ZipWritePool {
        queue: Arc<(Mutex<ZipWriteQueue>, Condvar)>,
        recycle: Arc<Mutex<Vec<Vec<u8>>>>,
        max_queued: usize,
    }

    impl ZipWritePool {
        fn enqueue(&self, destination: PathBuf, slice: &[u8], cancel: &AtomicBool) -> Result<()> {
            let mut buf = self
                .recycle
                .lock()
                .ok()
                .and_then(|mut pool| pool.pop())
                .unwrap_or_default();
            buf.clear();
            buf.extend_from_slice(slice);

            let (lock, cvar) = &*self.queue;
            let mut guard = lock.lock().map_err(|_| anyhow!("ZIP I/O lock poisoned"))?;
            while guard.jobs.len() >= self.max_queued && !guard.closed {
                if cancel.load(Ordering::Relaxed) {
                    bail!("Operation canceled");
                }
                let (next_g, _) = cvar
                    .wait_timeout(guard, Duration::from_millis(12))
                    .map_err(|_| anyhow!("ZIP I/O wait poisoned"))?;
                guard = next_g;
            }
            if cancel.load(Ordering::Relaxed) || guard.closed {
                bail!("Operation canceled");
            }
            guard.jobs.push_back(ZipWriteJob {
                destination,
                data: buf,
            });
            cvar.notify_one();
            Ok(())
        }
    }

    let total_uncompressed: u64 = prepared_files.iter().map(|f| f.uncompressed_size).sum();
    let use_parallel =
        prepared_files.len() > 1 && total_uncompressed >= ZIP_EXTRACT_PAR_MIN_TOTAL_BYTES;

    let progress_acc = AtomicU64::new(0);
    let cancel_flag = AtomicBool::new(false);

    if use_parallel {
        let finished_flag = AtomicBool::new(false);
        let use_write_pool = prepared_files.len() >= ZIP_WRITE_POOL_MIN_FILES;
        let io_threads = platform::HardwareTopology::current().small_file_io_threads();
        let closer = use_write_pool.then(|| Arc::new(native::DeferredFileCloser::new(io_threads)));
        let write_queue = Arc::new((
            Mutex::new(ZipWriteQueue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let recycle_pool = Arc::new(Mutex::new(Vec::<Vec<u8>>::with_capacity(
            ZIP_WRITE_POOL_RECYCLE_CAP,
        )));
        let io_error = Arc::new(Mutex::new(Option::<String>::None));
        let write_pool = use_write_pool.then(|| ZipWritePool {
            queue: Arc::clone(&write_queue),
            recycle: Arc::clone(&recycle_pool),
            max_queued: io_threads.saturating_mul(8),
        });

        let worker_result: Result<()> = std::thread::scope(|scope| {
            let mut io_handles = Vec::new();
            if use_write_pool {
                let closer = closer
                    .as_ref()
                    .expect("closer must exist when write pool is enabled");
                for _ in 0..io_threads {
                    let q = Arc::clone(&write_queue);
                    let recycle = Arc::clone(&recycle_pool);
                    let cancel_ref = &cancel_flag;
                    let prog_ref = &progress_acc;
                    let err_slot = Arc::clone(&io_error);
                    let closer = Arc::clone(closer);
                    io_handles.push(scope.spawn(move || {
                        platform::configure_worker_thread();
                        #[cfg(target_os = "linux")]
                        {
                            let mut batch_writer = platform::SmallFileBatchWriter::new();
                            let mut drained = Vec::with_capacity(32);
                            loop {
                                drained.clear();
                                {
                                    let (lock, cvar) = &*q;
                                    let Ok(mut guard) = lock.lock() else {
                                        break;
                                    };
                                    while guard.jobs.is_empty() && !guard.closed {
                                        guard = match cvar.wait(guard) {
                                            Ok(g) => g,
                                            Err(_) => return,
                                        };
                                    }
                                    while drained.len() < 32 {
                                        if let Some(j) = guard.jobs.pop_front() {
                                            drained.push(j);
                                        } else {
                                            break;
                                        }
                                    }
                                    if !drained.is_empty() {
                                        cvar.notify_all();
                                    } else {
                                        break;
                                    }
                                }

                                if !cancel_ref.load(Ordering::Relaxed) {
                                    let refs: Vec<(&Path, &[u8])> = drained
                                        .iter()
                                        .map(|j| (j.destination.as_path(), j.data.as_slice()))
                                        .collect();
                                    match batch_writer.write_batch(&refs) {
                                        Ok(()) => {
                                            let batch_bytes: u64 =
                                                drained.iter().map(|j| j.data.len() as u64).sum();
                                            if batch_bytes > 0 {
                                                prog_ref.fetch_add(batch_bytes, Ordering::Relaxed);
                                            }
                                        }
                                        Err(err) => {
                                            cancel_ref.store(true, Ordering::Relaxed);
                                            if let Ok(mut slot) = err_slot.lock()
                                                && slot.is_none()
                                            {
                                                *slot = Some(format!(
                                                    "Failed batched ZIP write: {err}"
                                                ));
                                            }
                                        }
                                    }
                                }

                                if let Ok(mut pool) = recycle.lock() {
                                    for mut job in drained.drain(..) {
                                        if job.data.capacity() <= ZIP_WRITE_POOL_INLINE_MAX_BYTES
                                            && pool.len() < ZIP_WRITE_POOL_RECYCLE_CAP
                                        {
                                            job.data.clear();
                                            pool.push(job.data);
                                        }
                                    }
                                }
                            }
                            let _ = closer;
                        }
                        #[cfg(not(target_os = "linux"))]
                        {
                            let mut dir_cache = platform::DirFdCache::new();
                            loop {
                                let mut job = {
                                    let (lock, cvar) = &*q;
                                    let Ok(mut guard) = lock.lock() else {
                                        break;
                                    };
                                    while guard.jobs.is_empty() && !guard.closed {
                                        guard = match cvar.wait(guard) {
                                            Ok(g) => g,
                                            Err(_) => return,
                                        };
                                    }
                                    match guard.jobs.pop_front() {
                                        Some(j) => {
                                            cvar.notify_all();
                                            j
                                        }
                                        None => break,
                                    }
                                };

                                if !cancel_ref.load(Ordering::Relaxed) {
                                    let res = (|| -> io::Result<File> {
                                        let mut out = dir_cache
                                            .create_file(&job.destination, job.data.len() as u64)?;
                                        out.write_all(&job.data)?;
                                        Ok(out)
                                    })();
                                    match res {
                                        Ok(out) => {
                                            closer.close(out);
                                            if !job.data.is_empty() {
                                                prog_ref.fetch_add(
                                                    job.data.len() as u64,
                                                    Ordering::Relaxed,
                                                );
                                            }
                                        }
                                        Err(err) => {
                                            let _ = fs::remove_file(&job.destination);
                                            cancel_ref.store(true, Ordering::Relaxed);
                                            if let Ok(mut slot) = err_slot.lock()
                                                && slot.is_none()
                                            {
                                                *slot = Some(format!(
                                                    "Failed to write {}: {err}",
                                                    job.destination.display()
                                                ));
                                            }
                                        }
                                    }
                                }

                                if job.data.capacity() <= ZIP_WRITE_POOL_INLINE_MAX_BYTES
                                    && let Ok(mut pool) = recycle.lock()
                                    && pool.len() < ZIP_WRITE_POOL_RECYCLE_CAP
                                {
                                    job.data.clear();
                                    pool.push(job.data);
                                }
                            }
                        }
                    }));
                }
            }

            let handle = scope.spawn(|| -> Result<()> {
                let entry_count = prepared_files.len();
                let res = prepared_files.par_iter().try_for_each_init(
                    || None::<ZipArchive<Cursor<&[u8]>>>,
                    |cached_archive, entry| {
                        if cancel_flag.load(Ordering::Relaxed) {
                            bail!("Operation canceled");
                        }
                        let allow_rapid = entry_count <= 2
                            || (entry_count <= 4 && entry.uncompressed_size >= 64 * 1024 * 1024);
                        extract_single_mmap_zip_entry(
                            src_file,
                            mmap,
                            path,
                            entry,
                            options,
                            cached_archive,
                            allow_rapid,
                            &|destination, data| {
                                if let Some(pool) = write_pool.as_ref()
                                    && data.len() <= ZIP_WRITE_POOL_INLINE_MAX_BYTES
                                {
                                    pool.enqueue(destination.to_path_buf(), data, &cancel_flag)?;
                                    return Ok(true);
                                }
                                Ok(false)
                            },
                            &mut |delta| {
                                progress_acc.fetch_add(delta, Ordering::Relaxed);
                            },
                            &mut || cancel_flag.load(Ordering::Relaxed),
                        )?;
                        Ok(())
                    },
                );
                {
                    let (lock, cvar) = &*write_queue;
                    if let Ok(mut guard) = lock.lock() {
                        if res.is_err() {
                            cancel_flag.store(true, Ordering::Relaxed);
                            guard.jobs.clear();
                        }
                        guard.closed = true;
                        cvar.notify_all();
                    }
                }
                for io_h in io_handles {
                    let _ = io_h.join();
                }
                finished_flag.store(true, Ordering::Release);
                res
            });

            while !finished_flag.load(Ordering::Acquire) {
                if should_cancel() {
                    cancel_flag.store(true, Ordering::Relaxed);
                }
                let delta = progress_acc.swap(0, Ordering::Relaxed);
                if delta > 0 {
                    progress(delta);
                }
                thread::sleep(Duration::from_millis(16));
            }

            let delta = progress_acc.swap(0, Ordering::Relaxed);
            if delta > 0 {
                progress(delta);
            }
            if let Ok(mut slot) = io_error.lock()
                && let Some(err_msg) = slot.take()
            {
                let _ = handle.join();
                bail!("{err_msg}");
            }
            handle
                .join()
                .map_err(|_| anyhow!("Parallel ZIP extraction worker panicked"))?
        });
        worker_result?;
    } else {
        let mut cached_archive: Option<ZipArchive<Cursor<&[u8]>>> = None;
        let entry_count = prepared_files.len();
        for entry in &prepared_files {
            if should_cancel() {
                cancel_flag.store(true, Ordering::Relaxed);
                bail!("Operation canceled");
            }
            let allow_rapid = entry_count <= 2
                || (entry_count <= 4 && entry.uncompressed_size >= 64 * 1024 * 1024);
            extract_single_mmap_zip_entry(
                src_file,
                mmap,
                path,
                entry,
                options,
                &mut cached_archive,
                allow_rapid,
                &|_, _| Ok(false),
                &mut *progress,
                &mut *should_cancel,
            )?;
        }
    }

    report.files_written += prepared_files.len();
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn extract_single_mmap_zip_entry<'a, F, C>(
    src_file: Option<&File>,
    mmap: &'a [u8],
    archive_path: &Path,
    entry: &PreparedZipExtractEntry,
    options: &ExtractOptions,
    cached_archive: &mut Option<ZipArchive<Cursor<&'a [u8]>>>,
    allow_rapid: bool,
    try_enqueue_write: &dyn Fn(&Path, &[u8]) -> Result<bool>,
    progress: &mut F,
    should_cancel: &mut C,
) -> Result<()>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    if should_cancel() {
        bail!("Operation canceled");
    }

    thread_local! {
        static EXTRACT_ZIP_TLS: RefCell<(WholeBufferDeflateDecompressor, Vec<u8>)> =
            RefCell::new((WholeBufferDeflateDecompressor::new(), Vec::new()));
    }

    if !entry.encrypted
        && entry.method == CompressionMethod::Deflated
        && let Some(chunk_index) = entry.chunk_index.as_ref()
        && let Ok(target_len) = usize::try_from(entry.uncompressed_size)
        && target_len > 0
    {
        let start = entry.data_start as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| anyhow!("ZIP entry offset overflow"))?;
        let slice = mmap
            .get(start..end)
            .ok_or_else(|| anyhow!("ZIP entry data extends beyond archive EOF"))?;

        if let Some(spans) = build_zip_chunk_spans(slice.len(), &chunk_index.compressed_sizes) {
            let chunk_uncomp = chunk_index.chunk_uncompressed_bytes as usize;
            let last_idx = spans.len() - 1;
            if !entry.atomic_replace && !options.scan_files {
                #[cfg(unix)]
                if let Ok(sink) =
                    platform::ParallelFileSink::open(&entry.destination, entry.uncompressed_size)
                {
                    let chunk_res: Result<u32> = (0..spans.len())
                        .into_par_iter()
                        .map(|idx| {
                            platform::configure_worker_thread();
                            let out_len = if idx == last_idx {
                                target_len - last_idx * chunk_uncomp
                            } else {
                                chunk_uncomp
                            };
                            let (cs, ce) = spans[idx];
                            thread_local! {
                                static ZIP_CHUNK_OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
                            }
                            ZIP_CHUNK_OUT.with(|cell| {
                                let mut buf = cell.borrow_mut();
                                if buf.len() < out_len {
                                    buf.resize(out_len, 0);
                                }
                                let out_chunk = &mut buf[..out_len];
                                decompress_zip_chunk_raw(&slice[cs..ce], out_chunk, idx == last_idx)?;
                                sink.write_chunk((idx * chunk_uncomp) as u64, out_chunk)
                                    .map_err(|e| anyhow!("Failed writing ZIP chunk to disk: {e}"))?;
                                let mut crc = Crc32Hasher::new();
                                crc.update(out_chunk);
                                Ok(crc)
                            })
                        })
                        .collect::<Result<Vec<Crc32Hasher>>>()
                        .map(|crcs| {
                            let mut acc = Crc32Hasher::new();
                            for crc in crcs {
                                acc.combine(&crc);
                            }
                            acc.finalize()
                        });
                    drop(sink);
                    if let Ok(computed_crc) = chunk_res
                        && computed_crc == entry.crc32
                    {
                        if should_cancel() {
                            let _ = fs::remove_file(&entry.destination);
                            bail!("Operation canceled");
                        }
                        progress(entry.uncompressed_size);
                        return Ok(());
                    }
                    let _ = fs::remove_file(&entry.destination);
                }

                #[cfg(not(unix))]
                if let Ok(out_file) = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&entry.destination)
                {
                    if platform::preallocate_and_set_len(&out_file, entry.uncompressed_size).is_ok()
                    {
                        // Safety: newly created exclusive file pre-sized to `entry.uncompressed_size`
                        // and decoded into disjoint mutable chunk slices; both `mmap_mut` and
                        // `out_file` are dropped before cleanup or return.
                        if let Ok(mut mmap_mut) = unsafe { memmap2::MmapMut::map_mut(&out_file) } {
                            let chunk_res: Result<u32> = mmap_mut[..target_len]
                                .par_chunks_mut(chunk_uncomp)
                                .enumerate()
                                .map(|(idx, out_chunk)| {
                                    let (cs, ce) = spans[idx];
                                    decompress_zip_chunk_raw(
                                        &slice[cs..ce],
                                        out_chunk,
                                        idx == last_idx,
                                    )?;
                                    let mut crc = Crc32Hasher::new();
                                    crc.update(out_chunk);
                                    Ok(crc)
                                })
                                .collect::<Result<Vec<Crc32Hasher>>>()
                                .map(|crcs| {
                                    let mut acc = Crc32Hasher::new();
                                    for crc in crcs {
                                        acc.combine(&crc);
                                    }
                                    acc.finalize()
                                });
                            drop(mmap_mut);
                            drop(out_file);
                            if let Ok(computed_crc) = chunk_res
                                && computed_crc == entry.crc32
                            {
                                if should_cancel() {
                                    let _ = fs::remove_file(&entry.destination);
                                    bail!("Operation canceled");
                                }
                                progress(entry.uncompressed_size);
                                return Ok(());
                            }
                            let _ = fs::remove_file(&entry.destination);
                        } else {
                            drop(out_file);
                            let _ = fs::remove_file(&entry.destination);
                        }
                    } else {
                        drop(out_file);
                        let _ = fs::remove_file(&entry.destination);
                    }
                }
            } else if entry.uncompressed_size <= ZIP_EXTRACT_SIMD_MAX_ENTRY_BYTES {
                let mut out_vec = vec![0u8; target_len];
                let chunk_res: Result<u32> = out_vec
                    .par_chunks_mut(chunk_uncomp)
                    .enumerate()
                    .map(|(idx, out_chunk)| {
                        let (cs, ce) = spans[idx];
                        decompress_zip_chunk_raw(&slice[cs..ce], out_chunk, idx == last_idx)?;
                        let mut crc = Crc32Hasher::new();
                        crc.update(out_chunk);
                        Ok(crc)
                    })
                    .collect::<Result<Vec<Crc32Hasher>>>()
                    .map(|crcs| {
                        let mut acc = Crc32Hasher::new();
                        for crc in crcs {
                            acc.combine(&crc);
                        }
                        acc.finalize()
                    });
                if let Ok(computed_crc) = chunk_res
                    && computed_crc == entry.crc32
                {
                    let file_name = entry
                        .destination
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("unknown");
                    amsi_scan_data(file_name, &out_vec, options)?;
                    write_extracted_bytes_to_path(
                        &entry.destination,
                        &out_vec,
                        entry.atomic_replace,
                        progress,
                        should_cancel,
                    )?;
                    return Ok(());
                }
            }
        }
    }

    if allow_rapid
        && !entry.encrypted
        && entry.method == CompressionMethod::Deflated
        && entry.chunk_index.is_none()
        && !options.scan_files
        && !entry.atomic_replace
        && entry.compressed_size >= 1024 * 1024
        && entry.uncompressed_size > 0
        && parallel_stream::parallel_decode_threads() > 1
    {
        let start = entry.data_start as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| anyhow!("ZIP entry offset overflow"))?;
        let slice = mmap
            .get(start..end)
            .ok_or_else(|| anyhow!("ZIP entry data extends beyond archive EOF"))?;
        if let Some(res) = crate::archive::codecs::deflate_rapid::try_extract_zip_deflate_rapid(
            slice,
            entry.uncompressed_size,
            entry.crc32,
            &entry.destination,
            should_cancel,
        ) {
            match res {
                Ok(()) => {
                    progress(entry.uncompressed_size);
                    return Ok(());
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    if !entry.encrypted
        && matches!(
            entry.method,
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
        && entry.uncompressed_size <= ZIP_EXTRACT_SIMD_MAX_ENTRY_BYTES
    {
        let start = entry.data_start as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| anyhow!("ZIP entry offset overflow"))?;
        let slice = mmap
            .get(start..end)
            .ok_or_else(|| anyhow!("ZIP entry data extends beyond archive EOF"))?;

        if entry.method == CompressionMethod::Stored {
            if slice.len() as u64 != entry.uncompressed_size {
                bail!(
                    "ZIP stored entry size mismatch for {}",
                    entry.destination.display()
                );
            }
            if crc32fast::hash(slice) != entry.crc32 {
                bail!("ZIP CRC32 mismatch for {}", entry.destination.display());
            }
            let file_name = entry
                .destination
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown");
            amsi_scan_data(file_name, slice, options)?;
            if !entry.atomic_replace
                && !options.scan_files
                && entry.uncompressed_size >= 1024 * 1024
                && let Some(src) = src_file
                && let Ok(out_file) =
                    platform::create_output_file(&entry.destination, entry.uncompressed_size)
            {
                if matches!(
                    platform::copy_file_range_exact(
                        src,
                        entry.data_start,
                        &out_file,
                        0,
                        entry.uncompressed_size,
                    ),
                    Ok(true)
                ) {
                    drop(out_file);
                    if entry.uncompressed_size > 0 {
                        progress(entry.uncompressed_size);
                    }
                    return Ok(());
                }
                drop(out_file);
                let _ = fs::remove_file(&entry.destination);
            }
            if !entry.atomic_replace && try_enqueue_write(&entry.destination, slice)? {
                return Ok(());
            }
            write_extracted_bytes_to_path(
                &entry.destination,
                slice,
                entry.atomic_replace,
                progress,
                should_cancel,
            )?;
            return Ok(());
        }

        let target_len = entry.uncompressed_size as usize;
        return EXTRACT_ZIP_TLS.with(|cell| {
            let (decompressor, out_buf) = &mut *cell.borrow_mut();
            let required = target_len.max(1);
            if out_buf.len() < required {
                out_buf.resize(required, 0);
            }
            let written = decompressor
                .deflate_decompress(slice, &mut out_buf[..required])
                .map_err(|e| {
                    anyhow!(
                        "Failed to deflate ZIP entry {}: {e:?}",
                        entry.destination.display()
                    )
                })?;
            if written != target_len {
                bail!(
                    "Decompressed size mismatch for {} (expected {target_len}, got {written})",
                    entry.destination.display()
                );
            }
            let data = &out_buf[..written];
            if crc32fast::hash(data) != entry.crc32 {
                bail!("ZIP CRC32 mismatch for {}", entry.destination.display());
            }
            let file_name = entry
                .destination
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown");
            amsi_scan_data(file_name, data, options)?;
            if !entry.atomic_replace && try_enqueue_write(&entry.destination, data)? {
                return Ok(());
            }
            write_extracted_bytes_to_path(
                &entry.destination,
                data,
                entry.atomic_replace,
                progress,
                should_cancel,
            )?;
            Ok(())
        });
    }

    let local_archive = match cached_archive {
        Some(archive) => archive,
        None => {
            let parsed = ZipArchive::new(Cursor::new(mmap)).with_context(|| {
                format!("Failed to read ZIP archive {}", archive_path.display())
            })?;
            cached_archive.insert(parsed)
        }
    };
    let mut reader = open_zip_entry_by_index_seek(
        local_archive,
        entry.index,
        options.password(),
        archive_path,
        "extract",
    )?;
    let entry_expected_size = Some(entry.uncompressed_size);
    let mut report = ExtractionReport::new(options.output_dir.clone());
    extract_stream_to_destination(
        &mut reader,
        &entry.destination,
        &mut report,
        progress,
        should_cancel,
        options.scan_files,
        entry_expected_size,
    )?;
    Ok(())
}

pub(crate) fn write_extracted_bytes_to_path<F, C>(
    destination: &Path,
    data: &[u8],
    atomic_replace: bool,
    progress: &mut F,
    should_cancel: &mut C,
) -> Result<()>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    const WRITE_CHUNK_BYTES: usize = 4 * 1024 * 1024;
    if should_cancel() {
        bail!("Operation canceled");
    }

    let target_path = if atomic_replace {
        temporary_output_path(destination)?
    } else {
        destination.to_path_buf()
    };

    let write_res = (|| -> Result<()> {
        let mut out = File::create(&target_path)
            .with_context(|| format!("Failed to create {}", target_path.display()))?;
        native::preallocate_file(&out, data.len() as u64);
        if !atomic_replace && data.len() <= WRITE_CHUNK_BYTES {
            out.write_all(data)
                .with_context(|| format!("Failed to write {}", target_path.display()))?;
            if !data.is_empty() {
                progress(data.len() as u64);
            }
            if should_cancel() {
                bail!("Operation canceled");
            }
        } else {
            for chunk in data.chunks(WRITE_CHUNK_BYTES) {
                if should_cancel() {
                    bail!("Operation canceled");
                }
                out.write_all(chunk)
                    .with_context(|| format!("Failed to write {}", target_path.display()))?;
                progress(chunk.len() as u64);
            }
            if should_cancel() {
                bail!("Operation canceled");
            }
        }
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&target_path);
        return write_res;
    }

    if atomic_replace {
        commit_staged_output_file(&target_path, destination)?;
    }

    Ok(())
}

pub(crate) fn list_single_file(path: &Path, suffix: &str) -> Result<Vec<ArchiveEntry>> {
    let output_name = single_file_output_name(path, suffix)?;
    let compressed_size = path.metadata().ok().map(|meta| meta.len());

    Ok(vec![ArchiveEntry {
        path: output_name.into(),
        is_dir: false,
        uncompressed_size: None,
        compressed_size,
    }])
}

pub(crate) fn extract_single_file<R, F>(
    mut reader: R,
    archive_path: &Path,
    suffix: &str,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<ExtractionReport>
where
    R: Read,
    F: FnMut(u64),
{
    let output_name = single_file_output_name(archive_path, suffix)?;
    let relative = PathBuf::from(output_name);
    let mut report = ExtractionReport::new(options.output_dir.clone());

    if plan.should_skip(&relative) {
        return Ok(report);
    }

    let destination = resolve_output_path(&relative, options, plan)?;

    if prepare_output_file(&destination, options.overwrite_mode, &mut report)? {
        extract_stream_to_destination(
            &mut reader,
            &destination,
            &mut report,
            progress,
            should_cancel,
            options.scan_files,
            None,
        )?;
    }

    Ok(report)
}

pub(crate) fn list_7z(path: &Path, password: Option<&str>) -> Result<Vec<ArchiveEntry>> {
    let sz_password = sevenz_password_from_option(password);
    let (mut reader, _) = open_archive_input_reader(path)?;
    let archive = SevenZArchive::read(&mut reader, &sz_password)
        .map_err(|error| map_sevenz_password_error(path, error, "read"))?;
    let mut entries = Vec::with_capacity(archive.files.len());

    for entry in archive.files {
        let raw_path = Path::new(entry.name());
        if contains_unsafe_components(raw_path) {
            bail!("7Z archive contains an unsafe entry path: {}", entry.name());
        }

        let safe_path = sanitize_relative_path(raw_path);
        if safe_path.as_os_str().is_empty() {
            continue;
        }

        entries.push(ArchiveEntry {
            path: safe_path,
            is_dir: entry.is_directory(),
            uncompressed_size: entry.has_stream().then_some(entry.size()),
            compressed_size: entry.has_stream().then_some(entry.compressed_size),
        });
    }

    Ok(entries)
}

pub(crate) fn extract_7z<F>(
    path: &Path,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<ExtractionReport>
where
    F: FnMut(u64),
{
    let password = sevenz_password_from_option(options.password());
    let (input_reader, _) = open_archive_input_reader(path)?;
    let is_single_file = matches!(input_reader, ArchiveInputReader::Single(_));
    let mut archive_reader = SevenZReader::new(input_reader, password.clone())
        .map_err(|error| map_sevenz_password_error(path, error, "read"))?;
    if is_single_file {
        archive_reader.set_input_complete(true);
        if let Ok(pos_file) = native::open_file_sequential(path) {
            archive_reader.set_positional_source(pos_file);
        }
    }
    let mut report = ExtractionReport::new(options.output_dir.clone());
    let mut known_dirs: HashSet<PathBuf> = HashSet::new();

    let cpu_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    if is_single_file && archive_reader.archive().blocks.len() > 1 {
        let parsed = archive_reader.archive().clone();
        drop(archive_reader);

        // Pre-validate paths, create directories, and create empty non-stream files.
        for file in &parsed.files {
            if should_cancel() {
                bail!("Operation canceled");
            }
            let raw_path = Path::new(file.name());
            if contains_unsafe_components(raw_path) {
                bail!("7Z archive contains an unsafe entry path: {}", file.name());
            }
            let safe_path = sanitize_relative_path(raw_path);
            if safe_path.as_os_str().is_empty() || plan.should_skip(&safe_path) {
                continue;
            }
            let destination = resolve_output_path(&safe_path, options, plan)?;
            if file.is_directory() {
                ensure_directory_cached(&destination, &mut report, &mut known_dirs)?;
            } else if (!file.has_stream || file.size == 0)
                && prepare_output_file_cached(
                    &destination,
                    options.overwrite_mode,
                    &mut report,
                    &mut known_dirs,
                )?
            {
                let mut empty_reader: &[u8] = &[];
                extract_stream_to_destination(
                    &mut empty_reader,
                    &destination,
                    &mut report,
                    progress,
                    should_cancel,
                    options.scan_files,
                    Some(0),
                )?;
            } else if let Some(parent) = destination.parent() {
                ensure_directory_cached(parent, &mut report, &mut known_dirs)?;
            }
        }

        let block_count = parsed.blocks.len();
        let threads_per_block = (cpu_count / block_count.max(1)).clamp(1, 8) as u32;
        let closer = Arc::new(native::DeferredFileCloser::new((cpu_count / 4).clamp(2, 6)));
        let files_written_acc = AtomicU64::new(report.files_written as u64);
        let progress_acc = AtomicU64::new(0);
        let cancel_flag = AtomicBool::new(false);
        let finished_flag = AtomicBool::new(false);

        let block_result: Result<()> = std::thread::scope(|scope| {
            let handle = scope.spawn(|| -> Result<()> {
                let res = (0..block_count)
                    .into_par_iter()
                    .try_for_each(|block_index| {
                        if cancel_flag.load(Ordering::Relaxed) {
                            bail!("Operation canceled");
                        }
                        let mut source = native::open_archive_buffered(path)?;
                        let mut decoder = SevenZBlockDecoder::new(
                            threads_per_block,
                            block_index,
                            &parsed,
                            &password,
                            &mut source,
                        );
                        decoder.set_input_complete(true);
                        decoder
                            .for_each_entries_direct(&mut |entry, reader| {
                                if cancel_flag.load(Ordering::Relaxed) {
                                    return Err(io::Error::new(
                                        io::ErrorKind::Interrupted,
                                        "Operation canceled",
                                    )
                                    .into());
                                }
                                if entry.is_directory() || !entry.has_stream || entry.size == 0 {
                                    return Ok(true);
                                }
                                let safe_path = sanitize_relative_path(Path::new(entry.name()));
                                if safe_path.as_os_str().is_empty() || plan.should_skip(&safe_path)
                                {
                                    // Drain unread stream bytes so subsequent files in the solid block align cleanly.
                                    reader.write_rest(&mut io::sink()).map_err(|e| {
                                        io::Error::other(format!("7Z skip drain error: {e}"))
                                    })?;
                                    return Ok(true);
                                }
                                let destination = resolve_output_path(&safe_path, options, plan)
                                    .map_err(|error| io::Error::other(error.to_string()))?;
                                let exists = destination.exists();
                                let can_write = if exists {
                                    match options.overwrite_mode {
                                        OverwriteMode::Overwrite => {
                                            if destination.is_dir() {
                                                return Err(io::Error::other(format!(
                                                    "Cannot overwrite directory with file: {}",
                                                    destination.display()
                                                ))
                                                .into());
                                            }
                                            true
                                        }
                                        OverwriteMode::Skip => false,
                                        OverwriteMode::Error => {
                                            return Err(io::Error::other(format!(
                                                "Refusing to overwrite existing file {}",
                                                destination.display()
                                            ))
                                            .into());
                                        }
                                    }
                                } else {
                                    true
                                };
                                if !can_write {
                                    reader.write_rest(&mut io::sink()).map_err(|e| {
                                        io::Error::other(format!("7Z skip drain error: {e}"))
                                    })?;
                                    return Ok(true);
                                }

                                if !options.scan_files && !exists {
                                    let norm = platform::normalize_fs_path(&destination);
                                    let out_file = File::create(norm.as_ref()).map_err(|e| {
                                        io::Error::other(format!(
                                            "Failed to create {}: {e}",
                                            destination.display()
                                        ))
                                    })?;
                                    native::preallocate_file(&out_file, entry.size);
                                    struct DirectProgressSink<'a> {
                                        file: File,
                                        progress: &'a AtomicU64,
                                        cancel: &'a AtomicBool,
                                    }
                                    impl Write for DirectProgressSink<'_> {
                                        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                                            if self.cancel.load(Ordering::Relaxed) {
                                                return Err(io::Error::new(
                                                    io::ErrorKind::Interrupted,
                                                    "Operation canceled",
                                                ));
                                            }
                                            self.file.write_all(buf)?;
                                            if !buf.is_empty() {
                                                self.progress
                                                    .fetch_add(buf.len() as u64, Ordering::Relaxed);
                                            }
                                            Ok(buf.len())
                                        }
                                        fn flush(&mut self) -> io::Result<()> {
                                            Ok(())
                                        }
                                    }
                                    let mut sink = DirectProgressSink {
                                        file: out_file,
                                        progress: &progress_acc,
                                        cancel: &cancel_flag,
                                    };
                                    if let Err(err) = reader.write_rest(&mut sink) {
                                        drop(sink);
                                        let _ = fs::remove_file(norm.as_ref());
                                        return Err(io::Error::other(format!(
                                            "Failed to extract {}: {err}",
                                            destination.display()
                                        ))
                                        .into());
                                    }
                                    closer.close(sink.file);
                                    files_written_acc.fetch_add(1, Ordering::Relaxed);
                                    return Ok(true);
                                }

                                let mut local_report =
                                    ExtractionReport::new(options.output_dir.clone());
                                let mut on_delta = |delta: u64| {
                                    progress_acc.fetch_add(delta, Ordering::Relaxed);
                                };
                                let mut check_cancel = || cancel_flag.load(Ordering::Relaxed);
                                extract_stream_to_destination(
                                    reader,
                                    &destination,
                                    &mut local_report,
                                    &mut on_delta,
                                    &mut check_cancel,
                                    options.scan_files,
                                    Some(entry.size),
                                )
                                .map_err(|error| io::Error::other(error.to_string()))?;
                                files_written_acc.fetch_add(
                                    local_report.files_written as u64,
                                    Ordering::Relaxed,
                                );
                                Ok(true)
                            })
                            .map(|_| ())
                            .map_err(|error| map_sevenz_password_error(path, error, "extract"))
                    });
                finished_flag.store(true, Ordering::Release);
                res
            });

            while !finished_flag.load(Ordering::Acquire) {
                if should_cancel() {
                    cancel_flag.store(true, Ordering::Relaxed);
                }
                let delta = progress_acc.swap(0, Ordering::Relaxed);
                if delta > 0 {
                    progress(delta);
                }
                thread::sleep(Duration::from_millis(16));
            }
            let delta = progress_acc.swap(0, Ordering::Relaxed);
            if delta > 0 {
                progress(delta);
            }
            handle
                .join()
                .map_err(|_| anyhow!("Parallel 7Z extraction worker panicked"))?
        });
        drop(closer);
        block_result?;
        report.files_written = files_written_acc.load(Ordering::Relaxed) as usize;
        return Ok(report);
    }

    let total_file_entries = archive_reader
        .archive()
        .files
        .iter()
        .filter(|f| !f.is_directory() && f.has_stream)
        .count();

    if options.scan_files {
        archive_reader.set_thread_count(cpu_count.clamp(1, 16) as u32);

        archive_reader
            .for_each_entries_direct(|entry, reader| {
                if should_cancel() {
                    return Err(
                        io::Error::new(io::ErrorKind::Interrupted, "Operation canceled").into(),
                    );
                }

                let raw_path = Path::new(entry.name());
                if contains_unsafe_components(raw_path) {
                    return Err(io::Error::other(format!(
                        "7Z archive contains an unsafe entry path: {}",
                        entry.name()
                    ))
                    .into());
                }

                let safe_path = sanitize_relative_path(raw_path);
                if safe_path.as_os_str().is_empty() || plan.should_skip(&safe_path) {
                    return Ok(true);
                }

                let destination = resolve_output_path(&safe_path, options, plan)
                    .map_err(|error| io::Error::other(error.to_string()))?;

                if entry.is_directory() {
                    ensure_directory_cached(&destination, &mut report, &mut known_dirs)
                        .map_err(|error| io::Error::other(error.to_string()))?;
                    return Ok(true);
                }

                if !prepare_output_file_cached(
                    &destination,
                    options.overwrite_mode,
                    &mut report,
                    &mut known_dirs,
                )
                .map_err(|error| io::Error::other(error.to_string()))?
                {
                    return Ok(true);
                }

                extract_stream_to_destination(
                    reader,
                    &destination,
                    &mut report,
                    progress,
                    should_cancel,
                    options.scan_files,
                    Some(entry.size),
                )
                .map_err(|error| io::Error::other(error.to_string()))?;

                Ok(true)
            })
            .map_err(|error| map_sevenz_password_error(path, error, "extract"))?;

        return Ok(report);
    }

    if total_file_entries < 32 {
        const SEVENZ_STREAM_CHUNK_BYTES: usize = 2 * 1024 * 1024;
        const SEVENZ_STREAM_CHUNK_POOL_CAP: usize = 10;

        enum SevenZStreamWriteCmd {
            BeginFile {
                destination: PathBuf,
                expected_size: u64,
            },
            WriteChunk(Vec<u8>),
            EndFile,
            Barrier(mpsc::SyncSender<()>),
        }

        let recycled_chunks = Arc::new(Mutex::new(Vec::<Vec<u8>>::with_capacity(
            SEVENZ_STREAM_CHUNK_POOL_CAP,
        )));
        let progress_acc = Arc::new(AtomicU64::new(0));
        let files_written_acc = Arc::new(AtomicU64::new(0));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let first_error = Arc::new(Mutex::new(Option::<String>::None));
        let mut seen_destinations: HashSet<PathBuf> = HashSet::new();

        archive_reader.set_thread_count(cpu_count.clamp(1, 16) as u32);
        let (tx, rx) = mpsc::sync_channel::<SevenZStreamWriteCmd>(8);

        let scope_res = std::thread::scope(|scope| -> Result<()> {
            let recycle_worker = Arc::clone(&recycled_chunks);
            let prog_worker = Arc::clone(&progress_acc);
            let fw_worker = Arc::clone(&files_written_acc);
            let cancel_worker = Arc::clone(&cancel_flag);
            let err_worker = Arc::clone(&first_error);

            let worker_handle = scope.spawn(move || {
                let mut current_file: Option<(PathBuf, File)> = None;
                let mut closer = native::DeferredFileCloser::new(2);
                let mut failed = false;

                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        SevenZStreamWriteCmd::BeginFile {
                            destination,
                            expected_size,
                        } => {
                            drop(current_file.take());
                            if failed || cancel_worker.load(Ordering::Relaxed) {
                                continue;
                            }
                            let norm = platform::normalize_fs_path(&destination);
                            match File::create(norm.as_ref()) {
                                Ok(file) => {
                                    native::preallocate_file(&file, expected_size);
                                    current_file = Some((destination, file));
                                }
                                Err(err) => {
                                    failed = true;
                                    cancel_worker.store(true, Ordering::Relaxed);
                                    if let Ok(mut slot) = err_worker.lock()
                                        && slot.is_none()
                                    {
                                        *slot = Some(format!(
                                            "Failed to create {}: {err}",
                                            destination.display()
                                        ));
                                    }
                                }
                            }
                        }
                        SevenZStreamWriteCmd::WriteChunk(mut buf) => {
                            if !failed
                                && !cancel_worker.load(Ordering::Relaxed)
                                && let Some((ref dest, ref mut file)) = current_file
                            {
                                if let Err(err) = file.write_all(&buf) {
                                    let dest_display = dest.display().to_string();
                                    let norm = platform::normalize_fs_path(dest).into_owned();
                                    drop(current_file.take());
                                    let _ = fs::remove_file(&norm);
                                    failed = true;
                                    cancel_worker.store(true, Ordering::Relaxed);
                                    if let Ok(mut slot) = err_worker.lock()
                                        && slot.is_none()
                                    {
                                        *slot =
                                            Some(format!("Failed to write {dest_display}: {err}"));
                                    }
                                } else if !buf.is_empty() {
                                    prog_worker.fetch_add(buf.len() as u64, Ordering::Relaxed);
                                }
                            }
                            if buf.capacity() <= SEVENZ_STREAM_CHUNK_BYTES * 2
                                && let Ok(mut pool) = recycle_worker.lock()
                                && pool.len() < SEVENZ_STREAM_CHUNK_POOL_CAP
                            {
                                buf.clear();
                                pool.push(buf);
                            }
                        }
                        SevenZStreamWriteCmd::EndFile => {
                            if let Some((dest, file)) = current_file.take() {
                                if failed || cancel_worker.load(Ordering::Relaxed) {
                                    drop(file);
                                    let norm = platform::normalize_fs_path(&dest);
                                    let _ = fs::remove_file(norm.as_ref());
                                } else {
                                    closer.close(file);
                                    fw_worker.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        SevenZStreamWriteCmd::Barrier(ack) => {
                            drop(current_file.take());
                            closer = native::DeferredFileCloser::new(2);
                            let _ = ack.send(());
                        }
                    }
                }
                if let Some((dest, file)) = current_file.take() {
                    drop(file);
                    let norm = platform::normalize_fs_path(&dest);
                    let _ = fs::remove_file(norm.as_ref());
                }
            });

            struct SevenZChunkedStreamSink<'a, F, C>
            where
                F: FnMut(u64),
                C: FnMut() -> bool,
            {
                tx: &'a mpsc::SyncSender<SevenZStreamWriteCmd>,
                recycled: &'a Arc<Mutex<Vec<Vec<u8>>>>,
                cur_buf: Vec<u8>,
                cancel_flag: &'a AtomicBool,
                should_cancel: &'a mut C,
                progress: &'a mut F,
                progress_acc: &'a AtomicU64,
            }

            impl<F, C> SevenZChunkedStreamSink<'_, F, C>
            where
                F: FnMut(u64),
                C: FnMut() -> bool,
            {
                fn take_buf(&self) -> Vec<u8> {
                    self.recycled
                        .lock()
                        .ok()
                        .and_then(|mut pool| pool.pop())
                        .unwrap_or_else(|| Vec::with_capacity(SEVENZ_STREAM_CHUNK_BYTES))
                }

                fn drain_progress(&mut self) {
                    let delta = self.progress_acc.swap(0, Ordering::Relaxed);
                    if delta > 0 {
                        (self.progress)(delta);
                    }
                }

                fn send_full_chunk(&mut self) -> io::Result<()> {
                    let next = self.take_buf();
                    let full = std::mem::replace(&mut self.cur_buf, next);
                    self.tx
                        .send(SevenZStreamWriteCmd::WriteChunk(full))
                        .map_err(|_| io::Error::other("7Z I/O writer stopped"))?;
                    self.drain_progress();
                    Ok(())
                }

                fn finish(mut self) -> io::Result<()> {
                    if !self.cur_buf.is_empty() {
                        let tail = std::mem::take(&mut self.cur_buf);
                        self.tx
                            .send(SevenZStreamWriteCmd::WriteChunk(tail))
                            .map_err(|_| io::Error::other("7Z I/O writer stopped"))?;
                    }
                    self.tx
                        .send(SevenZStreamWriteCmd::EndFile)
                        .map_err(|_| io::Error::other("7Z I/O writer stopped"))?;
                    self.drain_progress();
                    Ok(())
                }
            }

            impl<F, C> Write for SevenZChunkedStreamSink<'_, F, C>
            where
                F: FnMut(u64),
                C: FnMut() -> bool,
            {
                fn write(&mut self, mut data: &[u8]) -> io::Result<usize> {
                    if (self.should_cancel)() || self.cancel_flag.load(Ordering::Relaxed) {
                        self.cancel_flag.store(true, Ordering::Relaxed);
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "Operation canceled",
                        ));
                    }
                    let total = data.len();
                    while !data.is_empty() {
                        if self.cur_buf.capacity() == 0 {
                            self.cur_buf = self.take_buf();
                        }
                        let space = SEVENZ_STREAM_CHUNK_BYTES.saturating_sub(self.cur_buf.len());
                        let take = data.len().min(space);
                        self.cur_buf.extend_from_slice(&data[..take]);
                        data = &data[take..];
                        if self.cur_buf.len() >= SEVENZ_STREAM_CHUNK_BYTES {
                            self.send_full_chunk()?;
                        }
                    }
                    Ok(total)
                }

                fn flush(&mut self) -> io::Result<()> {
                    self.drain_progress();
                    Ok(())
                }
            }

            let read_res = archive_reader
                .for_each_entries_direct(|entry, reader| {
                    let delta = progress_acc.swap(0, Ordering::Relaxed);
                    if delta > 0 {
                        progress(delta);
                    }
                    if should_cancel() || cancel_flag.load(Ordering::Relaxed) {
                        cancel_flag.store(true, Ordering::Relaxed);
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "Operation canceled",
                        )
                        .into());
                    }

                    let raw_path = Path::new(entry.name());
                    if contains_unsafe_components(raw_path) {
                        return Err(io::Error::other(format!(
                            "7Z archive contains an unsafe entry path: {}",
                            entry.name()
                        ))
                        .into());
                    }

                    let safe_path = sanitize_relative_path(raw_path);
                    if safe_path.as_os_str().is_empty() || plan.should_skip(&safe_path) {
                        return Ok(true);
                    }

                    let destination = resolve_output_path(&safe_path, options, plan)
                        .map_err(|error| io::Error::other(error.to_string()))?;

                    if entry.is_directory() {
                        ensure_directory_cached(&destination, &mut report, &mut known_dirs)
                            .map_err(|error| io::Error::other(error.to_string()))?;
                        return Ok(true);
                    }

                    if let Some(parent) = destination.parent() {
                        ensure_directory_cached(parent, &mut report, &mut known_dirs)
                            .map_err(|error| io::Error::other(error.to_string()))?;
                    }

                    if !destination.exists() && seen_destinations.insert(destination.clone()) {
                        tx.send(SevenZStreamWriteCmd::BeginFile {
                            destination: destination.clone(),
                            expected_size: entry.size,
                        })
                        .map_err(|_| io::Error::other("7Z I/O writer stopped"))?;

                        if entry.has_stream && entry.size > 0 {
                            let mut sink = SevenZChunkedStreamSink {
                                tx: &tx,
                                recycled: &recycled_chunks,
                                cur_buf: Vec::new(),
                                cancel_flag: &cancel_flag,
                                should_cancel,
                                progress,
                                progress_acc: &progress_acc,
                            };
                            reader.write_rest(&mut sink).map_err(|e| {
                                io::Error::other(format!(
                                    "Failed to extract {}: {e}",
                                    destination.display()
                                ))
                            })?;
                            sink.finish().map_err(|e| {
                                io::Error::other(format!(
                                    "Failed to flush {}: {e}",
                                    destination.display()
                                ))
                            })?;
                        } else {
                            tx.send(SevenZStreamWriteCmd::EndFile)
                                .map_err(|_| io::Error::other("7Z I/O writer stopped"))?;
                        }
                    } else {
                        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
                        let _ = tx.send(SevenZStreamWriteCmd::Barrier(ack_tx));
                        let _ = ack_rx.recv();
                        let delta = progress_acc.swap(0, Ordering::Relaxed);
                        if delta > 0 {
                            progress(delta);
                        }
                        seen_destinations.insert(destination.clone());
                        if !prepare_output_file_cached(
                            &destination,
                            options.overwrite_mode,
                            &mut report,
                            &mut known_dirs,
                        )
                        .map_err(|error| io::Error::other(error.to_string()))?
                        {
                            return Ok(true);
                        }
                        extract_stream_to_destination(
                            reader,
                            &destination,
                            &mut report,
                            progress,
                            should_cancel,
                            options.scan_files,
                            Some(entry.size),
                        )
                        .map_err(|error| io::Error::other(error.to_string()))?;
                    }

                    Ok(true)
                })
                .map_err(|error| map_sevenz_password_error(path, error, "extract"));

            drop(tx);
            let _ = worker_handle.join();

            let delta = progress_acc.swap(0, Ordering::Relaxed);
            if delta > 0 {
                progress(delta);
            }
            if let Ok(mut slot) = first_error.lock()
                && let Some(err_msg) = slot.take()
            {
                bail!("{err_msg}");
            }
            read_res
        });

        scope_res?;
        report.files_written += files_written_acc.load(Ordering::Relaxed) as usize;
        return Ok(report);
    }

    const SEVENZ_PIPELINE_INLINE_MAX_BYTES: u64 = 2 * 1024 * 1024;
    const SEVENZ_BUFFER_RECYCLE_CAP: usize = 32;

    struct SevenZWriteJob {
        destination: PathBuf,
        data: Vec<u8>,
    }

    struct SevenZWriteQueue {
        jobs: VecDeque<SevenZWriteJob>,
        closed: bool,
        inflight: usize,
    }

    let io_threads = (cpu_count / 4).clamp(4, 8);
    let max_queued = io_threads.saturating_mul(8);

    let queue = Arc::new((
        Mutex::new(SevenZWriteQueue {
            jobs: VecDeque::new(),
            closed: false,
            inflight: 0,
        }),
        Condvar::new(),
    ));
    let recycled_bufs = Arc::new(Mutex::new(Vec::<Vec<u8>>::with_capacity(
        SEVENZ_BUFFER_RECYCLE_CAP,
    )));
    let progress_acc = Arc::new(AtomicU64::new(0));
    let files_written_acc = Arc::new(AtomicU64::new(0));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let first_error = Arc::new(Mutex::new(Option::<String>::None));
    let mut seen_destinations: HashSet<PathBuf> = HashSet::new();

    archive_reader.set_thread_count(cpu_count.clamp(1, 16) as u32);
    let closer = Arc::new(native::DeferredFileCloser::new(io_threads));

    let scope_res = std::thread::scope(|scope| -> Result<()> {
        let mut handles = Vec::with_capacity(io_threads);
        for _ in 0..io_threads {
            let q = Arc::clone(&queue);
            let recycle = Arc::clone(&recycled_bufs);
            let prog = Arc::clone(&progress_acc);
            let fw = Arc::clone(&files_written_acc);
            let cancel = Arc::clone(&cancel_flag);
            let err_slot = Arc::clone(&first_error);
            let closer = Arc::clone(&closer);
            handles.push(scope.spawn(move || {
                loop {
                    let mut job = {
                        let (lock, cvar) = &*q;
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        while guard.jobs.is_empty() && !guard.closed {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        match guard.jobs.pop_front() {
                            Some(j) => {
                                cvar.notify_all();
                                j
                            }
                            None => break,
                        }
                    };

                    if !cancel.load(Ordering::Relaxed) {
                        let norm = platform::normalize_fs_path(&job.destination);
                        let write_res = (|| -> io::Result<File> {
                            let mut out = File::create(norm.as_ref())?;
                            native::preallocate_file(&out, job.data.len() as u64);
                            out.write_all(&job.data)?;
                            Ok(out)
                        })();

                        match write_res {
                            Ok(out) => {
                                closer.close(out);
                                if !job.data.is_empty() {
                                    prog.fetch_add(job.data.len() as u64, Ordering::Relaxed);
                                }
                                fw.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(err) => {
                                let _ = fs::remove_file(norm.as_ref());
                                cancel.store(true, Ordering::Relaxed);
                                if let Ok(mut slot) = err_slot.lock()
                                    && slot.is_none()
                                {
                                    *slot = Some(format!(
                                        "Failed to write {}: {err}",
                                        job.destination.display()
                                    ));
                                }
                            }
                        }
                    }

                    if job.data.capacity() <= SEVENZ_PIPELINE_INLINE_MAX_BYTES as usize
                        && let Ok(mut pool) = recycle.lock()
                        && pool.len() < SEVENZ_BUFFER_RECYCLE_CAP
                    {
                        job.data.clear();
                        pool.push(job.data);
                    }

                    let (lock, cvar) = &*q;
                    if let Ok(mut guard) = lock.lock() {
                        guard.inflight = guard.inflight.saturating_sub(1);
                        cvar.notify_all();
                    }
                }
            }));
        }

        let read_res = archive_reader
            .for_each_entries_direct(|entry, reader| {
                let delta = progress_acc.swap(0, Ordering::Relaxed);
                if delta > 0 {
                    progress(delta);
                }
                if should_cancel() || cancel_flag.load(Ordering::Relaxed) {
                    cancel_flag.store(true, Ordering::Relaxed);
                    return Err(
                        io::Error::new(io::ErrorKind::Interrupted, "Operation canceled").into(),
                    );
                }

                let raw_path = Path::new(entry.name());
                if contains_unsafe_components(raw_path) {
                    return Err(io::Error::other(format!(
                        "7Z archive contains an unsafe entry path: {}",
                        entry.name()
                    ))
                    .into());
                }

                let safe_path = sanitize_relative_path(raw_path);
                if safe_path.as_os_str().is_empty() || plan.should_skip(&safe_path) {
                    return Ok(true);
                }

                let destination = resolve_output_path(&safe_path, options, plan)
                    .map_err(|error| io::Error::other(error.to_string()))?;

                if entry.is_directory() {
                    ensure_directory_cached(&destination, &mut report, &mut known_dirs)
                        .map_err(|error| io::Error::other(error.to_string()))?;
                    return Ok(true);
                }

                if let Some(parent) = destination.parent() {
                    ensure_directory_cached(parent, &mut report, &mut known_dirs)
                        .map_err(|error| io::Error::other(error.to_string()))?;
                }

                let can_pipeline = entry.size <= SEVENZ_PIPELINE_INLINE_MAX_BYTES
                    && !destination.exists()
                    && seen_destinations.insert(destination.clone());

                if can_pipeline {
                    let expected = entry.size as usize;
                    let mut buf = recycled_bufs
                        .lock()
                        .ok()
                        .and_then(|mut pool| pool.pop())
                        .unwrap_or_default();
                    buf.clear();
                    if buf.capacity() < expected {
                        buf.reserve(expected);
                    }
                    reader.write_rest(&mut buf).map_err(|e| {
                        io::Error::other(format!(
                            "Failed to extract {}: {e}",
                            destination.display()
                        ))
                    })?;

                    let (lock, cvar) = &*queue;
                    let mut guard = lock
                        .lock()
                        .map_err(|_| io::Error::other("7Z I/O lock poisoned"))?;
                    while guard.jobs.len() >= max_queued && !guard.closed {
                        if should_cancel() || cancel_flag.load(Ordering::Relaxed) {
                            cancel_flag.store(true, Ordering::Relaxed);
                            return Err(io::Error::new(
                                io::ErrorKind::Interrupted,
                                "Operation canceled",
                            )
                            .into());
                        }
                        let (next_g, _) = cvar
                            .wait_timeout(guard, Duration::from_millis(12))
                            .map_err(|_| io::Error::other("7Z I/O wait poisoned"))?;
                        guard = next_g;
                    }
                    if cancel_flag.load(Ordering::Relaxed) || guard.closed {
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "Operation canceled",
                        )
                        .into());
                    }
                    guard.inflight += 1;
                    guard.jobs.push_back(SevenZWriteJob {
                        destination,
                        data: buf,
                    });
                    cvar.notify_one();
                } else {
                    {
                        let (lock, cvar) = &*queue;
                        let mut guard = lock
                            .lock()
                            .map_err(|_| io::Error::other("7Z I/O lock poisoned"))?;
                        while guard.inflight > 0 {
                            let delta = progress_acc.swap(0, Ordering::Relaxed);
                            if delta > 0 {
                                progress(delta);
                            }
                            if should_cancel() {
                                cancel_flag.store(true, Ordering::Relaxed);
                                guard.jobs.clear();
                                guard.closed = true;
                                cvar.notify_all();
                                return Err(io::Error::new(
                                    io::ErrorKind::Interrupted,
                                    "Operation canceled",
                                )
                                .into());
                            }
                            if cancel_flag.load(Ordering::Relaxed) {
                                guard.jobs.clear();
                                guard.closed = true;
                                cvar.notify_all();
                                break;
                            }
                            let (next_g, _) =
                                cvar.wait_timeout(guard, Duration::from_millis(12))
                                    .map_err(|_| io::Error::other("7Z I/O wait poisoned"))?;
                            guard = next_g;
                        }
                    }
                    seen_destinations.insert(destination.clone());
                    if !prepare_output_file_cached(
                        &destination,
                        options.overwrite_mode,
                        &mut report,
                        &mut known_dirs,
                    )
                    .map_err(|error| io::Error::other(error.to_string()))?
                    {
                        return Ok(true);
                    }
                    extract_stream_to_destination(
                        reader,
                        &destination,
                        &mut report,
                        progress,
                        should_cancel,
                        options.scan_files,
                        Some(entry.size),
                    )
                    .map_err(|error| io::Error::other(error.to_string()))?;
                }

                Ok(true)
            })
            .map_err(|error| map_sevenz_password_error(path, error, "extract"));

        {
            let (lock, cvar) = &*queue;
            if let Ok(mut guard) = lock.lock() {
                if read_res.is_err() {
                    cancel_flag.store(true, Ordering::Relaxed);
                    guard.jobs.clear();
                }
                guard.closed = true;
                cvar.notify_all();
            }
        }
        for handle in handles {
            let _ = handle.join();
        }

        let delta = progress_acc.swap(0, Ordering::Relaxed);
        if delta > 0 {
            progress(delta);
        }

        if let Ok(mut slot) = first_error.lock()
            && let Some(err_msg) = slot.take()
        {
            bail!("{err_msg}");
        }
        read_res
    });

    scope_res?;
    report.files_written += files_written_acc.load(Ordering::Relaxed) as usize;
    Ok(report)
}

fn effective_lzma_dict_size(target_dict: u32, input_bytes: u64) -> u32 {
    #[cfg(target_pointer_width = "32")]
    let target_dict = target_dict.min(16 * 1024 * 1024);
    if input_bytes == 0 || input_bytes >= u64::from(target_dict) {
        return target_dict;
    }
    let rounded = (input_bytes as u32).next_power_of_two();
    rounded.clamp(64 * 1024, target_dict)
}

fn xz_turbo_profile(level: CompressionLevel) -> (u32, u32, u64, usize) {
    match level {
        CompressionLevel::Fastest => (1, 1 * 1024 * 1024, 4 * 1024 * 1024, 16),
        CompressionLevel::Fast => (3, 4 * 1024 * 1024, 16 * 1024 * 1024, 12),
        CompressionLevel::Normal => (6, 16 * 1024 * 1024, 48 * 1024 * 1024, 8),
        CompressionLevel::Maximum => (7, 32 * 1024 * 1024, 96 * 1024 * 1024, 4),
        CompressionLevel::Ultra => (9, 64 * 1024 * 1024, 192 * 1024 * 1024, 2),
    }
}

const XZ_FILTER_BCJ_X86: u64 = 0x04;
const XZ_FILTER_BCJ_ARM64: u64 = 0x0A;
const XZ_FILTER_BCJ_RISCV: u64 = 0x0B;

fn detect_xz_filters_for_file(
    path: &Path,
    input_len: u64,
    modern_7z: bool,
) -> Vec<TurboXzFilterFlags> {
    if input_len < 16 * 1024 {
        return Vec::new();
    }
    match detect_executable_filter(path) {
        Some(SevenZExecutableFilter::X86) => TurboXzFilterFlags::new(XZ_FILTER_BCJ_X86, &[])
            .into_iter()
            .collect(),
        Some(SevenZExecutableFilter::Arm64) if modern_7z => {
            TurboXzFilterFlags::new(XZ_FILTER_BCJ_ARM64, &[])
                .into_iter()
                .collect()
        }
        Some(SevenZExecutableFilter::RiscV) if modern_7z => {
            TurboXzFilterFlags::new(XZ_FILTER_BCJ_RISCV, &[])
                .into_iter()
                .collect()
        }
        Some(_) => Vec::new(),
        None => {
            if let Some(dist) = detect_delta_distance(path)
                && (1..=256).contains(&dist)
            {
                return TurboXzFilterFlags::new(TURBO_XZ_FILTER_DELTA, &[(dist - 1) as u8])
                    .into_iter()
                    .collect();
            }
            Vec::new()
        }
    }
}

fn create_xz_encoder<W: Write>(
    writer: W,
    options: &CompressionOptions,
    estimated_bytes: Option<u64>,
    filters: &[TurboXzFilterFlags],
) -> Result<TurboXzWriter<W>> {
    let (sdk_level, target_dict, block_size, max_block_threads) = xz_turbo_profile(options.level);
    let dict_size = match estimated_bytes {
        Some(est) if est > 0 => effective_lzma_dict_size(target_dict, est),
        _ => target_dict,
    };
    let requested = options.thread_count.max(1) as usize;
    let block_threads = if requested <= 1 || estimated_bytes.is_some_and(|b| b <= block_size) {
        1
    } else if let Some(sz) = estimated_bytes {
        (ceil_div_u64(sz.max(1), block_size) as usize).clamp(1, requested.min(max_block_threads))
    } else {
        requested.min(max_block_threads)
    };
    let inner_threads: u32 = if requested > 1 && block_threads.saturating_mul(2) <= requested {
        2
    } else {
        1
    };
    let props = LzmaEncProps::new()
        .with_level(sdk_level)
        .with_dict_size(dict_size)
        .with_num_threads(inner_threads);
    let mut encoder = TurboXzWriter::new(writer, &props)
        .map_err(|e| anyhow!("Failed to initialize XZ compression: {e:?}"))?;
    encoder
        .set_check(TurboXzCheck::Crc64)
        .map_err(|e| anyhow!("Failed to configure XZ CRC64 check: {e:?}"))?;
    if !filters.is_empty() {
        encoder
            .set_filters(filters)
            .map_err(|e| anyhow!("Failed to configure XZ filters: {e:?}"))?;
    }
    if block_threads > 1 {
        encoder.set_block_size(block_size);
        encoder.set_threads(block_threads);
    }
    Ok(encoder)
}

fn create_zstd_encoder<W: Write>(
    writer: W,
    options: &CompressionOptions,
    pledged_src_size: Option<u64>,
    enable_ldm: bool,
    dict: Option<&[u8]>,
) -> Result<ZstdEncoder<'static, W>> {
    let level = options.level.zstd_level() as i32;
    let thread_count = options.thread_count.max(1);
    let mut encoder = match dict {
        Some(d) => ZstdEncoder::with_dictionary(writer, level, d)
            .with_context(|| "Failed to initialize Zstd dictionary compression")?,
        None => ZstdEncoder::new(writer, level)
            .with_context(|| "Failed to initialize Zstd compression")?,
    };
    if thread_count > 1 {
        encoder
            .multithread(thread_count)
            .with_context(|| format!("Failed to enable {thread_count} threads for Zstd"))?;
    }
    if let Some(size) = pledged_src_size {
        let _ = encoder.set_pledged_src_size(Some(size));
    }
    if enable_ldm {
        let _ = encoder.long_distance_matching(true);
    }
    if level >= 19 {
        let _ = encoder.window_log(27);
    }
    Ok(encoder)
}

fn estimate_total_source_bytes_capped(sources: &[PathBuf], limit: u64) -> u64 {
    let mut total = 0u64;
    for s in sources {
        if let Ok(sz) = estimate_dir_size_capped(s, limit.saturating_sub(total)) {
            total = total.saturating_add(sz);
            if total >= limit {
                return limit;
            }
        }
    }
    total
}

fn should_cluster_tar(level: CompressionLevel) -> bool {
    matches!(
        level,
        CompressionLevel::Normal | CompressionLevel::Maximum | CompressionLevel::Ultra
    )
}

fn create_tar_zst_archive<F>(
    output_file: File,
    sources: &[PathBuf],
    report: &mut CompressionReport,
    options: &CompressionOptions,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    F: FnMut(u64),
{
    let dict = codecs::zstd_dict::load_optional_zstd_dict(options.zstd_dict.as_deref())?;
    let cluster = should_cluster_tar(options.level);
    let zstd_level = options.level.zstd_level();
    if options.thread_count > 1 && zstd_level <= 9 {
        let encoder = ParallelZstdWriter::new_with_dict(
            BufWriter::with_capacity(2 * 1024 * 1024, output_file),
            zstd_level as i32,
            options.thread_count as usize,
            dict,
        )?;
        let mut builder = TarBuilder::new(encoder);
        let mut seen_entries = HashSet::new();
        if cluster {
            add_sources_to_tar_clustered(
                &mut builder,
                sources,
                report,
                &mut seen_entries,
                excluded_paths,
                excluded_outputs,
                progress,
                should_cancel,
            )?;
        } else {
            add_sources_to_tar(
                &mut builder,
                sources,
                report,
                &mut seen_entries,
                excluded_paths,
                excluded_outputs,
                progress,
                should_cancel,
            )?;
        }
        builder
            .finish()
            .with_context(|| "Failed to finalize tar.zst archive")?;
        let mut buffered = builder
            .into_inner()
            .with_context(|| "Failed to finalize tar.zst archive")?
            .finish()
            .with_context(|| "Failed to finish parallel zstd stream")?;
        buffered
            .flush()
            .with_context(|| "Failed to flush tar.zst output")?;
        return Ok(());
    }

    let estimated_bytes = estimate_total_source_bytes_capped(sources, 16 * 1024 * 1024);
    let encoder = create_zstd_encoder(
        BufWriter::with_capacity(2 * 1024 * 1024, output_file),
        options,
        None,
        estimated_bytes >= 8 * 1024 * 1024,
        dict.as_deref().map(|v| v.as_slice()),
    )?;
    let mut builder = TarBuilder::new(encoder);
    let mut seen_entries = HashSet::new();
    if cluster {
        add_sources_to_tar_clustered(
            &mut builder,
            sources,
            report,
            &mut seen_entries,
            excluded_paths,
            excluded_outputs,
            progress,
            should_cancel,
        )?;
    } else {
        add_sources_to_tar(
            &mut builder,
            sources,
            report,
            &mut seen_entries,
            excluded_paths,
            excluded_outputs,
            progress,
            should_cancel,
        )?;
    }
    builder
        .finish()
        .with_context(|| "Failed to finalize tar.zst archive")?;
    let mut buffered = builder
        .into_inner()
        .with_context(|| "Failed to finalize tar.zst archive")?
        .finish()
        .with_context(|| "Failed to finish zstd stream")?;
    buffered
        .flush()
        .with_context(|| "Failed to flush tar.zst output")?;
    Ok(())
}

fn create_tar_lz4_archive<F>(
    output_file: File,
    sources: &[PathBuf],
    report: &mut CompressionReport,
    options: &CompressionOptions,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    F: FnMut(u64),
{
    let encoder = ParallelLz4Writer::new_with_level(
        BufWriter::with_capacity(2 * 1024 * 1024, output_file),
        options.thread_count.max(1) as usize,
        options.level.lz4_level(),
    )?;
    let mut builder = TarBuilder::new(encoder);
    let mut seen_entries = HashSet::new();
    add_sources_to_tar(
        &mut builder,
        sources,
        report,
        &mut seen_entries,
        excluded_paths,
        excluded_outputs,
        progress,
        should_cancel,
    )?;
    builder
        .finish()
        .with_context(|| "Failed to finalize tar.lz4 archive")?;
    let mut buffered = builder
        .into_inner()
        .with_context(|| "Failed to finalize tar.lz4 archive")?
        .finish()
        .with_context(|| "Failed to finish parallel lz4 frame")?;
    buffered
        .flush()
        .with_context(|| "Failed to flush tar.lz4 output")?;
    Ok(())
}

const SEVENZ_SOLID_BLOCK_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const ZIP_PROGRESS_EMIT_BYTES: u64 = 1024 * 1024;
const ZIP_PARALLEL_DEFLATE_MIN_FILE_BYTES: u64 = 8 * 1024 * 1024;
const ZIP_PARALLEL_DEFLATE_MIN_CHUNK_BYTES: u64 = 4 * 1024 * 1024;
const ZIP_PARALLEL_DEFLATE_MAX_CHUNK_BYTES: u64 = 8 * 1024 * 1024;
const ZIP_PARALLEL_DEFLATE_WINDOW_BYTES: u64 = 32 * 1024;
const ZIP_PARALLEL_DEFLATE_OUTPUT_BUFFER_BYTES: usize = 512 * 1024;
const ZIP_PARALLEL_DIRECT_DEFLATE_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const ZIP_PARALLEL_DIRECT_DEFLATE_MAX_INFLIGHT_INPUT_BYTES: u64 = 1024 * 1024 * 1024;
const ZIP_PARALLEL_DIRECT_MIXED_MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const ZIP_PARALLEL_DIRECT_MIXED_MAX_FILE_COUNT: usize = 16_384;
const ZIP_LOCAL_FILE_HEADER_SIGNATURE: u32 = 0x0403_4B50;
const ZIP_CENTRAL_DIRECTORY_HEADER_SIGNATURE: u32 = 0x0201_4B50;
const ZIP_END_OF_CENTRAL_DIRECTORY_SIGNATURE: u32 = 0x0605_4B50;
const ZIP64_END_OF_CENTRAL_DIRECTORY_SIGNATURE: u32 = 0x0606_4B50;
const ZIP64_END_OF_CENTRAL_DIRECTORY_LOCATOR_SIGNATURE: u32 = 0x0706_4B50;
const ZIP_UTF8_GENERAL_PURPOSE_FLAG: u16 = 1 << 11;
const ZIP_STORED_METHOD_ID: u16 = 0;
const ZIP_DEFLATE_METHOD_ID: u16 = 8;
const ZIP_BZIP2_METHOD_ID: u16 = 12;
const ZIP_ZSTD_METHOD_ID: u16 = 93;
const ZIP_XZ_METHOD_ID: u16 = 95;
const ZIP64_U32_MAX: u64 = u32::MAX as u64;
const ZIP_REGULAR_FILE_UNIX_MODE: u32 = 0o100644;
const ZIP_DIRECTORY_UNIX_MODE: u32 = 0o040755;
const ZIP_DIRECTORY_DOS_ATTRIBUTE: u32 = 0x10;

#[derive(Debug, Clone)]
struct PreparedZipDirectory {
    archive_path: String,
}

#[derive(Debug, Clone)]
struct PreparedZipFile {
    source_path: PathBuf,
    archive_path: String,
    archive_index: usize,
    input_len: u64,
    zip_method: ZipCompressionMethod,
}

#[derive(Debug, Clone)]
struct ZipWorkerChunk {
    files: Vec<PreparedZipFile>,
    total_bytes: u64,
}

#[derive(Debug, Clone, Copy)]
struct ParallelDeflateChunkSpec {
    index: usize,
    offset: u64,
    input_len: u64,
    is_last: bool,
}

#[derive(Debug)]
struct ParallelDeflateChunkOutput {
    index: usize,
    compressed: Vec<u8>,
    crc: Crc32Hasher,
}

#[derive(Debug)]
enum ParallelDeflateWorkerMessage {
    Progress(u64),
    Chunk(Result<ParallelDeflateChunkOutput>),
}

#[derive(Debug, Clone, Copy)]
struct SingleEntryZipHeaderLayout {
    version_needed: u16,
    version_made_by: u16,
    general_purpose_flag: u16,
    method: u16,
    last_mod_time: u16,
    last_mod_date: u16,
    use_zip64: bool,
}

#[derive(Debug, Clone)]
struct ManualZipCentralDirectoryEntry {
    header_layout: SingleEntryZipHeaderLayout,
    entry_name: Vec<u8>,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    external_attributes: u32,
    chunk_index: Option<ZipChunkIndex>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParallelDeflateEntryOutput {
    crc32: u32,
    compressed_size: u64,
    chunk_index: Option<ZipChunkIndex>,
}

#[derive(Debug)]
struct ParallelZipFileEntryOutput {
    archive_index: usize,
    header_layout: SingleEntryZipHeaderLayout,
    entry_name: Vec<u8>,
    compressed: Vec<u8>,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    external_attributes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ZipParallelPlan {
    worker_count: usize,
    task_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZipCompressionStrategy {
    DirectSerial,
    ParallelWorkers(ZipParallelPlan),
}

#[derive(Debug)]
struct ZipWorkerTask {
    worker_path: PathBuf,
    chunk: ZipWorkerChunk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SevenZCompressionStrategy {
    SolidLzma2,
    SolidBcj2Lzma2,
    SolidBcjArm64Lzma2,
    SolidBcjRiscvLzma2,
    SolidDeltaLzma2(u32),
    SolidPpmd,
    Copy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SevenZExecutableFilter {
    X86,
    Arm64,
    RiscV,
}

#[derive(Debug, Clone)]
struct PreparedSevenZDirectory {
    archive_path: String,
    metadata: fs::Metadata,
}

#[derive(Debug, Clone)]
struct PreparedSevenZFile {
    source_path: PathBuf,
    archive_path: String,
    input_len: u64,
    metadata: fs::Metadata,
    strategy: SevenZCompressionStrategy,
}

#[derive(Debug, Clone)]
enum PreparedSevenZEntry {
    Directory(PreparedSevenZDirectory),
    File(PreparedSevenZFile),
}

struct SharedProgressContext<'a, F, C> {
    progress: &'a mut F,
    should_cancel: &'a mut C,
}

struct SevenZProgressFileReader<'a, F, C> {
    path: PathBuf,
    reader: Option<File>,
    finished: bool,
    shared_context: Rc<RefCell<SharedProgressContext<'a, F, C>>>,
}

impl<'a, F, C> SevenZProgressFileReader<'a, F, C> {
    fn new(path: PathBuf, shared_context: Rc<RefCell<SharedProgressContext<'a, F, C>>>) -> Self {
        Self {
            path,
            reader: None,
            finished: false,
            shared_context,
        }
    }
}

impl<F, C> Read for SevenZProgressFileReader<'_, F, C>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.finished {
            return Ok(0);
        }

        {
            let mut context = self.shared_context.borrow_mut();
            if (context.should_cancel)() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Operation canceled",
                ));
            }
        }

        if self.reader.is_none() {
            self.reader = Some(native::open_file_sequential(&self.path)?);
        }

        let bytes_read = self.reader.as_mut().unwrap().read(buf)?;
        if bytes_read == 0 {
            self.finished = true;
            self.reader = None;
            return Ok(0);
        }

        let mut context = self.shared_context.borrow_mut();
        (context.progress)(bytes_read as u64);
        Ok(bytes_read)
    }
}

fn create_sevenz_archive<F>(
    output_file: File,
    sources: &[PathBuf],
    report: &mut CompressionReport,
    options: &CompressionOptions,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    F: FnMut(u64),
{
    let mut writer = SevenZWriter::new(output_file).context("Failed to initialize 7Z writer")?;
    writer.set_encrypt_header(options.encrypt_file_names && options.password().is_some());
    let allow_filters = options.password().is_none();
    let copy_methods = sevenz_copy_methods(options);

    let mut prepared_entries = Vec::new();
    let mut seen_entries = HashSet::new();

    for source in sources {
        ensure_not_canceled(should_cancel)?;
        if !source.exists() {
            bail!("Compression source not found: {}", source.display());
        }

        let root_name = source
            .file_name()
            .ok_or_else(|| anyhow!("Failed to derive an archive name from {}", source.display()))?;
        let source_canonical = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
        collect_sevenz_entries_with_canonical(
            source,
            &source_canonical,
            None,
            &PathBuf::from(root_name),
            &mut prepared_entries,
            &mut seen_entries,
            excluded_paths,
            excluded_outputs,
            allow_filters,
            options.level,
            options.modern_7z,
            should_cancel,
        )?;
    }

    let mut dirs = Vec::new();
    let mut solid_lzma2 = Vec::new();
    let mut solid_bcj2 = Vec::new();
    let mut solid_bcj_arm64 = Vec::new();
    let mut solid_bcj_riscv = Vec::new();
    let mut solid_delta: BTreeMap<u32, Vec<PreparedSevenZFile>> = BTreeMap::new();
    let mut solid_ppmd = Vec::new();
    let mut copy_files = Vec::new();

    for entry in prepared_entries {
        match entry {
            PreparedSevenZEntry::Directory(dir) => dirs.push(dir),
            PreparedSevenZEntry::File(file) => match file.strategy {
                SevenZCompressionStrategy::SolidLzma2 => solid_lzma2.push(file),
                SevenZCompressionStrategy::SolidBcj2Lzma2 => solid_bcj2.push(file),
                SevenZCompressionStrategy::SolidBcjArm64Lzma2 => solid_bcj_arm64.push(file),
                SevenZCompressionStrategy::SolidBcjRiscvLzma2 => solid_bcj_riscv.push(file),
                SevenZCompressionStrategy::SolidDeltaLzma2(dist) => {
                    solid_delta.entry(dist).or_default().push(file);
                }
                SevenZCompressionStrategy::SolidPpmd => solid_ppmd.push(file),
                SevenZCompressionStrategy::Copy => copy_files.push(file),
            },
        }
    }

    dirs.sort_by(|a, b| a.archive_path.cmp(&b.archive_path));

    let shared_context = Rc::new(RefCell::new(SharedProgressContext {
        progress,
        should_cancel,
    }));

    for directory in dirs {
        ensure_not_canceled_shared(&shared_context)?;
        writer
            .push_archive_entry::<&[u8]>(
                SevenZArchiveEntry::from_metadata(&directory.metadata, directory.archive_path),
                None,
            )
            .context("Failed to add directory to 7Z archive")?;
        report.directories_added += 1;
    }

    let use_simhash = options.level != CompressionLevel::Fastest;
    let solid_dict_bytes = u64::from(options.level.sevenz_dictionary_size());

    if !solid_lzma2.is_empty() {
        solid_lzma2.sort_by_cached_key(|f| solid_sort_key(&f.archive_path));
        if use_simhash {
            crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
                &mut solid_lzma2,
                solid_dict_bytes,
                |f| f.source_path.as_path(),
                |f| f.input_len,
            );
        }
        let total_bytes: u64 = solid_lzma2
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.input_len));
        let methods = sevenz_lzma2_methods(options, total_bytes);
        write_sevenz_solid_bucket(
            &mut writer,
            solid_lzma2,
            &methods,
            Rc::clone(&shared_context),
            report,
        )?;
    }

    if !solid_bcj2.is_empty() {
        solid_bcj2.sort_by_cached_key(|f| solid_sort_key(&f.archive_path));
        if use_simhash {
            crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
                &mut solid_bcj2,
                solid_dict_bytes,
                |f| f.source_path.as_path(),
                |f| f.input_len,
            );
        }
        let total_bytes: u64 = solid_bcj2
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.input_len));
        let methods = sevenz_bcj2_lzma2_methods(options, total_bytes);
        write_sevenz_solid_bucket(
            &mut writer,
            solid_bcj2,
            &methods,
            Rc::clone(&shared_context),
            report,
        )?;
    }

    if !solid_bcj_arm64.is_empty() {
        solid_bcj_arm64.sort_by_cached_key(|f| solid_sort_key(&f.archive_path));
        if use_simhash {
            crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
                &mut solid_bcj_arm64,
                solid_dict_bytes,
                |f| f.source_path.as_path(),
                |f| f.input_len,
            );
        }
        let total_bytes: u64 = solid_bcj_arm64
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.input_len));
        let methods = sevenz_bcj_arm64_lzma2_methods(options, total_bytes);
        write_sevenz_solid_bucket(
            &mut writer,
            solid_bcj_arm64,
            &methods,
            Rc::clone(&shared_context),
            report,
        )?;
    }

    if !solid_bcj_riscv.is_empty() {
        solid_bcj_riscv.sort_by_cached_key(|f| solid_sort_key(&f.archive_path));
        if use_simhash {
            crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
                &mut solid_bcj_riscv,
                solid_dict_bytes,
                |f| f.source_path.as_path(),
                |f| f.input_len,
            );
        }
        let total_bytes: u64 = solid_bcj_riscv
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.input_len));
        let methods = sevenz_bcj_riscv_lzma2_methods(options, total_bytes);
        write_sevenz_solid_bucket(
            &mut writer,
            solid_bcj_riscv,
            &methods,
            Rc::clone(&shared_context),
            report,
        )?;
    }

    for (dist, mut delta_files) in solid_delta {
        delta_files.sort_by_cached_key(|f| solid_sort_key(&f.archive_path));
        if use_simhash {
            crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
                &mut delta_files,
                solid_dict_bytes,
                |f| f.source_path.as_path(),
                |f| f.input_len,
            );
        }
        let total_bytes: u64 = delta_files
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.input_len));
        let methods = sevenz_delta_lzma2_methods(options, total_bytes, dist);
        write_sevenz_solid_bucket(
            &mut writer,
            delta_files,
            &methods,
            Rc::clone(&shared_context),
            report,
        )?;
    }

    if !solid_ppmd.is_empty() {
        solid_ppmd.sort_by_cached_key(|f| solid_sort_key(&f.archive_path));
        if use_simhash {
            crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
                &mut solid_ppmd,
                solid_dict_bytes,
                |f| f.source_path.as_path(),
                |f| f.input_len,
            );
        }
        let total_bytes: u64 = solid_ppmd
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.input_len));
        let methods = sevenz_ppmd_methods(total_bytes);
        write_sevenz_solid_bucket(
            &mut writer,
            solid_ppmd,
            &methods,
            Rc::clone(&shared_context),
            report,
        )?;
    }

    for file in copy_files {
        ensure_not_canceled_shared(&shared_context)?;
        push_sevenz_non_solid_file(
            &mut writer,
            file,
            &copy_methods,
            Rc::clone(&shared_context),
            report,
        )?;
    }

    writer
        .finish()
        .context("Failed to finalize 7Z archive output")?;
    Ok(())
}

fn solid_sort_key(archive_path: &str) -> (String, String, String) {
    let lower_path = archive_path.to_ascii_lowercase();
    let filename = lower_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&lower_path)
        .to_string();
    let ext = filename
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_string())
        .unwrap_or_default();
    (ext, filename, lower_path)
}

#[cfg(test)]
pub(crate) fn compute_content_simhash(path: &Path, file_len: u64) -> Option<u64> {
    crate::archive::codecs::solid_cluster::compute_content_simhash(path, file_len)
}

#[cfg(test)]
fn cluster_files_by_simhash_slice<T, P, L>(slice: &mut [T], path_of: P, len_of: L)
where
    T: Sync,
    P: Fn(&T) -> &Path + Sync,
    L: Fn(&T) -> u64 + Sync,
{
    crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
        slice,
        16 * 1024 * 1024,
        path_of,
        len_of,
    );
}

fn write_sevenz_solid_bucket<'a, F, C>(
    writer: &mut SevenZWriter<File>,
    files: Vec<PreparedSevenZFile>,
    methods: &[SevenZEncoderConfiguration],
    shared_context: Rc<RefCell<SharedProgressContext<'a, F, C>>>,
    report: &mut CompressionReport,
) -> Result<()>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    let mut solid_entries = Vec::new();
    let mut solid_readers = Vec::new();
    let mut solid_batch_bytes = 0u64;

    for file in files {
        ensure_not_canceled_shared(&shared_context)?;
        if file.input_len >= SEVENZ_SOLID_BLOCK_MAX_BYTES {
            flush_sevenz_solid_batch(
                writer,
                &mut solid_entries,
                &mut solid_readers,
                &mut solid_batch_bytes,
                methods,
            )?;
            push_sevenz_non_solid_file(writer, file, methods, Rc::clone(&shared_context), report)?;
            continue;
        }

        if solid_batch_bytes.saturating_add(file.input_len) > SEVENZ_SOLID_BLOCK_MAX_BYTES
            && !solid_entries.is_empty()
        {
            flush_sevenz_solid_batch(
                writer,
                &mut solid_entries,
                &mut solid_readers,
                &mut solid_batch_bytes,
                methods,
            )?;
        }

        report.files_added += 1;
        report.input_bytes += file.input_len;
        solid_batch_bytes = solid_batch_bytes.saturating_add(file.input_len);
        solid_entries.push(SevenZArchiveEntry::from_metadata(
            &file.metadata,
            file.archive_path,
        ));
        solid_readers.push(SevenZSourceReader::from(SevenZProgressFileReader::new(
            file.source_path,
            Rc::clone(&shared_context),
        )));
    }

    flush_sevenz_solid_batch(
        writer,
        &mut solid_entries,
        &mut solid_readers,
        &mut solid_batch_bytes,
        methods,
    )
}

fn sevenz_effective_threads(requested_threads: u32, batch_bytes: u64, chunk_size: u64) -> u32 {
    if requested_threads <= 1 || batch_bytes <= 2 * 1024 * 1024 {
        return 1;
    }
    if batch_bytes <= chunk_size {
        return requested_threads.min(2);
    }
    let needed_blocks = ceil_div_u64(batch_bytes, chunk_size.max(1)) as u32;
    needed_blocks.saturating_mul(2).clamp(2, requested_threads)
}

fn build_sevenz_lzma2_options(
    options: &CompressionOptions,
    batch_bytes: u64,
) -> SevenZLzma2Options {
    let mut target_dict = options.level.sevenz_dictionary_size();
    #[cfg(not(target_pointer_width = "32"))]
    if options.modern_7z && options.level == CompressionLevel::Ultra {
        target_dict = 128 * 1024 * 1024;
    }
    let dict_size = effective_lzma_dict_size(target_dict, batch_bytes);
    let chunk_size = (dict_size as u64).saturating_mul(4);
    let effective_threads = sevenz_effective_threads(options.thread_count, batch_bytes, chunk_size);
    let mut lzma2_options = if effective_threads > 1 {
        SevenZLzma2Options::from_level_mt(
            options.level.sevenz_level(),
            effective_threads,
            chunk_size,
        )
    } else {
        SevenZLzma2Options::from_level(options.level.sevenz_level())
    };
    lzma2_options.set_dictionary_size(dict_size);
    lzma2_options
}

fn sevenz_lzma2_methods(
    options: &CompressionOptions,
    batch_bytes: u64,
) -> Vec<SevenZEncoderConfiguration> {
    let lzma2_options = build_sevenz_lzma2_options(options, batch_bytes);
    let mut methods = vec![lzma2_options.into()];
    if let Some(password) = options.password() {
        methods.insert(
            0,
            SevenZAesEncoderOptions::new(SevenZPassword::new(password)).into(),
        );
    }
    methods
}

fn sevenz_bcj2_lzma2_methods(
    options: &CompressionOptions,
    batch_bytes: u64,
) -> Vec<SevenZEncoderConfiguration> {
    let lzma2_options = build_sevenz_lzma2_options(options, batch_bytes);
    vec![
        lzma2_options.into(),
        SevenZEncoderMethod::BCJ2_FILTER.into(),
    ]
}

fn sevenz_bcj_arm64_lzma2_methods(
    options: &CompressionOptions,
    batch_bytes: u64,
) -> Vec<SevenZEncoderConfiguration> {
    let lzma2_options = build_sevenz_lzma2_options(options, batch_bytes);
    vec![
        lzma2_options.into(),
        SevenZEncoderMethod::BCJ_ARM64_FILTER.into(),
    ]
}

fn sevenz_bcj_riscv_lzma2_methods(
    options: &CompressionOptions,
    batch_bytes: u64,
) -> Vec<SevenZEncoderConfiguration> {
    let lzma2_options = build_sevenz_lzma2_options(options, batch_bytes);
    vec![
        lzma2_options.into(),
        SevenZEncoderMethod::BCJ_RISCV_FILTER.into(),
    ]
}

fn sevenz_delta_lzma2_methods(
    options: &CompressionOptions,
    batch_bytes: u64,
    distance: u32,
) -> Vec<SevenZEncoderConfiguration> {
    let lzma2_options = build_sevenz_lzma2_options(options, batch_bytes);
    vec![
        lzma2_options.into(),
        SevenZDeltaOptions::from_distance(distance).into(),
    ]
}

fn sevenz_ppmd_methods(batch_bytes: u64) -> Vec<SevenZEncoderConfiguration> {
    let clamped = batch_bytes.clamp(4 * 1024 * 1024, 64 * 1024 * 1024) as u32;
    let mem = clamped.next_power_of_two().min(64 * 1024 * 1024);
    vec![SevenZPpmdOptions::from_order_memory_size(8, mem).into()]
}

pub(crate) fn detect_executable_filter(path: &Path) -> Option<SevenZExecutableFilter> {
    let file_name = path
        .file_name()
        .and_then(|v| v.to_str())
        .map(|v| v.to_ascii_lowercase())?;
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_default();

    let is_exec_candidate = matches!(
        ext.as_str(),
        "exe" | "dll" | "sys" | "ocx" | "pyd" | "efi" | "so" | "dylib" | "node"
    ) || file_name.contains(".so.");
    if !is_exec_candidate {
        return None;
    }

    let mut file = File::open(path).ok()?;
    let mut header = [0u8; 512];
    let n = file.read(&mut header).ok()?;
    let buf = &header[..n];

    // ELF: \x7FELF
    if buf.len() >= 20 && &buf[0..4] == b"\x7FELF" {
        let e_machine = match buf[5] {
            1 => u16::from_le_bytes([buf[18], buf[19]]),
            2 => u16::from_be_bytes([buf[18], buf[19]]),
            _ => return None,
        };
        return match e_machine {
            3 | 62 => Some(SevenZExecutableFilter::X86),
            183 => Some(SevenZExecutableFilter::Arm64),
            243 => Some(SevenZExecutableFilter::RiscV),
            _ => None,
        };
    }

    // PE: "MZ" -> e_lfanew -> "PE\0\0" + Machine
    if buf.len() >= 64 && &buf[0..2] == b"MZ" {
        let lfanew = u32::from_le_bytes([buf[60], buf[61], buf[62], buf[63]]) as usize;
        if lfanew >= 64 && lfanew <= 65536 {
            let mut pe_bytes = [0u8; 6];
            if lfanew + 6 <= buf.len() {
                pe_bytes.copy_from_slice(&buf[lfanew..lfanew + 6]);
            } else if file.seek(SeekFrom::Start(lfanew as u64)).is_ok()
                && file.read_exact(&mut pe_bytes).is_ok()
            {
            } else {
                return None;
            }
            if &pe_bytes[0..4] == b"PE\0\0" {
                let machine = u16::from_le_bytes([pe_bytes[4], pe_bytes[5]]);
                return match machine {
                    0x014C | 0x8664 => Some(SevenZExecutableFilter::X86),
                    0xAA64 | 0xA641 => Some(SevenZExecutableFilter::Arm64),
                    _ => None,
                };
            }
        }
        return None;
    }

    // Mach-O: 32/64 BE & LE; Fat/Universal (0xCAFEBABE / 0xBEBAFECA) returns None
    if buf.len() >= 8 {
        let cputype = match &buf[0..4] {
            [0xFE, 0xED, 0xFA, 0xCE] | [0xFE, 0xED, 0xFA, 0xCF] => {
                u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]])
            }
            [0xCE, 0xFA, 0xED, 0xFE] | [0xCF, 0xFA, 0xED, 0xFE] => {
                u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]])
            }
            _ => return None,
        };
        return match cputype {
            7 | 0x0100_0007 => Some(SevenZExecutableFilter::X86),
            0x0100_000C => Some(SevenZExecutableFilter::Arm64),
            _ => None,
        };
    }

    None
}

fn shannon_entropy_256(counts: &[u32; 256], total: usize) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let inv = 1.0 / (total as f64);
    let mut h = 0.0f64;
    for &c in counts {
        if c > 0 {
            let p = (c as f64) * inv;
            h -= p * p.log2();
        }
    }
    h
}

pub(crate) fn detect_delta_distance(path: &Path) -> Option<u32> {
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "wav" => {
            let mut file = File::open(path).ok()?;
            let mut buf = [0u8; 64];
            let n = file.read(&mut buf).ok()?;
            let hdr = &buf[..n];
            if hdr.len() < 12 || &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WAVE" {
                return None;
            }
            let mut pos = 12usize;
            while pos + 8 <= hdr.len() {
                let chunk_id = &hdr[pos..pos + 4];
                let chunk_size =
                    u32::from_le_bytes([hdr[pos + 4], hdr[pos + 5], hdr[pos + 6], hdr[pos + 7]])
                        as usize;
                let data_start = pos + 8;
                if chunk_id == b"fmt " {
                    if data_start + 14 > hdr.len() {
                        return None;
                    }
                    let audio_format = u16::from_le_bytes([hdr[data_start], hdr[data_start + 1]]);
                    let block_align =
                        u16::from_le_bytes([hdr[data_start + 12], hdr[data_start + 13]]);
                    if audio_format == 1 && (1..=8).contains(&block_align) {
                        return Some(u32::from(block_align));
                    }
                    return None;
                }
                let padded = chunk_size.saturating_add(chunk_size & 1);
                pos = data_start.checked_add(padded)?;
            }
            return None;
        }
        "bmp" => {
            let mut file = File::open(path).ok()?;
            let mut buf = [0u8; 54];
            file.read_exact(&mut buf).ok()?;
            if &buf[0..2] != b"BM" {
                return None;
            }
            let dib_size = u32::from_le_bytes([buf[14], buf[15], buf[16], buf[17]]);
            if dib_size < 40 {
                return None;
            }
            let bpp = u16::from_le_bytes([buf[28], buf[29]]);
            let compression = u32::from_le_bytes([buf[30], buf[31], buf[32], buf[33]]);
            if compression != 0 {
                return None;
            }
            return match bpp {
                24 => Some(3),
                32 => Some(4),
                _ => None,
            };
        }
        _ => {}
    }

    if is_ppmd_text_path(path)
        || is_likely_incompressible_path(path)
        || matches!(
            ext.as_str(),
            "rs" | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "py"
                | "js"
                | "ts"
                | "tsx"
                | "jsx"
                | "json"
                | "yaml"
                | "yml"
                | "toml"
                | "csv"
                | "tsv"
                | "log"
                | "ini"
                | "cfg"
                | "conf"
                | "sh"
                | "ps1"
                | "bat"
                | "sql"
                | "css"
                | "scss"
                | "svg"
                | "java"
                | "go"
                | "rb"
                | "php"
                | "cs"
        )
        || detect_executable_filter(path).is_some()
    {
        return None;
    }

    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len < 32 * 1024 {
        return None;
    }

    let sample_offset = (file_len / 4).min(4096);
    file.seek(SeekFrom::Start(sample_offset)).ok()?;
    let to_read = ((file_len - sample_offset) as usize).min(16 * 1024);
    let mut sample = vec![0u8; to_read];
    let n = file.read(&mut sample).ok()?;
    sample.truncate(n);
    if sample.len() < 4096 {
        return None;
    }

    let ascii_count = sample
        .iter()
        .filter(|&&b| matches!(b, 0x20..=0x7E | b'\t' | b'\n' | b'\r'))
        .count();
    if ascii_count.saturating_mul(100) > sample.len().saturating_mul(85) {
        return None;
    }

    let mut raw_counts = [0u32; 256];
    for &b in &sample {
        raw_counts[b as usize] += 1;
    }
    let raw_h = shannon_entropy_256(&raw_counts, sample.len());
    if raw_h < 0.8 {
        return None;
    }

    let mut best: Option<(u32, f64)> = None;
    for dist in [1u32, 2, 3, 4, 8] {
        let d = dist as usize;
        let mut counts = [0u32; 256];
        for i in d..sample.len() {
            let delta = sample[i].wrapping_sub(sample[i - d]);
            counts[delta as usize] += 1;
        }
        let h = shannon_entropy_256(&counts, sample.len() - d);
        if best.is_none_or(|(_, bh)| h < bh) {
            best = Some((dist, h));
        }
    }

    let (best_d, best_h) = best?;
    if best_h <= raw_h * 0.90 && (raw_h - best_h) >= 0.45 {
        Some(best_d)
    } else {
        None
    }
}

fn is_ppmd_text_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|v| v.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt" | "md" | "rst" | "html" | "htm" | "xml" | "tex" | "rtf"
    )
}

fn probe_high_entropy_4k(slice: &[u8]) -> bool {
    if slice.len() < 4096 {
        return false;
    }
    let mut seen = [false; 256];
    let mut distinct = 0u16;
    for &b in &slice[..4096] {
        if !seen[b as usize] {
            seen[b as usize] = true;
            distinct += 1;
        }
    }
    if distinct < 248 {
        return false;
    }
    let mut table = [u64::MAX; 1024];
    let mut exact_matches = 0u32;
    for i in 0..=4096 - 4 {
        let w = u32::from_le_bytes([slice[i], slice[i + 1], slice[i + 2], slice[i + 3]]);
        let slot = (w.wrapping_mul(0x9E37_79B1) >> 22) as usize;
        let w64 = u64::from(w);
        if table[slot] == w64 {
            exact_matches += 1;
            if exact_matches >= 8 {
                return false;
            }
        } else {
            table[slot] = w64;
        }
    }
    true
}

pub(crate) fn is_incompressible_by_sample(path: &Path, input_len: u64) -> bool {
    const SAMPLE_MIN_LEN: u64 = 1024 * 1024;
    const SAMPLE_LEN: usize = 64 * 1024;
    const PROBE_LEN: usize = 4096;

    if input_len < SAMPLE_MIN_LEN {
        return false;
    }

    if let Some(ext) = path.extension().and_then(|v| v.to_str()) {
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "txt"
                | "md"
                | "rst"
                | "rs"
                | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "go"
                | "java"
                | "py"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "json"
                | "xml"
                | "html"
                | "htm"
                | "css"
                | "scss"
                | "csv"
                | "tsv"
                | "log"
                | "sql"
                | "yaml"
                | "yml"
                | "toml"
                | "ini"
                | "cfg"
                | "conf"
                | "sh"
                | "ps1"
                | "bat"
                | "tar"
                | "svg"
                | "pdf"
                | "ps"
                | "bmp"
                | "wav"
                | "tex"
                | "rtf"
        ) {
            return false;
        }
    }

    let Ok(mut file) = File::open(path) else {
        return false;
    };

    let mut head = vec![0u8; SAMPLE_LEN];
    if file.read_exact(&mut head[..PROBE_LEN]).is_err() {
        return false;
    }
    let mid_offset = (input_len / 2).min(input_len.saturating_sub(SAMPLE_LEN as u64));
    let mut mid_probe = [0u8; PROBE_LEN];
    if file.seek(SeekFrom::Start(mid_offset)).is_ok()
        && file.read_exact(&mut mid_probe).is_ok()
        && probe_high_entropy_4k(&head[..PROBE_LEN])
        && probe_high_entropy_4k(&mid_probe)
    {
        return true;
    }

    if file.seek(SeekFrom::Start(PROBE_LEN as u64)).is_err()
        || file.read_exact(&mut head[PROBE_LEN..]).is_err()
    {
        return false;
    }
    let mut sample_comp = Vec::new();
    if crate::archive::codecs::lz4_native::compress_block_into(&head, &mut sample_comp, 1).is_err()
        || sample_comp.len() < SAMPLE_LEN * 98 / 100
    {
        return false;
    }

    if file.seek(SeekFrom::Start(mid_offset)).is_err() {
        return false;
    }
    let mut mid = vec![0u8; SAMPLE_LEN];
    if file.read_exact(&mut mid).is_err() {
        return false;
    }
    crate::archive::codecs::lz4_native::compress_block_into(&mid, &mut sample_comp, 1).is_ok()
        && sample_comp.len() >= SAMPLE_LEN * 98 / 100
}

fn sevenz_copy_methods(options: &CompressionOptions) -> Vec<SevenZEncoderConfiguration> {
    let mut methods = vec![SevenZEncoderMethod::COPY.into()];
    if let Some(password) = options.password() {
        methods.insert(
            0,
            SevenZAesEncoderOptions::new(SevenZPassword::new(password)).into(),
        );
    }
    methods
}

fn dir_entry_canonical_and_meta(
    parent_canonical: &Path,
    child: &fs::DirEntry,
) -> (PathBuf, Option<fs::Metadata>) {
    let child_path = child.path();
    let child_name = child.file_name();
    if let Ok(meta) = child.metadata()
        && !meta.file_type().is_symlink()
    {
        return (parent_canonical.join(child_name), Some(meta));
    }
    let canonical = fs::canonicalize(&child_path).unwrap_or(child_path);
    (canonical, None)
}

fn is_path_excluded(
    path_canonical: &Path,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
) -> bool {
    excluded_paths
        .iter()
        .any(|path| path_canonical == *path || path_canonical.starts_with(path))
        || excluded_outputs
            .iter()
            .any(|path| path_canonical == *path || path_canonical.starts_with(path))
}

fn collect_sevenz_entries_with_canonical(
    source: &Path,
    source_canonical: &Path,
    prefetched_meta: Option<fs::Metadata>,
    archive_path: &Path,
    prepared_entries: &mut Vec<PreparedSevenZEntry>,
    seen_entries: &mut HashSet<String>,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    allow_filters: bool,
    level: CompressionLevel,
    modern_7z: bool,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()> {
    ensure_not_canceled(should_cancel)?;
    if is_path_excluded(source_canonical, excluded_paths, excluded_outputs) {
        return Ok(());
    }

    let metadata = match prefetched_meta {
        Some(meta) if !meta.file_type().is_symlink() => meta,
        _ => fs::metadata(source)
            .with_context(|| format!("Failed to inspect {}", source.display()))?,
    };

    if metadata.is_dir() {
        let entry_name = normalize_tar_entry_path(archive_path)?;
        if seen_entries.insert(format!("dir:{entry_name}")) {
            prepared_entries.push(PreparedSevenZEntry::Directory(PreparedSevenZDirectory {
                archive_path: entry_name,
                metadata,
            }));
        }

        let mut children = fs::read_dir(source)
            .with_context(|| format!("Failed to enumerate {}", source.display()))?
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("Failed to read {}", source.display()))?;
        children.sort_by_key(|entry| entry.path());

        for child in children {
            let child_path = child.path();
            let child_name = child.file_name();
            let (child_canonical, child_meta) =
                dir_entry_canonical_and_meta(source_canonical, &child);
            if excluded_paths
                .iter()
                .any(|path| child_canonical == *path || child_canonical.starts_with(path))
            {
                continue;
            }
            if excluded_outputs.iter().any(|path| path == &child_canonical) {
                continue;
            }

            collect_sevenz_entries_with_canonical(
                &child_path,
                &child_canonical,
                child_meta,
                &archive_path.join(child_name),
                prepared_entries,
                seen_entries,
                excluded_paths,
                excluded_outputs,
                allow_filters,
                level,
                modern_7z,
                should_cancel,
            )?;
        }

        return Ok(());
    }

    if !metadata.is_file() {
        bail!("Unsupported compression source type: {}", source.display());
    }

    let entry_name = normalize_tar_entry_path(archive_path)?;
    if !seen_entries.insert(format!("file:{entry_name}")) {
        bail!("Duplicate archive entry name: {entry_name}");
    }

    let input_len = metadata.len();
    let strategy = if is_likely_incompressible_path(source) {
        SevenZCompressionStrategy::Copy
    } else if allow_filters && input_len >= 16 * 1024 {
        match detect_executable_filter(source) {
            Some(SevenZExecutableFilter::X86) => SevenZCompressionStrategy::SolidBcj2Lzma2,
            // BCJ_ARM64 (ID 0x0A) & BCJ_RISCV (ID 0x0B) require 7-Zip >= 23.00 and fail in 7-Zip 21.x / Bandizip 7.x;
            // enable them only when modern_7z is requested, keeping default archives universally compatible.
            Some(SevenZExecutableFilter::Arm64) => {
                if modern_7z {
                    SevenZCompressionStrategy::SolidBcjArm64Lzma2
                } else {
                    SevenZCompressionStrategy::SolidLzma2
                }
            }
            Some(SevenZExecutableFilter::RiscV) => {
                if modern_7z {
                    SevenZCompressionStrategy::SolidBcjRiscvLzma2
                } else {
                    SevenZCompressionStrategy::SolidLzma2
                }
            }
            None => {
                if let Some(dist) = detect_delta_distance(source) {
                    SevenZCompressionStrategy::SolidDeltaLzma2(dist)
                } else if level == CompressionLevel::Ultra && is_ppmd_text_path(source) {
                    SevenZCompressionStrategy::SolidPpmd
                } else if is_incompressible_by_sample(source, input_len) {
                    SevenZCompressionStrategy::Copy
                } else {
                    SevenZCompressionStrategy::SolidLzma2
                }
            }
        }
    } else if allow_filters
        && level == CompressionLevel::Ultra
        && input_len >= 4 * 1024
        && is_ppmd_text_path(source)
    {
        SevenZCompressionStrategy::SolidPpmd
    } else if is_incompressible_by_sample(source, input_len) {
        SevenZCompressionStrategy::Copy
    } else {
        SevenZCompressionStrategy::SolidLzma2
    };

    prepared_entries.push(PreparedSevenZEntry::File(PreparedSevenZFile {
        source_path: source.to_path_buf(),
        archive_path: entry_name,
        input_len,
        metadata,
        strategy,
    }));
    Ok(())
}

fn flush_sevenz_solid_batch<'a, F, C>(
    writer: &mut SevenZWriter<File>,
    solid_entries: &mut Vec<SevenZArchiveEntry>,
    solid_readers: &mut Vec<SevenZSourceReader<SevenZProgressFileReader<'a, F, C>>>,
    solid_batch_bytes: &mut u64,
    methods: &[SevenZEncoderConfiguration],
) -> Result<()>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    if solid_entries.is_empty() {
        return Ok(());
    }

    writer.set_content_methods(methods.to_vec());
    writer
        .push_archive_entries(std::mem::take(solid_entries), std::mem::take(solid_readers))
        .context("Failed to add solid 7Z batch")?;
    *solid_batch_bytes = 0;
    Ok(())
}

fn push_sevenz_non_solid_file<'a, F, C>(
    writer: &mut SevenZWriter<File>,
    file: PreparedSevenZFile,
    methods: &[SevenZEncoderConfiguration],
    shared_context: Rc<RefCell<SharedProgressContext<'a, F, C>>>,
    report: &mut CompressionReport,
) -> Result<()>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    writer.set_content_methods(methods.to_vec());
    let entry = SevenZArchiveEntry::from_metadata(&file.metadata, file.archive_path);
    let source_path = file.source_path;
    writer
        .push_archive_entry(
            entry,
            Some(SevenZProgressFileReader::new(
                source_path.clone(),
                shared_context,
            )),
        )
        .with_context(|| format!("Failed to add file {}", source_path.display()))?;
    report.files_added += 1;
    report.input_bytes += file.input_len;
    Ok(())
}

fn ensure_not_canceled_shared<F, C>(
    shared_context: &Rc<RefCell<SharedProgressContext<'_, F, C>>>,
) -> Result<()>
where
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    let mut context = shared_context.borrow_mut();
    if (context.should_cancel)() {
        bail!("Operation canceled");
    }
    Ok(())
}

fn is_likely_incompressible_path(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let file_name = file_name.to_ascii_lowercase();

    [
        ".7z", ".zip", ".rar", ".gz", ".tgz", ".bz2", ".bzip2", ".xz", ".txz", ".zst", ".tzst",
        ".lz4", ".jpg", ".jpeg", ".png", ".gif", ".webp", ".avif", ".heic", ".heif", ".mp3",
        ".aac", ".m4a", ".ogg", ".opus", ".flac", ".mp4", ".m4v", ".mkv", ".mov", ".avi", ".wmv",
        ".webm", ".apk", ".ipa", ".jar", ".war", ".ear", ".whl", ".docx", ".xlsx", ".pptx", ".odt",
        ".ods", ".odp", ".epub", ".cbz", ".woff2", ".br",
    ]
    .iter()
    .any(|suffix| file_name.ends_with(suffix))
}

fn estimate_dir_size_capped(path: &Path, limit: u64) -> Result<u64> {
    let meta = fs::metadata(path)?;
    if meta.is_file() {
        return Ok(meta.len().min(limit));
    }
    if !meta.is_dir() {
        return Ok(0);
    }
    let mut total: u64 = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let child_meta = match entry.metadata() {
            Ok(m) if !m.file_type().is_symlink() => m,
            _ => fs::metadata(entry.path())?,
        };
        if child_meta.is_file() {
            total = total.saturating_add(child_meta.len());
        } else if child_meta.is_dir() {
            total = total.saturating_add(estimate_dir_size_capped(
                &entry.path(),
                limit.saturating_sub(total),
            )?);
        }
        if total >= limit {
            return Ok(limit);
        }
    }
    Ok(total)
}

fn estimate_dir_size(path: &Path) -> Result<u64> {
    estimate_dir_size_capped(path, u64::MAX)
}

fn create_single_file_stream_archive<F>(
    mut output_file: File,
    sources: &[PathBuf],
    options: &CompressionOptions,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    report: &mut CompressionReport,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    F: FnMut(u64),
{
    let source = validate_single_file_stream_source(
        sources,
        options.format,
        excluded_paths,
        excluded_outputs,
    )?;
    let input = native::open_file_sequential(&source)
        .with_context(|| format!("Failed to read {}", source.display()))?;
    let input_len = input
        .metadata()
        .with_context(|| format!("Failed to inspect {}", source.display()))?
        .len();

    if options.thread_count > 1 {
        let can_mmap_fast = match options.format {
            CompressionFormat::Gz | CompressionFormat::Bz2 | CompressionFormat::Lz4 => {
                input_len >= 2 * 1024 * 1024
            }
            CompressionFormat::Zst => {
                options.level.zstd_level() <= 9 && input_len >= 8 * 1024 * 1024
            }
            _ => false,
        };
        if can_mmap_fast && let Some(mmap) = try_mmap_file(&input) {
            let mut buffered = BufWriter::with_capacity(4 * 1024 * 1024, output_file);
            let res = match options.format {
                CompressionFormat::Gz => compress_gzip_mmap_parallel(
                    &mmap[..],
                    &mut buffered,
                    options.level.gzip_level(),
                    options.thread_count as usize,
                    progress,
                    should_cancel,
                ),
                CompressionFormat::Bz2 => compress_bzip2_mmap_parallel(
                    &mmap[..],
                    &mut buffered,
                    options.level.bzip2_level(),
                    options.thread_count as usize,
                    progress,
                    should_cancel,
                ),
                CompressionFormat::Zst => {
                    let dict =
                        codecs::zstd_dict::load_optional_zstd_dict(options.zstd_dict.as_deref())
                            .map_err(io::Error::other)?;
                    compress_zstd_mmap_parallel_with_dict(
                        &mmap[..],
                        &mut buffered,
                        options.level.zstd_level() as i32,
                        options.thread_count as usize,
                        dict.as_deref().map(|v| v.as_slice()),
                        progress,
                        should_cancel,
                    )
                }
                CompressionFormat::Lz4 => compress_lz4_mmap_parallel(
                    &mmap[..],
                    &mut buffered,
                    options.level.lz4_level(),
                    options.thread_count as usize,
                    progress,
                    should_cancel,
                ),
                _ => unreachable!(),
            };
            res.map_err(|err| {
                if err.kind() == io::ErrorKind::Interrupted {
                    anyhow!("Operation canceled")
                } else {
                    anyhow!("Failed to compress {}: {err}", source.display())
                }
            })?;
            buffered.flush()?;
            report.files_added = 1;
            report.input_bytes = input_len;
            return Ok(());
        }
    }

    let mut reader = ProgressReader::new(input, progress, should_cancel);

    match options.format {
        CompressionFormat::Gz => {
            if options.thread_count > 1 && input_len >= 2 * 1024 * 1024 {
                let mut encoder = ParallelGzipWriter::new(
                    BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                    options.level.gzip_level(),
                    options.thread_count as usize,
                )?;
                copy_stream_unallocated(&mut reader, &mut encoder)
                    .with_context(|| format!("Failed to compress {}", source.display()))?;
                let mut buffered = encoder
                    .finish()
                    .with_context(|| format!("Failed to finalize {}", source.display()))?;
                buffered.flush()?;
            } else if input_len <= GZIP_LIBDEFLATER_MAX_BYTES {
                let mut input_data = Vec::with_capacity(input_len as usize);
                reader
                    .read_to_end(&mut input_data)
                    .with_context(|| format!("Failed to read {}", source.display()))?;
                if options.level == CompressionLevel::Fastest {
                    let raw = crate::archive::codecs::deflate_turbo::compress_raw_deflate(
                        &input_data,
                        true,
                    );
                    let mut crc = Crc32Hasher::new();
                    crc.update(&input_data);
                    let mut header = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
                    header[8] = 4; // XFL = fastest compression
                    output_file
                        .write_all(&header)
                        .with_context(|| format!("Failed to write {}", source.display()))?;
                    output_file
                        .write_all(&raw)
                        .with_context(|| format!("Failed to write {}", source.display()))?;
                    let mut trailer = [0u8; 8];
                    trailer[..4].copy_from_slice(&crc.finalize().to_le_bytes());
                    trailer[4..8].copy_from_slice(
                        &((input_data.len() as u64 & 0xffff_ffff) as u32).to_le_bytes(),
                    );
                    output_file
                        .write_all(&trailer)
                        .with_context(|| format!("Failed to write {}", source.display()))?;
                } else {
                    let mut compressor = create_gzip_compressor(options.level)?;
                    let compressed = compress_gzip_bytes(&input_data, &mut compressor)?;
                    output_file
                        .write_all(&compressed)
                        .with_context(|| format!("Failed to write {}", source.display()))?;
                }
            } else {
                let mut encoder = GzEncoder::new(
                    BufWriter::with_capacity(1024 * 1024, output_file),
                    GzCompression::new(options.level.gzip_level()),
                );
                copy_stream_unallocated(&mut reader, &mut encoder)
                    .with_context(|| format!("Failed to compress {}", source.display()))?;
                let mut buffered = encoder
                    .finish()
                    .with_context(|| format!("Failed to finalize {}", source.display()))?;
                buffered.flush()?;
            }
        }
        CompressionFormat::Bz2 => {
            if options.thread_count > 1 && input_len >= 1024 * 1024 {
                let mut encoder = ParallelBzip2Writer::new(
                    BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                    options.level.bzip2_level(),
                    options.thread_count as usize,
                );
                copy_stream_unallocated(&mut reader, &mut encoder)
                    .with_context(|| format!("Failed to compress {}", source.display()))?;
                let mut buffered = encoder
                    .finish()
                    .with_context(|| format!("Failed to finalize {}", source.display()))?;
                buffered.flush()?;
            } else {
                let mut encoder = BzEncoder::new(
                    BufWriter::with_capacity(1024 * 1024, output_file),
                    BzCompression::new(options.level.bzip2_level()),
                );
                copy_stream_unallocated(&mut reader, &mut encoder)
                    .with_context(|| format!("Failed to compress {}", source.display()))?;
                let mut buffered = encoder
                    .finish()
                    .with_context(|| format!("Failed to finalize {}", source.display()))?;
                buffered.flush()?;
            }
        }
        CompressionFormat::Xz => {
            let xz_filters = detect_xz_filters_for_file(&source, input_len, options.modern_7z);
            let mut encoder = create_xz_encoder(
                BufWriter::with_capacity(1024 * 1024, output_file),
                options,
                Some(input_len),
                &xz_filters,
            )?;
            copy_stream_unallocated(&mut reader, &mut encoder)
                .with_context(|| format!("Failed to compress {}", source.display()))?;
            let mut buffered = encoder
                .finish()
                .with_context(|| format!("Failed to finalize {}", source.display()))?;
            buffered.flush()?;
        }
        CompressionFormat::Zst => {
            let dict = codecs::zstd_dict::load_optional_zstd_dict(options.zstd_dict.as_deref())?;
            let zstd_level = options.level.zstd_level();
            if options.thread_count > 1 && zstd_level <= 9 && input_len >= 8 * 1024 * 1024 {
                let mut encoder = ParallelZstdWriter::new_with_dict(
                    BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                    zstd_level as i32,
                    options.thread_count as usize,
                    dict,
                )?;
                copy_stream_unallocated(&mut reader, &mut encoder)
                    .with_context(|| format!("Failed to compress {}", source.display()))?;
                let mut buffered = encoder
                    .finish()
                    .with_context(|| format!("Failed to finalize {}", source.display()))?;
                buffered.flush()?;
            } else {
                let mut encoder = create_zstd_encoder(
                    BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                    options,
                    Some(input_len),
                    input_len >= 8 * 1024 * 1024,
                    dict.as_deref().map(|v| v.as_slice()),
                )?;
                copy_stream_unallocated(&mut reader, &mut encoder)
                    .with_context(|| format!("Failed to compress {}", source.display()))?;
                let mut buffered = encoder
                    .finish()
                    .with_context(|| format!("Failed to finalize {}", source.display()))?;
                buffered.flush()?;
            }
        }
        CompressionFormat::Lz4 => {
            let mut encoder = ParallelLz4Writer::new_with_level(
                BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                options.thread_count.max(1) as usize,
                options.level.lz4_level(),
            )?;
            copy_stream_unallocated(&mut reader, &mut encoder)
                .with_context(|| format!("Failed to compress {}", source.display()))?;
            let mut buffered = encoder
                .finish()
                .with_context(|| format!("Failed to finalize {}", source.display()))?;
            buffered.flush()?;
        }
        _ => bail!("Unsupported single-file stream format: {}", options.format),
    }

    report.files_added = 1;
    report.input_bytes = input_len;
    Ok(())
}

fn validate_single_file_stream_source(
    sources: &[PathBuf],
    format: CompressionFormat,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
) -> Result<PathBuf> {
    let mut included_files = Vec::new();

    for source in sources {
        if !source.exists() {
            bail!("Compression source not found: {}", source.display());
        }
        if should_skip_compression_path(source, excluded_paths, excluded_outputs) {
            continue;
        }
        if source.is_dir() {
            bail!(
                "{} only supports a single source file. Use {} for folders or multiple items.",
                format,
                companion_tar_format_label(format)
            );
        }
        included_files.push(source.clone());
    }

    match included_files.as_slice() {
        [source] => Ok(source.clone()),
        [] => bail!("No files or folders were selected for compression"),
        _ => bail!(
            "{} only supports a single source file. Use {} for folders or multiple items.",
            format,
            companion_tar_format_label(format)
        ),
    }
}

fn companion_tar_format_label(format: CompressionFormat) -> &'static str {
    match format {
        CompressionFormat::Gz => "TAR.GZ",
        CompressionFormat::Bz2 => "TAR.BZ2",
        CompressionFormat::Xz => "TAR.XZ",
        _ => "TAR",
    }
}

fn should_skip_compression_path(
    path: &Path,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
) -> bool {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    excluded_paths
        .iter()
        .any(|excluded| canonical == *excluded || canonical.starts_with(excluded))
        || excluded_outputs
            .iter()
            .any(|excluded| canonical == *excluded || canonical.starts_with(excluded))
}

pub(crate) fn create_archive_from_sources<F>(
    sources: &[PathBuf],
    excluded_paths: &[PathBuf],
    output_path: &Path,
    options: CompressionOptions,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<CompressionReport>
where
    F: FnMut(u64),
{
    if sources.is_empty() {
        bail!("No files or folders were selected for compression");
    }
    if options.split_volume_size().is_some() && split_volume_base_path(output_path).is_some() {
        bail!("Choose a base archive name like archive.7z or archive.zip, not a split volume path");
    }
    if options.password().is_some() && !options.format.supports_password_encryption() {
        bail!(
            "{} compression does not support password encryption",
            options.format.label()
        );
    }
    if options.encrypt_file_names && !options.format.supports_encrypt_file_names() {
        bail!(
            "{} compression does not support encrypting file names",
            options.format.label()
        );
    }
    if options.encrypt_file_names && options.password().is_none() {
        bail!("Encrypting file names requires a password");
    }

    let parent = output_path.parent().ok_or_else(|| {
        anyhow!(
            "Cannot determine the parent folder for {}",
            output_path.display()
        )
    })?;
    fs::create_dir_all(parent).with_context(|| {
        format!(
            "Failed to create archive output directory {}",
            parent.display()
        )
    })?;

    if output_path.is_dir() {
        bail!(
            "Archive output path points to a directory: {}",
            output_path.display()
        );
    }

    let staged_output = temporary_output_path(output_path)?;
    let mut output_file = File::create(&staged_output)
        .with_context(|| format!("Failed to create archive {}", staged_output.display()))?;
    let mut excluded_outputs = vec![
        fs::canonicalize(&staged_output).unwrap_or_else(|_| staged_output.clone()),
        fs::canonicalize(output_path).unwrap_or_else(|_| output_path.to_path_buf()),
    ];
    if options.split_volume_size().is_some() {
        excluded_outputs.extend(collect_existing_split_volume_paths(output_path)?);
    }
    excluded_outputs.sort();
    excluded_outputs.dedup();
    let mut excluded_paths = excluded_paths
        .iter()
        .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect::<Vec<_>>();
    excluded_paths.sort();
    excluded_paths.dedup();
    let mut report = CompressionReport::new(output_path.to_path_buf());
    let mut seen_entries = HashSet::new();
    let result = (|| -> Result<()> {
        match options.format {
            CompressionFormat::SevenZip => {
                create_sevenz_archive(
                    output_file,
                    sources,
                    &mut report,
                    &options,
                    &excluded_paths,
                    &excluded_outputs,
                    progress,
                    should_cancel,
                )?;
            }
            CompressionFormat::Zip => {
                create_zip_archive(
                    output_file,
                    sources,
                    &mut report,
                    &options,
                    &excluded_paths,
                    &excluded_outputs,
                    progress,
                    should_cancel,
                    &staged_output,
                )?;
            }
            CompressionFormat::Tar => {
                let mut builder =
                    TarBuilder::new(BufWriter::with_capacity(2 * 1024 * 1024, output_file));
                add_sources_to_tar(
                    &mut builder,
                    sources,
                    &mut report,
                    &mut seen_entries,
                    &excluded_paths,
                    &excluded_outputs,
                    progress,
                    should_cancel,
                )?;
                let mut buffered = builder.into_inner().with_context(|| {
                    format!("Failed to finalize archive {}", staged_output.display())
                })?;
                buffered.flush().with_context(|| {
                    format!("Failed to flush archive {}", staged_output.display())
                })?;
            }
            CompressionFormat::TarGz => {
                let has_password = options.password().is_some();
                let cluster = should_cluster_tar(options.level);
                if options.thread_count > 1 && !has_password {
                    let encoder = ParallelGzipWriter::new(
                        BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                        options.level.gzip_level(),
                        options.thread_count as usize,
                    )?;
                    let mut builder = TarBuilder::new(encoder);
                    if cluster {
                        add_sources_to_tar_clustered(
                            &mut builder,
                            sources,
                            &mut report,
                            &mut seen_entries,
                            &excluded_paths,
                            &excluded_outputs,
                            progress,
                            should_cancel,
                        )?;
                    } else {
                        add_sources_to_tar(
                            &mut builder,
                            sources,
                            &mut report,
                            &mut seen_entries,
                            &excluded_paths,
                            &excluded_outputs,
                            progress,
                            should_cancel,
                        )?;
                    }
                    builder.finish().with_context(|| {
                        format!("Failed to finalize archive {}", staged_output.display())
                    })?;
                    let mut buffered = builder
                        .into_inner()
                        .with_context(|| {
                            format!("Failed to finalize archive {}", staged_output.display())
                        })?
                        .finish()
                        .with_context(|| {
                            format!(
                                "Failed to finish gzip stream for {}",
                                staged_output.display()
                            )
                        })?;
                    buffered.flush().with_context(|| {
                        format!("Failed to flush archive {}", staged_output.display())
                    })?;
                } else {
                    let total_source_bytes: u64 = sources
                        .iter()
                        .filter_map(|s| estimate_dir_size(s).ok())
                        .sum();
                    if total_source_bytes <= GZIP_LIBDEFLATER_IN_MEMORY_MAX_BYTES && !has_password {
                        let mut tar_data = Vec::with_capacity(
                            (total_source_bytes as usize).saturating_add(64 * 1024),
                        );
                        {
                            let mut builder = TarBuilder::new(&mut tar_data);
                            if cluster {
                                add_sources_to_tar_clustered(
                                    &mut builder,
                                    sources,
                                    &mut report,
                                    &mut seen_entries,
                                    &excluded_paths,
                                    &excluded_outputs,
                                    progress,
                                    should_cancel,
                                )?;
                            } else {
                                add_sources_to_tar(
                                    &mut builder,
                                    sources,
                                    &mut report,
                                    &mut seen_entries,
                                    &excluded_paths,
                                    &excluded_outputs,
                                    progress,
                                    should_cancel,
                                )?;
                            }
                            builder.finish().with_context(
                                || "Failed to finalize tar stage for gzip compression",
                            )?;
                        }
                        let mut compressor = create_gzip_compressor(options.level)?;
                        let compressed = compress_gzip_bytes(&tar_data, &mut compressor)?;
                        output_file
                            .write_all(&compressed)
                            .with_context(|| "Failed to write gzip-compressed output")?;
                    } else {
                        let encoder = GzEncoder::new(
                            BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                            GzCompression::new(options.level.gzip_level()),
                        );
                        let mut builder = TarBuilder::new(encoder);
                        if cluster {
                            add_sources_to_tar_clustered(
                                &mut builder,
                                sources,
                                &mut report,
                                &mut seen_entries,
                                &excluded_paths,
                                &excluded_outputs,
                                progress,
                                should_cancel,
                            )?;
                        } else {
                            add_sources_to_tar(
                                &mut builder,
                                sources,
                                &mut report,
                                &mut seen_entries,
                                &excluded_paths,
                                &excluded_outputs,
                                progress,
                                should_cancel,
                            )?;
                        }
                        builder.finish().with_context(|| {
                            format!("Failed to finalize archive {}", staged_output.display())
                        })?;
                        let mut buffered = builder
                            .into_inner()
                            .with_context(|| {
                                format!("Failed to finalize archive {}", staged_output.display())
                            })?
                            .finish()
                            .with_context(|| {
                                format!("Failed to finalize archive {}", staged_output.display())
                            })?;
                        buffered.flush().with_context(|| {
                            format!("Failed to flush archive {}", staged_output.display())
                        })?;
                    }
                }
            }
            CompressionFormat::TarBz2 => {
                let cluster = should_cluster_tar(options.level);
                if options.thread_count > 1 {
                    let encoder = ParallelBzip2Writer::new(
                        BufWriter::with_capacity(2 * 1024 * 1024, output_file),
                        options.level.bzip2_level(),
                        options.thread_count as usize,
                    );
                    let mut builder = TarBuilder::new(encoder);
                    if cluster {
                        add_sources_to_tar_clustered(
                            &mut builder,
                            sources,
                            &mut report,
                            &mut seen_entries,
                            &excluded_paths,
                            &excluded_outputs,
                            progress,
                            should_cancel,
                        )?;
                    } else {
                        add_sources_to_tar(
                            &mut builder,
                            sources,
                            &mut report,
                            &mut seen_entries,
                            &excluded_paths,
                            &excluded_outputs,
                            progress,
                            should_cancel,
                        )?;
                    }
                    builder.finish().with_context(|| {
                        format!("Failed to finalize archive {}", staged_output.display())
                    })?;
                    let mut buffered = builder
                        .into_inner()
                        .with_context(|| {
                            format!("Failed to finalize archive {}", staged_output.display())
                        })?
                        .finish()
                        .with_context(|| {
                            format!(
                                "Failed to finish bzip2 stream for {}",
                                staged_output.display()
                            )
                        })?;
                    buffered.flush().with_context(|| {
                        format!("Failed to flush archive {}", staged_output.display())
                    })?;
                } else {
                    let encoder = BzEncoder::new(
                        BufWriter::with_capacity(1024 * 1024, output_file),
                        BzCompression::new(options.level.bzip2_level()),
                    );
                    let mut builder = TarBuilder::new(encoder);
                    if cluster {
                        add_sources_to_tar_clustered(
                            &mut builder,
                            sources,
                            &mut report,
                            &mut seen_entries,
                            &excluded_paths,
                            &excluded_outputs,
                            progress,
                            should_cancel,
                        )?;
                    } else {
                        add_sources_to_tar(
                            &mut builder,
                            sources,
                            &mut report,
                            &mut seen_entries,
                            &excluded_paths,
                            &excluded_outputs,
                            progress,
                            should_cancel,
                        )?;
                    }
                    builder.finish().with_context(|| {
                        format!("Failed to finalize archive {}", staged_output.display())
                    })?;
                    let mut buffered = builder
                        .into_inner()
                        .with_context(|| {
                            format!("Failed to finalize archive {}", staged_output.display())
                        })?
                        .finish()
                        .with_context(|| {
                            format!("Failed to finalize archive {}", staged_output.display())
                        })?;
                    buffered.flush().with_context(|| {
                        format!("Failed to flush archive {}", staged_output.display())
                    })?;
                }
            }
            CompressionFormat::TarXz => {
                let cluster = should_cluster_tar(options.level);
                let encoder = create_xz_encoder(
                    BufWriter::with_capacity(1024 * 1024, output_file),
                    &options,
                    None,
                    &[],
                )?;
                let mut builder = TarBuilder::new(encoder);
                if cluster {
                    add_sources_to_tar_clustered(
                        &mut builder,
                        sources,
                        &mut report,
                        &mut seen_entries,
                        &excluded_paths,
                        &excluded_outputs,
                        progress,
                        should_cancel,
                    )?;
                } else {
                    add_sources_to_tar(
                        &mut builder,
                        sources,
                        &mut report,
                        &mut seen_entries,
                        &excluded_paths,
                        &excluded_outputs,
                        progress,
                        should_cancel,
                    )?;
                }
                builder.finish().with_context(|| {
                    format!("Failed to finalize archive {}", staged_output.display())
                })?;
                let mut buffered = builder
                    .into_inner()
                    .with_context(|| {
                        format!("Failed to finalize archive {}", staged_output.display())
                    })?
                    .finish()
                    .with_context(|| {
                        format!("Failed to finalize archive {}", staged_output.display())
                    })?;
                buffered.flush().with_context(|| {
                    format!("Failed to flush archive {}", staged_output.display())
                })?;
            }
            CompressionFormat::TarZst => {
                create_tar_zst_archive(
                    output_file,
                    sources,
                    &mut report,
                    &options,
                    &excluded_paths,
                    &excluded_outputs,
                    progress,
                    should_cancel,
                )?;
            }
            CompressionFormat::TarLz4 => {
                create_tar_lz4_archive(
                    output_file,
                    sources,
                    &mut report,
                    &options,
                    &excluded_paths,
                    &excluded_outputs,
                    progress,
                    should_cancel,
                )?;
            }
            CompressionFormat::Gz
            | CompressionFormat::Bz2
            | CompressionFormat::Xz
            | CompressionFormat::Zst
            | CompressionFormat::Lz4 => {
                create_single_file_stream_archive(
                    output_file,
                    sources,
                    &options,
                    &excluded_paths,
                    &excluded_outputs,
                    &mut report,
                    progress,
                    should_cancel,
                )?;
            }
        }
        ensure_not_canceled(should_cancel)?;
        let committed_output = commit_staged_archive_output(
            &staged_output,
            output_path,
            options.split_volume_size(),
            should_cancel,
        )?;
        report.archive_path = committed_output.archive_path;
        report.output_bytes = committed_output.output_bytes;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&staged_output);
    }

    result.map(|_| report)
}

fn create_zip_archive<F>(
    output_file: File,
    sources: &[PathBuf],
    report: &mut CompressionReport,
    options: &CompressionOptions,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
    staged_output: &Path,
) -> Result<()>
where
    F: FnMut(u64),
{
    let mut prepared_directories = Vec::new();
    let mut prepared_files = Vec::new();
    let mut collected_entries = HashSet::new();
    let password_encryption_enabled = options.password().is_some();

    for source in sources {
        ensure_not_canceled(should_cancel)?;
        if !source.exists() {
            bail!("Compression source not found: {}", source.display());
        }

        let root_name = source
            .file_name()
            .ok_or_else(|| anyhow!("Failed to derive an archive name from {}", source.display()))?;
        collect_zip_entries(
            source,
            &PathBuf::from(root_name),
            options,
            &mut prepared_directories,
            &mut prepared_files,
            &mut collected_entries,
            excluded_paths,
            excluded_outputs,
            should_cancel,
        )?;
    }

    if !password_encryption_enabled
        && should_use_parallel_deflate_single_file(options, &prepared_files)
    {
        write_parallel_deflate_single_file_zip_archive(
            output_file,
            &prepared_directories,
            &prepared_files[0],
            report,
            options,
            progress,
            should_cancel,
            staged_output,
        )?;
        return Ok(());
    }

    let strategy = if password_encryption_enabled {
        ZipCompressionStrategy::DirectSerial
    } else {
        zip_compression_strategy(options, &prepared_files)
    };
    if !password_encryption_enabled {
        if let ZipCompressionStrategy::ParallelWorkers(plan) = strategy {
            if let Some(parallel_direct_plan) =
                parallel_direct_zip_worker_plan(options, &prepared_files, plan)
            {
                write_parallel_deflate_multi_file_zip_archive(
                    output_file,
                    &prepared_directories,
                    &prepared_files,
                    report,
                    options,
                    progress,
                    should_cancel,
                    staged_output,
                    parallel_direct_plan,
                )?;
                return Ok(());
            }
        }
    }

    if !password_encryption_enabled
        && matches!(strategy, ZipCompressionStrategy::DirectSerial)
        && should_use_direct_serial_zip_archive(options, &prepared_files)
    {
        write_serial_direct_zip_archive(
            output_file,
            &prepared_directories,
            &prepared_files,
            report,
            options,
            progress,
            should_cancel,
            staged_output,
        )?;
        return Ok(());
    }

    let mut writer = zip::ZipWriter::new(BufWriter::with_capacity(1024 * 1024, output_file));
    let mut writer_seen_entries = HashSet::new();

    for directory in &prepared_directories {
        add_zip_directory(
            &mut writer,
            Path::new(&directory.archive_path),
            options,
            report,
            &mut writer_seen_entries,
        )?;
    }

    if matches!(strategy, ZipCompressionStrategy::DirectSerial) {
        for file in &prepared_files {
            add_zip_file(
                &mut writer,
                &file.source_path,
                Path::new(&file.archive_path),
                options,
                file.zip_method,
                report,
                &mut writer_seen_entries,
                progress,
                should_cancel,
            )?;
        }

        let mut buffered_output = writer
            .finish()
            .with_context(|| format!("Failed to finalize archive {}", staged_output.display()))?;
        buffered_output
            .flush()
            .with_context(|| format!("Failed to flush archive {}", staged_output.display()))?;
        drop(buffered_output);
        return Ok(());
    }

    report.files_added = prepared_files.len();
    report.input_bytes = prepared_files.iter().map(|file| file.input_len).sum();

    let parallel_plan = match strategy {
        ZipCompressionStrategy::DirectSerial => unreachable!("serial strategy handled above"),
        ZipCompressionStrategy::ParallelWorkers(plan) => plan,
    };
    let worker_chunks = split_prepared_zip_files(prepared_files, parallel_plan.task_count);
    let cancel_requested = Arc::new(AtomicBool::new(false));
    let (progress_tx, progress_rx) = mpsc::channel();
    let mut worker_tasks = VecDeque::with_capacity(worker_chunks.len());
    let mut worker_paths = Vec::with_capacity(worker_chunks.len());
    let mut worker_handles = Vec::with_capacity(worker_chunks.len());

    for (task_index, chunk) in worker_chunks.into_iter().enumerate() {
        let worker_path = temporary_parallel_zip_path(staged_output, task_index)?;
        worker_paths.push(worker_path);
        worker_tasks.push_back(ZipWorkerTask {
            worker_path: worker_paths[task_index].clone(),
            chunk,
        });
    }

    let shared_worker_tasks = Arc::new(Mutex::new(worker_tasks));

    for _ in 0..parallel_plan.worker_count {
        let worker_options = options.clone();
        let worker_progress_tx = progress_tx.clone();
        let worker_cancel_requested = Arc::clone(&cancel_requested);
        let worker_tasks = Arc::clone(&shared_worker_tasks);
        worker_handles.push(Some(thread::spawn(move || -> Result<()> {
            loop {
                if worker_cancel_requested.load(Ordering::Relaxed) {
                    break;
                }

                let task = {
                    let mut pending_tasks = worker_tasks
                        .lock()
                        .map_err(|_| anyhow!("ZIP worker task queue was poisoned"))?;
                    pending_tasks.pop_front()
                };
                let Some(task) = task else {
                    break;
                };

                if worker_cancel_requested.load(Ordering::Relaxed) {
                    break;
                }

                write_parallel_zip_worker_archive(
                    task.worker_path,
                    task.chunk,
                    &worker_options,
                    worker_progress_tx.clone(),
                    Arc::clone(&worker_cancel_requested),
                )?;
            }

            Ok(())
        })));
    }
    drop(progress_tx);

    let result = (|| -> Result<()> {
        let mut remaining_workers = worker_handles.len();
        let mut first_error = None;

        while remaining_workers > 0 {
            if should_cancel() {
                cancel_requested.store(true, Ordering::Relaxed);
            }

            while let Ok(delta) = progress_rx.try_recv() {
                progress(delta);
            }

            let mut joined_worker = false;
            for handle in &mut worker_handles {
                let Some(join_handle) = handle.as_ref() else {
                    continue;
                };
                if !join_handle.is_finished() {
                    continue;
                }

                let join_handle = handle.take().unwrap();
                remaining_workers -= 1;
                joined_worker = true;

                match join_handle.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                        cancel_requested.store(true, Ordering::Relaxed);
                    }
                    Err(_) => {
                        if first_error.is_none() {
                            first_error = Some(anyhow!("ZIP worker thread panicked"));
                        }
                        cancel_requested.store(true, Ordering::Relaxed);
                    }
                }
            }

            if remaining_workers == 0 {
                break;
            }

            if !joined_worker {
                match progress_rx.recv_timeout(Duration::from_millis(25)) {
                    Ok(delta) => progress(delta),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {}
                }
            }
        }

        while let Ok(delta) = progress_rx.try_recv() {
            progress(delta);
        }

        if cancel_requested.load(Ordering::Relaxed) && first_error.is_none() {
            bail!("Operation canceled");
        }
        if let Some(error) = first_error {
            return Err(error);
        }

        for worker_path in &worker_paths {
            ensure_not_canceled(should_cancel)?;
            let file = File::open(worker_path)
                .with_context(|| format!("Failed to open worker ZIP {}", worker_path.display()))?;
            let mut archive = ZipArchive::new(file).with_context(|| {
                format!(
                    "Failed to open worker ZIP archive {}",
                    worker_path.display()
                )
            })?;

            for index in 0..archive.len() {
                ensure_not_canceled(should_cancel)?;
                let entry = archive.by_index(index).with_context(|| {
                    format!(
                        "Failed to inspect worker ZIP entry #{index} in {}",
                        worker_path.display()
                    )
                })?;
                writer.raw_copy_file(entry).with_context(|| {
                    format!(
                        "Failed to merge worker ZIP entry #{index} from {}",
                        worker_path.display()
                    )
                })?;
            }
        }

        let mut buffered_output = writer
            .finish()
            .with_context(|| format!("Failed to finalize archive {}", staged_output.display()))?;
        buffered_output
            .flush()
            .with_context(|| format!("Failed to flush archive {}", staged_output.display()))?;
        drop(buffered_output);
        Ok(())
    })();

    for worker_path in worker_paths {
        let _ = fs::remove_file(worker_path);
    }

    result
}

fn collect_zip_entries(
    source: &Path,
    archive_path: &Path,
    options: &CompressionOptions,
    prepared_directories: &mut Vec<PreparedZipDirectory>,
    prepared_files: &mut Vec<PreparedZipFile>,
    seen_entries: &mut HashSet<String>,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()> {
    let source_canonical = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    collect_zip_entries_with_canonical(
        source,
        &source_canonical,
        None,
        archive_path,
        options,
        prepared_directories,
        prepared_files,
        seen_entries,
        excluded_paths,
        excluded_outputs,
        should_cancel,
    )
}

fn collect_zip_entries_with_canonical(
    source: &Path,
    source_canonical: &Path,
    prefetched_meta: Option<fs::Metadata>,
    archive_path: &Path,
    options: &CompressionOptions,
    prepared_directories: &mut Vec<PreparedZipDirectory>,
    prepared_files: &mut Vec<PreparedZipFile>,
    seen_entries: &mut HashSet<String>,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()> {
    ensure_not_canceled(should_cancel)?;
    if is_path_excluded(source_canonical, excluded_paths, excluded_outputs) {
        return Ok(());
    }

    let metadata = match prefetched_meta {
        Some(meta) if !meta.file_type().is_symlink() => meta,
        _ => fs::metadata(source)
            .with_context(|| format!("Failed to inspect {}", source.display()))?,
    };

    if metadata.is_dir() {
        let entry_name = normalize_zip_directory_path(archive_path)?;
        if seen_entries.insert(format!("dir:{entry_name}")) {
            prepared_directories.push(PreparedZipDirectory {
                archive_path: entry_name,
            });
        }

        let mut children = fs::read_dir(source)
            .with_context(|| format!("Failed to enumerate {}", source.display()))?
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("Failed to read {}", source.display()))?;
        children.sort_by_key(|entry| entry.path());

        for child in children {
            let child_path = child.path();
            let child_name = child.file_name();
            let (child_canonical, child_meta) =
                dir_entry_canonical_and_meta(source_canonical, &child);
            if excluded_paths
                .iter()
                .any(|path| child_canonical == *path || child_canonical.starts_with(path))
            {
                continue;
            }
            if excluded_outputs.iter().any(|path| path == &child_canonical) {
                continue;
            }

            collect_zip_entries_with_canonical(
                &child_path,
                &child_canonical,
                child_meta,
                &archive_path.join(child_name),
                options,
                prepared_directories,
                prepared_files,
                seen_entries,
                excluded_paths,
                excluded_outputs,
                should_cancel,
            )?;
        }
        return Ok(());
    }

    if !metadata.is_file() {
        bail!("Unsupported compression source type: {}", source.display());
    }

    let entry_name = normalize_zip_file_path(archive_path)?;
    if !seen_entries.insert(format!("file:{entry_name}")) {
        bail!("Duplicate archive entry name: {entry_name}");
    }

    let input_len = metadata.len();
    prepared_files.push(PreparedZipFile {
        source_path: source.to_path_buf(),
        archive_path: entry_name,
        archive_index: prepared_files.len(),
        input_len,
        zip_method: effective_zip_method_for_path(source, input_len, options),
    });
    Ok(())
}

fn write_parallel_zip_worker_archive(
    worker_path: PathBuf,
    chunk: ZipWorkerChunk,
    options: &CompressionOptions,
    progress_tx: mpsc::Sender<u64>,
    cancel_requested: Arc<AtomicBool>,
) -> Result<()> {
    let output_file = File::create(&worker_path)
        .with_context(|| format!("Failed to create worker ZIP {}", worker_path.display()))?;
    let mut writer = zip::ZipWriter::new(BufWriter::with_capacity(1024 * 1024, output_file));
    let mut report = CompressionReport::new(worker_path.clone());
    let mut seen_entries = HashSet::new();
    let mut pending_progress = 0u64;
    let mut progress = |delta: u64| {
        pending_progress = pending_progress.saturating_add(delta);
        if pending_progress >= ZIP_PROGRESS_EMIT_BYTES {
            let _ = progress_tx.send(pending_progress);
            pending_progress = 0;
        }
    };
    let mut should_cancel = || cancel_requested.load(Ordering::Relaxed);

    let result = (|| -> Result<()> {
        for file in &chunk.files {
            add_zip_file(
                &mut writer,
                &file.source_path,
                Path::new(&file.archive_path),
                &options,
                file.zip_method,
                &mut report,
                &mut seen_entries,
                &mut progress,
                &mut should_cancel,
            )?;
        }

        let mut buffered_output = writer
            .finish()
            .with_context(|| format!("Failed to finalize worker ZIP {}", worker_path.display()))?;
        buffered_output
            .flush()
            .with_context(|| format!("Failed to flush worker ZIP {}", worker_path.display()))?;
        drop(buffered_output);
        Ok(())
    })();

    if pending_progress > 0 {
        let _ = progress_tx.send(pending_progress);
    }

    if result.is_err() {
        let _ = fs::remove_file(&worker_path);
    }

    result
}

fn zip_compression_strategy(
    options: &CompressionOptions,
    prepared_files: &[PreparedZipFile],
) -> ZipCompressionStrategy {
    let file_count = prepared_files.len();
    let total_bytes: u64 = prepared_files.iter().map(|file| file.input_len).sum();
    let requested_threads = options.thread_count.max(1) as usize;

    if requested_threads <= 1 || file_count <= 1 {
        return ZipCompressionStrategy::DirectSerial;
    }

    let (
        worker_limit,
        minimum_parallel_bytes,
        minimum_worker_bytes,
        task_multiplier,
        minimum_task_bytes,
    ) = match options.zip_method {
        ZipCompressionMethod::Stored => return ZipCompressionStrategy::DirectSerial,
        ZipCompressionMethod::Deflate => (
            requested_threads,
            1024 * 1024,
            2 * 1024 * 1024,
            3usize,
            1024 * 1024,
        ),
        ZipCompressionMethod::Zstd => (
            requested_threads.min(16),
            16 * 1024 * 1024,
            16 * 1024 * 1024,
            2usize,
            16 * 1024 * 1024,
        ),
        ZipCompressionMethod::Bzip2 => (
            requested_threads.min(8),
            16 * 1024 * 1024,
            16 * 1024 * 1024,
            2usize,
            16 * 1024 * 1024,
        ),
        ZipCompressionMethod::Xz => (
            requested_threads.min(4),
            32 * 1024 * 1024,
            32 * 1024 * 1024,
            2usize,
            32 * 1024 * 1024,
        ),
    };

    if total_bytes < minimum_parallel_bytes {
        return ZipCompressionStrategy::DirectSerial;
    }

    let byte_limited_workers = ceil_div_u64(total_bytes, minimum_worker_bytes) as usize;
    let worker_count = worker_limit
        .min(file_count)
        .min(byte_limited_workers.max(1));
    if worker_count <= 1 {
        ZipCompressionStrategy::DirectSerial
    } else {
        let byte_limited_tasks = ceil_div_u64(total_bytes, minimum_task_bytes) as usize;
        let task_count = worker_count
            .saturating_mul(task_multiplier)
            .min(file_count)
            .min(byte_limited_tasks.max(worker_count));
        ZipCompressionStrategy::ParallelWorkers(ZipParallelPlan {
            worker_count,
            task_count,
        })
    }
}

fn split_prepared_zip_files(
    prepared_files: Vec<PreparedZipFile>,
    task_count: usize,
) -> Vec<ZipWorkerChunk> {
    let task_count = task_count.max(1).min(prepared_files.len());
    if task_count <= 1 {
        let total_bytes = prepared_files.iter().map(|file| file.input_len).sum();
        return vec![ZipWorkerChunk {
            files: prepared_files,
            total_bytes,
        }];
    }

    let mut files = prepared_files;
    files.sort_by(|left, right| {
        right
            .input_len
            .cmp(&left.input_len)
            .then_with(|| left.archive_index.cmp(&right.archive_index))
    });

    let mut chunks = (0..task_count)
        .map(|_| ZipWorkerChunk {
            files: Vec::new(),
            total_bytes: 0,
        })
        .collect::<Vec<_>>();

    for file in files {
        let target_index = chunks
            .iter()
            .enumerate()
            .min_by_key(|(_, chunk)| (chunk.total_bytes, chunk.files.len()))
            .map(|(index, _)| index)
            .unwrap_or(0);
        let chunk = &mut chunks[target_index];
        chunk.total_bytes = chunk.total_bytes.saturating_add(file.input_len.max(1));
        chunk.files.push(file);
    }

    chunks.retain(|chunk| !chunk.files.is_empty());
    for chunk in &mut chunks {
        chunk.files.sort_by_key(|file| file.archive_index);
    }
    chunks.sort_by_key(|chunk| chunk.files[0].archive_index);

    chunks
}

fn temporary_parallel_zip_path(staged_output: &Path, worker_index: usize) -> Result<PathBuf> {
    let file_name = staged_output
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("Invalid staged ZIP file name: {}", staged_output.display()))?;
    let worker_output =
        staged_output.with_file_name(format!("{file_name}.zip-worker-{worker_index}.zip"));
    temporary_output_path(&worker_output)
}

fn parallel_direct_zip_worker_plan(
    options: &CompressionOptions,
    prepared_files: &[PreparedZipFile],
    plan: ZipParallelPlan,
) -> Option<ZipParallelPlan> {
    if matches!(options.zip_method, ZipCompressionMethod::Stored) {
        return None;
    }
    if prepared_files.len() <= 1 || plan.worker_count <= 1 {
        return None;
    }
    if prepared_files.iter().any(|file| {
        !matches!(
            file.zip_method,
            ZipCompressionMethod::Deflate
                | ZipCompressionMethod::Stored
                | ZipCompressionMethod::Zstd
                | ZipCompressionMethod::Bzip2
                | ZipCompressionMethod::Xz
        )
    }) {
        return None;
    }
    let has_stored_entries = prepared_files
        .iter()
        .any(|file| file.zip_method == ZipCompressionMethod::Stored);
    if has_stored_entries {
        let total_bytes: u64 = prepared_files.iter().map(|file| file.input_len).sum();
        if total_bytes > ZIP_PARALLEL_DIRECT_MIXED_MAX_TOTAL_BYTES
            || prepared_files.len() > ZIP_PARALLEL_DIRECT_MIXED_MAX_FILE_COUNT
        {
            return None;
        }
    }

    let max_file_bytes = prepared_files
        .iter()
        .map(|file| file.input_len)
        .max()
        .unwrap_or(0);
    if max_file_bytes == 0 || max_file_bytes > ZIP_PARALLEL_DIRECT_DEFLATE_MAX_FILE_BYTES {
        return None;
    }

    let budget_workers = ceil_div_u64(
        ZIP_PARALLEL_DIRECT_DEFLATE_MAX_INFLIGHT_INPUT_BYTES,
        max_file_bytes,
    ) as usize;
    let worker_count = plan
        .worker_count
        .min(prepared_files.len())
        .min(budget_workers.max(1));
    if worker_count <= 1 {
        return None;
    }

    let task_count = plan.task_count.max(worker_count).min(prepared_files.len());
    Some(ZipParallelPlan {
        worker_count,
        task_count,
    })
}

fn should_use_direct_serial_zip_archive(
    options: &CompressionOptions,
    prepared_files: &[PreparedZipFile],
) -> bool {
    matches!(
        options.zip_method,
        ZipCompressionMethod::Stored | ZipCompressionMethod::Deflate
    ) && !prepared_files.is_empty()
        && prepared_files.iter().all(|file| {
            matches!(
                file.zip_method,
                ZipCompressionMethod::Stored | ZipCompressionMethod::Deflate
            )
        })
        && prepared_files
            .iter()
            .map(|file| file.input_len)
            .max()
            .unwrap_or(0)
            <= ZIP_PARALLEL_DIRECT_DEFLATE_MAX_FILE_BYTES
}

fn should_use_parallel_deflate_single_file(
    options: &CompressionOptions,
    prepared_files: &[PreparedZipFile],
) -> bool {
    matches!(options.zip_method, ZipCompressionMethod::Deflate)
        && options.thread_count > 1
        && prepared_files.len() == 1
        && prepared_files[0].zip_method == ZipCompressionMethod::Deflate
        && prepared_files[0].input_len >= ZIP_PARALLEL_DEFLATE_MIN_FILE_BYTES
}

fn write_parallel_deflate_multi_file_zip_archive<F>(
    output: File,
    directories: &[PreparedZipDirectory],
    prepared_files: &[PreparedZipFile],
    report: &mut CompressionReport,
    options: &CompressionOptions,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
    staged_output: &Path,
    plan: ZipParallelPlan,
) -> Result<()>
where
    F: FnMut(u64),
{
    let directory_layout = stored_directory_zip_header_layout();
    let mut output = BufWriter::with_capacity(4 * 1024 * 1024, output);
    let mut central_directory_entries =
        Vec::with_capacity(directories.len() + prepared_files.len());
    let mut current_output_offset = 0u64;

    for directory in directories {
        ensure_not_canceled(should_cancel)?;
        let entry_name = directory.archive_path.as_bytes().to_vec();
        let local_header_offset = current_output_offset;
        write_single_entry_zip_local_header(&mut output, &directory_layout, &entry_name, 0, 0, 0)?;
        current_output_offset = current_output_offset
            .checked_add(zip_local_file_record_len(
                &directory_layout,
                entry_name.len(),
                0,
            ))
            .ok_or_else(|| anyhow!("ZIP output offset overflowed"))?;
        central_directory_entries.push(ManualZipCentralDirectoryEntry {
            header_layout: directory_layout,
            entry_name,
            crc32: 0,
            compressed_size: 0,
            uncompressed_size: 0,
            local_header_offset,
            external_attributes: (ZIP_DIRECTORY_UNIX_MODE << 16) | ZIP_DIRECTORY_DOS_ATTRIBUTE,
            chunk_index: None,
        });
    }

    let cancel_requested = Arc::new(AtomicBool::new(false));
    let worker_chunks = split_prepared_zip_files(prepared_files.to_vec(), plan.task_count);
    let shared_tasks = Arc::new(Mutex::new(VecDeque::from(worker_chunks)));
    let (progress_tx, progress_rx) = mpsc::channel();
    let result_channel_capacity = plan
        .worker_count
        .saturating_mul(4)
        .max(1)
        .min(prepared_files.len().max(1));
    let (result_tx, result_rx) = mpsc::sync_channel(result_channel_capacity);
    let mut worker_handles = Vec::with_capacity(plan.worker_count);

    for _ in 0..plan.worker_count {
        let shared_tasks = Arc::clone(&shared_tasks);
        let progress_tx = progress_tx.clone();
        let result_tx = result_tx.clone();
        let cancel_requested = Arc::clone(&cancel_requested);
        let level = options.level;
        worker_handles.push(Some(thread::spawn(move || -> Result<()> {
            loop {
                if cancel_requested.load(Ordering::Relaxed) {
                    break;
                }

                let task = {
                    let mut pending_tasks = shared_tasks
                        .lock()
                        .map_err(|_| anyhow!("ZIP direct worker task queue was poisoned"))?;
                    pending_tasks.pop_front()
                };
                let Some(chunk) = task else {
                    break;
                };

                let result = compress_parallel_zip_file_chunk(
                    chunk,
                    level,
                    &progress_tx,
                    &result_tx,
                    Arc::clone(&cancel_requested),
                );
                if let Err(error) = result {
                    let _ = result_tx.send(Err(error));
                    cancel_requested.store(true, Ordering::Relaxed);
                    break;
                }
            }

            Ok(())
        })));
    }
    drop(progress_tx);
    drop(result_tx);

    let mut pending_entries = BTreeMap::new();
    let mut expected_archive_index = prepared_files
        .first()
        .map(|file| file.archive_index)
        .unwrap_or(0);
    let mut remaining_workers = worker_handles.len();
    let mut written_files = 0usize;
    let mut first_error = None;

    while remaining_workers > 0 {
        if should_cancel() {
            cancel_requested.store(true, Ordering::Relaxed);
        }

        while let Ok(delta) = progress_rx.try_recv() {
            progress(delta);
        }

        match result_rx.recv_timeout(Duration::from_millis(25)) {
            Ok(result) => {
                handle_parallel_zip_file_entry_result(
                    result,
                    &mut pending_entries,
                    &mut expected_archive_index,
                    &mut central_directory_entries,
                    &mut current_output_offset,
                    &mut written_files,
                    &mut output,
                    &mut first_error,
                    &cancel_requested,
                )?;
                while let Ok(more) = result_rx.try_recv() {
                    handle_parallel_zip_file_entry_result(
                        more,
                        &mut pending_entries,
                        &mut expected_archive_index,
                        &mut central_directory_entries,
                        &mut current_output_offset,
                        &mut written_files,
                        &mut output,
                        &mut first_error,
                        &cancel_requested,
                    )?;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
        }

        for handle in &mut worker_handles {
            let Some(join_handle) = handle.as_ref() else {
                continue;
            };
            if !join_handle.is_finished() {
                continue;
            }

            let join_handle = handle.take().unwrap();
            remaining_workers -= 1;

            match join_handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    cancel_requested.store(true, Ordering::Relaxed);
                }
                Err(_) => {
                    if first_error.is_none() {
                        first_error = Some(anyhow!("ZIP direct worker thread panicked"));
                    }
                    cancel_requested.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    while let Ok(delta) = progress_rx.try_recv() {
        progress(delta);
    }
    while let Ok(result) = result_rx.try_recv() {
        handle_parallel_zip_file_entry_result(
            result,
            &mut pending_entries,
            &mut expected_archive_index,
            &mut central_directory_entries,
            &mut current_output_offset,
            &mut written_files,
            &mut output,
            &mut first_error,
            &cancel_requested,
        )?;
    }

    if cancel_requested.load(Ordering::Relaxed) && first_error.is_none() {
        bail!("Operation canceled");
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    if written_files != prepared_files.len() {
        bail!("Parallel ZIP deflate writer did not produce every file entry");
    }

    write_manual_zip_central_directory_and_end(&mut output, &central_directory_entries)?;
    output
        .flush()
        .with_context(|| format!("Failed to flush archive {}", staged_output.display()))?;
    report.files_added = prepared_files.len();
    report.directories_added = directories.len();
    report.input_bytes = prepared_files.iter().map(|file| file.input_len).sum();
    Ok(())
}

fn write_serial_direct_zip_archive<F>(
    output: File,
    directories: &[PreparedZipDirectory],
    prepared_files: &[PreparedZipFile],
    report: &mut CompressionReport,
    options: &CompressionOptions,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
    staged_output: &Path,
) -> Result<()>
where
    F: FnMut(u64),
{
    let directory_layout = stored_directory_zip_header_layout();
    let mut output = BufWriter::with_capacity(1024 * 1024, output);
    let mut central_directory_entries =
        Vec::with_capacity(directories.len() + prepared_files.len());
    let mut current_output_offset = 0u64;

    for directory in directories {
        ensure_not_canceled(should_cancel)?;
        let entry_name = directory.archive_path.as_bytes().to_vec();
        let local_header_offset = current_output_offset;
        write_single_entry_zip_local_header(&mut output, &directory_layout, &entry_name, 0, 0, 0)?;
        current_output_offset = current_output_offset
            .checked_add(zip_local_file_record_len(
                &directory_layout,
                entry_name.len(),
                0,
            ))
            .ok_or_else(|| anyhow!("ZIP output offset overflowed"))?;
        central_directory_entries.push(ManualZipCentralDirectoryEntry {
            header_layout: directory_layout,
            entry_name,
            crc32: 0,
            compressed_size: 0,
            uncompressed_size: 0,
            local_header_offset,
            external_attributes: (ZIP_DIRECTORY_UNIX_MODE << 16) | ZIP_DIRECTORY_DOS_ATTRIBUTE,
            chunk_index: None,
        });
        report.directories_added += 1;
    }

    let mut reusable_input = Vec::new();
    let mut reusable_compressed = Vec::new();
    let mut deflate_compressor = create_zip_whole_buffer_deflate_compressor(options.level)?;

    for file in prepared_files {
        ensure_not_canceled(should_cancel)?;
        let entry_name = file.archive_path.as_bytes().to_vec();
        let crc32 = read_zip_file_bytes_into(
            &file.source_path,
            file.input_len,
            progress,
            should_cancel,
            &mut reusable_input,
        )?;

        let (header_layout, compressed) = match file.zip_method {
            ZipCompressionMethod::Stored => {
                let input_capacity = reusable_input.capacity();
                let input_bytes =
                    std::mem::replace(&mut reusable_input, Vec::with_capacity(input_capacity));
                (stored_file_zip_header_layout(file.input_len), input_bytes)
            }
            ZipCompressionMethod::Deflate => (
                deflate_zip_header_layout(file.input_len),
                compress_zip_whole_buffer_deflate_into(
                    &reusable_input,
                    options.level,
                    &mut deflate_compressor,
                    &mut reusable_compressed,
                )?,
            ),
            ZipCompressionMethod::Zstd => (
                single_entry_zip_header_layout(file.input_len, ZIP_ZSTD_METHOD_ID),
                compress_zstd_bytes(&reusable_input, options.level)?,
            ),
            ZipCompressionMethod::Bzip2 => (
                single_entry_zip_header_layout(file.input_len, ZIP_BZIP2_METHOD_ID),
                compress_bzip2_bytes(&reusable_input, options.level)?,
            ),
            ZipCompressionMethod::Xz => (
                single_entry_zip_header_layout(file.input_len, ZIP_XZ_METHOD_ID),
                compress_xz_bytes(&reusable_input, options.level)?,
            ),
        };
        let compressed_size = compressed.len() as u64;
        reusable_input.clear();

        write_manual_zip_file_entry(
            &mut output,
            ParallelZipFileEntryOutput {
                archive_index: file.archive_index,
                header_layout,
                entry_name,
                compressed,
                crc32,
                compressed_size,
                uncompressed_size: file.input_len,
                external_attributes: ZIP_REGULAR_FILE_UNIX_MODE << 16,
            },
            &mut central_directory_entries,
            &mut current_output_offset,
        )?;
        report.files_added += 1;
        report.input_bytes = report.input_bytes.saturating_add(file.input_len);
    }

    write_manual_zip_central_directory_and_end(&mut output, &central_directory_entries)?;
    output
        .flush()
        .with_context(|| format!("Failed to flush archive {}", staged_output.display()))?;
    Ok(())
}

fn handle_parallel_zip_file_entry_result<W>(
    result: Result<ParallelZipFileEntryOutput>,
    pending_entries: &mut BTreeMap<usize, ParallelZipFileEntryOutput>,
    expected_archive_index: &mut usize,
    central_directory_entries: &mut Vec<ManualZipCentralDirectoryEntry>,
    current_output_offset: &mut u64,
    written_files: &mut usize,
    output: &mut W,
    first_error: &mut Option<anyhow::Error>,
    cancel_requested: &Arc<AtomicBool>,
) -> Result<()>
where
    W: Write + Seek,
{
    match result {
        Ok(entry) => {
            pending_entries.insert(entry.archive_index, entry);
            flush_parallel_zip_file_entries(
                output,
                pending_entries,
                expected_archive_index,
                central_directory_entries,
                current_output_offset,
                written_files,
            )?;
        }
        Err(error) => {
            if first_error.is_none() {
                *first_error = Some(error);
            }
            cancel_requested.store(true, Ordering::Relaxed);
        }
    }

    Ok(())
}

fn flush_parallel_zip_file_entries<W>(
    output: &mut W,
    pending_entries: &mut BTreeMap<usize, ParallelZipFileEntryOutput>,
    expected_archive_index: &mut usize,
    central_directory_entries: &mut Vec<ManualZipCentralDirectoryEntry>,
    current_output_offset: &mut u64,
    written_files: &mut usize,
) -> Result<()>
where
    W: Write + Seek,
{
    while let Some(entry) = pending_entries.remove(expected_archive_index) {
        write_manual_zip_file_entry(
            output,
            entry,
            central_directory_entries,
            current_output_offset,
        )?;
        *expected_archive_index += 1;
        *written_files += 1;
    }

    Ok(())
}

fn write_manual_zip_file_entry<W>(
    output: &mut W,
    entry: ParallelZipFileEntryOutput,
    central_directory_entries: &mut Vec<ManualZipCentralDirectoryEntry>,
    current_output_offset: &mut u64,
) -> Result<()>
where
    W: Write + Seek,
{
    let local_header_offset = *current_output_offset;
    write_single_entry_zip_local_header(
        output,
        &entry.header_layout,
        &entry.entry_name,
        entry.crc32,
        entry.uncompressed_size,
        entry.compressed_size,
    )?;
    output.write_all(&entry.compressed)?;
    *current_output_offset = current_output_offset
        .checked_add(zip_local_file_record_len(
            &entry.header_layout,
            entry.entry_name.len(),
            entry.compressed_size,
        ))
        .ok_or_else(|| anyhow!("ZIP output offset overflowed"))?;
    central_directory_entries.push(ManualZipCentralDirectoryEntry {
        header_layout: entry.header_layout,
        entry_name: entry.entry_name,
        crc32: entry.crc32,
        compressed_size: entry.compressed_size,
        uncompressed_size: entry.uncompressed_size,
        local_header_offset,
        external_attributes: entry.external_attributes,
        chunk_index: None,
    });
    Ok(())
}

fn compress_parallel_zip_file_chunk(
    chunk: ZipWorkerChunk,
    level: CompressionLevel,
    progress_tx: &mpsc::Sender<u64>,
    result_tx: &mpsc::SyncSender<Result<ParallelZipFileEntryOutput>>,
    cancel_requested: Arc<AtomicBool>,
) -> Result<()> {
    let mut pending_progress = 0u64;
    let mut deflate_compressor = create_zip_whole_buffer_deflate_compressor(level)?;
    let mut reusable_input = Vec::new();
    let mut reusable_compressed = Vec::new();

    for file in chunk.files {
        if cancel_requested.load(Ordering::Relaxed) {
            bail!("Operation canceled");
        }

        let entry_name = file.archive_path.as_bytes().to_vec();
        let crc32 = read_parallel_zip_file_bytes_into(
            &file.source_path,
            file.input_len,
            progress_tx,
            &cancel_requested,
            &mut pending_progress,
            &mut reusable_input,
        )?;

        let (header_layout, compressed) = match file.zip_method {
            ZipCompressionMethod::Stored => {
                let cap = reusable_input.capacity();
                let owned = std::mem::replace(&mut reusable_input, Vec::with_capacity(cap));
                (stored_file_zip_header_layout(file.input_len), owned)
            }
            ZipCompressionMethod::Deflate => (
                deflate_zip_header_layout(file.input_len),
                compress_zip_whole_buffer_deflate_into(
                    &reusable_input,
                    level,
                    &mut deflate_compressor,
                    &mut reusable_compressed,
                )?,
            ),
            ZipCompressionMethod::Zstd => (
                single_entry_zip_header_layout(file.input_len, ZIP_ZSTD_METHOD_ID),
                compress_zstd_bytes(&reusable_input, level)?,
            ),
            ZipCompressionMethod::Bzip2 => (
                single_entry_zip_header_layout(file.input_len, ZIP_BZIP2_METHOD_ID),
                compress_bzip2_bytes(&reusable_input, level)?,
            ),
            ZipCompressionMethod::Xz => (
                single_entry_zip_header_layout(file.input_len, ZIP_XZ_METHOD_ID),
                compress_xz_bytes(&reusable_input, level)?,
            ),
        };
        reusable_input.clear();
        let compressed_size = compressed.len() as u64;

        result_tx
            .send(Ok(ParallelZipFileEntryOutput {
                archive_index: file.archive_index,
                header_layout,
                entry_name,
                compressed,
                crc32,
                compressed_size,
                uncompressed_size: file.input_len,
                external_attributes: ZIP_REGULAR_FILE_UNIX_MODE << 16,
            }))
            .map_err(|_| anyhow!("ZIP direct writer result channel disconnected"))?;
    }

    flush_parallel_zip_progress(progress_tx, &mut pending_progress);
    Ok(())
}

fn read_zip_bytes_chunked(
    source_path: &Path,
    expected_len: u64,
    bytes: &mut Vec<u8>,
    mut check_cancel: impl FnMut() -> Result<()>,
    mut on_chunk: impl FnMut(u64),
) -> Result<u32> {
    let mut input = native::open_file_sequential(source_path)
        .with_context(|| format!("Failed to open {}", source_path.display()))?;
    let capacity =
        usize::try_from(expected_len).context("ZIP direct input exceeded addressable memory")?;
    // Reuse already-initialized memory safely without constructing uninitialized `&mut [u8]`.
    if bytes.len() < capacity {
        bytes.resize(capacity, 0);
    } else {
        bytes.truncate(capacity);
    }

    let mut crc = Crc32Hasher::new();
    let mut offset = 0usize;
    while offset < capacity {
        check_cancel()?;
        let read_len = (capacity - offset).min(ZIP_PROGRESS_EMIT_BYTES as usize);
        let slice = &mut bytes[offset..offset + read_len];
        input
            .read_exact(slice)
            .with_context(|| format!("Failed to read ZIP input {}", source_path.display()))?;
        crc.update(slice);
        offset += read_len;
        on_chunk(read_len as u64);
    }

    Ok(crc.finalize())
}

fn read_parallel_zip_file_bytes_into(
    source_path: &Path,
    expected_len: u64,
    progress_tx: &mpsc::Sender<u64>,
    cancel_requested: &Arc<AtomicBool>,
    pending_progress: &mut u64,
    bytes: &mut Vec<u8>,
) -> Result<u32> {
    read_zip_bytes_chunked(
        source_path,
        expected_len,
        bytes,
        || {
            if cancel_requested.load(Ordering::Relaxed) {
                bail!("Operation canceled");
            }
            Ok(())
        },
        |read_len| {
            *pending_progress = pending_progress.saturating_add(read_len);
            if *pending_progress >= ZIP_PROGRESS_EMIT_BYTES {
                flush_parallel_zip_progress(progress_tx, pending_progress);
            }
        },
    )
}

fn read_zip_file_bytes_into<F>(
    source_path: &Path,
    expected_len: u64,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
    bytes: &mut Vec<u8>,
) -> Result<u32>
where
    F: FnMut(u64),
{
    read_zip_bytes_chunked(
        source_path,
        expected_len,
        bytes,
        || ensure_not_canceled(should_cancel),
        |read_len| progress(read_len),
    )
}

fn flush_parallel_zip_progress(progress_tx: &mpsc::Sender<u64>, pending_progress: &mut u64) {
    if *pending_progress > 0 {
        let _ = progress_tx.send(*pending_progress);
        *pending_progress = 0;
    }
}

#[cfg(test)]
fn write_parallel_deflate_single_entry_zip<F>(
    zip_path: &Path,
    file: &PreparedZipFile,
    options: &CompressionOptions,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    F: FnMut(u64),
{
    let header_layout = deflate_zip_header_layout(file.input_len);
    let cancel_requested = Arc::new(AtomicBool::new(false));
    let result = (|| -> Result<()> {
        let mut output = File::create(zip_path)
            .with_context(|| format!("Failed to create parallel ZIP {}", zip_path.display()))?;
        let entry_name_bytes = file.archive_path.as_bytes().to_vec();
        write_single_entry_zip_local_header(
            &mut output,
            &header_layout,
            &entry_name_bytes,
            0,
            file.input_len,
            0,
        )?;
        let file_output = write_parallel_deflate_entry_data(
            &mut output,
            file,
            options,
            progress,
            should_cancel,
            &cancel_requested,
        )?;

        finalize_single_entry_zip_archive(
            &mut output,
            &header_layout,
            &entry_name_bytes,
            file_output.crc32,
            file_output.compressed_size,
            file.input_len,
        )?;
        output
            .flush()
            .with_context(|| format!("Failed to flush parallel ZIP {}", zip_path.display()))?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(zip_path);
    }

    result
}

fn write_parallel_deflate_single_file_zip_archive<F>(
    output: File,
    directories: &[PreparedZipDirectory],
    file: &PreparedZipFile,
    report: &mut CompressionReport,
    options: &CompressionOptions,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
    staged_output: &Path,
) -> Result<()>
where
    F: FnMut(u64),
{
    let mut output = BufWriter::with_capacity(4 * 1024 * 1024, output);
    let directory_layout = stored_directory_zip_header_layout();
    let file_layout = deflate_zip_header_layout(file.input_len);
    let file_entry_name = file.archive_path.as_bytes().to_vec();
    let mut central_directory_entries = Vec::with_capacity(directories.len() + 1);

    for directory in directories {
        ensure_not_canceled(should_cancel)?;
        let entry_name = directory.archive_path.as_bytes().to_vec();
        let local_header_offset = output.stream_position()?;
        write_single_entry_zip_local_header(&mut output, &directory_layout, &entry_name, 0, 0, 0)?;
        central_directory_entries.push(ManualZipCentralDirectoryEntry {
            header_layout: directory_layout,
            entry_name,
            crc32: 0,
            compressed_size: 0,
            uncompressed_size: 0,
            local_header_offset,
            external_attributes: (ZIP_DIRECTORY_UNIX_MODE << 16) | ZIP_DIRECTORY_DOS_ATTRIBUTE,
            chunk_index: None,
        });
    }

    ensure_not_canceled(should_cancel)?;
    let cancel_requested = Arc::new(AtomicBool::new(false));
    let file_local_header_offset = output.stream_position()?;
    write_single_entry_zip_local_header(
        &mut output,
        &file_layout,
        &file_entry_name,
        0,
        file.input_len,
        0,
    )?;
    let file_output = write_parallel_deflate_entry_data(
        &mut output,
        file,
        options,
        progress,
        should_cancel,
        &cancel_requested,
    )?;
    let after_file_data = output.stream_position()?;

    output.seek(SeekFrom::Start(file_local_header_offset))?;
    write_single_entry_zip_local_header(
        &mut output,
        &file_layout,
        &file_entry_name,
        file_output.crc32,
        file.input_len,
        file_output.compressed_size,
    )?;
    output.seek(SeekFrom::Start(after_file_data))?;

    central_directory_entries.push(ManualZipCentralDirectoryEntry {
        header_layout: file_layout,
        entry_name: file_entry_name,
        crc32: file_output.crc32,
        compressed_size: file_output.compressed_size,
        uncompressed_size: file.input_len,
        local_header_offset: file_local_header_offset,
        external_attributes: ZIP_REGULAR_FILE_UNIX_MODE << 16,
        chunk_index: file_output.chunk_index,
    });
    write_manual_zip_central_directory_and_end(&mut output, &central_directory_entries)?;
    output
        .flush()
        .with_context(|| format!("Failed to flush archive {}", staged_output.display()))?;
    report.files_added = 1;
    report.directories_added = directories.len();
    report.input_bytes = file.input_len;
    Ok(())
}

struct ParallelDeflateScratch {
    input_file: File,
    compressor: RawDeflateCompressor,
    chunk_buf: Vec<u8>,
    dictionary_buf: Vec<u8>,
    scratch: Vec<u8>,
}

fn write_parallel_deflate_entry_data<W, F>(
    output: &mut W,
    file: &PreparedZipFile,
    options: &CompressionOptions,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
    cancel_requested: &Arc<AtomicBool>,
) -> Result<ParallelDeflateEntryOutput>
where
    W: Write,
    F: FnMut(u64),
{
    let chunk_specs = parallel_deflate_chunk_specs(file.input_len, options.thread_count.max(1));
    let uniform_chunk_size = chunk_specs.first().map(|s| s.input_len).unwrap_or(0);
    let independent_chunks = matches!(
        options.level,
        CompressionLevel::Fastest | CompressionLevel::Fast | CompressionLevel::Normal
    ) && (2..=ZIP_CHUNK_INDEX_MAX_CHUNKS).contains(&chunk_specs.len())
        && uniform_chunk_size > 0
        && u32::try_from(uniform_chunk_size).is_ok()
        && chunk_specs[..chunk_specs.len() - 1]
            .iter()
            .all(|s| s.input_len == uniform_chunk_size);
    let shared_specs = Arc::new(Mutex::new(VecDeque::from(chunk_specs.clone())));
    let (message_tx, message_rx) = mpsc::channel();
    let worker_count = (options.thread_count.max(1) as usize).min(chunk_specs.len().max(1));
    let mut worker_handles = Vec::with_capacity(worker_count);

    cancel_requested.store(false, Ordering::Relaxed);
    let mmap_shared = File::open(&file.source_path)
        .ok()
        .and_then(|f| try_mmap_file(&f))
        .filter(|m| m.len() as u64 == file.input_len)
        .map(Arc::new);

    if matches!(
        options.level,
        CompressionLevel::Maximum | CompressionLevel::Ultra
    ) && let Some(mmap) = mmap_shared.as_ref()
    {
        ensure_not_canceled(should_cancel)?;
        let iterations = if options.level == CompressionLevel::Ultra {
            3
        } else {
            2
        };
        let compressed = crate::archive::codecs::deflate_optimal::compress_raw_deflate_optimal(
            &mmap[..],
            iterations,
            true,
        );
        ensure_not_canceled(should_cancel)?;
        let crc_chunks: Vec<Crc32Hasher> = mmap[..]
            .par_chunks(1024 * 1024)
            .map(|c| {
                let mut h = Crc32Hasher::new();
                h.update(c);
                h
            })
            .collect();
        let mut combined = Crc32Hasher::new();
        for h in crc_chunks {
            combined.combine(&h);
        }
        output.write_all(&compressed)?;
        progress(mmap.len() as u64);
        return Ok(ParallelDeflateEntryOutput {
            crc32: combined.finalize(),
            compressed_size: compressed.len() as u64,
            chunk_index: None,
        });
    }

    for _ in 0..worker_count {
        let source_path = file.source_path.clone();
        let mmap_worker = mmap_shared.clone();
        let shared_specs = Arc::clone(&shared_specs);
        let cancel_requested = Arc::clone(cancel_requested);
        let message_tx = message_tx.clone();
        let level = options.level;
        let use_dictionary = !independent_chunks;
        worker_handles.push(Some(thread::spawn(move || -> Result<()> {
            if let Some(mmap) = mmap_worker {
                let mut compressor = create_zip_deflate_compressor(level);
                let mut scratch = vec![0u8; ZIP_PARALLEL_DEFLATE_OUTPUT_BUFFER_BYTES];
                loop {
                    if cancel_requested.load(Ordering::Relaxed) {
                        break;
                    }
                    let spec = {
                        let mut pending_specs = shared_specs
                            .lock()
                            .map_err(|_| anyhow!("Parallel deflate task queue was poisoned"))?;
                        pending_specs.pop_front()
                    };
                    let Some(spec) = spec else {
                        break;
                    };

                    let start = spec.offset as usize;
                    let end = start + spec.input_len as usize;
                    let dict_opt = if use_dictionary {
                        let dict_start =
                            start.saturating_sub(ZIP_PARALLEL_DEFLATE_WINDOW_BYTES as usize);
                        (dict_start < start).then_some(&mmap[dict_start..start])
                    } else {
                        None
                    };
                    let chunk_slice = &mmap[start..end];

                    let result = (|| -> Result<ParallelDeflateChunkOutput> {
                        if cancel_requested.load(Ordering::Relaxed) {
                            bail!("Operation canceled");
                        }
                        let mut crc = Crc32Hasher::new();
                        crc.update(chunk_slice);
                        let compressed = if level == CompressionLevel::Fastest && dict_opt.is_none()
                        {
                            crate::archive::codecs::deflate_turbo::compress_raw_deflate(
                                chunk_slice,
                                spec.is_last,
                            )
                        } else {
                            compress_parallel_deflate_bytes_with_compressor_and_scratch(
                                chunk_slice,
                                dict_opt,
                                spec.is_last,
                                &mut compressor,
                                &mut scratch,
                            )?
                        };
                        let _ =
                            message_tx.send(ParallelDeflateWorkerMessage::Progress(spec.input_len));
                        Ok(ParallelDeflateChunkOutput {
                            index: spec.index,
                            compressed,
                            crc,
                        })
                    })();
                    let failed = result.is_err();
                    let _ = message_tx.send(ParallelDeflateWorkerMessage::Chunk(result));
                    if failed {
                        cancel_requested.store(true, Ordering::Relaxed);
                        break;
                    }
                }
                return Ok(());
            }

            let input_file = native::open_file_sequential(&source_path)
                .with_context(|| format!("Failed to open {}", source_path.display()))?;
            let mut tls = ParallelDeflateScratch {
                input_file,
                compressor: create_zip_deflate_compressor(level),
                chunk_buf: Vec::new(),
                dictionary_buf: Vec::new(),
                scratch: vec![0u8; ZIP_PARALLEL_DEFLATE_OUTPUT_BUFFER_BYTES],
            };
            loop {
                if cancel_requested.load(Ordering::Relaxed) {
                    break;
                }

                let spec = {
                    let mut pending_specs = shared_specs
                        .lock()
                        .map_err(|_| anyhow!("Parallel deflate task queue was poisoned"))?;
                    pending_specs.pop_front()
                };
                let Some(spec) = spec else {
                    break;
                };

                let result = compress_parallel_deflate_chunk_reused(
                    &source_path,
                    spec,
                    level,
                    use_dictionary,
                    Arc::clone(&cancel_requested),
                    &message_tx,
                    &mut tls,
                );
                let failed = result.is_err();
                let _ = message_tx.send(ParallelDeflateWorkerMessage::Chunk(result));
                if failed {
                    cancel_requested.store(true, Ordering::Relaxed);
                    break;
                }
            }

            Ok(())
        })));
    }
    drop(message_tx);

    let mut pending_outputs = BTreeMap::new();
    let mut expected_index = 0usize;
    let mut compressed_size = 0u64;
    let mut combined_crc: Option<Crc32Hasher> = None;
    let mut chunk_comp_sizes = independent_chunks.then(|| Vec::with_capacity(chunk_specs.len()));
    let mut remaining_workers = worker_handles.len();
    let mut first_error = None;

    while remaining_workers > 0 {
        if should_cancel() {
            cancel_requested.store(true, Ordering::Relaxed);
        }

        match message_rx.recv_timeout(Duration::from_millis(25)) {
            Ok(ParallelDeflateWorkerMessage::Progress(delta)) => progress(delta),
            Ok(ParallelDeflateWorkerMessage::Chunk(result)) => {
                handle_parallel_deflate_chunk_result(
                    result,
                    &mut pending_outputs,
                    &mut expected_index,
                    &mut combined_crc,
                    &mut compressed_size,
                    &mut chunk_comp_sizes,
                    output,
                    &mut first_error,
                    cancel_requested,
                )?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
        }

        for handle in &mut worker_handles {
            let Some(join_handle) = handle.as_ref() else {
                continue;
            };
            if !join_handle.is_finished() {
                continue;
            }

            let join_handle = handle.take().unwrap();
            remaining_workers -= 1;

            match join_handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    cancel_requested.store(true, Ordering::Relaxed);
                }
                Err(_) => {
                    if first_error.is_none() {
                        first_error = Some(anyhow!("Parallel deflate worker thread panicked"));
                    }
                    cancel_requested.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    while let Ok(message) = message_rx.try_recv() {
        match message {
            ParallelDeflateWorkerMessage::Progress(delta) => progress(delta),
            ParallelDeflateWorkerMessage::Chunk(result) => {
                handle_parallel_deflate_chunk_result(
                    result,
                    &mut pending_outputs,
                    &mut expected_index,
                    &mut combined_crc,
                    &mut compressed_size,
                    &mut chunk_comp_sizes,
                    output,
                    &mut first_error,
                    cancel_requested,
                )?;
            }
        }
    }

    if cancel_requested.load(Ordering::Relaxed) && first_error.is_none() {
        bail!("Operation canceled");
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    if expected_index != chunk_specs.len() {
        bail!("Parallel deflate did not produce every ZIP chunk");
    }

    let crc32 = combined_crc
        .ok_or_else(|| anyhow!("Parallel deflate CRC was not computed"))?
        .finalize();
    let chunk_index = chunk_comp_sizes
        .zip(u32::try_from(uniform_chunk_size).ok())
        .and_then(|(sizes, chunk_uncompressed_bytes)| {
            (sizes.len() == chunk_specs.len()).then_some(ZipChunkIndex {
                chunk_uncompressed_bytes,
                compressed_sizes: sizes,
            })
        });

    Ok(ParallelDeflateEntryOutput {
        crc32,
        compressed_size,
        chunk_index,
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_parallel_deflate_chunk_result<W>(
    result: Result<ParallelDeflateChunkOutput>,
    pending_outputs: &mut BTreeMap<usize, ParallelDeflateChunkOutput>,
    expected_index: &mut usize,
    combined_crc: &mut Option<Crc32Hasher>,
    compressed_size: &mut u64,
    chunk_comp_sizes: &mut Option<Vec<u32>>,
    output: &mut W,
    first_error: &mut Option<anyhow::Error>,
    cancel_requested: &Arc<AtomicBool>,
) -> Result<()>
where
    W: Write,
{
    match result {
        Ok(output_chunk) => {
            pending_outputs.insert(output_chunk.index, output_chunk);
            flush_parallel_deflate_outputs(
                output,
                pending_outputs,
                expected_index,
                combined_crc,
                compressed_size,
                chunk_comp_sizes,
            )?;
        }
        Err(error) => {
            if first_error.is_none() {
                *first_error = Some(error);
            }
            cancel_requested.store(true, Ordering::Relaxed);
        }
    }

    Ok(())
}

fn flush_parallel_deflate_outputs<W>(
    output: &mut W,
    pending_outputs: &mut BTreeMap<usize, ParallelDeflateChunkOutput>,
    expected_index: &mut usize,
    combined_crc: &mut Option<Crc32Hasher>,
    compressed_size: &mut u64,
    chunk_comp_sizes: &mut Option<Vec<u32>>,
) -> Result<()>
where
    W: Write,
{
    while let Some(chunk) = pending_outputs.remove(expected_index) {
        output.write_all(&chunk.compressed)?;
        if let Some(sizes) = chunk_comp_sizes.as_mut() {
            if let Ok(sz) = u32::try_from(chunk.compressed.len()) {
                sizes.push(sz);
            } else {
                *chunk_comp_sizes = None;
            }
        }
        *compressed_size = compressed_size
            .checked_add(chunk.compressed.len() as u64)
            .ok_or_else(|| anyhow!("Parallel ZIP compressed size overflow"))?;
        match combined_crc {
            Some(crc) => crc.combine(&chunk.crc),
            None => *combined_crc = Some(chunk.crc),
        }
        *expected_index += 1;
    }

    Ok(())
}

fn compress_parallel_deflate_chunk_reused(
    source_path: &Path,
    spec: ParallelDeflateChunkSpec,
    level: CompressionLevel,
    use_dictionary: bool,
    cancel_requested: Arc<AtomicBool>,
    message_tx: &mpsc::Sender<ParallelDeflateWorkerMessage>,
    tls: &mut ParallelDeflateScratch,
) -> Result<ParallelDeflateChunkOutput> {
    if cancel_requested.load(Ordering::Relaxed) {
        bail!("Operation canceled");
    }

    let dictionary_len = if use_dictionary {
        spec.offset.min(ZIP_PARALLEL_DEFLATE_WINDOW_BYTES) as usize
    } else {
        0
    };
    if dictionary_len > 0 {
        tls.input_file
            .seek(SeekFrom::Start(spec.offset - dictionary_len as u64))?;
        tls.dictionary_buf.resize(dictionary_len, 0);
        tls.input_file
            .read_exact(&mut tls.dictionary_buf[..dictionary_len])
            .with_context(|| {
                format!(
                    "Failed to read the ZIP preset dictionary from {}",
                    source_path.display()
                )
            })?;
    } else {
        tls.dictionary_buf.clear();
    }

    let target_len = spec.input_len as usize;
    tls.input_file.seek(SeekFrom::Start(spec.offset))?;
    tls.chunk_buf.clear();
    if tls.chunk_buf.capacity() < target_len {
        tls.chunk_buf.reserve(target_len);
    }

    let mut filled = 0usize;
    let mut pending_progress = 0u64;
    while filled < target_len {
        if cancel_requested.load(Ordering::Relaxed) {
            bail!("Operation canceled");
        }

        let want = (target_len - filled).min(ZIP_PROGRESS_EMIT_BYTES as usize);
        let spare = &mut tls.chunk_buf.spare_capacity_mut()[..want];
        let slice = unsafe { std::slice::from_raw_parts_mut(spare.as_mut_ptr() as *mut u8, want) };
        let bytes_read = tls.input_file.read(slice).with_context(|| {
            format!(
                "Failed to read ZIP chunk from {} at offset {}",
                source_path.display(),
                spec.offset + filled as u64
            )
        })?;
        if bytes_read == 0 {
            bail!(
                "Unexpected end of file while reading ZIP chunk from {}",
                source_path.display()
            );
        }

        unsafe {
            tls.chunk_buf.set_len(filled + bytes_read);
        }
        filled += bytes_read;
        pending_progress = pending_progress.saturating_add(bytes_read as u64);
        if pending_progress >= ZIP_PROGRESS_EMIT_BYTES {
            let _ = message_tx.send(ParallelDeflateWorkerMessage::Progress(pending_progress));
            pending_progress = 0;
        }
    }

    if pending_progress > 0 {
        let _ = message_tx.send(ParallelDeflateWorkerMessage::Progress(pending_progress));
    }

    let mut crc = Crc32Hasher::new();
    crc.update(&tls.chunk_buf);
    let dict_opt = (!tls.dictionary_buf.is_empty()).then_some(tls.dictionary_buf.as_slice());
    let compressed = if level == CompressionLevel::Fastest && dict_opt.is_none() {
        crate::archive::codecs::deflate_turbo::compress_raw_deflate(&tls.chunk_buf, spec.is_last)
    } else {
        compress_parallel_deflate_bytes_with_compressor_and_scratch(
            &tls.chunk_buf,
            dict_opt,
            spec.is_last,
            &mut tls.compressor,
            &mut tls.scratch,
        )?
    };

    Ok(ParallelDeflateChunkOutput {
        index: spec.index,
        compressed,
        crc,
    })
}

#[cfg(test)]
fn compress_parallel_deflate_bytes(
    input: &[u8],
    dictionary: Option<&[u8]>,
    is_last: bool,
    level: CompressionLevel,
) -> Result<Vec<u8>> {
    let mut compressor = create_zip_deflate_compressor(level);
    let mut scratch = vec![0u8; ZIP_PARALLEL_DEFLATE_OUTPUT_BUFFER_BYTES];
    compress_parallel_deflate_bytes_with_compressor_and_scratch(
        input,
        dictionary,
        is_last,
        &mut compressor,
        &mut scratch,
    )
}

fn create_zip_whole_buffer_deflate_compressor(
    level: CompressionLevel,
) -> Result<WholeBufferDeflateCompressor> {
    let compression_level = WholeBufferDeflateLevel::new(level.zip_libdeflate_level())
        .map_err(|_| anyhow!("Unsupported ZIP whole-buffer deflate level"))?;
    Ok(WholeBufferDeflateCompressor::new(compression_level))
}

fn compress_zip_whole_buffer_deflate_into(
    input: &[u8],
    level: CompressionLevel,
    compressor: &mut WholeBufferDeflateCompressor,
    scratch: &mut Vec<u8>,
) -> Result<Vec<u8>> {
    if level == CompressionLevel::Fastest {
        return Ok(crate::archive::codecs::deflate_turbo::compress_raw_deflate(
            input, true,
        ));
    }

    if level == CompressionLevel::Maximum {
        let parallel = input.len() >= 2 * 1024 * 1024;
        return Ok(
            crate::archive::codecs::deflate_optimal::compress_raw_deflate_optimal(
                input, 2, parallel,
            ),
        );
    }

    if level == CompressionLevel::Ultra && !input.is_empty() {
        if input.len() <= crate::archive::codecs::zopfli_zip::ZIP_ZOPFLI_MAX_ENTRY_BYTES {
            let output_capacity = compressor.deflate_compress_bound(input.len());
            if scratch.len() < output_capacity {
                scratch.resize(output_capacity, 0);
            }
            let written = compressor
                .deflate_compress(input, &mut scratch[..output_capacity])
                .map_err(|error| anyhow!("Failed to compress a ZIP deflate buffer: {error}"))?;
            if let Ok(zopfli_out) =
                crate::archive::codecs::zopfli_zip::compress_raw_deflate_zopfli(input)
                && zopfli_out.len() < written
            {
                return Ok(zopfli_out);
            }
            return Ok(scratch[..written].to_vec());
        }
        return Ok(
            crate::archive::codecs::deflate_optimal::compress_raw_deflate_optimal(input, 3, true),
        );
    }

    let output_capacity = compressor.deflate_compress_bound(input.len());
    if scratch.len() < output_capacity {
        scratch.resize(output_capacity, 0);
    }
    let written = compressor
        .deflate_compress(input, &mut scratch[..output_capacity])
        .map_err(|error| anyhow!("Failed to compress a ZIP deflate buffer: {error}"))?;

    Ok(scratch[..written].to_vec())
}

fn compress_zstd_bytes(input: &[u8], level: CompressionLevel) -> Result<Vec<u8>> {
    thread_local! {
        static ZIP_ZSTD_COMP: RefCell<Option<(i32, zstd::bulk::Compressor<'static>)>> =
            const { RefCell::new(None) };
    }
    let zstd_level = level.zstd_level() as i32;
    ZIP_ZSTD_COMP.with(|cell| {
        let mut slot = cell.borrow_mut();
        let needs_new = match slot.as_ref() {
            Some((lvl, _)) => *lvl != zstd_level,
            None => true,
        };
        if needs_new {
            let comp = zstd::bulk::Compressor::new(zstd_level)
                .map_err(|error| anyhow!("Failed to initialize ZIP Zstd compressor: {error}"))?;
            *slot = Some((zstd_level, comp));
        }
        slot.as_mut()
            .expect("compressor initialized")
            .1
            .compress(input)
            .map_err(|error| anyhow!("Failed to compress a ZIP Zstd buffer: {error}"))
    })
}

fn compress_bzip2_bytes(input: &[u8], level: CompressionLevel) -> Result<Vec<u8>> {
    let bz_level = BzCompression::new(level.bzip2_level());
    let mut encoder = BzEncoder::new(Vec::new(), bz_level);
    encoder
        .write_all(input)
        .map_err(|error| anyhow!("Failed to compress a ZIP Bzip2 buffer: {error}"))?;
    encoder
        .finish()
        .map_err(|error| anyhow!("Failed to finalize Bzip2 buffer: {error}"))
}

fn compress_xz_bytes(input: &[u8], level: CompressionLevel) -> Result<Vec<u8>> {
    let (sdk_level, target_dict, _, _) = xz_turbo_profile(level);
    let dict_size = effective_lzma_dict_size(target_dict, input.len() as u64);
    let props = LzmaEncProps::new()
        .with_level(sdk_level)
        .with_dict_size(dict_size)
        .with_num_threads(1);
    turbo_encode_xz(
        input,
        &props,
        TurboXzCheck::Crc64,
        LZMA_TURBO_DEFAULT_BLOCK_SIZE,
    )
    .map_err(|error| anyhow!("Failed to compress a ZIP XZ buffer: {error:?}"))
}

const GZIP_LIBDEFLATER_MAX_BYTES: u64 = 512 * 1024 * 1024;
const GZIP_LIBDEFLATER_IN_MEMORY_MAX_BYTES: u64 = 16 * 1024 * 1024;

fn copy_stream_unallocated<R: Read, W: Write>(reader: &mut R, writer: &mut W) -> io::Result<u64> {
    thread_local! {
        static STREAM_COPY_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; native::ARCHIVE_IO_BUF_BYTES]);
    }
    STREAM_COPY_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            total += n as u64;
        }
        Ok(total)
    })
}

fn create_gzip_compressor(level: CompressionLevel) -> Result<WholeBufferDeflateCompressor> {
    let compression_level = WholeBufferDeflateLevel::new(level.gzip_libdeflate_level())
        .map_err(|_| anyhow!("Unsupported gzip compression level"))?;
    Ok(WholeBufferDeflateCompressor::new(compression_level))
}

fn compress_gzip_bytes(
    input: &[u8],
    compressor: &mut WholeBufferDeflateCompressor,
) -> Result<Vec<u8>> {
    let output_capacity = compressor.gzip_compress_bound(input.len());
    let mut output = vec![0u8; output_capacity];
    let written = compressor
        .gzip_compress(input, &mut output)
        .map_err(|error| anyhow!("Failed to compress gzip buffer: {error}"))?;
    output.truncate(written);
    Ok(output)
}

fn create_zip_deflate_compressor(level: CompressionLevel) -> RawDeflateCompressor {
    RawDeflateCompressor::new(GzCompression::new(level.zip_deflate_level()), false)
}

fn compress_parallel_deflate_bytes_with_compressor_and_scratch(
    input: &[u8],
    dictionary: Option<&[u8]>,
    is_last: bool,
    compressor: &mut RawDeflateCompressor,
    scratch: &mut [u8],
) -> Result<Vec<u8>> {
    compressor.reset();
    if let Some(dictionary) = dictionary.filter(|dictionary| !dictionary.is_empty()) {
        compressor
            .set_dictionary(dictionary)
            .context("Failed to configure the ZIP preset dictionary")?;
    }

    let mut output = Vec::with_capacity(input.len() / 2 + 128);
    let mut input_offset = 0usize;
    let final_flush = if is_last {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };

    loop {
        let before_in = compressor.total_in();
        let before_out = compressor.total_out();
        let flush = if input_offset >= input.len() {
            final_flush
        } else {
            FlushCompress::None
        };
        let status = compressor
            .compress(&input[input_offset..], scratch, flush)
            .context("Failed to compress a ZIP deflate chunk")?;
        let consumed = (compressor.total_in() - before_in) as usize;
        let produced = (compressor.total_out() - before_out) as usize;
        input_offset += consumed;
        if produced > 0 {
            output.extend_from_slice(&scratch[..produced]);
        }

        if input_offset >= input.len() {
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
            bail!("ZIP deflate chunk compressor made no forward progress");
        }
    }

    Ok(output)
}

fn parallel_deflate_chunk_specs(
    total_bytes: u64,
    thread_count: u32,
) -> Vec<ParallelDeflateChunkSpec> {
    let thread_count = thread_count.max(1) as u64;
    let target_chunk_bytes = ceil_div_u64(total_bytes, thread_count.saturating_mul(3)).clamp(
        ZIP_PARALLEL_DEFLATE_MIN_CHUNK_BYTES,
        ZIP_PARALLEL_DEFLATE_MAX_CHUNK_BYTES,
    );
    let mut specs = Vec::new();
    let mut offset = 0u64;
    let mut index = 0usize;

    while offset < total_bytes {
        let input_len = (total_bytes - offset).min(target_chunk_bytes);
        specs.push(ParallelDeflateChunkSpec {
            index,
            offset,
            input_len,
            is_last: offset + input_len >= total_bytes,
        });
        offset += input_len;
        index += 1;
    }

    specs
}

fn single_entry_zip_header_layout(
    uncompressed_size: u64,
    method: u16,
) -> SingleEntryZipHeaderLayout {
    let use_zip64 = uncompressed_size > ZIP64_U32_MAX;
    let version_needed = if use_zip64 { 45 } else { 20 };
    let version_made_by = (3u16 << 8) | version_needed;
    let general_purpose_flag = ZIP_UTF8_GENERAL_PURPOSE_FLAG;
    let last_modified = DateTime::default_for_write();
    let (last_mod_date, last_mod_time): (u16, u16) = last_modified.into();

    SingleEntryZipHeaderLayout {
        version_needed,
        version_made_by,
        general_purpose_flag,
        method,
        last_mod_time,
        last_mod_date,
        use_zip64,
    }
}

fn deflate_zip_header_layout(uncompressed_size: u64) -> SingleEntryZipHeaderLayout {
    single_entry_zip_header_layout(uncompressed_size, ZIP_DEFLATE_METHOD_ID)
}

fn stored_directory_zip_header_layout() -> SingleEntryZipHeaderLayout {
    let version_needed = 20;
    let version_made_by = (3u16 << 8) | version_needed;
    let last_modified = DateTime::default_for_write();
    let (last_mod_date, last_mod_time): (u16, u16) = last_modified.into();

    SingleEntryZipHeaderLayout {
        version_needed,
        version_made_by,
        general_purpose_flag: ZIP_UTF8_GENERAL_PURPOSE_FLAG,
        method: ZIP_STORED_METHOD_ID,
        last_mod_time,
        last_mod_date,
        use_zip64: false,
    }
}

fn stored_file_zip_header_layout(uncompressed_size: u64) -> SingleEntryZipHeaderLayout {
    let use_zip64 = uncompressed_size > ZIP64_U32_MAX;
    let version_needed = if use_zip64 { 45 } else { 20 };
    let version_made_by = (3u16 << 8) | version_needed;
    let last_modified = DateTime::default_for_write();
    let (last_mod_date, last_mod_time): (u16, u16) = last_modified.into();

    SingleEntryZipHeaderLayout {
        version_needed,
        version_made_by,
        general_purpose_flag: ZIP_UTF8_GENERAL_PURPOSE_FLAG,
        method: ZIP_STORED_METHOD_ID,
        last_mod_time,
        last_mod_date,
        use_zip64,
    }
}

fn zip_local_file_record_len(
    layout: &SingleEntryZipHeaderLayout,
    entry_name_len: usize,
    compressed_size: u64,
) -> u64 {
    let zip64_extra_len = if layout.use_zip64 { 20u64 } else { 0u64 };
    30u64 + entry_name_len as u64 + zip64_extra_len + compressed_size
}

fn write_single_entry_zip_local_header<W: Write>(
    output: &mut W,
    layout: &SingleEntryZipHeaderLayout,
    entry_name: &[u8],
    crc32: u32,
    uncompressed_size: u64,
    compressed_size: u64,
) -> Result<()> {
    write_u32(output, ZIP_LOCAL_FILE_HEADER_SIGNATURE)?;
    write_u16(output, layout.version_needed)?;
    write_u16(output, layout.general_purpose_flag)?;
    write_u16(output, layout.method)?;
    write_u16(output, layout.last_mod_time)?;
    write_u16(output, layout.last_mod_date)?;
    write_u32(output, crc32)?;
    if layout.use_zip64 {
        write_u32(output, u32::MAX)?;
        write_u32(output, u32::MAX)?;
    } else {
        write_u32(
            output,
            u32::try_from(compressed_size)
                .context("ZIP compressed size overflowed 32-bit local header field")?,
        )?;
        write_u32(
            output,
            u32::try_from(uncompressed_size)
                .context("ZIP uncompressed size overflowed 32-bit local header field")?,
        )?;
    }
    write_u16(
        output,
        u16::try_from(entry_name.len()).context("ZIP entry name is too long")?,
    )?;
    let local_extra_len = if layout.use_zip64 { 20u16 } else { 0u16 };
    write_u16(output, local_extra_len)?;
    output.write_all(entry_name)?;
    if layout.use_zip64 {
        write_u16(output, 0x0001)?;
        write_u16(output, 16)?;
        write_u64(output, uncompressed_size)?;
        write_u64(output, compressed_size)?;
    }
    Ok(())
}

#[cfg(test)]
fn finalize_single_entry_zip_archive<W>(
    output: &mut W,
    layout: &SingleEntryZipHeaderLayout,
    entry_name: &[u8],
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
) -> Result<()>
where
    W: Write + Seek,
{
    if !layout.use_zip64 && (compressed_size > ZIP64_U32_MAX || uncompressed_size > ZIP64_U32_MAX) {
        bail!("Parallel ZIP entry exceeded the non-ZIP64 size limits");
    }

    let local_header_offset = 0u64;
    output.seek(SeekFrom::Start(0))?;
    write_single_entry_zip_local_header(
        output,
        layout,
        entry_name,
        crc32,
        uncompressed_size,
        compressed_size,
    )?;

    let central_directory_offset = output.seek(SeekFrom::End(0))?;
    write_single_entry_zip_central_directory_entry(
        output,
        layout,
        entry_name,
        crc32,
        compressed_size,
        uncompressed_size,
        local_header_offset,
        ZIP_REGULAR_FILE_UNIX_MODE << 16,
        &[],
    )?;
    let central_directory_size = output
        .stream_position()?
        .checked_sub(central_directory_offset)
        .ok_or_else(|| anyhow!("ZIP central directory position underflow"))?;
    write_manual_zip_end_of_central_directory(
        output,
        layout.version_made_by,
        layout.version_needed,
        1,
        central_directory_size,
        central_directory_offset,
        layout.use_zip64,
    )
}

fn write_manual_zip_central_directory_and_end<W>(
    output: &mut W,
    entries: &[ManualZipCentralDirectoryEntry],
) -> Result<()>
where
    W: Write + Seek,
{
    let central_directory_offset = output.stream_position()?;
    let mut version_needed = 20u16;
    let mut version_made_by = (3u16 << 8) | version_needed;
    let mut requires_zip64 = false;

    for entry in entries {
        let extra_tail = entry
            .chunk_index
            .as_ref()
            .and_then(encode_zip_chunk_index_extra)
            .unwrap_or_default();
        write_single_entry_zip_central_directory_entry(
            output,
            &entry.header_layout,
            &entry.entry_name,
            entry.crc32,
            entry.compressed_size,
            entry.uncompressed_size,
            entry.local_header_offset,
            entry.external_attributes,
            &extra_tail,
        )?;
        version_needed = version_needed.max(entry.header_layout.version_needed);
        version_made_by = version_made_by.max(entry.header_layout.version_made_by);
        requires_zip64 |=
            entry.header_layout.use_zip64 || entry.local_header_offset > ZIP64_U32_MAX;
    }

    let central_directory_size = output
        .stream_position()?
        .checked_sub(central_directory_offset)
        .ok_or_else(|| anyhow!("ZIP central directory position underflow"))?;
    write_manual_zip_end_of_central_directory(
        output,
        version_made_by,
        version_needed,
        entries.len() as u64,
        central_directory_size,
        central_directory_offset,
        requires_zip64,
    )
}

fn write_manual_zip_end_of_central_directory<W>(
    output: &mut W,
    version_made_by: u16,
    version_needed: u16,
    entry_count: u64,
    central_directory_size: u64,
    central_directory_offset: u64,
    requires_zip64: bool,
) -> Result<()>
where
    W: Write + Seek,
{
    let needs_zip64 = requires_zip64
        || entry_count > u16::MAX as u64
        || central_directory_size > ZIP64_U32_MAX
        || central_directory_offset > ZIP64_U32_MAX;
    let archive_version_needed = if needs_zip64 {
        version_needed.max(45)
    } else {
        version_needed
    };
    let archive_version_made_by = if needs_zip64 {
        version_made_by.max((3u16 << 8) | 45)
    } else {
        version_made_by
    };

    if needs_zip64 {
        let zip64_eocd_offset = output.stream_position()?;
        write_u32(output, ZIP64_END_OF_CENTRAL_DIRECTORY_SIGNATURE)?;
        write_u64(output, 44)?;
        write_u16(output, archive_version_made_by)?;
        write_u16(output, archive_version_needed)?;
        write_u32(output, 0)?;
        write_u32(output, 0)?;
        write_u64(output, entry_count)?;
        write_u64(output, entry_count)?;
        write_u64(output, central_directory_size)?;
        write_u64(output, central_directory_offset)?;

        write_u32(output, ZIP64_END_OF_CENTRAL_DIRECTORY_LOCATOR_SIGNATURE)?;
        write_u32(output, 0)?;
        write_u64(output, zip64_eocd_offset)?;
        write_u32(output, 1)?;
    }

    write_u32(output, ZIP_END_OF_CENTRAL_DIRECTORY_SIGNATURE)?;
    write_u16(output, 0)?;
    write_u16(output, 0)?;
    if needs_zip64 {
        write_u16(output, u16::MAX)?;
        write_u16(output, u16::MAX)?;
        write_u32(output, u32::MAX)?;
        write_u32(output, u32::MAX)?;
    } else {
        write_u16(
            output,
            u16::try_from(entry_count).context("ZIP entry count overflowed 16-bit EOCD field")?,
        )?;
        write_u16(
            output,
            u16::try_from(entry_count).context("ZIP entry count overflowed 16-bit EOCD field")?,
        )?;
        write_u32(
            output,
            u32::try_from(central_directory_size)
                .context("ZIP central directory size overflowed 32-bit EOCD field")?,
        )?;
        write_u32(
            output,
            u32::try_from(central_directory_offset)
                .context("ZIP central directory offset overflowed 32-bit EOCD field")?,
        )?;
    }
    write_u16(output, 0)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_single_entry_zip_central_directory_entry<W: Write>(
    output: &mut W,
    layout: &SingleEntryZipHeaderLayout,
    entry_name: &[u8],
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    external_attributes: u32,
    extra_tail: &[u8],
) -> Result<()> {
    let use_zip64_sizes = layout.use_zip64;
    let use_zip64_offset = local_header_offset > ZIP64_U32_MAX;
    let zip64_extra_bytes =
        (if use_zip64_sizes { 16 } else { 0 }) + (if use_zip64_offset { 8 } else { 0 });
    let zip64_total = if zip64_extra_bytes > 0 {
        4u16.checked_add(zip64_extra_bytes)
            .ok_or_else(|| anyhow!("ZIP central directory extra field length overflow"))?
    } else {
        0u16
    };
    let (emit_extra_tail, central_extra_len) = match u16::try_from(extra_tail.len())
        .ok()
        .and_then(|tail_len| zip64_total.checked_add(tail_len))
    {
        Some(total) => (true, total),
        None => (false, zip64_total),
    };

    write_u32(output, ZIP_CENTRAL_DIRECTORY_HEADER_SIGNATURE)?;
    write_u16(output, layout.version_made_by)?;
    write_u16(output, layout.version_needed)?;
    write_u16(output, layout.general_purpose_flag)?;
    write_u16(output, layout.method)?;
    write_u16(output, layout.last_mod_time)?;
    write_u16(output, layout.last_mod_date)?;
    write_u32(output, crc32)?;
    if use_zip64_sizes {
        write_u32(output, u32::MAX)?;
        write_u32(output, u32::MAX)?;
    } else {
        write_u32(
            output,
            u32::try_from(compressed_size)
                .context("ZIP compressed size overflowed 32-bit central directory field")?,
        )?;
        write_u32(
            output,
            u32::try_from(uncompressed_size)
                .context("ZIP uncompressed size overflowed 32-bit central directory field")?,
        )?;
    }
    write_u16(
        output,
        u16::try_from(entry_name.len()).context("ZIP entry name is too long")?,
    )?;
    write_u16(output, central_extra_len)?;
    write_u16(output, 0)?;
    write_u16(output, 0)?;
    write_u16(output, 0)?;
    write_u32(output, external_attributes)?;
    if use_zip64_offset {
        write_u32(output, u32::MAX)?;
    } else {
        write_u32(
            output,
            u32::try_from(local_header_offset)
                .context("ZIP local header offset overflowed 32-bit central directory field")?,
        )?;
    }
    output.write_all(entry_name)?;
    if zip64_extra_bytes > 0 {
        write_u16(output, 0x0001)?;
        write_u16(output, zip64_extra_bytes)?;
        if use_zip64_sizes {
            write_u64(output, uncompressed_size)?;
            write_u64(output, compressed_size)?;
        }
        if use_zip64_offset {
            write_u64(output, local_header_offset)?;
        }
    }
    if emit_extra_tail && !extra_tail.is_empty() {
        output.write_all(extra_tail)?;
    }
    Ok(())
}

fn write_u16<W: Write>(writer: &mut W, value: u16) -> io::Result<()> {
    writer.write_all(&value.to_le_bytes())
}

fn write_u32<W: Write>(writer: &mut W, value: u32) -> io::Result<()> {
    writer.write_all(&value.to_le_bytes())
}

fn write_u64<W: Write>(writer: &mut W, value: u64) -> io::Result<()> {
    writer.write_all(&value.to_le_bytes())
}

fn add_zip_directory(
    writer: &mut zip::ZipWriter<BufWriter<File>>,
    archive_path: &Path,
    options: &CompressionOptions,
    report: &mut CompressionReport,
    seen_entries: &mut HashSet<String>,
) -> Result<()> {
    let entry_name = normalize_zip_directory_path(archive_path)?;
    if !seen_entries.insert(entry_name.clone()) {
        return Ok(());
    }

    writer
        .add_directory(&entry_name, zip_directory_options(options, 0o755))
        .with_context(|| format!("Failed to add directory {} to ZIP archive", entry_name))?;
    report.directories_added += 1;
    Ok(())
}

fn add_zip_file<F>(
    writer: &mut zip::ZipWriter<BufWriter<File>>,
    source: &Path,
    archive_path: &Path,
    options: &CompressionOptions,
    zip_method: ZipCompressionMethod,
    report: &mut CompressionReport,
    seen_entries: &mut HashSet<String>,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    F: FnMut(u64),
{
    let entry_name = normalize_zip_file_path(archive_path)?;
    if !seen_entries.insert(entry_name.clone()) {
        bail!("Duplicate archive entry name: {entry_name}");
    }

    let metadata = source
        .metadata()
        .with_context(|| format!("Failed to inspect {}", source.display()))?;
    let mut input = native::open_file_sequential(source)
        .with_context(|| format!("Failed to open {}", source.display()))?;

    writer
        .start_file(&entry_name, zip_file_options(options, zip_method, 0o644))
        .with_context(|| format!("Failed to add file {} to ZIP archive", entry_name))?;
    copy_with_progress(&mut input, writer, progress, should_cancel)
        .with_context(|| format!("Failed to write {} into ZIP archive", source.display()))?;
    report.files_added += 1;
    report.input_bytes += metadata.len();
    Ok(())
}

fn add_sources_to_tar<W, F>(
    builder: &mut TarBuilder<W>,
    sources: &[PathBuf],
    report: &mut CompressionReport,
    seen_entries: &mut HashSet<String>,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    W: Write,
    F: FnMut(u64),
{
    for source in sources {
        ensure_not_canceled(should_cancel)?;
        if !source.exists() {
            bail!("Compression source not found: {}", source.display());
        }

        let root_name = source
            .file_name()
            .ok_or_else(|| anyhow!("Failed to derive an archive name from {}", source.display()))?;
        let source_canonical = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
        add_source_to_tar_with_canonical(
            builder,
            source,
            &source_canonical,
            None,
            &PathBuf::from(root_name),
            report,
            seen_entries,
            excluded_paths,
            excluded_outputs,
            progress,
            should_cancel,
        )?;
    }
    Ok(())
}

struct PreparedTarDir {
    source_path: PathBuf,
    archive_path: PathBuf,
    entry_name: String,
}

struct PreparedTarFile {
    source_path: PathBuf,
    archive_path: PathBuf,
    metadata: fs::Metadata,
    sort_key: (bool, String, String, String),
}

fn collect_tar_entries_clustered(
    source: &Path,
    source_canonical: &Path,
    prefetched_meta: Option<fs::Metadata>,
    archive_path: &Path,
    dirs: &mut Vec<PreparedTarDir>,
    files: &mut Vec<PreparedTarFile>,
    seen_collection: &mut HashSet<String>,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()> {
    ensure_not_canceled(should_cancel)?;
    if is_path_excluded(source_canonical, excluded_paths, excluded_outputs) {
        return Ok(());
    }

    let metadata = match prefetched_meta {
        Some(meta) if !meta.file_type().is_symlink() => meta,
        _ => fs::metadata(source)
            .with_context(|| format!("Failed to inspect {}", source.display()))?,
    };

    if metadata.is_dir() {
        let entry_name = normalize_tar_entry_path(archive_path)?;
        if seen_collection.insert(format!("dir:{entry_name}")) {
            dirs.push(PreparedTarDir {
                source_path: source.to_path_buf(),
                archive_path: archive_path.to_path_buf(),
                entry_name,
            });
        }

        let mut children = fs::read_dir(source)
            .with_context(|| format!("Failed to enumerate {}", source.display()))?
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("Failed to read {}", source.display()))?;
        children.sort_by_key(|entry| entry.path());

        for child in children {
            let child_path = child.path();
            let child_name = child.file_name();
            let (child_canonical, child_meta) =
                dir_entry_canonical_and_meta(source_canonical, &child);
            if excluded_paths
                .iter()
                .any(|path| child_canonical == *path || child_canonical.starts_with(path))
            {
                continue;
            }
            if excluded_outputs.iter().any(|path| path == &child_canonical) {
                continue;
            }

            collect_tar_entries_clustered(
                &child_path,
                &child_canonical,
                child_meta,
                &archive_path.join(child_name),
                dirs,
                files,
                seen_collection,
                excluded_paths,
                excluded_outputs,
                should_cancel,
            )?;
        }
        return Ok(());
    }

    if !metadata.is_file() {
        bail!("Unsupported compression source type: {}", source.display());
    }

    let entry_name = normalize_tar_entry_path(archive_path)?;
    if !seen_collection.insert(format!("file:{entry_name}")) {
        bail!("Duplicate archive entry name: {entry_name}");
    }

    let (ext, filename, lower_path) = solid_sort_key(&entry_name);
    let incomp = is_likely_incompressible_path(source);
    files.push(PreparedTarFile {
        source_path: source.to_path_buf(),
        archive_path: archive_path.to_path_buf(),
        metadata,
        sort_key: (incomp, ext, filename, lower_path),
    });
    Ok(())
}

fn add_sources_to_tar_clustered<W, F>(
    builder: &mut TarBuilder<W>,
    sources: &[PathBuf],
    report: &mut CompressionReport,
    seen_entries: &mut HashSet<String>,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    W: Write,
    F: FnMut(u64),
{
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut seen_collection = HashSet::new();

    for source in sources {
        ensure_not_canceled(should_cancel)?;
        if !source.exists() {
            bail!("Compression source not found: {}", source.display());
        }
        let root_name = source
            .file_name()
            .ok_or_else(|| anyhow!("Failed to derive an archive name from {}", source.display()))?;
        let source_canonical = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
        collect_tar_entries_clustered(
            source,
            &source_canonical,
            None,
            &PathBuf::from(root_name),
            &mut dirs,
            &mut files,
            &mut seen_collection,
            excluded_paths,
            excluded_outputs,
            should_cancel,
        )?;
    }

    dirs.sort_by(|a, b| a.entry_name.cmp(&b.entry_name));
    files.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
    let compressible_end = files.partition_point(|f| !f.sort_key.0);
    if compressible_end >= 4 {
        crate::archive::codecs::solid_cluster::cluster_files_for_solid_reuse(
            &mut files[..compressible_end],
            16 * 1024 * 1024,
            |f| f.source_path.as_path(),
            |f| f.metadata.len(),
        );
    }

    for dir in dirs {
        ensure_not_canceled(should_cancel)?;
        add_tar_directory(
            builder,
            &dir.source_path,
            &dir.archive_path,
            report,
            seen_entries,
        )?;
    }

    for file in files {
        ensure_not_canceled(should_cancel)?;
        add_tar_file(
            builder,
            &file.source_path,
            &file.metadata,
            &file.archive_path,
            report,
            seen_entries,
            progress,
            should_cancel,
        )?;
    }

    Ok(())
}

fn add_source_to_tar_with_canonical<W, F>(
    builder: &mut TarBuilder<W>,
    source: &Path,
    source_canonical: &Path,
    prefetched_meta: Option<fs::Metadata>,
    archive_path: &Path,
    report: &mut CompressionReport,
    seen_entries: &mut HashSet<String>,
    excluded_paths: &[PathBuf],
    excluded_outputs: &[PathBuf],
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    W: Write,
    F: FnMut(u64),
{
    ensure_not_canceled(should_cancel)?;
    if is_path_excluded(source_canonical, excluded_paths, excluded_outputs) {
        return Ok(());
    }

    let metadata = match prefetched_meta {
        Some(meta) if !meta.file_type().is_symlink() => meta,
        _ => fs::metadata(source)
            .with_context(|| format!("Failed to inspect {}", source.display()))?,
    };

    if metadata.is_dir() {
        add_tar_directory(builder, source, archive_path, report, seen_entries)?;

        let mut children = fs::read_dir(source)
            .with_context(|| format!("Failed to enumerate {}", source.display()))?
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("Failed to read {}", source.display()))?;
        children.sort_by_key(|entry| entry.path());

        for child in children {
            let child_path = child.path();
            let child_name = child.file_name();
            let (child_canonical, child_meta) =
                dir_entry_canonical_and_meta(source_canonical, &child);
            if excluded_paths
                .iter()
                .any(|path| child_canonical == *path || child_canonical.starts_with(path))
            {
                continue;
            }
            if excluded_outputs.iter().any(|path| path == &child_canonical) {
                continue;
            }

            add_source_to_tar_with_canonical(
                builder,
                &child_path,
                &child_canonical,
                child_meta,
                &archive_path.join(child_name),
                report,
                seen_entries,
                excluded_paths,
                excluded_outputs,
                progress,
                should_cancel,
            )?;
        }
        return Ok(());
    }

    if !metadata.is_file() {
        bail!("Unsupported compression source type: {}", source.display());
    }

    add_tar_file(
        builder,
        source,
        &metadata,
        archive_path,
        report,
        seen_entries,
        progress,
        should_cancel,
    )
}

fn add_tar_directory<W>(
    builder: &mut TarBuilder<W>,
    source: &Path,
    archive_path: &Path,
    report: &mut CompressionReport,
    seen_entries: &mut HashSet<String>,
) -> Result<()>
where
    W: Write,
{
    let entry_name = normalize_tar_entry_path(archive_path)?;
    if !seen_entries.insert(format!("dir:{entry_name}")) {
        return Ok(());
    }

    builder
        .append_dir(&entry_name, source)
        .with_context(|| format!("Failed to add directory {} to TAR archive", entry_name))?;
    report.directories_added += 1;
    Ok(())
}

fn add_tar_file<W, F>(
    builder: &mut TarBuilder<W>,
    source: &Path,
    metadata: &fs::Metadata,
    archive_path: &Path,
    report: &mut CompressionReport,
    seen_entries: &mut HashSet<String>,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<()>
where
    W: Write,
    F: FnMut(u64),
{
    let entry_name = normalize_tar_entry_path(archive_path)?;
    if !seen_entries.insert(format!("file:{entry_name}")) {
        bail!("Duplicate archive entry name: {entry_name}");
    }

    let input = native::open_file_sequential(source)
        .with_context(|| format!("Failed to open {}", source.display()))?;

    let mut header = TarHeader::new_gnu();
    header.set_metadata_in_mode(metadata, TarHeaderMode::Complete);
    let mut input = ProgressReader::new(input, progress, should_cancel);
    builder
        .append_data(&mut header, &entry_name, &mut input)
        .with_context(|| format!("Failed to add file {} to TAR archive", entry_name))?;
    report.files_added += 1;
    report.input_bytes += metadata.len();
    Ok(())
}

fn extract_stream_to_destination<R, F>(
    reader: &mut R,
    destination: &Path,
    report: &mut ExtractionReport,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
    scan_files: bool,
    expected_size: Option<u64>,
) -> Result<()>
where
    R: Read + ?Sized,
    F: FnMut(u64),
{
    let atomic_replace = scan_files || destination.exists();
    let write_target = if atomic_replace {
        temporary_output_path(destination)?
    } else {
        destination.to_path_buf()
    };

    let result = (|| -> Result<()> {
        let output = File::create(&write_target)
            .with_context(|| format!("Failed to create {}", write_target.display()))?;
        if let Some(sz) = expected_size {
            native::preallocate_file(&output, sz);
        }
        let buf_cap = expected_size
            .map(|s| (s as usize).clamp(64 * 1024, 2 * 1024 * 1024))
            .unwrap_or(1024 * 1024);
        let mut buffered_output = BufWriter::with_capacity(buf_cap, output);
        copy_with_progress(reader, &mut buffered_output, progress, should_cancel)
            .with_context(|| format!("Failed to extract {}", destination.display()))?;
        buffered_output
            .flush()
            .with_context(|| format!("Failed to flush {}", write_target.display()))?;
        drop(buffered_output);

        if scan_files {
            let name = destination
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown");
            amsi_scan_staged_file(
                name,
                &write_target,
                &ExtractOptions {
                    scan_files: true,
                    ..ExtractOptions::default()
                },
            )?;
        }
        if atomic_replace {
            commit_staged_output_file(&write_target, destination)?;
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&write_target);
        if let Some(parent) = destination.parent() {
            let _ = remove_empty_directories_upward(parent, destination.parent());
        }
    } else {
        report.files_written += 1;
    }

    result
}

struct CommittedArchiveOutput {
    archive_path: PathBuf,
    output_bytes: u64,
}

fn commit_staged_archive_output(
    staged_output: &Path,
    destination: &Path,
    split_volume_size: Option<u64>,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<CommittedArchiveOutput> {
    let output_bytes = staged_output
        .metadata()
        .with_context(|| format!("Failed to inspect archive {}", staged_output.display()))?
        .len();

    if let Some(volume_size) = split_volume_size {
        let archive_path = split_staged_output_file_into_volumes(
            staged_output,
            destination,
            volume_size,
            should_cancel,
        )?;
        return Ok(CommittedArchiveOutput {
            archive_path,
            output_bytes,
        });
    }

    commit_staged_output_file(staged_output, destination)?;
    Ok(CommittedArchiveOutput {
        archive_path: destination.to_path_buf(),
        output_bytes,
    })
}

fn temporary_output_path(destination: &Path) -> Result<PathBuf> {
    let parent = destination.parent().ok_or_else(|| {
        anyhow!(
            "Cannot determine the parent folder for {}",
            destination.display()
        )
    })?;
    let file_name = destination
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("Invalid destination file name: {}", destination.display()))?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    for attempt in 0..1024u32 {
        let candidate = parent.join(format!(
            ".{file_name}.fastzip-part-{}-{timestamp}-{attempt}",
            std::process::id()
        ));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }

    bail!(
        "Failed to allocate a temporary output path for {}",
        destination.display()
    )
}

fn commit_staged_output_file(staged_output: &Path, destination: &Path) -> Result<()> {
    platform::replace_file_atomic(staged_output, destination).with_context(|| {
        format!(
            "Failed to replace {} with {}",
            destination.display(),
            staged_output.display()
        )
    })
}

fn commit_split_volume_set_with<F>(
    destination: &Path,
    staged_parts: &[PathBuf],
    final_parts: &[PathBuf],
    mut rename_fn: F,
) -> Result<()>
where
    F: FnMut(&Path, &Path) -> io::Result<()>,
{
    if destination.is_dir() {
        bail!(
            "Cannot replace directory with archive: {}",
            destination.display()
        );
    }
    for final_part in final_parts {
        if final_part.is_dir() {
            bail!(
                "Cannot replace directory with split volume: {}",
                final_part.display()
            );
        }
    }

    let mut existing_set: HashSet<PathBuf> = HashSet::new();
    let mut existing_old: Vec<PathBuf> = Vec::new();
    let mut push_existing = |path: PathBuf| {
        if path.is_file() && existing_set.insert(path.clone()) {
            existing_old.push(path);
        }
    };

    push_existing(destination.to_path_buf());
    for existing_part in collect_existing_split_volume_paths(destination)? {
        push_existing(existing_part);
    }
    for final_part in final_parts {
        push_existing(final_part.clone());
    }

    let mut backups: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(existing_old.len());
    for old_path in existing_old {
        let backup_path = temporary_output_path(&old_path)?;
        if let Err(err) = rename_fn(&old_path, &backup_path) {
            for (orig, backup) in backups.into_iter().rev() {
                let _ = fs::rename(&backup, &orig);
            }
            return Err(err).with_context(|| format!("Failed to back up {}", old_path.display()));
        }
        backups.push((old_path, backup_path));
    }

    let mut published: Vec<(&Path, &Path)> = Vec::with_capacity(staged_parts.len());
    for (staged_part, final_part) in staged_parts.iter().zip(final_parts.iter()) {
        if let Err(err) = rename_fn(staged_part, final_part) {
            for (staged_orig, published_final) in published.into_iter().rev() {
                if fs::rename(published_final, staged_orig).is_err() {
                    let _ = fs::remove_file(published_final);
                }
            }
            for (orig, backup) in backups.into_iter().rev() {
                let _ = fs::rename(&backup, &orig);
            }
            return Err(err).with_context(|| {
                format!(
                    "Failed to publish {} into {}",
                    staged_part.display(),
                    final_part.display()
                )
            });
        }
        published.push((staged_part.as_path(), final_part.as_path()));
    }

    for (_, backup) in backups {
        let _ = fs::remove_file(&backup);
    }
    Ok(())
}

fn split_staged_output_file_into_volumes(
    staged_output: &Path,
    destination: &Path,
    volume_size: u64,
    should_cancel: &mut impl FnMut() -> bool,
) -> Result<PathBuf> {
    let total_bytes = staged_output
        .metadata()
        .with_context(|| format!("Failed to inspect archive {}", staged_output.display()))?
        .len();
    let part_count: u32 = ceil_div_u64(total_bytes.max(1), volume_size.max(1))
        .try_into()
        .map_err(|_| anyhow!("Split volume count overflowed"))?;
    let width = 3usize.max(part_count.to_string().len());
    let final_parts = (1..=part_count)
        .map(|part_index| split_volume_output_path(destination, part_index, width))
        .collect::<Result<Vec<_>>>()?;
    let staged_parts = final_parts
        .iter()
        .map(|path| temporary_output_path(path))
        .collect::<Result<Vec<_>>>()?;

    let result = (|| -> Result<()> {
        let mut input = File::open(staged_output)
            .with_context(|| format!("Failed to open {}", staged_output.display()))?;
        let mut buffer = vec![0u8; 1024 * 1024];

        for staged_part in &staged_parts {
            ensure_not_canceled(should_cancel)?;
            let mut remaining = volume_size;
            let mut wrote_bytes = 0u64;
            let part_file = File::create(staged_part)
                .with_context(|| format!("Failed to create {}", staged_part.display()))?;
            let mut output = BufWriter::with_capacity(1024 * 1024, part_file);

            while remaining > 0 {
                ensure_not_canceled(should_cancel)?;
                let read_len = remaining.min(buffer.len() as u64) as usize;
                let bytes_read = input
                    .read(&mut buffer[..read_len])
                    .with_context(|| format!("Failed to read {}", staged_output.display()))?;
                if bytes_read == 0 {
                    break;
                }

                output
                    .write_all(&buffer[..bytes_read])
                    .with_context(|| format!("Failed to write {}", staged_part.display()))?;
                wrote_bytes = wrote_bytes.saturating_add(bytes_read as u64);
                remaining = remaining.saturating_sub(bytes_read as u64);
            }

            output
                .flush()
                .with_context(|| format!("Failed to flush {}", staged_part.display()))?;
            if wrote_bytes == 0 {
                bail!(
                    "Failed to split archive into volume {}",
                    staged_part.display()
                );
            }
        }

        commit_split_volume_set_with(
            destination,
            &staged_parts,
            &final_parts,
            platform::replace_file_atomic,
        )?;

        fs::remove_file(staged_output)
            .with_context(|| format!("Failed to remove {}", staged_output.display()))?;
        Ok(())
    })();

    if result.is_err() {
        for staged_part in staged_parts {
            let _ = fs::remove_file(staged_part);
        }
    }

    result?;
    Ok(final_parts[0].clone())
}

fn remove_empty_directories_upward(start: &Path, stop_at: Option<&Path>) -> Result<()> {
    let stop_at = stop_at.and_then(|path| fs::canonicalize(path).ok());
    let mut current = Some(start.to_path_buf());

    while let Some(path) = current {
        if stop_at.as_ref().is_some_and(|stop| stop == &path) {
            break;
        }

        match fs::remove_dir(&path) {
            Ok(()) => {
                current = path.parent().map(Path::to_path_buf);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                current = path.parent().map(Path::to_path_buf);
            }
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => break,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Failed to clean up temporary directory {}", path.display())
                });
            }
        }
    }

    Ok(())
}

fn copy_with_progress<R, W, F>(
    reader: &mut R,
    writer: &mut W,
    progress: &mut F,
    should_cancel: &mut impl FnMut() -> bool,
) -> io::Result<u64>
where
    R: Read + ?Sized,
    W: Write,
    F: FnMut(u64),
{
    thread_local! {
        static IO_COPY_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; 1024 * 1024]);
    }
    IO_COPY_BUF.with(|cell| {
        let mut buffer = cell.borrow_mut();
        let mut total = 0u64;

        loop {
            if should_cancel() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Operation canceled",
                ));
            }
            let bytes_read = reader.read(&mut buffer)?;
            if bytes_read == 0 {
                break;
            }

            writer.write_all(&buffer[..bytes_read])?;
            total += bytes_read as u64;
            progress(bytes_read as u64);
        }

        Ok(total)
    })
}

struct ProgressReader<'a, R, F, C> {
    inner: R,
    progress: &'a mut F,
    should_cancel: &'a mut C,
}

impl<'a, R, F, C> ProgressReader<'a, R, F, C> {
    fn new(inner: R, progress: &'a mut F, should_cancel: &'a mut C) -> Self {
        Self {
            inner,
            progress,
            should_cancel,
        }
    }
}

impl<R, F, C> Read for ProgressReader<'_, R, F, C>
where
    R: Read,
    F: FnMut(u64),
    C: FnMut() -> bool,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if (self.should_cancel)() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            ));
        }

        let bytes_read = self.inner.read(buf)?;
        if bytes_read > 0 {
            (self.progress)(bytes_read as u64);
        }
        Ok(bytes_read)
    }
}

fn ensure_not_canceled(should_cancel: &mut impl FnMut() -> bool) -> Result<()> {
    if should_cancel() {
        bail!("Operation canceled");
    }
    Ok(())
}

fn ceil_div_u64(value: u64, divisor: u64) -> u64 {
    if divisor == 0 {
        return value;
    }
    value.saturating_add(divisor - 1) / divisor
}

fn effective_zip_method_for_path(
    path: &Path,
    input_len: u64,
    options: &CompressionOptions,
) -> ZipCompressionMethod {
    if matches!(options.zip_method, ZipCompressionMethod::Stored)
        || (!is_likely_incompressible_path(path) && !is_incompressible_by_sample(path, input_len))
    {
        options.zip_method
    } else {
        ZipCompressionMethod::Stored
    }
}

fn zip_file_options<'a>(
    options: &'a CompressionOptions,
    zip_method: ZipCompressionMethod,
    unix_permissions: u32,
) -> ZipFileOptions<'a, ()> {
    let zip_method = zip_method.to_zip_method();
    let compression_level = match zip_method {
        CompressionMethod::Stored => None,
        CompressionMethod::Zstd => Some(options.level.zstd_level()),
        CompressionMethod::Deflated => Some(i64::from(options.level.zip_deflate_level())),
        _ => options.level.zip_level(),
    };

    let file_options = ZipFileOptions::default()
        .compression_method(zip_method)
        .compression_level(compression_level)
        .unix_permissions(unix_permissions);
    if let Some(password) = options.password() {
        file_options.with_aes_encryption(ZipAesMode::Aes256, password)
    } else {
        file_options
    }
}

fn zip_directory_options(options: &CompressionOptions, unix_permissions: u32) -> SimpleFileOptions {
    let compression_level = match options.zip_method {
        ZipCompressionMethod::Stored => None,
        ZipCompressionMethod::Zstd => Some(options.level.zstd_level()),
        ZipCompressionMethod::Deflate => Some(i64::from(options.level.zip_deflate_level())),
        _ => options.level.zip_level(),
    };

    SimpleFileOptions::default()
        .compression_method(options.zip_method.to_zip_method())
        .compression_level(compression_level)
        .unix_permissions(unix_permissions)
}

fn normalize_zip_file_path(path: &Path) -> Result<String> {
    normalize_zip_path(path, false)
}

fn normalize_zip_directory_path(path: &Path) -> Result<String> {
    normalize_zip_path(path, true)
}

fn normalize_tar_entry_path(path: &Path) -> Result<String> {
    normalize_zip_path(path, false)
}

fn normalize_zip_path(path: &Path, trailing_slash: bool) -> Result<String> {
    let sanitized = sanitize_relative_path(path);
    if sanitized.as_os_str().is_empty() {
        bail!("Archive entry path is empty");
    }

    let mut value = sanitized
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().replace('\\', "/")),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if value.is_empty() {
        bail!("Archive entry path is empty");
    }
    if trailing_slash && !value.ends_with('/') {
        value.push('/');
    }
    Ok(value)
}

pub(crate) fn resolve_output_path(
    relative: &Path,
    options: &ExtractOptions,
    plan: &ExtractPathPlan,
) -> Result<PathBuf> {
    if let Some(path) = plan.renamed_path(relative) {
        return Ok(path.clone());
    }

    if options.keep_paths {
        return Ok(options.output_dir.join(relative));
    }

    let file_name = relative.file_name().ok_or_else(|| {
        anyhow!(
            "Failed to derive a flat output file name from {}",
            relative.display()
        )
    })?;
    Ok(options.output_dir.join(file_name))
}

#[cfg(target_os = "windows")]
pub(crate) fn amsi_scan_data(file_name: &str, data: &[u8], options: &ExtractOptions) -> Result<()> {
    if !options.scan_files {
        return Ok(());
    }
    let Some(session) = crate::amsi::AmsiSession::new() else {
        anyhow::bail!(
            "AMSI scan unavailable while extracting '{}' — extraction blocked (fail closed)",
            file_name
        );
    };
    match session.scan(file_name, data) {
        crate::amsi::AmsiResult::Clean => Ok(()),
        crate::amsi::AmsiResult::Detected(score) => {
            anyhow::bail!(
                "AMSI detected malware in file '{}' (score {score}) — extraction blocked",
                file_name
            );
        }
        crate::amsi::AmsiResult::BlockedByPolicy(score) => {
            anyhow::bail!(
                "AMSI blocked file '{}' by administrator policy (code {score}) — extraction blocked",
                file_name
            );
        }
        crate::amsi::AmsiResult::TooLarge { len, max } => {
            anyhow::bail!(
                "AMSI scan skipped for '{}' because {len} bytes exceeds the {max}-byte single-buffer scan limit",
                file_name
            );
        }
        crate::amsi::AmsiResult::Unavailable => {
            anyhow::bail!(
                "AMSI scanner became unavailable for '{}' — extraction blocked",
                file_name
            );
        }
        crate::amsi::AmsiResult::ScanFailed(hr) => {
            anyhow::bail!(
                "AMSI scan failed for '{}' (HRESULT 0x{:08x}) — extraction blocked",
                file_name,
                hr as u32
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn amsi_scan_data(
    _file_name: &str,
    _data: &[u8],
    _options: &ExtractOptions,
) -> Result<()> {
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn amsi_scan_staged_file(
    file_name: &str,
    staged_path: &Path,
    options: &ExtractOptions,
) -> Result<()> {
    if !options.scan_files {
        return Ok(());
    }
    let len = fs::metadata(staged_path)
        .with_context(|| {
            format!(
                "Failed to inspect staged output for AMSI scan: {}",
                staged_path.display()
            )
        })?
        .len();
    let max = crate::amsi::AMSI_MAX_SCAN_BYTES as u64;
    if len > max {
        anyhow::bail!(
            "AMSI scan skipped for '{}' because {len} bytes exceeds the {max}-byte single-buffer scan limit",
            file_name
        );
    }
    let data = fs::read(staged_path).with_context(|| {
        format!(
            "Failed to read staged output for AMSI scan: {}",
            staged_path.display()
        )
    })?;
    amsi_scan_data(file_name, &data, options)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn amsi_scan_staged_file(
    _file_name: &str,
    _staged_path: &Path,
    _options: &ExtractOptions,
) -> Result<()> {
    Ok(())
}

pub(crate) fn ensure_directory_cached(
    path: &Path,
    report: &mut ExtractionReport,
    known_dirs: &mut HashSet<PathBuf>,
) -> Result<()> {
    if path.as_os_str().is_empty() || known_dirs.contains(path) {
        return Ok(());
    }
    create_directory(path, report)?;
    known_dirs.insert(path.to_path_buf());
    Ok(())
}

pub(crate) fn prepare_output_file_cached(
    destination: &Path,
    overwrite_mode: OverwriteMode,
    report: &mut ExtractionReport,
    known_dirs: &mut HashSet<PathBuf>,
) -> Result<bool> {
    if let Some(parent) = destination.parent() {
        ensure_directory_cached(parent, report, known_dirs)?;
    }

    if destination.exists() {
        match overwrite_mode {
            OverwriteMode::Overwrite => {
                if destination.is_dir() {
                    bail!(
                        "Cannot overwrite directory with file: {}",
                        destination.display()
                    );
                }
                Ok(true)
            }
            OverwriteMode::Skip => Ok(false),
            OverwriteMode::Error => bail!(
                "Refusing to overwrite existing file {}",
                destination.display()
            ),
        }
    } else {
        Ok(true)
    }
}

pub(crate) fn prepare_output_file(
    destination: &Path,
    overwrite_mode: OverwriteMode,
    report: &mut ExtractionReport,
) -> Result<bool> {
    if let Some(parent) = destination.parent() {
        create_directory(parent, report)?;
    }

    if destination.exists() {
        match overwrite_mode {
            OverwriteMode::Overwrite => {
                if destination.is_dir() {
                    bail!(
                        "Cannot overwrite directory with file: {}",
                        destination.display()
                    );
                }
                Ok(true)
            }
            OverwriteMode::Skip => Ok(false),
            OverwriteMode::Error => bail!(
                "Refusing to overwrite existing file {}",
                destination.display()
            ),
        }
    } else {
        Ok(true)
    }
}

pub(crate) fn create_directory(path: &Path, report: &mut ExtractionReport) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }

    if path.exists() {
        if path.is_dir() {
            return Ok(());
        }
        bail!(
            "Expected a directory path, found a file at {}",
            path.display()
        );
    }

    fs::create_dir_all(path)
        .with_context(|| format!("Failed to create directory {}", path.display()))?;
    report.directories_created += 1;
    Ok(())
}

pub(crate) fn sanitize_relative_path(path: &Path) -> PathBuf {
    let mut sanitized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => sanitized.push(value),
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => {}
        }
    }
    sanitized
}

pub(crate) fn contains_unsafe_components(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(
            component,
            Component::Prefix(_) | Component::RootDir | Component::ParentDir
        )
    })
}

pub(crate) fn single_file_output_name(path: &Path, suffix: &str) -> Result<OsString> {
    let file_name = path
        .file_name()
        .ok_or_else(|| anyhow!("Archive path is missing a file name"))?;
    let file_name = file_name.to_string_lossy();

    if !file_name.to_ascii_lowercase().ends_with(suffix) {
        bail!(
            "Archive {} does not end with the expected suffix {}",
            path.display(),
            suffix
        );
    }

    let output_name = &file_name[..file_name.len() - suffix.len()];
    if output_name.is_empty() {
        bail!("Failed to derive an output name from {}", path.display());
    }

    Ok(OsString::from(output_name))
}

pub(crate) fn normalize_archive_rel_path(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(v) => Some(v.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Resolve user exclusion patterns (e.g., `node_modules`, `.git`, `*.tmp`) against staged source paths.
pub fn resolve_excluded_paths(sources: &[PathBuf], patterns: &[String]) -> Vec<PathBuf> {
    let cleaned_patterns: Vec<String> = patterns
        .iter()
        .map(|p| p.trim().replace('\\', "/"))
        .filter(|p| !p.is_empty())
        .collect();
    if cleaned_patterns.is_empty() {
        return Vec::new();
    }

    let mut excluded = Vec::new();
    for source in sources {
        collect_excluded_for_source(source, source, &cleaned_patterns, &mut excluded);
    }
    excluded.sort();
    excluded.dedup();
    excluded
}

fn collect_excluded_for_source(
    root: &Path,
    current: &Path,
    patterns: &[String],
    excluded: &mut Vec<PathBuf>,
) {
    let file_name = current
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rel_path = current
        .strip_prefix(root)
        .ok()
        .map(normalize_archive_rel_path)
        .unwrap_or_else(|| file_name.clone());

    if patterns
        .iter()
        .any(|pat| matches_exclusion_pattern(pat, &file_name, &rel_path))
    {
        excluded.push(current.to_path_buf());
        return;
    }

    if current.is_dir() {
        if let Ok(entries) = fs::read_dir(current) {
            for entry in entries.flatten() {
                collect_excluded_for_source(root, &entry.path(), patterns, excluded);
            }
        }
    }
}

fn matches_exclusion_pattern(pattern: &str, name: &str, rel_path: &str) -> bool {
    let pat = pattern.trim_matches('/');
    if pat.is_empty() {
        return false;
    }
    let eq = |a: &str, b: &str| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };

    if pat.contains('*') || pat.contains('?') {
        wildcard_match(pat, name) || (!rel_path.is_empty() && wildcard_match(pat, rel_path))
    } else {
        eq(pat, name) || (!rel_path.is_empty() && eq(pat, rel_path))
    }
}

fn wildcard_match(pattern: &str, candidate: &str) -> bool {
    let p: Vec<char> = if cfg!(windows) {
        pattern.to_ascii_lowercase().chars().collect()
    } else {
        pattern.chars().collect()
    };
    let s: Vec<char> = if cfg!(windows) {
        candidate.to_ascii_lowercase().chars().collect()
    } else {
        candidate.chars().collect()
    };

    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star, mut match_idx) = (None, 0usize);

    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            match_idx = si;
            pi += 1;
        } else if let Some(star_idx) = star {
            pi = star_idx + 1;
            match_idx += 1;
            si = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Decompress as RawDeflateDecompressor;
    use flate2::FlushDecompress;
    use tempfile::tempdir;

    #[test]
    fn parallel_raw_deflate_chunks_round_trip() {
        let payload = vec![b'Z'; 24 * 1024 * 1024];
        let specs = parallel_deflate_chunk_specs(payload.len() as u64, 4);
        assert!(specs.len() > 1);

        let mut encoded = Vec::new();
        for spec in specs {
            let start = spec.offset as usize;
            let end = start + spec.input_len as usize;
            let dictionary_start = start.saturating_sub(ZIP_PARALLEL_DEFLATE_WINDOW_BYTES as usize);
            let dictionary =
                (dictionary_start < start).then_some(&payload[dictionary_start..start]);
            let chunk = compress_parallel_deflate_bytes(
                &payload[start..end],
                dictionary,
                spec.is_last,
                CompressionLevel::Fastest,
            )
            .unwrap();
            encoded.extend_from_slice(&chunk);
        }

        let mut decoder = RawDeflateDecompressor::new(false);
        let mut decoded = vec![0u8; payload.len()];
        let status = decoder
            .decompress(&encoded, &mut decoded, FlushDecompress::Finish)
            .unwrap();
        assert_eq!(status, FlateStatus::StreamEnd);
        assert_eq!(decoded, payload);
    }

    #[test]
    fn writes_parallel_single_entry_zip_archives() {
        let temp = tempdir().unwrap();
        let source_path = temp.path().join("payload.bin");
        let payload = vec![b'Q'; 40 * 1024 * 1024];
        fs::write(&source_path, &payload).unwrap();
        let zip_path = temp.path().join("parallel-single.zip");
        let prepared = PreparedZipFile {
            source_path: source_path.clone(),
            archive_path: "payload.bin".to_string(),
            archive_index: 0,
            input_len: payload.len() as u64,
            zip_method: ZipCompressionMethod::Deflate,
        };

        write_parallel_deflate_single_entry_zip(
            &zip_path,
            &prepared,
            &CompressionOptions {
                format: CompressionFormat::Zip,
                level: CompressionLevel::Fastest,
                zip_method: ZipCompressionMethod::Deflate,
                thread_count: 4,
                ..CompressionOptions::default()
            },
            &mut |_delta| {},
            &mut || false,
        )
        .unwrap();

        let file = File::open(&zip_path).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        let mut entry = archive.by_name("payload.bin").unwrap();
        let mut decoded = Vec::new();
        entry.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, payload);
        assert_eq!(entry.compression(), CompressionMethod::Deflated);
    }

    #[test]
    fn suggests_parent_output_dir_for_matching_wrapped_root() {
        let archive = Path::new("demo").join("notes.zip");
        let entries = vec![
            ArchiveEntry {
                path: PathBuf::from("notes"),
                is_dir: true,
                uncompressed_size: None,
                compressed_size: None,
            },
            ArchiveEntry {
                path: PathBuf::from("notes/chapter1.txt"),
                is_dir: false,
                uncompressed_size: Some(12),
                compressed_size: Some(8),
            },
        ];

        assert_eq!(
            suggested_extract_output_dir(&archive, &entries, true),
            PathBuf::from("demo")
        );
    }

    #[test]
    fn keeps_default_output_dir_when_archive_is_not_wrapped_by_matching_root() {
        let archive = Path::new("demo").join("notes.zip");
        let entries = vec![ArchiveEntry {
            path: PathBuf::from("chapter1.txt"),
            is_dir: false,
            uncompressed_size: Some(12),
            compressed_size: Some(8),
        }];

        assert_eq!(
            suggested_extract_output_dir(&archive, &entries, true),
            Path::new("demo").join("notes")
        );
    }

    #[test]
    fn keeps_default_output_dir_for_flat_extraction() {
        let archive = Path::new("demo").join("notes.zip");
        let entries = vec![ArchiveEntry {
            path: PathBuf::from("notes/chapter1.txt"),
            is_dir: false,
            uncompressed_size: Some(12),
            compressed_size: Some(8),
        }];

        assert_eq!(
            suggested_extract_output_dir(&archive, &entries, false),
            Path::new("demo").join("notes")
        );
    }

    #[test]
    fn selective_plan_keeps_selected_files_and_folders() {
        let entries = vec![
            ArchiveEntry {
                path: PathBuf::from("docs"),
                is_dir: true,
                uncompressed_size: None,
                compressed_size: None,
            },
            ArchiveEntry {
                path: PathBuf::from("docs/guide.md"),
                is_dir: false,
                uncompressed_size: Some(10),
                compressed_size: Some(8),
            },
            ArchiveEntry {
                path: PathBuf::from("src/main.rs"),
                is_dir: false,
                uncompressed_size: Some(20),
                compressed_size: Some(15),
            },
            ArchiveEntry {
                path: PathBuf::from("other.txt"),
                is_dir: false,
                uncompressed_size: Some(5),
                compressed_size: Some(5),
            },
        ];

        let plan = ExtractPathPlan::from_selected_entries(&entries, &[PathBuf::from("docs")]);
        assert!(!plan.should_skip(Path::new("docs")));
        assert!(!plan.should_skip(Path::new("docs/guide.md")));
        assert!(plan.should_skip(Path::new("src/main.rs")));
        assert!(plan.should_skip(Path::new("other.txt")));
    }

    #[test]
    fn resolves_exclusion_patterns_against_sources() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("proj");
        fs::create_dir_all(proj.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(proj.join("src")).unwrap();
        fs::write(proj.join("node_modules/pkg/index.js"), b"skip").unwrap();
        fs::write(proj.join("src/app.ts"), b"keep").unwrap();
        fs::write(proj.join("debug.tmp"), b"skip").unwrap();

        let excluded = resolve_excluded_paths(
            std::slice::from_ref(&proj),
            &["node_modules".to_string(), "*.tmp".to_string()],
        );
        assert!(excluded.contains(&proj.join("node_modules")));
        assert!(excluded.contains(&proj.join("debug.tmp")));
        assert!(!excluded.contains(&proj.join("src/app.ts")));
    }

    #[test]
    fn zip_chunk_index_extra_roundtrip_and_blaze_compat() {
        let index = ZipChunkIndex {
            chunk_uncompressed_bytes: 1_048_576,
            compressed_sizes: vec![120_000, 118_500, 95_000],
        };
        let encoded = encode_zip_chunk_index_extra(&index).expect("chunk index should encode");
        assert_eq!(&encoded[..2], &ZIP_CHUNK_INDEX_EXTRA_ID.to_le_bytes());

        let expected_comp: u64 = index.compressed_sizes.iter().map(|&s| s as u64).sum();
        let expected_uncomp: u64 = 2 * 1_048_576 + 500_000;
        assert_eq!(
            parse_zip_chunk_index_extra(&encoded, expected_comp, expected_uncomp),
            Some(index.clone())
        );

        // Compatibility with blazezip 0x7A42 extra field ID.
        let mut blaze_encoded = encoded.clone();
        blaze_encoded[..2].copy_from_slice(&ZIP_BLAZE_CHUNK_INDEX_EXTRA_ID.to_le_bytes());
        assert_eq!(
            parse_zip_chunk_index_extra(&blaze_encoded, expected_comp, expected_uncomp),
            Some(index)
        );

        // Reject mismatched compressed or uncompressed sizes, and truncated bodies.
        assert!(
            parse_zip_chunk_index_extra(&encoded, expected_comp + 1, expected_uncomp).is_none()
        );
        assert!(parse_zip_chunk_index_extra(&encoded, expected_comp, 1_048_576).is_none());
        assert!(
            parse_zip_chunk_index_extra(
                &encoded[..encoded.len() - 1],
                expected_comp,
                expected_uncomp
            )
            .is_none()
        );
    }

    #[test]
    fn parallel_single_file_zip_writes_chunk_index_and_extracts_parallel() {
        let dir = tempdir().unwrap();
        let input_path = dir.path().join("big_payload.log");
        let payload: Vec<u8> = (0..(9 * 1024 * 1024 + 321))
            .map(|i| b"2026-12-09T03:00:00Z fastzip-parallel-zip-chunk-index-test\n"[i % 59])
            .collect();
        fs::write(&input_path, &payload).unwrap();

        let normal_zip = dir.path().join("normal.zip");
        let opts = CompressionOptions {
            format: CompressionFormat::Zip,
            level: CompressionLevel::Normal,
            thread_count: 4,
            ..CompressionOptions::default()
        };
        create_archive_from_sources(
            std::slice::from_ref(&input_path),
            &[],
            &normal_zip,
            opts,
            &mut |_| {},
            &mut || false,
        )
        .unwrap();

        let file = File::open(&normal_zip).unwrap();
        let mut archive = ZipArchive::new(BufReader::new(file)).unwrap();
        assert_eq!(archive.len(), 1);
        let raw = archive.by_index_raw(0).unwrap();
        let extra = raw
            .extra_data()
            .expect("Normal single-file parallel ZIP should embed chunk index extra field");
        assert!(
            parse_zip_chunk_index_extra(extra, raw.compressed_size(), raw.size()).is_some(),
            "0x5A46 chunk index should validate against entry sizes"
        );
        drop(raw);
        drop(archive);

        let out_dir = dir.path().join("out");
        fs::create_dir_all(&out_dir).unwrap();
        let ext_opts = ExtractOptions {
            output_dir: out_dir.clone(),
            overwrite_mode: OverwriteMode::Overwrite,
            ..ExtractOptions::default()
        };
        extract_zip(
            &normal_zip,
            &ext_opts,
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(fs::read(out_dir.join("big_payload.log")).unwrap(), payload);

        let report = super::test::test_archive(&normal_zip, None).unwrap();
        assert!(report.is_healthy());
        assert_eq!(report.bytes_read, payload.len() as u64);

        // Maximum/Ultra keeps 32 KiB cross-chunk preset dictionary and omits chunk index.
        let max_zip = dir.path().join("maximum.zip");
        let max_opts = CompressionOptions {
            format: CompressionFormat::Zip,
            level: CompressionLevel::Maximum,
            thread_count: 4,
            ..CompressionOptions::default()
        };
        create_archive_from_sources(
            &[input_path],
            &[],
            &max_zip,
            max_opts,
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        let max_file = File::open(&max_zip).unwrap();
        let mut max_archive = ZipArchive::new(BufReader::new(max_file)).unwrap();
        let max_raw = max_archive.by_index_raw(0).unwrap();
        let has_chunk_index = max_raw
            .extra_data()
            .and_then(|e| parse_zip_chunk_index_extra(e, max_raw.compressed_size(), max_raw.size()))
            .is_some();
        assert!(!has_chunk_index);
    }

    #[test]
    fn incompressible_path_and_sampling_classify_accurately() {
        assert!(!is_likely_incompressible_path(Path::new("backup.tar")));
        assert!(!is_likely_incompressible_path(Path::new("audio.wav")));
        assert!(is_likely_incompressible_path(Path::new("stream.lz4")));
        assert!(is_likely_incompressible_path(Path::new("font.woff2")));
        assert!(is_likely_incompressible_path(Path::new("icon.png")));

        let dir = tempfile::tempdir().unwrap();
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let next_byte = |state: &mut u64| -> u8 {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            (*state >> 56) as u8
        };

        let rand_path = dir.path().join("opaque.bin");
        let rand_buf: Vec<u8> = (0..(1536 * 1024)).map(|_| next_byte(&mut x)).collect();
        fs::write(&rand_path, &rand_buf).unwrap();
        assert!(is_incompressible_by_sample(
            &rand_path,
            rand_buf.len() as u64
        ));

        let comp_path = dir.path().join("compressible.bin");
        let comp_buf = vec![0x42u8; 1536 * 1024];
        fs::write(&comp_path, &comp_buf).unwrap();
        assert!(!is_incompressible_by_sample(
            &comp_path,
            comp_buf.len() as u64
        ));

        let mut half_buf: Vec<u8> = (0..(768 * 1024)).map(|_| next_byte(&mut x)).collect();
        half_buf.resize(1536 * 1024, 0u8);
        let half_path = dir.path().join("half.bin");
        fs::write(&half_path, &half_buf).unwrap();
        assert!(!is_incompressible_by_sample(
            &half_path,
            half_buf.len() as u64
        ));
    }

    #[test]
    fn tar_file_compressed_into_zip_uses_deflate_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let tar_path = dir.path().join("silesia.tar");
        let zip_path = dir.path().join("silesia.zip");
        let out_dir = dir.path().join("out");

        let mut tar_data = Vec::with_capacity(128 * 1024);
        let pattern =
            b"SILESIA_TAR_HEADER_AND_REPETITIVE_TEXT_PAYLOAD_FOR_DEFLATE_CHECK_0123456789\n";
        while tar_data.len() < 128 * 1024 {
            tar_data.extend_from_slice(pattern);
        }
        fs::write(&tar_path, &tar_data).unwrap();

        let opts = CompressionOptions {
            format: CompressionFormat::Zip,
            level: CompressionLevel::Normal,
            ..CompressionOptions::default()
        };
        create_archive_from_sources(
            std::slice::from_ref(&tar_path),
            &[],
            &zip_path,
            opts,
            &mut |_| {},
            &mut || false,
        )
        .unwrap();

        {
            let file = File::open(&zip_path).unwrap();
            let mut archive = ZipArchive::new(BufReader::new(file)).unwrap();
            let mut entry = archive.by_index(0).unwrap();
            assert_eq!(entry.compression(), CompressionMethod::Deflated);
            assert!(
                entry.compressed_size() < entry.size() / 2,
                "expected Deflate compression on .tar input, got {} / {}",
                entry.compressed_size(),
                entry.size()
            );
            let mut roundtrip = Vec::new();
            entry.read_to_end(&mut roundtrip).unwrap();
            assert_eq!(roundtrip, tar_data);
        }

        fs::create_dir_all(&out_dir).unwrap();
        super::native::NativeBackend
            .extract_archive_with_progress_and_cancel(
                &zip_path,
                ArchiveFormat::Zip,
                &ExtractOptions {
                    output_dir: out_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    ..ExtractOptions::default()
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(fs::read(out_dir.join("silesia.tar")).unwrap(), tar_data);
    }

    #[test]
    fn magic_byte_executable_and_delta_detection() {
        let dir = tempfile::tempdir().unwrap();

        let make_pe = |machine: u16| -> Vec<u8> {
            let mut b = vec![0u8; 256];
            b[0..2].copy_from_slice(b"MZ");
            b[60..64].copy_from_slice(&128u32.to_le_bytes());
            b[128..132].copy_from_slice(b"PE\0\0");
            b[132..134].copy_from_slice(&machine.to_le_bytes());
            b
        };
        let pe_x64 = dir.path().join("x64.dll");
        fs::write(&pe_x64, make_pe(0x8664)).unwrap();
        assert_eq!(
            detect_executable_filter(&pe_x64),
            Some(SevenZExecutableFilter::X86)
        );

        let pe_arm = dir.path().join("arm64.dll");
        fs::write(&pe_arm, make_pe(0xAA64)).unwrap();
        assert_eq!(
            detect_executable_filter(&pe_arm),
            Some(SevenZExecutableFilter::Arm64)
        );

        let mut elf_arm = vec![0u8; 64];
        elf_arm[0..4].copy_from_slice(b"\x7FELF");
        elf_arm[5] = 1; // LE
        elf_arm[18..20].copy_from_slice(&183u16.to_le_bytes());
        let elf_path = dir.path().join("libfoo.so");
        fs::write(&elf_path, &elf_arm).unwrap();
        assert_eq!(
            detect_executable_filter(&elf_path),
            Some(SevenZExecutableFilter::Arm64)
        );

        let mut elf_be = vec![0u8; 64];
        elf_be[0..4].copy_from_slice(b"\x7FELF");
        elf_be[5] = 2; // BE
        elf_be[18..20].copy_from_slice(&62u16.to_be_bytes());
        let elf_be_path = dir.path().join("libbar.so.1");
        fs::write(&elf_be_path, &elf_be).unwrap();
        assert_eq!(
            detect_executable_filter(&elf_be_path),
            Some(SevenZExecutableFilter::X86)
        );

        let mut macho_arm = vec![0u8; 64];
        macho_arm[0..4].copy_from_slice(&[0xCF, 0xFA, 0xED, 0xFE]); // MH_MAGIC_64 LE
        macho_arm[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes());
        let dylib = dir.path().join("libmac.dylib");
        fs::write(&dylib, &macho_arm).unwrap();
        assert_eq!(
            detect_executable_filter(&dylib),
            Some(SevenZExecutableFilter::Arm64)
        );

        let mut macho_fat = vec![0u8; 64];
        macho_fat[0..4].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE]);
        let fat_dylib = dir.path().join("fat.dylib");
        fs::write(&fat_dylib, &macho_fat).unwrap();
        assert_eq!(detect_executable_filter(&fat_dylib), None);

        // Synthetic PCM WAV (block_align = 4) and 24-bit BMP
        let mut wav = vec![0u8; 44];
        wav[0..4].copy_from_slice(b"RIFF");
        wav[8..12].copy_from_slice(b"WAVE");
        wav[12..16].copy_from_slice(b"fmt ");
        wav[16..20].copy_from_slice(&16u32.to_le_bytes());
        wav[20..22].copy_from_slice(&1u16.to_le_bytes());
        wav[32..34].copy_from_slice(&4u16.to_le_bytes());
        let wav_path = dir.path().join("audio.wav");
        fs::write(&wav_path, &wav).unwrap();
        assert_eq!(detect_delta_distance(&wav_path), Some(4));

        let mut bmp = vec![0u8; 54];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        let bmp_path = dir.path().join("img.bmp");
        fs::write(&bmp_path, &bmp).unwrap();
        assert_eq!(detect_delta_distance(&bmp_path), Some(3));
    }

    #[test]
    fn smart_delta_stride_detection_and_7z_size_reduction() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Extensionless smooth 16-bit LE medical/waveform raster -> Delta(2)
        let mut s16 = Vec::with_capacity(128 * 1024);
        for i in 0..65_536u32 {
            let val = ((i.wrapping_mul(19)) & 0xFFFF) as u16;
            s16.extend_from_slice(&val.to_le_bytes());
        }
        let raster_path = dir.path().join("medical_raster");
        fs::write(&raster_path, &s16).unwrap();
        assert_eq!(detect_delta_distance(&raster_path), Some(2));

        // 2. Smooth 32-bit LE array (.raw) -> Delta(4)
        let mut s32 = Vec::with_capacity(128 * 1024);
        for i in 0..32_768u32 {
            let v = i.wrapping_mul(257).wrapping_add(0x0102_0300);
            s32.extend_from_slice(&v.to_le_bytes());
        }
        let raw32_path = dir.path().join("frame.raw");
        fs::write(&raw32_path, &s32).unwrap();
        assert_eq!(detect_delta_distance(&raw32_path), Some(4));

        // 3. Smooth 64-bit monotonic table (.dat) -> Delta(8)
        let mut s64 = Vec::with_capacity(128 * 1024);
        for i in 0..16_384u64 {
            let v = i.wrapping_mul(0x0101_0101_0001).wrapping_add(1_000_000);
            s64.extend_from_slice(&v.to_le_bytes());
        }
        let dat64_path = dir.path().join("offsets.dat");
        fs::write(&dat64_path, &s64).unwrap();
        assert_eq!(detect_delta_distance(&dat64_path), Some(8));

        // 4. Plain ASCII text and pseudo-random incompressible binary -> None
        let txt_path = dir.path().join("large_text");
        fs::write(
            &txt_path,
            b"0123456789abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ\n".repeat(1024),
        )
        .unwrap();
        assert_eq!(detect_delta_distance(&txt_path), None);

        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let mut rand_bytes = Vec::with_capacity(64 * 1024);
        for _ in 0..(64 * 1024 / 8) {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            rand_bytes.extend_from_slice(&rng.to_le_bytes());
        }
        let rand_path = dir.path().join("noise.bin");
        fs::write(&rand_path, &rand_bytes).unwrap();
        assert_eq!(detect_delta_distance(&rand_path), None);

        // 5. Real 7Z Delta compression strictly beats plain LZMA2 and roundtrips losslessly.
        let mut smooth_u16 = Vec::with_capacity(128 * 1024);
        let mut acc = 0i32;
        for i in 0..65_536i32 {
            acc += (i % 7) - 2;
            smooth_u16.extend_from_slice(&((acc as i16) as u16).to_le_bytes());
        }
        let raw_bin = dir.path().join("wave_no_ext");
        fs::write(&raw_bin, &smooth_u16).unwrap();
        assert_eq!(detect_delta_distance(&raw_bin), Some(2));

        let arc_delta = dir.path().join("delta.7z");
        create_archive_from_sources(
            &[raw_bin.clone()],
            &[],
            &arc_delta,
            CompressionOptions {
                format: CompressionFormat::SevenZip,
                level: CompressionLevel::Normal,
                thread_count: 2,
                ..CompressionOptions::default()
            },
            &mut |_| {},
            &mut || false,
        )
        .unwrap();

        let arc_plain = dir.path().join("plain.7z");
        {
            let mut w = SevenZWriter::create(&arc_plain).unwrap();
            let opts = SevenZLzma2Options::from_level(CompressionLevel::Normal.sevenz_level());
            w.set_content_methods(vec![opts.into()]);
            w.push_archive_entry(
                SevenZArchiveEntry::from_path(&raw_bin, "wave_no_ext".to_string()),
                Some(File::open(&raw_bin).unwrap()),
            )
            .unwrap();
            w.finish().unwrap();
        }

        let delta_size = fs::metadata(&arc_delta).unwrap().len();
        let plain_size = fs::metadata(&arc_plain).unwrap().len();
        assert!(
            delta_size < plain_size,
            "expected Delta(2) 7z ({delta_size}) < plain LZMA2 ({plain_size})"
        );

        let ext_dir = dir.path().join("out");
        extract_7z(
            &arc_delta,
            &ExtractOptions {
                output_dir: ext_dir.clone(),
                overwrite_mode: OverwriteMode::Overwrite,
                ..ExtractOptions::default()
            },
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(fs::read(ext_dir.join("wave_no_ext")).unwrap(), smooth_u16);
    }

    #[test]
    fn sevenz_solid_clustering_and_multi_filter_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("project");
        fs::create_dir_all(src_dir.join("assets")).unwrap();
        fs::create_dir_all(src_dir.join("src")).unwrap();

        let shared_code = b"pub fn fast_pipeline_step(acc: u64, x: u64) -> u64 { acc.wrapping_mul(6364136223846793005).wrapping_add(x) }\n".repeat(400);
        for i in 0..4 {
            fs::write(
                src_dir.join("src").join(format!("mod_{i}.rs")),
                &shared_code,
            )
            .unwrap();
            let mut fake_png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
            fake_png.extend((0..16384).map(|k| ((k * 131 + i * 17) & 0xFF) as u8));
            fs::write(
                src_dir.join("assets").join(format!("img_{i}.png")),
                &fake_png,
            )
            .unwrap();
        }

        // Add ARM64 PE DLL + PCM WAV + Ultra PPMd text
        let mut arm_dll = vec![0u8; 32 * 1024];
        arm_dll[0..2].copy_from_slice(b"MZ");
        arm_dll[60..64].copy_from_slice(&128u32.to_le_bytes());
        arm_dll[128..132].copy_from_slice(b"PE\0\0");
        arm_dll[132..134].copy_from_slice(&0xAA64u16.to_le_bytes());
        fs::write(src_dir.join("native_arm64.dll"), &arm_dll).unwrap();

        let mut wav = vec![0u8; 32 * 1024];
        wav[0..4].copy_from_slice(b"RIFF");
        wav[8..12].copy_from_slice(b"WAVE");
        wav[12..16].copy_from_slice(b"fmt ");
        wav[16..20].copy_from_slice(&16u32.to_le_bytes());
        wav[20..22].copy_from_slice(&1u16.to_le_bytes());
        wav[32..34].copy_from_slice(&4u16.to_le_bytes());
        fs::write(src_dir.join("sample.wav"), &wav).unwrap();

        fs::write(
            src_dir.join("notes.txt"),
            "The quick brown fox jumps over the lazy dog.\n".repeat(400),
        )
        .unwrap();

        let out_7z = dir.path().join("ultra.7z");
        let opts = CompressionOptions {
            format: CompressionFormat::SevenZip,
            level: CompressionLevel::Ultra,
            thread_count: 4,
            ..CompressionOptions::default()
        };
        create_archive_from_sources(
            &[src_dir.clone()],
            &[],
            &out_7z,
            opts,
            &mut |_| {},
            &mut || false,
        )
        .unwrap();

        // Repetitive 4x mod_*.rs (~176 KB) clustered into one solid block should compress well below 40 KB + ~66 KB PNGs + tiny WAV/DLL
        let out_len = fs::metadata(&out_7z).unwrap().len();
        assert!(
            out_len < 130 * 1024,
            "Expected tight clustered 7z size, got {out_len}"
        );

        let extract_dir = dir.path().join("extracted");
        let ext_opts = ExtractOptions {
            output_dir: extract_dir.clone(),
            overwrite_mode: OverwriteMode::Overwrite,
            ..ExtractOptions::default()
        };
        extract_7z(
            &out_7z,
            &ext_opts,
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(
            fs::read(extract_dir.join("project/src/mod_3.rs")).unwrap(),
            shared_code
        );
        assert_eq!(
            fs::read(extract_dir.join("project/native_arm64.dll")).unwrap(),
            arm_dll
        );
        assert_eq!(
            fs::read(extract_dir.join("project/sample.wav")).unwrap(),
            wav
        );

        let report = super::test::test_archive(&out_7z, None).unwrap();
        assert!(report.is_healthy());
    }

    #[test]
    fn libdeflate_12_zstd_extremes_and_extract_tar_overwrite_modes() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("payloads");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        let body = b"alpha beta gamma delta epsilon zeta eta theta\n".repeat(250);
        fs::write(src_dir.join("a.txt"), &body).unwrap();
        fs::write(src_dir.join("sub/b.txt"), &body).unwrap();

        // Ultra ZIP (libdeflater level 12) + Zstd ZIP method
        for method in [ZipCompressionMethod::Deflate, ZipCompressionMethod::Zstd] {
            let zip_path = dir.path().join(format!("{:?}.zip", method));
            create_archive_from_sources(
                &[src_dir.clone()],
                &[],
                &zip_path,
                CompressionOptions {
                    format: CompressionFormat::Zip,
                    level: CompressionLevel::Ultra,
                    zip_method: method,
                    thread_count: 4,
                    ..CompressionOptions::default()
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
            assert!(
                super::test::test_archive(&zip_path, None)
                    .unwrap()
                    .is_healthy()
            );
        }

        // Single-file Fastest (-3) & Ultra (22) .zst + Ultra tar.zst
        let zst_src = src_dir.join("a.txt");
        for lvl in [CompressionLevel::Fastest, CompressionLevel::Ultra] {
            let out_zst = dir.path().join(format!("single_{:?}.zst", lvl));
            create_archive_from_sources(
                &[zst_src.clone()],
                &[],
                &out_zst,
                CompressionOptions {
                    format: CompressionFormat::Zst,
                    level: lvl,
                    thread_count: 4,
                    ..CompressionOptions::default()
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
            assert!(
                super::test::test_archive(&out_zst, None)
                    .unwrap()
                    .is_healthy()
            );
        }

        let tar_zst = dir.path().join("bundle_ultra.tar.zst");
        create_archive_from_sources(
            &[src_dir],
            &[],
            &tar_zst,
            CompressionOptions {
                format: CompressionFormat::TarZst,
                level: CompressionLevel::Ultra,
                thread_count: 4,
                ..CompressionOptions::default()
            },
            &mut |_| {},
            &mut || false,
        )
        .unwrap();

        // Fresh directory fast path
        let fresh_out = dir.path().join("fresh_out");
        extract_tar(
            super::native::open_parallel_zstd_reader_for_path(&tar_zst)
                .unwrap()
                .0,
            &ExtractOptions {
                output_dir: fresh_out.clone(),
                overwrite_mode: OverwriteMode::Error,
                ..ExtractOptions::default()
            },
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(
            fs::read(fresh_out.join("payloads/sub/b.txt")).unwrap(),
            body
        );

        // Pre-populated dir: Skip preserves sentinel, Error rejects
        let pre_file = fresh_out.join("payloads/a.txt");
        fs::write(&pre_file, b"sentinel").unwrap();
        extract_tar(
            super::native::open_parallel_zstd_reader_for_path(&tar_zst)
                .unwrap()
                .0,
            &ExtractOptions {
                output_dir: fresh_out.clone(),
                overwrite_mode: OverwriteMode::Skip,
                ..ExtractOptions::default()
            },
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(fs::read(&pre_file).unwrap(), b"sentinel");

        let err_res = extract_tar(
            super::native::open_parallel_zstd_reader_for_path(&tar_zst)
                .unwrap()
                .0,
            &ExtractOptions {
                output_dir: fresh_out.clone(),
                overwrite_mode: OverwriteMode::Error,
                ..ExtractOptions::default()
            },
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        );
        assert!(err_res.is_err());

        extract_tar(
            super::native::open_parallel_zstd_reader_for_path(&tar_zst)
                .unwrap()
                .0,
            &ExtractOptions {
                output_dir: fresh_out,
                overwrite_mode: OverwriteMode::Overwrite,
                ..ExtractOptions::default()
            },
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(fs::read(&pre_file).unwrap(), body);
    }

    #[test]
    fn xz_bcj_delta_and_modern_7z_arm64_riscv_roundtrip() {
        let dir = tempfile::tempdir().unwrap();

        // 1. PE x86 synthetic executable -> XZ BCJ x86 roundtrip
        let mut pe_x86 = vec![0u8; 32 * 1024];
        pe_x86[0..2].copy_from_slice(b"MZ");
        pe_x86[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe_x86[64..68].copy_from_slice(b"PE\0\0");
        pe_x86[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        for i in (128..pe_x86.len() - 5).step_by(16) {
            pe_x86[i] = 0xE8;
            let rel = (0x4000u32.wrapping_sub(i as u32)).to_le_bytes();
            pe_x86[i + 1..i + 5].copy_from_slice(&rel);
        }
        let pe_path = dir.path().join("sample_x86.exe");
        fs::write(&pe_path, &pe_x86).unwrap();
        let filters_x86 = detect_xz_filters_for_file(&pe_path, pe_x86.len() as u64, false);
        assert_eq!(filters_x86.len(), 1);
        assert_eq!(filters_x86[0].id, XZ_FILTER_BCJ_X86);

        let pe_xz = dir.path().join("sample_x86.exe.xz");
        create_archive_from_sources(
            &[pe_path],
            &[],
            &pe_xz,
            CompressionOptions {
                format: CompressionFormat::Xz,
                level: CompressionLevel::Normal,
                thread_count: 2,
                ..CompressionOptions::default()
            },
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        let out_pe_dir = dir.path().join("out_pe");
        fs::create_dir_all(&out_pe_dir).unwrap();
        super::native::NativeBackend
            .extract_archive_with_progress_and_cancel(
                &pe_xz,
                ArchiveFormat::Xz,
                &ExtractOptions {
                    output_dir: out_pe_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    ..ExtractOptions::default()
                },
                &ExtractPathPlan::default(),
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        assert_eq!(fs::read(out_pe_dir.join("sample_x86.exe")).unwrap(), pe_x86);
        assert!(
            super::test::test_archive(&pe_xz, None)
                .unwrap()
                .is_healthy()
        );

        // 2. 24-bit uncompressed BMP -> XZ Delta-3 roundtrip
        let mut bmp = vec![0u8; 32 * 1024];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[30..34].copy_from_slice(&0u32.to_le_bytes());
        for (idx, chunk) in bmp[54..].chunks_exact_mut(3).enumerate() {
            chunk[0] = (idx & 0xFF) as u8;
            chunk[1] = ((idx * 2) & 0xFF) as u8;
            chunk[2] = ((idx * 3) & 0xFF) as u8;
        }
        let bmp_path = dir.path().join("gradient.bmp");
        fs::write(&bmp_path, &bmp).unwrap();
        let filters_bmp = detect_xz_filters_for_file(&bmp_path, bmp.len() as u64, false);
        assert_eq!(filters_bmp.len(), 1);
        assert_eq!(filters_bmp[0].id, TURBO_XZ_FILTER_DELTA);
        assert_eq!(filters_bmp[0].props(), &[2u8]);

        let bmp_xz = dir.path().join("gradient.bmp.xz");
        create_archive_from_sources(
            &[bmp_path],
            &[],
            &bmp_xz,
            CompressionOptions {
                format: CompressionFormat::Xz,
                level: CompressionLevel::Normal,
                thread_count: 2,
                ..CompressionOptions::default()
            },
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert!(
            super::test::test_archive(&bmp_xz, None)
                .unwrap()
                .is_healthy()
        );

        // 3. ARM64 + RISC-V ELFs -> legacy vs modern_7z roundtrip
        let modern_dir = dir.path().join("modern_bins");
        fs::create_dir_all(&modern_dir).unwrap();
        let mut arm64_elf = vec![0u8; 32 * 1024];
        arm64_elf[0..6].copy_from_slice(b"\x7FELF\x02\x01");
        arm64_elf[18..20].copy_from_slice(&183u16.to_le_bytes());
        for chunk in arm64_elf[128..].chunks_exact_mut(4) {
            chunk.copy_from_slice(&0x9400_0001u32.to_le_bytes());
        }
        let arm64_path = modern_dir.join("libarm64.so");
        fs::write(&arm64_path, &arm64_elf).unwrap();

        let mut riscv_elf = vec![0u8; 32 * 1024];
        riscv_elf[0..6].copy_from_slice(b"\x7FELF\x02\x01");
        riscv_elf[18..20].copy_from_slice(&243u16.to_le_bytes());
        for chunk in riscv_elf[128..].chunks_exact_mut(4) {
            chunk.copy_from_slice(&0x0000_00EFu32.to_le_bytes());
        }
        let riscv_path = modern_dir.join("libriscv.so");
        fs::write(&riscv_path, &riscv_elf).unwrap();

        assert_eq!(
            detect_executable_filter(&arm64_path),
            Some(SevenZExecutableFilter::Arm64)
        );
        assert_eq!(
            detect_executable_filter(&riscv_path),
            Some(SevenZExecutableFilter::RiscV)
        );
        assert!(detect_xz_filters_for_file(&arm64_path, arm64_elf.len() as u64, false).is_empty());
        assert_eq!(
            detect_xz_filters_for_file(&arm64_path, arm64_elf.len() as u64, true)[0].id,
            XZ_FILTER_BCJ_ARM64
        );
        assert_eq!(
            detect_xz_filters_for_file(&riscv_path, riscv_elf.len() as u64, true)[0].id,
            XZ_FILTER_BCJ_RISCV
        );

        let modern_7z_path = dir.path().join("modern.7z");
        create_archive_from_sources(
            &[modern_dir],
            &[],
            &modern_7z_path,
            CompressionOptions {
                format: CompressionFormat::SevenZip,
                level: CompressionLevel::Normal,
                thread_count: 4,
                modern_7z: true,
                ..CompressionOptions::default()
            },
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        let modern_out = dir.path().join("modern_out");
        extract_7z(
            &modern_7z_path,
            &ExtractOptions {
                output_dir: modern_out.clone(),
                overwrite_mode: OverwriteMode::Overwrite,
                ..ExtractOptions::default()
            },
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(
            fs::read(modern_out.join("modern_bins/libarm64.so")).unwrap(),
            arm64_elf
        );
        assert_eq!(
            fs::read(modern_out.join("modern_bins/libriscv.so")).unwrap(),
            riscv_elf
        );
        assert!(
            super::test::test_archive(&modern_7z_path, None)
                .unwrap()
                .is_healthy()
        );
    }

    #[test]
    fn simhash_content_clustering_groups_cross_dir_clones_and_shrinks_7z() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("multi_ver");
        fs::create_dir_all(root.join("dir_a")).unwrap();
        fs::create_dir_all(root.join("dir_b")).unwrap();

        let base_a: Vec<u8> = (0..1200)
            .flat_map(|i| {
                format!("function serviceAlpha_{i}() {{ return {i} * 17 + 3; }}\n").into_bytes()
            })
            .collect();
        let mut base_a_v2 = base_a.clone();
        base_a_v2.extend_from_slice(b"// minor patch v2\n");

        let base_b: Vec<u8> = (0..1200)
            .flat_map(|i| {
                format!("<node id=\"{i}\" weight=\"{}\" active=\"true\"/>\n", i * 11).into_bytes()
            })
            .collect();
        let mut base_b_v2 = base_b.clone();
        base_b_v2.extend_from_slice(b"<!-- v2 -->\n");

        let p_a1 = root.join("dir_a/alpha.ts");
        let p_b1 = root.join("dir_a/beta.xml");
        let p_a2 = root.join("dir_b/z_cloned_alpha.txt");
        let p_b2 = root.join("dir_b/z_cloned_beta.cfg");
        fs::write(&p_a1, &base_a).unwrap();
        fs::write(&p_b1, &base_b).unwrap();
        fs::write(&p_a2, &base_a_v2).unwrap();
        fs::write(&p_b2, &base_b_v2).unwrap();

        let h_a1 = compute_content_simhash(&p_a1, base_a.len() as u64).unwrap();
        let h_a2 = compute_content_simhash(&p_a2, base_a_v2.len() as u64).unwrap();
        let h_b1 = compute_content_simhash(&p_b1, base_b.len() as u64).unwrap();
        let h_b2 = compute_content_simhash(&p_b2, base_b_v2.len() as u64).unwrap();
        assert!((h_a1 ^ h_a2).count_ones() <= 14);
        assert!((h_b1 ^ h_b2).count_ones() <= 14);

        let mut items = vec![
            (p_b2.clone(), base_b_v2.len() as u64, "cfg"),
            (p_a2.clone(), base_a_v2.len() as u64, "txt"),
            (p_a1.clone(), base_a.len() as u64, "ts"),
            (p_b1.clone(), base_b.len() as u64, "xml"),
        ];
        cluster_files_by_simhash_slice(&mut items, |x| x.0.as_path(), |x| x.1);
        let tags: Vec<&str> = items.iter().map(|x| x.2).collect();
        let pos_a1 = tags.iter().position(|&t| t == "ts").unwrap();
        let pos_a2 = tags.iter().position(|&t| t == "txt").unwrap();
        let pos_b1 = tags.iter().position(|&t| t == "xml").unwrap();
        let pos_b2 = tags.iter().position(|&t| t == "cfg").unwrap();
        assert_eq!(
            pos_a1.abs_diff(pos_a2),
            1,
            "expected alpha clones adjacent: {tags:?}"
        );
        assert_eq!(
            pos_b1.abs_diff(pos_b2),
            1,
            "expected beta clones adjacent: {tags:?}"
        );

        let out_7z = dir.path().join("clustered.7z");
        create_archive_from_sources(
            &[root],
            &[],
            &out_7z,
            CompressionOptions {
                format: CompressionFormat::SevenZip,
                level: CompressionLevel::Normal,
                thread_count: 4,
                ..CompressionOptions::default()
            },
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert!(
            super::test::test_archive(&out_7z, None)
                .unwrap()
                .is_healthy()
        );
    }

    #[test]
    fn zopfli_ultra_zip_shrinks_below_normal_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("zopfli_src");
        fs::create_dir_all(&src_dir).unwrap();

        let mut corpus = Vec::new();
        for i in 0..800u32 {
            let line = format!(
                "{{\"seq\":{i},\"path\":\"src/archive/codecs/mod.rs\",\"status\":\"ok\",\"bytes\":{}}}\n",
                i * 17 + 91
            );
            corpus.extend_from_slice(line.as_bytes());
        }
        for k in 0..4 {
            fs::write(src_dir.join(format!("data_{k}.json")), &corpus).unwrap();
        }

        let normal_zip = dir.path().join("normal.zip");
        let ultra_zip = dir.path().join("ultra.zip");
        for (lvl, out_path) in [
            (CompressionLevel::Normal, &normal_zip),
            (CompressionLevel::Ultra, &ultra_zip),
        ] {
            create_archive_from_sources(
                std::slice::from_ref(&src_dir),
                &[],
                out_path,
                CompressionOptions {
                    format: CompressionFormat::Zip,
                    level: lvl,
                    thread_count: 4,
                    ..CompressionOptions::default()
                },
                &mut |_| {},
                &mut || false,
            )
            .unwrap();
        }

        let normal_sz = fs::metadata(&normal_zip).unwrap().len();
        let ultra_sz = fs::metadata(&ultra_zip).unwrap().len();
        assert!(
            ultra_sz < normal_sz,
            "expected Ultra Zopfli ZIP ({ultra_sz}) < Normal ZIP ({normal_sz})"
        );

        let extract_dir = dir.path().join("out_ultra");
        extract_zip(
            &ultra_zip,
            &ExtractOptions {
                output_dir: extract_dir.clone(),
                overwrite_mode: OverwriteMode::Overwrite,
                ..ExtractOptions::default()
            },
            &ExtractPathPlan::default(),
            &mut |_| {},
            &mut || false,
        )
        .unwrap();
        assert_eq!(
            fs::read(extract_dir.join("zopfli_src/data_2.json")).unwrap(),
            corpus
        );
        assert!(
            super::test::test_archive(&ultra_zip, None)
                .unwrap()
                .is_healthy()
        );
    }

    #[test]
    fn commit_staged_output_file_preserves_existing_on_missing_staged() {
        let dir = tempdir().unwrap();
        let dest = dir.path().join("target.zip");
        fs::write(&dest, b"original-archive-bytes").unwrap();
        let missing_staged = dir.path().join("missing.tmp");

        let err = commit_staged_output_file(&missing_staged, &dest).unwrap_err();
        assert!(err.to_string().contains("Failed to replace"));
        assert_eq!(fs::read(&dest).unwrap(), b"original-archive-bytes");
    }

    #[test]
    fn commit_staged_output_file_replaces_existing_file() {
        let dir = tempdir().unwrap();
        let dest = dir.path().join("target.zip");
        let staged = dir.path().join(".target.zip.fastzip-part");
        fs::write(&dest, b"old-bytes").unwrap();
        fs::write(&staged, b"new-bytes").unwrap();

        commit_staged_output_file(&staged, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new-bytes");
        assert!(!staged.exists());
    }

    #[test]
    fn commit_split_volume_set_rolls_back_all_old_volumes_on_publish_failure() {
        let dir = tempdir().unwrap();
        let base = dir.path().join("bundle.zip");
        let old1 = dir.path().join("bundle.zip.001");
        let old2 = dir.path().join("bundle.zip.002");
        let old3 = dir.path().join("bundle.zip.003");
        fs::write(&base, b"old-base").unwrap();
        fs::write(&old1, b"old-part-1").unwrap();
        fs::write(&old2, b"old-part-2").unwrap();
        fs::write(&old3, b"old-part-3").unwrap();

        let staged1 = temporary_output_path(&old1).unwrap();
        let staged2 = temporary_output_path(&old2).unwrap();
        fs::write(&staged1, b"new-part-1").unwrap();
        fs::write(&staged2, b"new-part-2").unwrap();

        let err = commit_split_volume_set_with(
            &base,
            &[staged1.clone(), staged2.clone()],
            &[old1.clone(), old2.clone()],
            |src, dst| {
                if dst == old2 {
                    return Err(io::Error::other("injected publish failure on volume 2"));
                }
                platform::replace_file_atomic(src, dst)
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("Failed to publish"));

        assert_eq!(fs::read(&base).unwrap(), b"old-base");
        assert_eq!(fs::read(&old1).unwrap(), b"old-part-1");
        assert_eq!(fs::read(&old2).unwrap(), b"old-part-2");
        assert_eq!(fs::read(&old3).unwrap(), b"old-part-3");
        assert_eq!(fs::read(&staged1).unwrap(), b"new-part-1");
        assert_eq!(fs::read(&staged2).unwrap(), b"new-part-2");

        let leftover_backups: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name().to_string_lossy().contains(".fastzip-part-")
                    && !e.path().eq(&staged1)
                    && !e.path().eq(&staged2)
            })
            .collect();
        assert!(
            leftover_backups.is_empty(),
            "unexpected leftover backups: {leftover_backups:?}"
        );
    }
}
