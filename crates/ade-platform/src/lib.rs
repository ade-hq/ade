//! ADE's platform layer: every OS-specific line of ADE lives in this crate
//! (`docs/contracts/platform.md`). The core, the desktop shell and later the CLI call it only
//! through the traits below, so each OS lane can be built and checked on its own.
//!
//! Layout (contract section 10): the traits and their types in `api`, shared types in `types`,
//! errors in `error`, the stage trace in `trace`, store backups in `backup`, in-memory fakes of every
//! trait in `fake`, pure algorithms in `portable`, and one module per OS (`linux`, `windows`,
//! `macos`, with `unix` for what Linux and macOS share).

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

pub mod api;
pub mod backup;
mod build_id;
mod desktop;
mod desktop_log;
pub mod error;
pub mod fake;
mod file_revision;
pub mod fixture_fs;
mod host;
mod log_file;
pub mod portable;
pub mod project_folders;
pub mod trace;
pub mod types;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
mod unix;
#[cfg(target_os = "windows")]
mod windows;

pub use api::ipc::*;
pub use api::lifetime::*;
pub use api::machine::*;
pub use api::network::*;
pub use api::paths::*;
pub use api::process::*;
pub use api::pty::*;
pub use api::sandbox::*;
pub use api::secrets::*;
pub use api::shell::*;
pub use backup::{Published, Verdict, publish_backup};
pub use build_id::{BUILD_COMMIT, BUILD_RELEASE, build_id};
pub use desktop::{
    APP_OUTLIVES_WINDOW, DOCK_BADGE, DROP_POINT_PHYSICAL, DesktopLink, EDITOR_SUPPORTED,
    EditorOption, FilePlace, HeaderDoubleClick, OWN_WINDOW_FRAME, Opening, SchemeUnread,
    SystemScheme, TRAFFIC_LIGHTS, WEBVIEW_MUST_BE_FOUND, WebviewProfile, desktop_notification,
    editor_options, editor_takes_line, interface_locale, on_full_screen, on_quit_request,
    open_editor, open_file, place_qwen_window, system_language, system_scheme, webview_profile,
};
#[cfg(feature = "window")]
pub use desktop::{name_windows, on_toolkit_end, system_message};
pub use desktop_log::{ProjectOpeningStep, record_desktop_failure, record_project_opening_slow};
pub use error::{OsCode, PathRefusal, PlatformError};
pub use file_revision::{
    FileIdentity, file_identity, file_name_from_git, freed_by_removal, has_single_file_link,
    is_junction, same_file_revision,
};
pub use host::{
    CardDriver, CardMemory, GpuMemory, HostOs, InferenceMemory, RocmHost, card_memory,
    copy_executable, covering_mount, host_os, inference_memory, is_runnable_file, link_executable,
    recorded_home, refresh_copy, replace_process, restrict_to_owner, rocm_host, same_program,
    short_path, without_console,
};
pub use host::{GpuBackend, GpuDevice, gpu_devices};
pub use portable::paths::{own_exe, own_exe_replaced};
pub use trace::{Stage, Trace, TraceEvent, TraceMark, TraceSink};
pub use types::*;

/// For `raise_window!`, which names GTK in the window's crate.
#[cfg(all(target_os = "linux", feature = "window"))]
#[doc(hidden)]
pub use gtk;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The core host's local date at an instant, using the zone rules for that date.
pub fn local_date_at(instant: chrono::DateTime<chrono::Utc>) -> chrono::NaiveDate {
    instant.with_timezone(&chrono::Local).date_naive()
}

/// One per process (1.1, rule 1).
pub struct Platform {
    pub pty: Arc<dyn PtySystem>,
    pub processes: Arc<dyn ProcessSupervisor>,
    pub ipc: Arc<dyn LocalIpc>,
    pub lifetime: Arc<dyn CoreLifetime>,
    pub paths: Arc<dyn Paths>,
    pub machine_load: Arc<dyn MachineLoadSource>,
    pub network: Arc<dyn NetworkSource>,
    pub shells: Arc<dyn Shells>,
    pub secrets: Arc<dyn SecretStore>,
    pub sandbox: Arc<dyn Sandbox>,
    pub desktop: Arc<DesktopLink>,
    pub trace: Arc<Trace>,
}

