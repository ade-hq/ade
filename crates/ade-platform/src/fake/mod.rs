//! In-memory fakes of every trait, for core and UI tests on any OS (contract 1.1).
//!
//! `fake::platform` builds a `Platform` over a simulated machine (`world`): processes are threads
//! running fake programs, containment follows one of the three models of 1.5.1, terminals have the
//! reader, control and closer behaviour of 1.4.3, and the core lock, the endpoint and the secret
//! store are shared by every platform instance built on the same machine. Paths work on the real
//! file system under a test root. `FakeHandle` injects the faults the contract names (a slow spawn,
//! a slow resize, a hung `ClosePseudoConsole`, a cancelled overlapped write, a unit check past its
//! bound, durability failures) and simulates a core crash and restart.
//!
//! The fakes model Unix exit statuses and signals; the Windows-only behaviours (overlapped input,
//! the pseudoconsole closer, `AsInput` interrupts, job containment) are switched on through
//! `FakeFaults` and `FakeContainment`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::api::ipc::UserId;
use crate::trace::{Trace, TraceSink};
use crate::types::{BootId, ProcessIdentity};
use crate::{Platform, PlatformError};

pub mod fixture;
mod ipc;
mod lifetime;
pub mod notices;
mod paths;
mod process;
mod program;
mod pty;
mod secrets;
mod shell;
mod world;

pub use world::{Event, FakeContainment, FakeProgram, Gone, ProcCtx};

use world::World;

pub use ipc::OtherUserServer;
#[cfg(windows)]
pub(crate) use paths::canonical_path;
pub use paths::test_paths;

/// What the fake machine looks like.
#[derive(Clone)]
pub struct FakeConfig {
    /// A real, writable directory. The fake home, every ADE directory and the endpoint's path live
    /// under it.
    pub root: PathBuf,
    /// Fixture directory for sidecars located next to the packaged core.
    pub bundled_dir: Option<PathBuf>,
    pub containment: FakeContainment,
    pub trace_sinks: Vec<Arc<dyn TraceSink>>,
}

impl FakeConfig {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FakeConfig {
            root: root.into(),
            bundled_dir: None,
            containment: FakeContainment::Cgroup,
            trace_sinks: Vec::new(),
        }
    }
}

/// Faults the fakes inject; change them at any time through `FakeHandle::set_faults`.
#[derive(Clone, Debug, Default)]
pub struct FakeFaults {
    /// The OS part of a PTY spawn takes this long; past 5 s the spawn returns Timeout and the late
    /// child is abandoned (1.4.3).
    pub spawn_delay: Option<Duration>,
    /// `spawn` takes this long between building its return value and opening the reader's gate,
    /// after the child already runs, so the child writes output before `spawn` returns.
    pub spawn_return_delay: Option<Duration>,
    /// Each resize's OS call takes this long; past 2 s the call returns Timeout (1.4.3).
    pub resize_delay: Option<Duration>,
    pub close: CloseModel,
    pub input: InputModel,
    pub interrupt: InterruptModel,
    /// `ProcessTree::unit` outlives its bound and reports `Unknown`.
    pub unit_check_hangs: bool,
    /// The final PTY stop report cannot establish whether the unit is empty.
    pub close_unit_unknown: bool,
    /// `ProcessTree::members` outlives its bound and reports `complete: false`.
    pub members_check_hangs: bool,
    /// The system cannot tell which programs work in a folder (1.5.4), as on macOS. Otherwise the
    /// fakes answer as the system they run on, since their folders are real.
    pub programs_untold: bool,
    /// The registry query reports Claude Code managed settings.
    pub claude_registry_policy_seen: bool,
    pub paths: PathsFaults,
    pub secrets: SecretsFaults,
    /// Turning autostart off while a core runs is refused, as macOS's `unregister()` would end it
    /// (3.3).
    pub autostart_off_conflicts_while_running: bool,
}

/// How a terminal's close sequence starts (1.4.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloseModel {
    /// SIGHUP to every member.
    #[default]
    Unix,
    /// A closer thread calls `ClosePseudoConsole`; with `hang` that call never returns until
    /// `FakeHandle::release_hung_calls`.
    PseudoConsole { hang: bool },
}

