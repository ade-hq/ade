//! The OS this process runs on, and the one file-system question the vendor-folder fallback of
//! accounts.md 2.7 asks. The core never selects an OS itself; it asks here.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(windows, test))]
mod windows;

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

pub use libloading::Library as NativeLibrary;

/// Loads an absolute library path. Windows resolves dependencies in the
/// library's folder and System32.
///
/// # Safety
///
/// The caller must trust the library and its dependencies to load into this
/// process, and use the correct types for any symbols it calls.
pub unsafe fn load_native_library(path: &Path) -> Result<NativeLibrary, libloading::Error> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
        };
        // SAFETY: caller supplies the trusted absolute path.
        unsafe {
            Library::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .map(Into::into)
        }
    }
    #[cfg(not(windows))]
    // SAFETY: caller supplies the trusted absolute path.
    unsafe {
        NativeLibrary::new(path)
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

/// The current user's home folder as the system's account record spells it, links unresolved.
/// None when the lookup fails, and outside Linux, where no sandbox asks.
pub fn recorded_home() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::recorded_home()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[derive(Default)]
pub struct InferenceMemory {
    pub ram_available_bytes: Option<u64>,
    pub gpus: Vec<GpuMemory>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuMemory {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// The kernel driver of a card, which decides the compute stack that runs on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardDriver {
    Amdgpu,
    Nvidia,
}

/// One card as it reads now (local-engines.md 5.1, Card memory).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardMemory {
    /// `pci:<domain>:<bus>:<device>.<function>` (local-engines.md 2.2).
    pub id: String,
    pub driver: CardDriver,
    /// None when the driver gives no reading.
    pub memory: Option<GpuMemory>,
    /// A monitor is connected, or the system cannot tell.
    pub may_have_screen: bool,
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

/// The AMD and NVIDIA cards of the host. Empty where ADE cannot read them.
pub async fn card_memory() -> Vec<CardMemory> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::card_memory().await
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// A GPU of the device list of the Local models snapshot (local-engines.md 2.2, ADE-26).
/// [`GpuMemory`] stays the reading of the fit estimate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuDevice {
    /// `pci:<domain>:<bus>:<device>.<function>` in lowercase hexadecimal, or `apple-gpu` for the
    /// GPU of an Apple Silicon Mac. The same card keeps it across core and host restarts while it
    /// stays in its slot; Windows adapter LUIDs change at every boot, so they are never the id.
    pub id: String,
    /// The compute stacks of local-engines.md 3 the card can run, each once.
    pub backends: Vec<GpuBackend>,
    pub name: String,
    /// None when the OS gives no reading. Unknown never counts as enough memory.
    pub total_bytes: Option<u64>,
    /// None when the OS gives no free reading.
    pub available_bytes: Option<u64>,
    /// The card shares system memory: `total_bytes` is what the OS lets the GPU use, and the page
    /// shows no discrete-GPU split.
    pub unified: bool,
}

/// A compute stack a card runs, named as `engine_backend` of local-engines.md 2.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpuBackend {
    Cuda13,
    Hip,
    Metal,
    Rocm,
    Vulkan,
}

/// The GPUs of the host, in the order the OS reports them; a card removed while core runs is gone
/// from the next call. Empty where ADE cannot read them. The blocking reads of macOS and Windows
/// run on a blocking thread.
pub async fn gpu_devices() -> Vec<GpuDevice> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::gpu_devices().await
    }
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(macos::gpu_devices)
            .await
            .unwrap_or_default()
    }
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(windows::gpu_devices)
            .await
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Vec::new()
    }
}

/// What the host offers the vLLM ROCm package (local-models.md, vLLM ROCm qualification package).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RocmHost {
    /// The glibc major and minor version; None for another C library or no reading.
    pub glibc: Option<(u16, u16)>,
    /// The amdgpu kernel module is loaded.
    pub amdgpu: bool,
    /// This user may read and write `/dev/kfd`.
    pub kfd_access: bool,
    /// This user may read and write at least one `/dev/dri/renderD*`.
    pub render_node_access: bool,
}