#[derive(Clone, Default)]
pub struct PlatformConfig {
    /// Tests only. Every ADE directory, the lock file and the Unix socket go under this root.
    /// Requires `instance_suffix`; `native` refuses one without the other.
    pub root_override: Option<PathBuf>,
    /// Tests only, 1 to 16 characters of [a-z0-9]. Appended to every name that does not live under a
    /// directory: the Windows pipe and stop event, the systemd unit, the launchd label and the Windows task.
    pub instance_suffix: Option<String>,
    /// Extra receivers of stage events (1.7).
    pub trace_sinks: Vec<Arc<dyn TraceSink>>,
    /// Tests only, with `root_override`. The `Paths` every other module of `native` uses, and
    /// `Platform::paths`, in place of this OS's own: the contract rows that are not a paths card's
    /// own pass `fake::test_paths`, so the IPC and lifetime cards need no paths card (decision 25).
    pub paths_override: Option<Arc<dyn Paths>>,
    /// Tests only, with `root_override`. The executable the login-shell probe starts with
    /// `--ade-env-dump` in place of the core (5.3): the contract suite passes the fixture, which
    /// dispatches that flag as the core does (decision 25).
    pub probe_exe: Option<PathBuf>,
}

impl PlatformConfig {
    /// The checks `native` makes before it builds anything. The fakes take a `FakeConfig` instead and
    /// check only that its root is absolute.
    pub(crate) fn check(&self) -> Result<(), PlatformError> {
        if self.root_override.is_none()
            && (self.paths_override.is_some() || self.probe_exe.is_some())
        {
            return Err(PlatformError::InvalidInput {
                what: "paths_override",
                reason: "paths_override and probe_exe are for tests under root_override".into(),
            });
        }
        match (&self.root_override, &self.instance_suffix) {
            (None, None) => Ok(()),
            (Some(root), Some(suffix)) => {
                if !root.is_absolute() {
                    return Err(PlatformError::InvalidInput {
                        what: "root_override",
                        reason: "the test root must be an absolute path".into(),
                    });
                }
                portable::names::check_instance_suffix(suffix).map_err(|reason| {
                    PlatformError::InvalidInput {
                        what: "instance_suffix",
                        reason,
                    }
                })
            }
            _ => Err(PlatformError::InvalidInput {
                what: "root_override",
                reason: "root_override and instance_suffix are set together or not at all".into(),
            }),
        }
    }
}

/// The permission bits of a file (`0o7777`), or 0 on an OS whose files have none. A caller outside
/// this crate reads them through here and carries no OS-specific code.
pub fn permission_bits(metadata: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o7777
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        0
    }
}

/// Resolve the machine-wide settings paths declared by a caller. Windows names are relative
/// to ProgramData. macOS can also have system preferences outside the Unix settings paths.
pub fn system_config_paths(
    env: &Environment,
    unix: &[&str],
    macos: &[&str],
    windows: &[&str],
) -> Vec<PathBuf> {
    match host_os() {
        HostOs::Linux => unix.iter().map(PathBuf::from).collect(),
        HostOs::Macos => unix.iter().chain(macos).map(PathBuf::from).collect(),
        HostOs::Windows => {
            let root = env
                .get(std::ffi::OsStr::new("ProgramData"))
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
            windows.iter().map(|path| root.join(path)).collect()
        }
    }
}

/// Whether Windows holds a value of that name under `key`, for the machine or for the user. A key
/// that cannot be read counts as held. `false` on a system without a registry.
pub fn policy_value_exists(key: &str, value: &str) -> bool {
    #[cfg(target_os = "windows")]
    return windows::policy_value_exists(key, value);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (key, value);
        false
    }
}

/// Whether Windows holds managed settings for Claude Code in the registry.
pub fn claude_registry_policy_seen() -> bool {
    policy_value_exists(r"SOFTWARE\Policies\ClaudeCode", "Settings")
}

