use std::fs::{File, Metadata};
use std::path::Path;

/// Whether the opened file has exactly one name. An unavailable link count fails the check.
pub fn has_single_file_link(file: &File, metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let _ = file;
        metadata.nlink() == 1
    }
    #[cfg(windows)]
    {
        use std::{mem::MaybeUninit, os::windows::io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };

        let _ = metadata;
        let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
        // SAFETY: The handle is live and the buffer is writable for the duration of the call.
        let success =
            unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
        // SAFETY: A successful call initialized the output structure.
        success != 0 && unsafe { info.assume_init().nNumberOfLinks == 1 }
    }
}

/// Which file lies at a path: another one, or the same one changed, compares as different.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

/// The identity of the file at `path`, through links. None when there is no file, and on Windows.
pub fn file_identity(path: &Path) -> Option<FileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let file = std::fs::metadata(path).ok()?;
        Some(FileIdentity {
            device: file.dev(),
            inode: file.ino(),
            size: file.len(),
            changed: (file.ctime(), file.ctime_nsec()),
        })
    }
    #[cfg(windows)]
    {
        let _ = path;
        None
    }
}

/// Compare the metadata collected from one open file before and after reading it.
pub fn same_file_revision(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if (before.ctime(), before.ctime_nsec()) != (after.ctime(), after.ctime_nsec()) {
            return false;
        }
    }
    before.len() == after.len()
        && before
            .modified()
            .ok()
            .zip(after.modified().ok())
            .is_some_and(|(a, b)| a == b)
}
