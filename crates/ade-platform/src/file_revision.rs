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

/// A file name as Git prints it with `-z`: the bytes of the file system on Unix, UTF-8 on Windows.
pub fn file_name_from_git(name: Vec<u8>) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStringExt::from_vec(name)
    }
    #[cfg(not(unix))]
    {
        String::from_utf8_lossy(&name).into_owned().into()
    }
}

/// The disk space that the removal of this name of a file gives back: none while the file has
/// another name. Windows does not say so without opening the file, so its length counts there.
pub fn freed_by_removal(metadata: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if metadata.nlink() == 1 {
            metadata.blocks() * 512
        } else {
            0
        }
    }
    #[cfg(windows)]
    {
        metadata.len()
    }
}

/// Whether the entry, read without following it, is a junction: package managers make these on
/// Windows, where a symbolic link needs a privilege. An entry that cannot be asked is an error.
pub fn is_junction(path: &Path, metadata: &Metadata) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        let _ = (path, metadata);
        Ok(false)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FileAttributeTagInfo, GetFileInformationByHandleEx,
        };
        use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;

        if !metadata.file_type().is_symlink_dir() {
            return Ok(false);
        }
        let link = std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: The handle is live and the buffer has the size that is passed.
        let success = unsafe {
            GetFileInformationByHandleEx(
                link.as_raw_handle(),
                FileAttributeTagInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        if success == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(info.ReparseTag == IO_REPARSE_TAG_MOUNT_POINT)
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