/// Exchanges two entries of one directory in one step (`renameat2` with `RENAME_EXCHANGE` on
/// Linux): after it, each name holds what the other held. Both must exist. Unsupported on an OS
/// without such a call; nothing weaker is tried.
pub fn exchange_entries(first: &std::path::Path, second: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    return linux::exchange_entries(first, second);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (first, second);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "an atomic exchange of two entries",
        ))
    }
}

/// Sets the permission bits of a file; a no-op on an OS whose files have none.
pub fn set_permission_bits(path: &std::path::Path, bits: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits & 0o7777))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, bits);
        Ok(())
    }
}

/// Whether this OS has an atomic exchange of two directories (Linux, macOS). Where it does and a
/// file system still answers `Unsupported`, the caller leaves the live tree alone; the two-rename
/// replacement is only for the other OS.
pub fn has_atomic_exchange() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos"))
}

/// Exchanges two existing directories in one step, so a reader that opens either path sees the old
/// tree or the new one and never a missing path: `renameat2` with `RENAME_EXCHANGE` on Linux
/// (renameat2(2)), `renamex_np` with `RENAME_SWAP` on macOS (renamex_np(3)).
/// `ErrorKind::Unsupported` where the OS or the file system has no such call, and on Windows,
/// which has no atomic swap of two directories; nothing changed then.
pub fn exchange_directories(
    first: &std::path::Path,
    second: &std::path::Path,
) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::{ffi::CString, io, os::unix::ffi::OsStrExt};
        let name = |path: &std::path::Path| {
            CString::new(path.as_os_str().as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path holds a NUL"))
        };
        let (first, second) = (name(first)?, name(second)?);
        // SAFETY: both names are NUL-terminated and outlive the call.
        #[cfg(target_os = "linux")]
        let status = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                first.as_ptr(),
                libc::AT_FDCWD,
                second.as_ptr(),
                libc::RENAME_EXCHANGE,
            )
        };
        // SAFETY: both names are NUL-terminated and outlive the call.
        #[cfg(target_os = "macos")]
        let status =
            unsafe { libc::renamex_np(first.as_ptr(), second.as_ptr(), libc::RENAME_SWAP) };
        if status == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the file system cannot exchange two directories",
            )),
            _ => Err(error),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (first, second);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "directory exchange is not implemented on this OS",
        ))
    }
}

/// The implementation for the OS this crate is compiled for.
pub fn native(config: PlatformConfig) -> Result<Platform, PlatformError> {
    config.check()?;
    let mut file = None;
    if let Some(path) = std::env::var_os(portable::names::TRACE_ENV) {
        let sink = trace::FileSink::open(std::path::Path::new(&path))
            .map_err(|e| PlatformError::io("open the trace file", e))?;
        file = Some(sink);
    }
    native_for_os(context(config, file))
}

/// This OS's `Paths` alone: for what must work when the rest of `native` or its caller cannot.
pub fn native_paths(config: PlatformConfig) -> Result<Arc<dyn Paths>, PlatformError> {
    config.check()?;
    paths_for_os(&context(config, None))
}

fn context(config: PlatformConfig, file: Option<trace::FileSink>) -> Arc<NativeContext> {
    Arc::new(NativeContext {
        root_override: config.root_override,
        instance_suffix: config.instance_suffix,
        paths_override: config.paths_override,
        probe_exe: config.probe_exe,
        trace: Arc::new(Trace::new(config.trace_sinks, file)),
        shared: Mutex::new(HashMap::new()),
    })
}

#[cfg(target_os = "linux")]
fn native_for_os(ctx: Arc<NativeContext>) -> Result<Platform, PlatformError> {
    linux::native(ctx)
}

#[cfg(target_os = "linux")]
fn paths_for_os(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    linux::native_paths(ctx)
}

#[cfg(target_os = "macos")]
fn native_for_os(ctx: Arc<NativeContext>) -> Result<Platform, PlatformError> {
    macos::native(ctx)
}

#[cfg(target_os = "macos")]
fn paths_for_os(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    macos::native_paths(ctx)
}

#[cfg(target_os = "windows")]
fn native_for_os(ctx: Arc<NativeContext>) -> Result<Platform, PlatformError> {
    windows::native(ctx)
}

