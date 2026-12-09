#![allow(dead_code)]

use std::borrow::Cow;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::OnceLock;
use std::thread;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HardwareTopology {
    pub logical_cpus: usize,
    pub performance_cpus: usize,
}

impl HardwareTopology {
    pub(crate) fn current() -> &'static Self {
        static TOPOLOGY: OnceLock<HardwareTopology> = OnceLock::new();
        TOPOLOGY.get_or_init(Self::detect)
    }

    fn detect() -> Self {
        let logical_cpus = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .max(1);
        #[cfg(target_os = "macos")]
        let performance_cpus = macos::detect_performance_cpus(logical_cpus).clamp(1, logical_cpus);
        #[cfg(not(target_os = "macos"))]
        let performance_cpus = logical_cpus;
        Self {
            logical_cpus,
            performance_cpus,
        }
    }

    pub(crate) fn small_file_io_threads(&self) -> usize {
        #[cfg(windows)]
        {
            (self.logical_cpus / 4).clamp(4, 8)
        }
        #[cfg(target_os = "macos")]
        {
            (self.performance_cpus / 2).clamp(2, 6)
        }
        #[cfg(target_os = "linux")]
        {
            (self.logical_cpus / 2).clamp(4, 16)
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = self.logical_cpus;
            4
        }
    }

    pub(crate) fn heavy_compress_threads(&self, requested: usize) -> usize {
        let req = requested.max(1);
        #[cfg(target_os = "macos")]
        {
            req.min(self.performance_cpus.max(1))
        }
        #[cfg(not(target_os = "macos"))]
        {
            req
        }
    }
}

pub(crate) fn configure_worker_thread() {
    #[cfg(target_os = "macos")]
    {
        macos::configure_worker_thread();
    }
}

pub(crate) fn normalize_fs_path(path: &Path) -> Cow<'_, Path> {
    #[cfg(windows)]
    {
        windows::normalize_fs_path(path)
    }
    #[cfg(not(windows))]
    {
        Cow::Borrowed(path)
    }
}

pub(crate) fn open_file_sequential(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        windows::open_file_sequential(path)
    }
    #[cfg(target_os = "linux")]
    {
        linux::open_file_sequential(path)
    }
    #[cfg(target_os = "macos")]
    {
        macos::open_file_sequential(path)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        File::open(path)
    }
}

pub(crate) fn advise_mmap_sequential(mmap: &memmap2::Mmap) {
    #[cfg(target_os = "linux")]
    {
        linux::advise_mmap_sequential(mmap);
    }
    #[cfg(target_os = "macos")]
    {
        macos::advise_mmap_sequential(mmap);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = mmap;
    }
}

pub(crate) fn preallocate_file(file: &File, expected_size: u64) {
    #[cfg(windows)]
    {
        windows::preallocate_file(file, expected_size);
    }
    #[cfg(target_os = "linux")]
    {
        linux::preallocate_file(file, expected_size);
    }
    #[cfg(target_os = "macos")]
    {
        macos::preallocate_file(file, expected_size);
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (file, expected_size);
    }
}

pub(crate) fn preallocate_and_set_len(file: &File, total_size: u64) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::preallocate_and_set_len(file, total_size)
    }
    #[cfg(target_os = "linux")]
    {
        linux::preallocate_and_set_len(file, total_size)
    }
    #[cfg(target_os = "macos")]
    {
        macos::preallocate_and_set_len(file, total_size)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        file.set_len(total_size)
    }
}

pub(crate) fn create_output_file(path: &Path, expected_size: u64) -> io::Result<File> {
    #[cfg(windows)]
    {
        windows::create_output_file(path, expected_size)
    }
    #[cfg(target_os = "linux")]
    {
        linux::create_output_file(path, expected_size)
    }
    #[cfg(target_os = "macos")]
    {
        macos::create_output_file(path, expected_size)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = expected_size;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
    }
}

pub(crate) fn replace_file_atomic(staged: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::replace_file_atomic(staged, destination)
    }
    #[cfg(not(windows))]
    {
        if destination.is_dir() {
            return Err(io::Error::other(format!(
                "Cannot replace directory with file: {}",
                destination.display()
            )));
        }
        std::fs::rename(staged, destination)
    }
}