/// How `PtyInput::write` reaches the child (1.4.2, 1.4.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputModel {
    /// A non-blocking master: what fits is written.
    #[default]
    Direct,
    /// One overlapped write at a time, cancelled when `wait` passes.
    Overlapped { cancel: CancelRace },
}

/// What a cancelled overlapped write does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CancelRace {
    /// The cancel completes at once with what the child took.
    #[default]
    Prompt,
    /// The write completes in full although it was cancelled.
    CompletesInFull,
    /// The completion arrives this long after the cancel (more than 100 ms: `InputUnsettled`).
    Late(Duration),
}

/// What `interrupt_foreground` returns (1.6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InterruptModel {
    /// Unix: SIGINT to the foreground group, `Delivery::Sent`.
    #[default]
    Signal,
    /// Windows: `Delivery::AsInput(0x03)`.
    AsInput,
}

/// Outcomes of the durability calls of 4.8.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Durability {
    #[default]
    Works,
    /// The file system refuses the call: `Unsupported`, nothing changed.
    Unsupported,
    /// The call fails with an I/O error.
    Fails,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathsFaults {
    /// Identity reported for one existing directory at this canonical fixture path.
    pub file_id_override: Option<(PathBuf, crate::FileId)>,
    pub sync_file: Durability,
    /// `Unsupported` refuses before renaming; `Fails` renames, then fails the directory flush
    /// (`NotDurable`).
    pub rename: Durability,
    /// Renames onto these targets complete, then fail their directory flush (`NotDurable`),
    /// whatever `rename` says.
    pub not_durable_onto: Vec<PathBuf>,
    /// The `sync_dir` call alone; `durable_rename`'s own flush follows `rename` and
    /// `not_durable_onto`.
    pub sync_dir: Durability,
}

/// How the fake secret store answers a prompt (6.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PromptAnswer {
    /// The user unlocks.
    #[default]
    Accept,
    /// The user dismisses: `UserDenied`.
    Dismiss,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecretsFaults {
    pub prompt: PromptAnswer,
    /// No secret service at all: `Unavailable`.
    pub unavailable: bool,
}

/// What every fake component of one platform instance shares.
pub(crate) struct Instance {
    pub(crate) world: Arc<World>,
    pub(crate) id: u64,
    pub(crate) core_pid: u32,
    pub(crate) trace: Arc<Trace>,
    pub(crate) faults: Arc<Mutex<FakeFaults>>,
    pub(crate) root: PathBuf,
    pub(crate) bundled_dir: Option<PathBuf>,
    pub(crate) secrets: Arc<Mutex<secrets::Store>>,
}

impl Instance {
    /// The person's home folder, for `Paths` and for the environment of a shell alike.
    pub(crate) fn home(&self) -> PathBuf {
        paths::home_below(&self.root)
    }

