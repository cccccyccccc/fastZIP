use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use io_uring::{IoUring, opcode, squeue, types};

const LARGE_MMAP_BYTES: usize = 4 * 1024 * 1024;
const DIR_FD_CACHE_CAP: usize = 128;
const IO_URING_BATCH_LIMIT: usize = 32;

pub(crate) fn open_file_sequential(path: &Path) -> io::Result<File> {
    let file = File::open(path)?;
    // Best-effort hint for kernel sequential read-ahead (works on glibc & musl).
    unsafe {
        let _ = libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
    }
    Ok(file)
}

pub(crate) fn advise_mmap_sequential(mmap: &memmap2::Mmap) {
    let ptr = mmap.as_ptr() as *mut libc::c_void;
    let len = mmap.len();
    if ptr.is_null() || len == 0 {
        return;
    }
    unsafe {
        let _ = libc::madvise(ptr, len, libc::MADV_SEQUENTIAL | libc::MADV_WILLNEED);
        if len >= LARGE_MMAP_BYTES {
            let _ = libc::madvise(ptr, len, libc::MADV_HUGEPAGE);
        }
    }
}

pub(crate) fn preallocate_file(file: &File, expected_size: u64) {
    if expected_size >= 1024 * 1024
        && let Ok(len) = libc::off_t::try_from(expected_size)
    {
        // FALLOC_FL_KEEP_SIZE reserves physical extents without altering logical EOF.
        unsafe {
            let _ = libc::fallocate(file.as_raw_fd(), libc::FALLOC_FL_KEEP_SIZE, 0, len);
        }
    }
}

pub(crate) fn preallocate_and_set_len(file: &File, total_size: u64) -> io::Result<()> {
    preallocate_file(file, total_size);
    file.set_len(total_size)
}

pub(crate) fn create_output_file(path: &Path, expected_size: u64) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    preallocate_file(&file, expected_size);
    Ok(file)
}

pub(crate) fn write_all_at(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    file.write_all_at(data, offset)
}

pub(crate) fn advise_dontneed_range(file: &File, offset: u64, len: u64) {
    if len == 0 {
        return;
    }
    let Ok(off) = libc::off_t::try_from(offset) else {
        return;
    };
    let Ok(adv_len) = libc::off_t::try_from(len) else {
        return;
    };
    unsafe {
        let _ = libc::posix_fadvise(file.as_raw_fd(), off, adv_len, libc::POSIX_FADV_DONTNEED);
    }
}

pub(crate) fn copy_file_range_exact(
    src: &File,
    src_offset: u64,
    dst: &File,
    dst_offset: u64,
    len: u64,
) -> io::Result<bool> {
    if len == 0 {
        return Ok(true);
    }
    let mut off_in = i64::try_from(src_offset).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "copy_file_range source offset overflow",
        )
    })?;
    let mut off_out = i64::try_from(dst_offset).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "copy_file_range dest offset overflow",
        )
    })?;
    let mut remaining = len;
    let mut first_call = true;

    while remaining > 0 {
        let chunk = usize::try_from(remaining).unwrap_or(usize::MAX / 2);
        let copied = unsafe {
            libc::syscall(
                libc::SYS_copy_file_range,
                src.as_raw_fd(),
                &raw mut off_in,
                dst.as_raw_fd(),
                &raw mut off_out,
                chunk,
                0u32,
            )
        };
        if copied < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if first_call
                && matches!(
                    err.raw_os_error(),
                    Some(
                        libc::ENOSYS
                            | libc::EXDEV
                            | libc::EINVAL
                            | libc::EOPNOTSUPP
                            | libc::EISDIR
                            | libc::EPERM
                    )
                )
            {
                return Ok(false);
            }
            return Err(err);
        }
        if copied == 0 {
            if first_call {
                return Ok(false);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "copy_file_range reached EOF prematurely",
            ));
        }
        first_call = false;
        remaining -= copied as u64;
    }

    Ok(true)
}

pub(crate) struct DirFdCache {
    dirs: HashMap<PathBuf, OwnedFd>,
}

impl DirFdCache {
    pub(crate) fn new() -> Self {
        Self {
            dirs: HashMap::with_capacity(DIR_FD_CACHE_CAP),
        }
    }