pub(crate) fn write_all_at(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::write_all_at(file, offset, data)
    }
    #[cfg(target_os = "linux")]
    {
        linux::write_all_at(file, offset, data)
    }
    #[cfg(target_os = "macos")]
    {
        macos::write_all_at(file, offset, data)
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(data, offset)
    }
}

pub(crate) fn advise_dontneed_range(file: &File, offset: u64, len: u64) {
    #[cfg(target_os = "linux")]
    {
        linux::advise_dontneed_range(file, offset, len);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, offset, len);
    }
}

pub(crate) fn copy_file_range_exact(
    src: &File,
    src_offset: u64,
    dst: &File,
    dst_offset: u64,
    len: u64,
) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        linux::copy_file_range_exact(src, src_offset, dst, dst_offset, len)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (src, src_offset, dst, dst_offset, len);
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
pub(crate) type DirFdCache = linux::DirFdCache;

#[cfg(target_os = "linux")]
pub(crate) type SmallFileBatchWriter = linux::SmallFileBatchWriter;

#[cfg(not(target_os = "linux"))]
pub(crate) struct SmallFileBatchWriter {
    dir_cache: DirFdCache,
}

#[cfg(not(target_os = "linux"))]
impl SmallFileBatchWriter {
    pub(crate) fn new() -> Self {
        Self {
            dir_cache: DirFdCache::new(),
        }
    }

    pub(crate) fn dir_cache_mut(&mut self) -> &mut DirFdCache {
        &mut self.dir_cache
    }

    pub(crate) fn create_file(&mut self, path: &Path, expected_size: u64) -> io::Result<File> {
        self.dir_cache.create_file(path, expected_size)
    }

    pub(crate) fn write_batch(&mut self, items: &[(&Path, &[u8])]) -> io::Result<()> {
        use std::io::Write;
        for &(path, data) in items {
            let mut out = self.dir_cache.create_file(path, data.len() as u64)?;
            out.write_all(data)?;
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) struct DirFdCache;

#[cfg(not(target_os = "linux"))]
impl DirFdCache {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn create_file(&mut self, path: &Path, expected_size: u64) -> io::Result<File> {
        create_output_file(path, expected_size)
    }
}

#[cfg(windows)]
pub(crate) type DeferredFileCloser = windows::DeferredFileCloser;

#[cfg(not(windows))]
pub(crate) struct DeferredFileCloser;

#[cfg(not(windows))]
impl DeferredFileCloser {
    pub(crate) fn new(_threads: usize) -> Self {
        Self
    }

    pub(crate) fn close(&self, file: File) {
        drop(file);
    }
}

const LARGE_SINK_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) struct ParallelFileSink {
    file: File,
    large_output: bool,
}

impl ParallelFileSink {
    pub(crate) fn open(destination: &Path, total_size: u64) -> io::Result<Self> {
        let normalized = normalize_fs_path(destination);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(normalized.as_ref())?;
        if let Err(err) = preallocate_and_set_len(&file, total_size) {
            drop(file);
            let _ = std::fs::remove_file(normalized.as_ref());
            return Err(err);
        }
        Ok(Self {
            file,
            large_output: total_size >= LARGE_SINK_BYTES,
        })
    }

    pub(crate) fn write_chunk(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            return linux::write_chunk_uring(&self.file, offset, data, self.large_output);
        }
        #[cfg(not(target_os = "linux"))]
        {
            write_all_at(&self.file, offset, data)?;
            if self.large_output {
                advise_dontneed_range(&self.file, offset, data.len() as u64);
            }
            Ok(())
        }
    }

    pub(crate) fn into_file(self) -> File {
        self.file
    }
}

