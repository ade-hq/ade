//! File system steps that tests of other crates need and that differ by OS: symbolic links and a file
//! that refuses to be opened. They keep those crates free of OS-specific code (`docs/contracts/platform.md`).

use std::{io, path::Path};

/// Make `link` a symbolic link to the directory `target`.
pub fn link_directory(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(target, link);
}

/// Make `link` a symbolic link to the file `target`.
pub fn link_file(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_file(target, link);
}

/// Make opening the file at `path` fail for a user who is not an administrator, while its name and kind
/// stay visible. Returns whether the OS can do that: Windows has no file mode that refuses a read.
pub fn deny_reading(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000))?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        let _ = path;
        Ok(false)
    }
}
