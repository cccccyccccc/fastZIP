use std::borrow::Cow;
use std::ffi::{OsString, c_void};
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ALLOCATION_INFO, FILE_END_OF_FILE_INFO, FileAllocationInfo, FileEndOfFileInfo,
    MOVEFILE_REPLACE_EXISTING, MoveFileExW, SetFileInformationByHandle,
};

pub(crate) fn normalize_fs_path(path: &Path) -> Cow<'_, Path> {
    if !path.is_absolute() {
        return Cow::Borrowed(path);
    }

    let mut comps = path.components();
    let Some(Component::Prefix(prefix_comp)) = comps.next() else {
        return Cow::Borrowed(path);
    };

    enum RootKind {
        Disk(u8),
        Unc(OsString, OsString),
    }

    let root = match prefix_comp.kind() {
        Prefix::Disk(drive) => RootKind::Disk(drive.to_ascii_uppercase()),
        Prefix::UNC(server, share) => RootKind::Unc(server.to_os_string(), share.to_os_string()),
        Prefix::Verbatim(_)
        | Prefix::VerbatimUNC(_, _)
        | Prefix::VerbatimDisk(_)
        | Prefix::DeviceNS(_) => return Cow::Borrowed(path),
    };

    let mut stack: Vec<OsString> = Vec::new();
    for comp in comps {
        match comp {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                if stack.pop().is_none() {
                    return Cow::Borrowed(path);
                }
            }
            Component::Normal(part) => stack.push(part.to_os_string()),
            Component::Prefix(_) => return Cow::Borrowed(path),
        }
    }

    let mut out = OsString::new();
    match root {
        RootKind::Disk(drive) => {
            if !drive.is_ascii_alphabetic() {
                return Cow::Borrowed(path);
            }
            let prefix = [b'\\', b'\\', b'?', b'\\', drive, b':', b'\\'];
            let prefix_str = std::str::from_utf8(&prefix).expect("valid ASCII drive prefix");
            out.push(prefix_str);
        }
        RootKind::Unc(server, share) => {
            out.push("\\\\?\\UNC\\");
            out.push(server);
            out.push("\\");
            out.push(share);
            if !stack.is_empty() {
                out.push("\\");
            }
        }
    }

    for (idx, part) in stack.iter().enumerate() {
        if idx > 0 {
            out.push("\\");
        }
        out.push(part);
    }

    Cow::Owned(PathBuf::from(out))
}

pub(crate) fn open_file_sequential(path: &Path) -> io::Result<File> {
    const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
    let normalized = normalize_fs_path(path);
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(normalized.as_ref())
}

pub(crate) fn create_output_file(path: &Path, expected_size: u64) -> io::Result<File> {
    let normalized = normalize_fs_path(path);
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(normalized.as_ref())?;
    preallocate_file(&file, expected_size);
    Ok(file)
}

pub(crate) fn preallocate_file(file: &File, expected_size: u64) {
    if expected_size < 64 * 1024 {
        return;
    }
    let Ok(alloc) = i64::try_from(expected_size) else {
        return;
    };
    let info = FILE_ALLOCATION_INFO {
        AllocationSize: alloc,
    };
    // Best-effort contiguous NTFS cluster reservation without mutating logical EOF.
    unsafe {
        let _ = SetFileInformationByHandle(
            file.as_raw_handle() as HANDLE,
            FileAllocationInfo,
            (&raw const info).cast::<c_void>(),
            size_of::<FILE_ALLOCATION_INFO>() as u32,
        );
    }
}

pub(crate) fn preallocate_and_set_len(file: &File, total_size: u64) -> io::Result<()> {
    let Ok(size_i64) = i64::try_from(total_size) else {
        return file.set_len(total_size);
    };

    let alloc_info = FILE_ALLOCATION_INFO {
        AllocationSize: size_i64,
    };
    let eof_info = FILE_END_OF_FILE_INFO {
        EndOfFile: size_i64,
    };
    let handle = file.as_raw_handle() as HANDLE;

    let _alloc_ok = unsafe {
        SetFileInformationByHandle(
            handle,
            FileAllocationInfo,
            (&raw const alloc_info).cast::<c_void>(),
            size_of::<FILE_ALLOCATION_INFO>() as u32,
        )
    } != 0;
    let eof_ok = unsafe {
        SetFileInformationByHandle(
            handle,
            FileEndOfFileInfo,
            (&raw const eof_info).cast::<c_void>(),
            size_of::<FILE_END_OF_FILE_INFO>() as u32,
        )
    } != 0;

    if eof_ok {
        return Ok(());
    }
    file.set_len(total_size)
}

pub(crate) fn replace_file_atomic(staged: &Path, destination: &Path) -> io::Result<()> {
    if destination.is_dir() {
        return Err(io::Error::other(format!(
            "Cannot replace directory with file: {}",
            destination.display()
        )));
    }
    let src_norm = normalize_fs_path(staged);
    let dst_norm = normalize_fs_path(destination);
    let src_w: Vec<u16> = src_norm
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = dst_norm
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_REPLACE_EXISTING) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn write_all_at(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    let mut written = 0usize;
    while written < data.len() {
        let n = file.seek_write(&data[written..], offset + written as u64)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "Windows seek_write returned 0 bytes",
            ));
        }
        written += n;
    }
    Ok(())
}

/// Asynchronous file handle closer for Windows extraction write pools.
///
/// Closing a freshly written file on Windows synchronously invokes NTFS and
/// Defender minifilter post-close hooks; offloading `Drop` to a bounded pool of
/// dedicated closer threads keeps writer threads feeding new files and drains all
/// pending closes deterministically on `Drop`.
pub(crate) struct DeferredFileCloser {
    tx: Option<mpsc::SyncSender<File>>,
    handles: Vec<thread::JoinHandle<()>>,
}

impl DeferredFileCloser {
    pub(crate) fn new(threads: usize) -> Self {
        let worker_count = threads.clamp(1, 8);
        let (tx, rx) = mpsc::sync_channel::<File>(256);
        let rx = Arc::new(Mutex::new(rx));
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let rx = Arc::clone(&rx);
            handles.push(thread::spawn(move || {
                loop {
                    let file = {
                        let Ok(guard) = rx.lock() else {
                            break;
                        };
                        match guard.recv() {
                            Ok(file) => file,
                            Err(_) => break,
                        }
                    };
                    drop(file);
                }
            }));
        }
        Self {
            tx: Some(tx),
            handles,
        }
    }

    pub(crate) fn close(&self, file: File) {
        if let Some(tx) = self.tx.as_ref()
            && let Err(mpsc::SendError(file)) = tx.send(file)
        {
            drop(file);
        }
    }
}

impl Drop for DeferredFileCloser {
    fn drop(&mut self) {
        self.tx.take();
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}