/// The vLLM ROCm prerequisites of this host (local-engines.md 11.1). Blocking: a few file-system
/// checks, no process. Outside Linux nothing is available.
pub fn rocm_host() -> RocmHost {
    #[cfg(target_os = "linux")]
    {
        crate::linux::rocm_host()
    }
    #[cfg(not(target_os = "linux"))]
    {
        RocmHost::default()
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

/// Keeps Windows from opening a console window for a program that a process without a console
/// starts in the background: the window, or a core started from it. Its own children share the
/// hidden console. Nothing changes on Linux and macOS, nor for a program that is not a console one.
pub fn without_console(command: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    command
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

/// Keep `launcher`, a copy of the program `core`, current: the one rule for every launcher that is a
/// copy, as all of ADE's are on Windows. `replace(core, launcher)` puts the copy in place
/// ([`copy_executable`]).
///
/// A missing copy is made, and only that can fail. A copy that already is `core` is not written
/// again. An older one is replaced; while a process runs it Windows refuses that, so it stays,
/// still starts, and the next call tries again.
pub fn refresh_copy(
    core: &Path,
    launcher: &Path,
    replace: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    // Launches at once share the launchers, and Windows refuses one of two renames at a time.
    static REFRESH: Mutex<()> = Mutex::new(());
    let _refresh = REFRESH.lock().unwrap_or_else(PoisonError::into_inner);
    if !launcher.is_file() {
        if let Some(folder) = launcher.parent() {
            fs::create_dir_all(folder)?;
        }
        return replace(core, launcher);
    }
    if !same_program(launcher, core) {
        let _ = replace(core, launcher);
    }
    Ok(())
}

/// Whether the copy `launcher` already is the program `core`: the same size and modification time
/// ([`copy_executable`] gives the copy the time of its source).
pub fn same_program(launcher: &Path, core: &Path) -> bool {
    let (Ok(launcher), Ok(core)) = (fs::metadata(launcher), fs::metadata(core)) else {
        return false;
    };
    let (Ok(launcher_time), Ok(core_time)) = (launcher.modified(), core.modified()) else {
        return false;
    };
    launcher.is_file() && launcher.len() == core.len() && launcher_time == core_time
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
    fn a_missing_launcher_copy_is_created_with_its_folder() {
        let dir = scratch("refresh-missing");
        let core = program(&dir, "core", b"the core", 1_000_000);
        let launcher = dir.join("bin").join("ade-memory.exe");
        refresh_copy(&core, &launcher, copy_executable).unwrap();
        assert_eq!(fs::read(&launcher).unwrap(), b"the core");
        assert!(same_program(&launcher, &core));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_outdated_launcher_copy_is_replaced() {
        let dir = scratch("refresh-outdated");
        let core = program(&dir, "core", b"the newer core", 2_000_000);
        let launcher = program(&dir, "ade-memory.exe", b"old", 1_000_000);
        refresh_copy(&core, &launcher, copy_executable).unwrap();
        assert_eq!(fs::read(&launcher).unwrap(), b"the newer core");
        assert_eq!(names(&dir), ["ade-memory.exe", "core"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_current_launcher_copy_is_not_written_again() {
        let dir = scratch("refresh-current");
        let core = program(&dir, "core", b"the core", 1_000_000);
        let launcher = dir.join("ade-memory.exe");
        refresh_copy(&core, &launcher, copy_executable).unwrap();
        refresh_copy(&core, &launcher, |_, _| {
            panic!("a current copy was written")
        })
        .unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    const HOLD: &str = "ADE_TEST_HOLD_LAUNCHER_COPY";

    /// The program of the next case: it runs until its input closes, 60 seconds at most. An
    /// ordinary run of the tests returns at once.
    #[cfg(windows)]
    #[test]
    fn stand_in() {
        if std::env::var_os(HOLD).is_none() {
            return;
        }
        let (closed, input) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = closed.send(());
        });
        let _ = input.recv_timeout(Duration::from_secs(60));
    }

    #[cfg(windows)]
    #[test]
    fn a_launcher_copy_in_use_is_kept_and_replaced_once_it_is_free() {
        use std::{process::Stdio, time::Instant};

        let dir = scratch("refresh-in-use");
        let own = std::env::current_exe().unwrap();
        let core = program(&dir, "core", b"the newer core", 2_000_000);
        let launcher = dir.join("ade-memory.exe");
        refresh_copy(&own, &launcher, copy_executable).unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let mut running = std::process::Command::new(&launcher)
            .args(["--exact", &format!("{module}::stand_in")])
            .env(HOLD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();

        let refused = copy_executable(&core, &launcher).is_err();
        let refreshed = refresh_copy(&core, &launcher, copy_executable);
        let kept = same_program(&launcher, &own);
        let alive = running.try_wait().unwrap().is_none();
        let left = names(&dir);
        let _ = running.kill();
        running.wait().unwrap();

        assert!(refused, "the running program did not hold its file");
        refreshed.unwrap();
        assert!(kept && alive);
        assert_eq!(left, ["ade-memory.exe", "core"]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !same_program(&launcher, &core) {
            assert!(Instant::now() < deadline, "the free copy was not replaced");
            refresh_copy(&core, &launcher, copy_executable).unwrap();
            thread::sleep(Duration::from_millis(50));
        }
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
