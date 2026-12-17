use std::{ffi::CString, io, mem::MaybeUninit, os::unix::ffi::OsStrExt, path::Path};

use crate::DiskSpace;

/// Free and total bytes on the filesystem holding this existing path.
pub(crate) fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL terminated and stat points to writable storage of the required size.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: statvfs successfully initialized the structure.
    let stat = unsafe { stat.assume_init() };
    let bytes = |blocks| {
        u64::try_from(u128::from(stat.f_frsize) * u128::from(blocks))
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
    };
    Ok(DiskSpace {
        available_bytes: bytes(stat.f_bavail)?,
        total_bytes: bytes(stat.f_blocks)?,
    })
}