    pub(crate) fn faults(&self) -> FakeFaults {
        self.faults
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// Test controls for a fake machine and the platform instances built on it.
pub struct FakeHandle {
    world: Arc<World>,
    faults: Arc<Mutex<FakeFaults>>,
    config: FakeConfig,
    current: Mutex<u64>,
    secrets: Arc<Mutex<secrets::Store>>,
}

/// A fake platform over a new simulated machine, and the handle that controls it.
pub fn platform(config: FakeConfig) -> Result<(Platform, FakeHandle), PlatformError> {
    if !config.root.is_absolute() {
        return Err(PlatformError::InvalidInput {
            what: "fake root",
            reason: "the fake root must be an absolute path".into(),
        });
    }
    std::fs::create_dir_all(&config.root)
        .map_err(|e| PlatformError::io("create the fake root", e))?;
    let world = World::new(config.containment);
    let handle = FakeHandle {
        world,
        faults: Arc::new(Mutex::new(FakeFaults::default())),
        config,
        current: Mutex::new(0),
        secrets: Arc::new(Mutex::new(secrets::Store::default())),
    };
    let platform = handle.new_instance();
    Ok((platform, handle))
}

/// A `Trace` whose file sink writes to `out`, as `native()` builds one for `ADE_PLATFORM_TRACE`:
/// for tests of the writer itself.
pub fn file_trace(out: Box<dyn std::io::Write + Send>) -> Result<Trace, PlatformError> {
    let sink = crate::trace::FileSink::with_writer(out)
        .map_err(|e| PlatformError::io("start the trace writer", e))?;
    Ok(Trace::new(Vec::new(), Some(sink)))
}

/// How many `flush` calls wait on `trace`'s file sink right now.
pub fn trace_flushes_waiting(trace: &Trace) -> usize {
    trace.flushes_waiting()
}

/// The permission bits of the file at `path`, for tests that check a file is owner-only (4.6);
/// None on an OS without Unix permission bits. Panics when the file cannot be inspected.
pub fn unix_mode(path: &std::path::Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path).expect("inspect the file");
        Some(meta.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Sets the permission bits of the file at `path` where the OS has them; nothing elsewhere.
/// Panics when they cannot be set.
pub fn set_unix_mode(path: &std::path::Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .expect("set the file's permission bits");
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

/// Create a fixture symlink on Unix. Return false on hosts where the fixture has no symlink case.
pub fn fixture_file_symlink(
    target: &std::path::Path,
    link: &std::path::Path,
) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)?;
        Ok(true)
    }
    #[cfg(not(unix))]
    {
        let _ = (target, link);
        Ok(false)
    }
}

impl FakeHandle {
    fn current(&self) -> MutexGuard<'_, u64> {
        self.current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn new_instance(&self) -> Platform {
        let (id, core_pid) = {
            let mut state = self.world.lock();
            let id = state.next_id();
            let unit = state.new_unit(id, "core", false);
            let core_pid = state.new_proc(unit, None, None, None);
            state.set_root(unit, core_pid);
            state.cores.insert(id, core_pid);
            (id, core_pid)
        };
        *self.current() = id;
        let inst = Arc::new(Instance {
            world: self.world.clone(),
            id,
            core_pid,
            trace: Arc::new(Trace::new(self.config.trace_sinks.clone(), None)),
            faults: self.faults.clone(),
            root: self.config.root.clone(),
            bundled_dir: self.config.bundled_dir.clone(),
            secrets: self.secrets.clone(),
        });
        let paths: Arc<dyn crate::Paths> = Arc::new(paths::FakePaths::new(inst.clone()));
        Platform {
            machine_load: Arc::new(crate::api::machine::UnsupportedMachineLoad),
            network: Arc::new(crate::api::network::UnsupportedNetwork),
            pty: Arc::new(pty::FakePty::new(inst.clone())),
            processes: Arc::new(process::FakeSupervisor::new(inst.clone())),
            ipc: Arc::new(ipc::FakeIpc::new(inst.clone(), paths.clone())),
            lifetime: Arc::new(lifetime::FakeLifetime::new(inst.clone(), paths.clone())),
            paths,
            shells: Arc::new(shell::FakeShells::new(inst.clone())),
            secrets: Arc::new(secrets::FakeSecrets::new(inst.clone())),
            sandbox: Arc::new(crate::api::sandbox::NoSandbox {
                reason: "the fakes model S1: no sandbox (contract section 7)",
            }),
            desktop: Arc::new(crate::DesktopLink::new(Some("fake"))),
            trace: inst.trace.clone(),
        }
    }

    pub fn set_faults(&self, change: impl FnOnce(&mut FakeFaults)) {
        let mut faults = self
            .faults
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        change(&mut faults);
    }

    /// Match the host user before starting a fixture that also uses native IPC.
    pub fn set_user(&self, user: UserId) {
        self.world.lock().user = user;
    }

    /// Another process on the same machine (the app beside the core, or a second core): its own
    /// platform instance sharing processes, the core lock, the endpoint and the secret store.
    pub fn another_instance(&self) -> Platform {
        let current = *self.current();
        let platform = self.new_instance();
        *self.current() = current;
        platform
    }

    /// The current core instance dies and a new one starts: see `crash`. Returns the new instance.
    pub fn crash_and_restart(&self) -> Platform {
        let old = *self.current();
        self.crash_instance(old);
        self.new_instance()
    }

    /// The platform instance whose own process is `pid` dies (3.3, "The core crashes"): its process
    /// ends, its lock and endpoints go, and its units end as each containment says: cgroups and
    /// jobs are killed, the sessions of its terminals get SIGHUP. False when no instance has that pid.
    pub fn crash(&self, pid: u32) -> bool {
        let instance = self
            .world
            .lock()
            .cores
            .iter()
            .find(|(_, core)| **core == pid)
            .map(|(id, _)| *id);
        match instance {
            Some(id) => {
                self.crash_instance(id);
                true
            }
            None => false,
        }
    }

