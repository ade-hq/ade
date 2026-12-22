//! The OS this process runs on, and the one file-system question the vendor-folder fallback of
//! accounts.md 2.7 asks. The core never selects an OS itself; it asks here.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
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
        copy_executable(target, link)
    }
}

/// Copy the program `target` to `link` so that nobody who starts `link` ever finds half a program.
/// The bytes go to a hidden sibling of its own (named for this call) first, which takes the modification time of `target` (the
/// copy's check against the core compares size and that time); then one rename puts it in place of
/// `link`, so `link` is the old file or the whole new one. When `link` cannot be replaced (on
/// Windows a program that runs holds its file), the error comes back, `link` is untouched and the
/// sibling is gone.
pub fn copy_executable(target: &Path, link: &Path) -> std::io::Result<()> {
    let name = link
        .file_name()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // One staging name per call: two copies of one launcher at once (the installers of a launch
    // do not share a lock) must not consume each other's file.
    static COPIES: AtomicU64 = AtomicU64::new(0);
    let staging = link.with_file_name(format!(
        ".{}.{}.{}.new",
        name.to_string_lossy(),
        std::process::id(),
        COPIES.fetch_add(1, Ordering::Relaxed)
    ));
    let result = stage_copy(target, &staging).and_then(|()| fs::rename(&staging, link));
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
}

fn stage_copy(target: &Path, staging: &Path) -> std::io::Result<()> {
    fs::copy(target, staging)?;
    let modified = fs::metadata(target)?.modified()?;
    // Windows' own copy keeps the time already; setting it makes the check independent of that.
    // The copy is whole either way, so a refusal here is not an error.
    if let Ok(file) = fs::File::options().write(true).open(staging) {
        let _ = file.set_modified(modified);
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use std::{
        sync::Barrier,
        thread,
        time::{Duration, SystemTime},
    };

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ade-host-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn program(dir: &Path, name: &str, bytes: &[u8], age: u64) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(age))
            .unwrap();
        path
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_copied_program_keeps_the_modification_time_of_its_source() {
        let dir = scratch("copy-time");
        let source = program(&dir, "core", b"core bytes", 1_000_000);
        let link = dir.join("ade-hook.exe");
        copy_executable(&source, &link).unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"core bytes");
        assert_eq!(
            fs::metadata(&link).unwrap().modified().unwrap(),
            fs::metadata(&source).unwrap().modified().unwrap()
        );
        assert_eq!(names(&dir), ["ade-hook.exe", "core"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_replaces_the_old_program_whole_and_leaves_nothing_beside_it() {
        let dir = scratch("copy-replace");
        let source = program(&dir, "core", b"the newer core", 2_000_000);
        let link = program(&dir, "ade-hook.exe", b"old", 1_000_000);
        copy_executable(&source, &link).unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"the newer core");
        assert_eq!(names(&dir), ["ade-hook.exe", "core"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_that_cannot_land_leaves_the_place_as_it_was_and_no_stray_file() {
        let dir = scratch("copy-refused");
        let source = program(&dir, "core", b"the newer core", 2_000_000);
        // A directory cannot be replaced by a file, on any platform: the rename is refused.
        let link = dir.join("ade-hook.exe");
        fs::create_dir(&link).unwrap();
        assert!(copy_executable(&source, &link).is_err());
        assert!(link.is_dir());
        assert_eq!(names(&dir), ["ade-hook.exe", "core"]);
        // A source that is gone fails the same way.
        assert!(copy_executable(&dir.join("missing"), &dir.join("other.exe")).is_err());
        assert_eq!(names(&dir), ["ade-hook.exe", "core"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copies_of_one_launcher_at_once_do_not_consume_each_others_staging_file() {
        let dir = scratch("copy-race");
        let source = program(&dir, "core", b"the core", 2_000_000);
        let link = dir.join("ade-hook.exe");
        for _ in 0..20 {
            let barrier = Barrier::new(8);
            let results: Vec<std::io::Result<()>> = thread::scope(|scope| {
                let copies: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            copy_executable(&source, &link)
                        })
                    })
                    .collect();
                copies
                    .into_iter()
                    .map(|copy| copy.join().unwrap())
                    .collect()
            });
            if cfg!(windows) {
                // Windows refuses a rename onto a file another call has open at that moment; the
                // other calls still publish a whole program.
                assert!(results.iter().any(|result| result.is_ok()));
            } else {
                for result in &results {
                    result.as_ref().unwrap();
                }
            }
            assert_eq!(fs::read(&link).unwrap(), b"the core");
            assert_eq!(names(&dir), ["ade-hook.exe", "core"]);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