    fn get_or_open_dir(&mut self, parent: &Path) -> Option<libc::c_int> {
        if let Some(fd) = self.dirs.get(parent) {
            return Some(fd.as_raw_fd());
        }
        let dir_cstr = CString::new(parent.as_os_str().as_bytes()).ok()?;
        let raw_fd = unsafe {
            libc::open(
                dir_cstr.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if raw_fd < 0 {
            return None;
        }
        if self.dirs.len() >= DIR_FD_CACHE_CAP {
            let mut removed = 0usize;
            let half = DIR_FD_CACHE_CAP / 2;
            self.dirs.retain(|_, _| {
                if removed < half {
                    removed += 1;
                    false
                } else {
                    true
                }
            });
        }
        let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let fd_val = owned.as_raw_fd();
        self.dirs.insert(parent.to_path_buf(), owned);
        Some(fd_val)
    }

    pub(crate) fn create_file(&mut self, path: &Path, expected_size: u64) -> io::Result<File> {
        if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name())
            && !parent.as_os_str().is_empty()
            && let Ok(name_cstr) = CString::new(file_name.as_bytes())
            && let Some(dir_fd) = self.get_or_open_dir(parent)
        {
            let raw_fd = loop {
                let fd = unsafe {
                    libc::openat(
                        dir_fd,
                        name_cstr.as_ptr(),
                        libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC,
                        0o644 as libc::mode_t,
                    )
                };
                if fd >= 0 {
                    break fd;
                }
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                if err.raw_os_error() == Some(libc::EMFILE) {
                    self.dirs.clear();
                    return create_output_file(path, expected_size);
                }
                break -1;
            };
            if raw_fd >= 0 {
                let file = unsafe { File::from_raw_fd(raw_fd) };
                preallocate_file(&file, expected_size);
                return Ok(file);
            }
        }

        create_output_file(path, expected_size)
    }

    fn prepare_openat(&mut self, path: &Path) -> Option<(libc::c_int, CString)> {
        let parent = path.parent()?;
        let file_name = path.file_name()?;
        if parent.as_os_str().is_empty() {
            return None;
        }
        let name_cstr = CString::new(file_name.as_bytes()).ok()?;
        let dir_fd = self.get_or_open_dir(parent)?;
        Some((dir_fd, name_cstr))
    }
}

pub(crate) struct SmallFileBatchWriter {
    dir_cache: DirFdCache,
    ring: Option<IoUring>,
}

impl SmallFileBatchWriter {
    pub(crate) fn new() -> Self {
        Self {
            dir_cache: DirFdCache::new(),
            ring: IoUring::new(128).ok(),
        }
    }

    pub(crate) fn dir_cache_mut(&mut self) -> &mut DirFdCache {
        &mut self.dir_cache
    }

    pub(crate) fn create_file(&mut self, path: &Path, expected_size: u64) -> io::Result<File> {
        self.dir_cache.create_file(path, expected_size)
    }