    fn crash_instance(&self, old: u64) {
        {
            let mut state = self.world.lock();
            if let Some(core) = state.cores.get(&old).copied() {
                let status = state.signal_status(crate::types::Signal::Kill);
                state.end(core, status);
            }
            let units: Vec<_> = state
                .units
                .iter()
                .filter(|(_, u)| u.instance == old)
                .map(|(id, u)| (*id, u.pty, u.containment.proves_completeness()))
                .collect();
            for (unit, pty, complete) in units {
                if complete {
                    state.kill_unit(unit);
                } else if pty {
                    state.signal_members(unit, crate::types::Signal::Hangup);
                }
            }
            if state.core.lock.is_some_and(|(instance, _)| instance == old) {
                state.core.lock = None;
            }
            state
                .endpoints
                .retain(|_, endpoint| endpoint.instance != old);
            state.core.auto_stop.remove(&old);
        }
        self.world.notify();
    }

    /// Releases every call a fault made hang (the fake `ClosePseudoConsole`).
    pub fn release_hung_calls(&self) {
        self.world.lock().hang_released = true;
        self.world.notify();
    }

    /// The live process with this pid, as the OS would report it.
    pub fn identity_of(&self, pid: u32) -> Option<ProcessIdentity> {
        self.world.lock().alive_identity(pid)
    }

    /// Simulates pid reuse: a new, unrelated process takes `pid`, which must not be alive. As on
    /// an OS, the pid is free only once the old process has fully exited: this waits, up to a
    /// bound, for its program thread to finish, which ends the process by pid.
    pub fn reuse_pid(&self, pid: u32) -> Option<ProcessIdentity> {
        let guard = self.world.lock();
        let (mut state, free) = self.world.wait_until(
            guard,
            Some(std::time::Instant::now() + Duration::from_secs(10)),
            |s| !s.exiting.contains(&pid),
        );
        if !free {
            return None;
        }
        let unit = state.new_unit(0, "unrelated", false);
        let identity = state.proc_with_pid(pid, unit)?;
        state.set_root(unit, identity.pid);
        Some(identity)
    }

    /// The machine reboots in the records' eyes: a new boot id.
    pub fn set_boot(&self, boot: BootId) {
        self.world.lock().boot = boot;
    }

    /// Makes `program` runnable at `path` by the fake spawns.
    pub fn register_program(&self, path: impl AsRef<Path>, program: FakeProgram) {
        let key = program::key(path.as_ref());
        self.world.lock().programs.insert(key, program);
    }

    /// Moves the program at `from` to `to` with its file, as when a folder is taken off PATH or a
    /// program is installed again: a search and a start find it only in its new place.
    pub fn move_program(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) {
        let (from, to) = (from.as_ref(), to.as_ref());
        let key = program::key(from);
        let program = self.world.lock().programs.remove(&key);
        std::fs::create_dir_all(to.parent().expect("a program has a folder"))
            .and_then(|()| std::fs::rename(from, to))
            .expect("move the program's file");
        set_unix_mode(to, 0o755);
        self.register_program(to, program.expect("a registered program"));
    }

    /// A process of another OS user serves `address` on this machine until the returned value is
    /// dropped: a client's server check must refuse it (2.4).
    pub fn serve_as_other_user(&self, address: &crate::EndpointAddress) -> OtherUserServer {
        ipc::serve_as(&self.world, address, UserId::Uid(4242))
    }

    /// A client of another OS user connects to the current endpoint; the listener must reject it
    /// and stay usable (2.4). Returns false when nothing listens.
    pub fn connect_as_other_user(&self) -> bool {
        ipc::connect_as(&self.world, UserId::Uid(4242))
    }

    /// Locks or unlocks the fake secret store's collection.
    pub fn lock_secrets(&self, locked: bool) {
        secrets::set_locked(&self.secrets, locked);
    }

    /// How many unlock prompts the fake secret store has shown.
    pub fn prompts_shown(&self) -> usize {
        secrets::prompts_shown(&self.secrets)
    }

    pub fn root(&self) -> &Path {
        &self.config.root
    }
}