/// Fast SIMD/16-byte-stride check for whether a buffer consists solely of zero bytes.
#[inline]
pub(crate) fn is_all_zero(data: &[u8]) -> bool {
    let mut chunks = data.chunks_exact(16);
    for chunk in &mut chunks {
        if u128::from_ne_bytes(chunk.try_into().unwrap()) != 0 {
            return false;
        }
    }
    chunks.remainder().iter().all(|&b| b == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use tempfile::tempdir;

    #[test]
    fn topology_bounds_and_normalize_path() {
        let topo = HardwareTopology::current();
        assert!(topo.logical_cpus >= 1);
        assert!(topo.performance_cpus >= 1 && topo.performance_cpus <= topo.logical_cpus);
        assert!(topo.small_file_io_threads() >= 2);
        assert_eq!(topo.heavy_compress_threads(1), 1);

        let rel = Path::new("relative/sub/file.txt");
        assert_eq!(normalize_fs_path(rel).as_ref(), rel);

        #[cfg(windows)]
        {
            assert_eq!(
                normalize_fs_path(Path::new(r"C:\a\b\..\c\.\d.txt")).as_ref(),
                Path::new(r"\\?\C:\a\c\d.txt")
            );
            assert_eq!(
                normalize_fs_path(Path::new(r"\\?\C:\already\verbatim.txt")).as_ref(),
                Path::new(r"\\?\C:\already\verbatim.txt")
            );
            assert_eq!(
                normalize_fs_path(Path::new(r"\\server\share\dir\..\file.bin")).as_ref(),
                Path::new(r"\\?\UNC\server\share\file.bin")
            );
            // Underflowing '..' past root falls back safely.
            let bad = Path::new(r"C:\..\..\escape.txt");
            assert_eq!(normalize_fs_path(bad).as_ref(), bad);
        }
    }

    #[test]
    fn dir_fd_cache_and_parallel_file_sink_roundtrip() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("sub").join("created.bin");
        std::fs::create_dir_all(nested.parent().unwrap()).unwrap();

        let mut cache = DirFdCache::new();
        {
            use std::io::Write;
            let mut f = cache.create_file(&nested, 64 * 1024 + 123).unwrap();
            f.write_all(b"hello-platform").unwrap();
        }
        assert_eq!(std::fs::read(&nested).unwrap(), b"hello-platform");

        let sink_path = dir.path().join("sink.bin");
        let total = 128 * 1024u64;
        let sink = ParallelFileSink::open(&sink_path, total).unwrap();
        let part_a = vec![0xAAu8; 64 * 1024];
        let part_b = vec![0x55u8; 64 * 1024];
        sink.write_chunk(64 * 1024, &part_b).unwrap();
        sink.write_chunk(0, &part_a).unwrap();
        drop(sink);

        let mut read_back = Vec::new();
        open_file_sequential(&sink_path)
            .unwrap()
            .read_to_end(&mut read_back)
            .unwrap();
        assert_eq!(read_back.len(), total as usize);
        assert!(read_back[..64 * 1024].iter().all(|&b| b == 0xAA));
        assert!(read_back[64 * 1024..].iter().all(|&b| b == 0x55));
    }

    #[test]
    fn small_file_batch_writer_roundtrip() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a")).unwrap();
        std::fs::create_dir_all(dir.path().join("b")).unwrap();

        let mut payloads = Vec::with_capacity(64);
        let mut paths = Vec::with_capacity(64);
        for i in 0..64usize {
            let sub = if i % 2 == 0 { "a" } else { "b" };
            paths.push(dir.path().join(sub).join(format!("item_{i:02}.bin")));
            let data = match i % 3 {
                0 => Vec::new(),
                1 => vec![(i as u8).wrapping_mul(3); 512],
                _ => vec![(i as u8).wrapping_add(7); 32 * 1024],
            };
            payloads.push(data);
        }

        let refs: Vec<(&Path, &[u8])> = paths
            .iter()
            .zip(payloads.iter())
            .map(|(p, d)| (p.as_path(), d.as_slice()))
            .collect();
        let mut writer = SmallFileBatchWriter::new();
        writer.write_batch(&refs).unwrap();

        for (p, expected) in paths.iter().zip(payloads.iter()) {
            assert_eq!(std::fs::read(p).unwrap(), *expected);
        }
    }
}