    pub(crate) fn write_batch(&mut self, items: &[(&Path, &[u8])]) -> io::Result<()> {
        if self.ring.is_none() || items.len() < 2 {
            return self.write_sequential_fallback(items);
        }

        for chunk in items.chunks(IO_URING_BATCH_LIMIT) {
            if self.ring.is_some() {
                match self.write_uring_chunk(chunk) {
                    Ok(()) => continue,
                    Err(err) if self.ring.is_none() => {
                        let _ = err;
                        self.write_sequential_fallback(chunk)?;
                        continue;
                    }
                    Err(err) if err.raw_os_error() == Some(libc::EMFILE) => {
                        self.dir_cache.dirs.clear();
                        self.write_sequential_fallback(chunk)?;
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }
            self.write_sequential_fallback(chunk)?;
        }
        Ok(())
    }

    fn write_sequential_fallback(&mut self, items: &[(&Path, &[u8])]) -> io::Result<()> {
        for &(path, data) in items {
            let mut out = self.dir_cache.create_file(path, data.len() as u64)?;
            out.write_all(data)?;
        }
        Ok(())
    }

    fn write_uring_chunk(&mut self, chunk: &[(&Path, &[u8])]) -> io::Result<()> {
        struct PreparedSpec<'a> {
            path: &'a Path,
            data: &'a [u8],
            dir_fd: libc::c_int,
            name_cstr: CString,
        }

        let mut specs = Vec::with_capacity(chunk.len());
        let mut fallback_items = Vec::new();
        for &(path, data) in chunk {
            if data.len() <= u32::MAX as usize
                && let Some((dir_fd, name_cstr)) = self.dir_cache.prepare_openat(path)
            {
                specs.push(PreparedSpec {
                    path,
                    data,
                    dir_fd,
                    name_cstr,
                });
            } else {
                fallback_items.push((path, data));
            }
        }

        if specs.is_empty() {
            return self.write_sequential_fallback(&fallback_items);
        }

        let n = specs.len();
        let mut opened_fds: Vec<Option<OwnedFd>> = (0..n).map(|_| None).collect();
        let mut open_err: Option<io::Error> = None;

        {
            let ring = self.ring.as_mut().expect("io_uring checked");
            {
                let mut sq = ring.submission();
                for (i, spec) in specs.iter().enumerate() {
                    let sqe = opcode::OpenAt::new(types::Fd(spec.dir_fd), spec.name_cstr.as_ptr())
                        .flags(libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC)
                        .mode(0o644)
                        .build()
                        .user_data(i as u64);
                    unsafe {
                        let _ = sq.push(&sqe);
                    }
                }
            }

            if let Err(err) = ring.submit_and_wait(n) {
                if matches!(
                    err.raw_os_error(),
                    Some(libc::ENOSYS | libc::EPERM | libc::EACCES)
                ) {
                    self.ring = None;
                }
                return Err(err);
            }

            for cqe in ring.completion() {
                let idx = cqe.user_data() as usize;
                let res = cqe.result();
                if res >= 0 && idx < n {
                    opened_fds[idx] = Some(unsafe { OwnedFd::from_raw_fd(res) });
                } else if open_err.is_none() {
                    open_err = Some(io::Error::from_raw_os_error(-res));
                }
            }
        }

        if let Some(err) = open_err {
            if matches!(
                err.raw_os_error(),
                Some(libc::ENOSYS | libc::EPERM | libc::EACCES)
            ) {
                self.ring = None;
            }
            for spec in &specs {
                let _ = std::fs::remove_file(spec.path);
            }
            return Err(err);
        }

        let mut raw_fds: Vec<libc::c_int> = opened_fds
            .iter_mut()
            .map(|opt| opt.take().expect("all openat succeeded").into_raw_fd())
            .collect();
        let mut fd_closed = vec![false; n];
        let mut written_lens = vec![0isize; n];
        let mut expected_cqes = 0usize;
        let mut io_err: Option<io::Error> = None;

        {
            let ring = self.ring.as_mut().expect("io_uring checked");
            {
                let mut sq = ring.submission();
                for (i, spec) in specs.iter().enumerate() {
                    let fd = types::Fd(raw_fds[i]);
                    if !spec.data.is_empty() {
                        let write_sqe =
                            opcode::Write::new(fd, spec.data.as_ptr(), spec.data.len() as u32)
                                .offset(0)
                                .build()
                                .flags(squeue::Flags::IO_LINK)
                                .user_data(((i as u64) << 1) | 0);
                        unsafe {
                            let _ = sq.push(&write_sqe);
                        }
                        expected_cqes += 1;
                    }
                    let close_sqe = opcode::Close::new(fd)
                        .build()
                        .user_data(((i as u64) << 1) | 1);
                    unsafe {
                        let _ = sq.push(&close_sqe);
                    }
                    expected_cqes += 1;
                }
            }

            if let Err(err) = ring.submit_and_wait(expected_cqes) {
                io_err = Some(err);
            } else {
                for cqe in ring.completion() {
                    let tag = cqe.user_data();
                    let idx = (tag >> 1) as usize;
                    let is_close = (tag & 1) != 0;
                    let res = cqe.result();
                    if idx < n {
                        if is_close {
                            if res >= 0 {
                                fd_closed[idx] = true;
                            }
                        } else if res < 0 {
                            if io_err.is_none() {
                                io_err = Some(io::Error::from_raw_os_error(-res));
                            }
                        } else {
                            written_lens[idx] = res as isize;
                        }
                    }
                }
            }
        }

        // Guarantee every descriptor is closed even if a linked SQE canceled its Close.
        for (i, &closed) in fd_closed.iter().enumerate() {
            if !closed && raw_fds[i] >= 0 {
                unsafe {
                    libc::close(raw_fds[i]);
                }
                raw_fds[i] = -1;
            }
        }

        if let Some(err) = io_err {
            for spec in &specs {
                let _ = std::fs::remove_file(spec.path);
            }
            return Err(err);
        }

        // Complete any rare short writes sequentially.
        for (i, spec) in specs.iter().enumerate() {
            if !spec.data.is_empty() {
                let done = written_lens[i] as usize;
                if done < spec.data.len() {
                    let out = OpenOptions::new().write(true).open(spec.path)?;
                    out.write_all_at(&spec.data[done..], done as u64)?;
                }
            }
        }

        self.write_sequential_fallback(&fallback_items)
    }
}

struct ThreadWriteRing {
    ring: Option<IoUring>,
    disabled: bool,
}

thread_local! {
    static LARGE_WRITE_RING: RefCell<ThreadWriteRing> = const {
        RefCell::new(ThreadWriteRing {
            ring: None,
            disabled: false,
        })
    };
}

#[inline]
fn write_chunk_fallback(file: &File, offset: u64, data: &[u8], drop_cache: bool) -> io::Result<()> {
    write_all_at(file, offset, data)?;
    if drop_cache {
        advise_dontneed_range(file, offset, data.len() as u64);
    }
    Ok(())
}

pub(crate) fn write_chunk_uring(
    file: &File,
    offset: u64,
    data: &[u8],
    drop_cache: bool,
) -> io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }

    const URING_MIN_BYTES: usize = 256 * 1024;
    const URING_SEG_BYTES: usize = 1024 * 1024;
    const URING_MAX_BATCH_SEGS: usize = 16;

    if data.len() < URING_MIN_BYTES {
        return write_chunk_fallback(file, offset, data, drop_cache);
    }

    LARGE_WRITE_RING.with(|cell| -> io::Result<()> {
        let mut state = cell.borrow_mut();
        if state.disabled {
            return write_chunk_fallback(file, offset, data, drop_cache);
        }
        if state.ring.is_none() {
            match IoUring::new(64) {
                Ok(ring) => state.ring = Some(ring),
                Err(_) => {
                    state.disabled = true;
                    return write_chunk_fallback(file, offset, data, drop_cache);
                }
            }
        }

        let fd = types::Fd(file.as_raw_fd());
        let mut batch_start = 0usize;

        while batch_start < data.len() {
            let remaining = data.len() - batch_start;
            let seg_count = remaining
                .div_ceil(URING_SEG_BYTES)
                .min(URING_MAX_BATCH_SEGS);
            let mut written = [0usize; URING_MAX_BATCH_SEGS];
            let mut expected_cqes = 0usize;
            let mut submit_err: Option<io::Error> = None;
            let mut disable_ring = false;
            let mut hard_err: Option<io::Error> = None;

            {
                let ring = state.ring.as_mut().expect("io_uring initialized");
                {
                    let mut sq = ring.submission();
                    for i in 0..seg_count {
                        let seg_start = batch_start + i * URING_SEG_BYTES;
                        let seg_end = (seg_start + URING_SEG_BYTES).min(data.len());
                        let seg = &data[seg_start..seg_end];
                        let seg_offset = offset + seg_start as u64;

                        let mut write_sqe = opcode::Write::new(fd, seg.as_ptr(), seg.len() as u32)
                            .offset(seg_offset)
                            .build()
                            .user_data((i as u64) << 1);
                        if drop_cache {
                            write_sqe = write_sqe.flags(squeue::Flags::IO_LINK);
                        }
                        unsafe {
                            let _ = sq.push(&write_sqe);
                        }
                        expected_cqes += 1;

                        if drop_cache {
                            let fadvise_sqe = opcode::Fadvise::new(
                                fd,
                                seg.len() as libc::off_t,
                                libc::POSIX_FADV_DONTNEED,
                            )
                            .offset(seg_offset)
                            .build()
                            .user_data(((i as u64) << 1) | 1);
                            unsafe {
                                let _ = sq.push(&fadvise_sqe);
                            }
                            expected_cqes += 1;
                        }
                    }
                }

                if let Err(err) = ring.submit_and_wait(expected_cqes) {
                    submit_err = Some(err);
                } else {
                    for cqe in ring.completion() {
                        let tag = cqe.user_data();
                        let idx = (tag >> 1) as usize;
                        let is_fadvise = (tag & 1) != 0;
                        let res = cqe.result();
                        if idx < seg_count && !is_fadvise {
                            if res < 0 {
                                let code = -res;
                                if matches!(
                                    code,
                                    libc::ENOSYS | libc::EPERM | libc::EACCES | libc::EOPNOTSUPP
                                ) {
                                    disable_ring = true;
                                } else if hard_err.is_none() {
                                    hard_err = Some(io::Error::from_raw_os_error(code));
                                }
                            } else {
                                written[idx] = res as usize;
                            }
                        }
                    }
                }
            }

            if let Some(err) = submit_err {
                state.ring = None;
                if matches!(
                    err.raw_os_error(),
                    Some(libc::ENOSYS | libc::EPERM | libc::EACCES | libc::EOPNOTSUPP)
                ) {
                    state.disabled = true;
                    return write_chunk_fallback(
                        file,
                        offset + batch_start as u64,
                        &data[batch_start..],
                        drop_cache,
                    );
                }
                return Err(err);
            }

            if disable_ring {
                state.disabled = true;
                state.ring = None;
                return write_chunk_fallback(
                    file,
                    offset + batch_start as u64,
                    &data[batch_start..],
                    drop_cache,
                );
            }

            if let Some(err) = hard_err {
                return Err(err);
            }

            for i in 0..seg_count {
                let seg_start = batch_start + i * URING_SEG_BYTES;
                let seg_end = (seg_start + URING_SEG_BYTES).min(data.len());
                let seg = &data[seg_start..seg_end];
                let seg_offset = offset + seg_start as u64;
                let done = written[i].min(seg.len());
                if done < seg.len() {
                    write_all_at(file, seg_offset + done as u64, &seg[done..])?;
                    if drop_cache {
                        advise_dontneed_range(file, seg_offset, seg.len() as u64);
                    }
                }
            }

            batch_start += seg_count * URING_SEG_BYTES;
        }

        Ok(())
    })
}