#[cfg(target_os = "windows")]
fn paths_for_os(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    windows::native_paths(ctx)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn native_for_os(_ctx: Arc<NativeContext>) -> Result<Platform, PlatformError> {
    Err(PlatformError::unsupported("this operating system"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn paths_for_os(_ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    Err(PlatformError::unsupported("this operating system"))
}

/// What every OS module's constructors receive (section 10's hand-over seam): the checked
/// configuration, the trace, and per-platform shared state, so the cards that split one OS can
/// share internals without editing a `mod.rs`.
#[allow(
    dead_code,
    reason = "fields and helpers for the OS cards; the P0 stubs read only some of them"
)]
pub(crate) struct NativeContext {
    pub(crate) root_override: Option<PathBuf>,
    pub(crate) instance_suffix: Option<String>,
    /// `PlatformConfig::paths_override`: the OS `mod.rs` hands it to every module in place of this
    /// OS's own `Paths`. A started core (`CoreLifetime::start`) then runs with `--test-paths`, or
    /// `ADE_PLATFORM_TEST_PATHS=1`, so the fixture core resolves the same rendezvous.
    pub(crate) paths_override: Option<Arc<dyn Paths>>,
    /// `PlatformConfig::probe_exe`: the shell card's probe starts it instead of the core.
    pub(crate) probe_exe: Option<PathBuf>,
    pub(crate) trace: Arc<Trace>,
    shared: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

#[allow(
    dead_code,
    reason = "helpers for the OS cards; the P0 stubs do not call them"
)]
impl NativeContext {
    /// The one `T` of this platform instance, created on first use. Two modules of one OS that need
    /// common state (the units the instance started, a spawn lock) both ask for the same type.
    pub(crate) fn shared<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut map = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = map
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()));
        match entry.clone().downcast::<T>() {
            Ok(value) => value,
            Err(_) => unreachable!("the map is keyed by the value's own TypeId"),
        }
    }

    /// `base`, or `base-<suffix>` under a test suffix.
    pub(crate) fn suffixed(&self, base: &str) -> String {
        portable::names::with_suffix(base, self.instance_suffix.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_pairs_root_and_suffix() {
        let ok = PlatformConfig {
            root_override: Some(std::env::temp_dir().join("ade-t")),
            instance_suffix: Some("t1".into()),
            ..PlatformConfig::default()
        };
        assert!(ok.check().is_ok());
        let probe_only = PlatformConfig {
            probe_exe: Some(std::env::temp_dir().join("fixture")),
            ..PlatformConfig::default()
        };
        assert_eq!(probe_only.check().unwrap_err().code(), "invalid_input");
        assert!(PlatformConfig::default().check().is_ok());
        let root_only = PlatformConfig {
            instance_suffix: None,
            ..ok.clone()
        };
        assert_eq!(root_only.check().unwrap_err().code(), "invalid_input");
        let suffix_only = PlatformConfig {
            root_override: None,
            ..ok.clone()
        };
        assert_eq!(suffix_only.check().unwrap_err().code(), "invalid_input");
        let bad_suffix = PlatformConfig {
            instance_suffix: Some("Bad".into()),
            ..ok
        };
        assert_eq!(bad_suffix.check().unwrap_err().code(), "invalid_input");
    }

    #[test]
    fn shared_state_is_one_per_type() {
        let ctx = NativeContext {
            root_override: None,
            instance_suffix: Some("x".into()),
            paths_override: None,
            probe_exe: None,
            trace: Arc::new(Trace::new(Vec::new(), None)),
            shared: Mutex::new(HashMap::new()),
        };
        let a = ctx.shared::<Mutex<Vec<u32>>>();
        a.lock().unwrap().push(1);
        assert_eq!(*ctx.shared::<Mutex<Vec<u32>>>().lock().unwrap(), vec![1]);
        assert_eq!(
            *ctx.shared::<Mutex<Vec<u8>>>().lock().unwrap(),
            Vec::<u8>::new()
        );
        assert_eq!(ctx.suffixed("ade-core"), "ade-core-x");
    }
}
