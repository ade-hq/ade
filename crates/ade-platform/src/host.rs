//! The OS this process runs on, and the one file-system question the vendor-folder fallback of
//! accounts.md 2.7 asks. The core never selects an OS itself; it asks here.

use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Linux,
    Macos,
    Windows,
}

/// The OS the build targets.
pub const fn host_os() -> HostOs {
    if cfg!(windows) {
        HostOs::Windows
    } else if cfg!(target_os = "macos") {
        HostOs::Macos
    } else {
        HostOs::Linux
    }
}

/// Mount point covering an absolute path in this process's mount namespace.
/// Linux can find it even when the current user cannot enter the directory.
pub fn covering_mount(path: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::covering_mount(path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        None
    }
}

#[derive(Default)]
pub struct InferenceMemory {
    pub ram_available_bytes: Option<u64>,
    pub gpus: Vec<GpuMemory>,
}

pub struct GpuMemory {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// Available host RAM and the dedicated VRAM readings for each probed GPU.
pub async fn inference_memory() -> InferenceMemory {
    #[cfg(target_os = "linux")]
    {
        crate::linux::inference_memory().await
    }
    #[cfg(not(target_os = "linux"))]
    {
        InferenceMemory::default()
    }
}

/// A regular file (a link is followed) the user can run: on Linux and macOS one with an execute
/// bit, on Windows any regular file, since the extension decides there.
pub fn is_runnable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// Run `command` in place of this process. On Linux and macOS that is `exec`, which returns only
/// its error; Windows has no `exec`, so the child runs to its end and its exit code comes back.
pub fn replace_process(command: &mut std::process::Command) -> std::io::Result<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(not(unix))]
    {
        Ok(command.status()?.code().unwrap_or(1))
    }
}

/// Make `link` name the executable `target`: a symbolic link on Linux and macOS, a copy on Windows,
/// where a link needs a privilege. The program is started by the link's path.
pub fn link_executable(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(not(unix))]
    {
        fs::copy(target, link).map(|_| ())
    }
}

/// The 8.3 short form of an existing path, on Windows where the volume keeps short names. Where it
/// keeps none, the answer is the path as given, so the caller checks what comes back. `None` on
/// Linux and macOS, and when the path does not exist or the call fails.
pub fn short_path(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        windows_short_path(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

#[cfg(windows)]
fn windows_short_path(path: &Path) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut buffer = vec![0u16; 260];
    loop {
        // SAFETY: `wide` is NUL-terminated and outlives the call; the buffer holds the given
        // number of UTF-16 units.
        let length =
            unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) }
                as usize;
        if length == 0 {
            return None;
        }
        if length < buffer.len() {
            return Some(PathBuf::from(OsString::from_wide(&buffer[..length])));
        }
        // Too small: `length` is the size needed, with the terminating NUL.
        buffer.resize(length, 0);
    }
}

/// Keep a folder of ADE's own to its owner: mode 0700 on Linux and macOS, nothing to change on
/// Windows, where a folder under the user's profile is already the user's.
pub fn restrict_to_owner(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}
