//! Core lifetime (contract section 3).

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::BoxFuture;
use crate::api::ipc::EndpointAddress;
use crate::error::PlatformError;
use crate::types::ProcessIdentity;

/// The longest ordered shutdown the core may take, the final `Trace::flush` included (3.2).
pub const SHUTDOWN_BUDGET: Duration = Duration::from_secs(35);
/// systemd's stop limit in the unit, longer than the budget (3.2, decision 4).
pub const TIMEOUT_STOP_SEC: Duration = Duration::from_secs(45);
/// What the app passes to `stop` when it has no reason to differ (3.2).
pub const DEFAULT_STOP_BUDGET: Duration = Duration::from_secs(45);
/// How long `start()` waits for a core that holds the lock but has not yet bound its endpoint, or
/// for Windows to release a dead core's lock (3.2).
pub const START_BOUND: Duration = Duration::from_secs(10);
/// Desktop startup lets an ordered stop finish, with the same margin as the stop caller.
pub const PREVIOUS_CORE_BOUND: Duration = DEFAULT_STOP_BUDGET;
/// `stop(budget)` blocks at most `budget` plus this (3.1).
pub const STOP_EXTRA: Duration = Duration::from_secs(3);
/// The size in bytes past which a start shortens `core.log`, to half of this at most
/// (logging.md 2.5, which has the reason for the number).
pub const CORE_LOG_LIMIT: u64 = 16 * 1024 * 1024;

pub trait CoreLifetime: Send + Sync {
    // In the core.
    /// Non-blocking (decision 1). Locks `Rendezvous::lock`, then writes the instance record with phase
    /// Starting (3.1, decision 19). AlreadyRunning { pid, endpoint } when another core holds the lock:
    /// pid and endpoint from its record if that names a live process, otherwise None and the address.
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError>;
    /// The service manager's readiness: after the lock and `bind` (decision 3).
    /// Linux: sd_notify READY=1. Windows and macOS: no-op.
    fn notify_ready(&self) -> Result<(), PlatformError>;
    /// Linux: sd_notify STOPPING=1. Windows and macOS: no-op.
    fn notify_stopping(&self) -> Result<(), PlatformError>;
    /// Resolves when the OS or `stop()` asks the core to stop (3.3). Then the core runs its ordered
    /// shutdown within SHUTDOWN_BUDGET.
    fn stop_requested(&self) -> BoxFuture<'_, StopCause>;

    // In the desktop app or the CLI.
    /// Idempotent. Makes the core startable by the OS service manager. Never turns on start at login.
    fn install(&self, core_exe: &Path) -> Result<Installed, PlatformError>;
    fn uninstall(&self) -> Result<(), PlatformError>;
    /// Idempotent (decision 1): returns the running core when one is live. Bounded by START_BOUND, plus
    /// the wait the caller asks for. Never waits for the core's own readiness (ADE-9b's `hello`).
    fn start(&self, wait: StartWait) -> Result<Started, PlatformError>;
    /// Desktop startup announces a live stopping core and gives it the full shutdown bound and
    /// margin. The native start retains its own submission budget after that instance ends.
    fn start_for_desktop(
        &self,
        wait: StartWait,
        waiting: &mut dyn FnMut(),
    ) -> Result<Started, PlatformError> {
        match wait_to_start(self, Some(waiting))?.0 {
            Some(record) => Ok(Started::AlreadyRunning { record }),
            None => self.start(wait),
        }
    }
    /// The record of a live core, checked against the OS (3.1); None when no recorded core lives.
    fn running(&self) -> Result<Option<InstanceRecord>, PlatformError>;
    /// Asks the recorded core to stop, waits up to `budget`, then forces it, and returns once that
    /// instance has ended. Blocking, bounded by budget + 3 s. Never signals a process whose identity
    /// differs from the record.
    fn stop(&self, budget: Duration) -> Result<Stopped, PlatformError>;
    /// Same as `stop`, with the identity of the process selected for the stop.
    fn stop_for_desktop(
        &self,
        budget: Duration,
        target: &mut dyn FnMut(&ProcessIdentity),
    ) -> Result<Stopped, PlatformError> {
        if let Some(record) = self.running()? {
            target(&record.process);
        }
        self.stop(budget)
    }
    /// `stop(budget)` that never forces, for an installer, which leaves everything as it is when the
    /// core does not end: Timeout after `budget`, Conflict at once when the core cannot hear the
    /// request. A core that was asked may still end later. Windows only so far.
    fn stop_in_order(&self, _budget: Duration) -> Result<Stopped, PlatformError> {
        Err(PlatformError::unsupported("a stop that never forces"))
    }
    /// For offline maintenance such as a restore: `stop(budget)`, then take the instance lock for the
    /// caller, retrying for up to START_BOUND while the OS releases the old holder's lock. Conflict if
    /// another core took the lock first. While the guard lives, no core can start.
    fn stop_and_hold(&self, budget: Duration) -> Result<InstanceGuard, PlatformError>;
    fn status(&self) -> Result<CoreStatus, PlatformError>;
    fn autostart(&self) -> Result<Autostart, PlatformError>;
    fn set_autostart(
        &self,
        enabled: bool,
        if_running: IfCoreRunning,
    ) -> Result<Autostart, PlatformError>;
}

/// A live record can move into Stopping just before the native start checks it. Announce and wait
/// here, at that check, before selecting any way to submit a new core.
pub(crate) fn wait_to_start(
    lifetime: &(impl CoreLifetime + ?Sized),
    mut waiting: Option<&mut dyn FnMut()>,
) -> Result<(Option<InstanceRecord>, Instant), PlatformError> {
    let start_deadline = Instant::now() + START_BOUND;
    let mut stop_deadline = None;
    while let Some(record) = lifetime.running()? {
        if record.phase != InstancePhase::Stopping {
            return Ok((Some(record), start_deadline));
        }
        if let Some(announce) = waiting.take() {
            stop_deadline = Some(Instant::now() + START_BOUND);
            announce();
        }
        let left = stop_deadline
            .unwrap_or(start_deadline)
            .saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(PlatformError::Timeout {
                what: "wait for the previous core",
                after: if stop_deadline.is_some() {
                    PREVIOUS_CORE_BOUND
                } else {
                    START_BOUND
                },
            });
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
    let submit_deadline = if stop_deadline.is_some() {
        Instant::now() + START_BOUND
    } else {
        start_deadline
    };
    Ok((None, submit_deadline))
}

/// What an OS implementation keeps alive behind an `InstanceGuard`: the locked file, and the way it
/// replaces the instance record. Dropping it releases the lock.
pub(crate) trait InstanceHold: Send + Sync {
    /// Replaces `<runtime>/core.instance` atomically (decision 19).
    fn write_record(&self, record: &InstanceRecord) -> Result<(), PlatformError>;
}

/// Holds the locked file. Released on drop and when the process dies.
pub struct InstanceGuard {
    hold: Box<dyn InstanceHold>,
    /// One record per phase, and one for the final shutdown milestone.
    records: [OnceLock<InstanceRecord>; 4],
    current: AtomicU8,
    writing: Mutex<()>,
}

fn phase_slot(phase: InstancePhase) -> u8 {
    match phase {
        InstancePhase::Starting => 0,
        InstancePhase::Serving => 1,
        InstancePhase::Stopping => 2,
        InstancePhase::ShutdownComplete => 3,
    }
}

impl InstanceGuard {
    /// `record` has already been written by the caller while holding the lock.
    pub(crate) fn new(record: InstanceRecord, hold: Box<dyn InstanceHold>) -> Self {
        let slot = phase_slot(record.phase);
        let records = std::array::from_fn(|_| OnceLock::new());
        let _ = records[usize::from(slot)].set(record);
        InstanceGuard {
            hold,
            records,
            current: AtomicU8::new(slot),
            writing: Mutex::new(()),
        }
    }

    pub fn record(&self) -> &InstanceRecord {
        let slot = usize::from(self.current.load(Ordering::Acquire));
        self.records[slot]
            .get()
            .expect("the current phase's record is always set")
    }

    /// The core calls it after `bind` (Serving) and when its ordered shutdown begins (Stopping).
    pub fn set_phase(&self, phase: InstancePhase) -> Result<(), PlatformError> {
        self.publish(phase, None, phase_slot(phase))
    }

    /// The core has completed the ordered stop of its terminals and closed the store.
    pub fn set_shutdown_ready(&self, status: ShutdownReady) -> Result<(), PlatformError> {
        self.publish(InstancePhase::ShutdownComplete, Some(status), 3)
    }

    fn publish(
        &self,
        phase: InstancePhase,
        shutdown_ready: Option<ShutdownReady>,
        slot: u8,
    ) -> Result<(), PlatformError> {
        let _writing = self
            .writing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = self.record();
        if previous.shutdown_ready.is_some() {
            return Ok(());
        }
        if shutdown_ready.is_some() && previous.phase != InstancePhase::Stopping {
            return Err(PlatformError::Conflict {
                what: "instance record",
                reason: "the core is not stopping".into(),
            });
        }
        let next = InstanceRecord {
            phase,
            shutdown_ready,
            ..previous.clone()
        };
        self.hold.write_record(&next)?;
        let _ = self.records[usize::from(slot)].set(next);
        self.current.store(slot, Ordering::Release);
        Ok(())
    }
}

impl fmt::Debug for InstanceGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceGuard")
            .field("record", self.record())
            .finish()
    }
}

/// Decision 19. Written only by the lock holder, as `<runtime>/core.instance` (JSON, mode 0600 on
/// Unix), replaced atomically by a rename in the runtime directory.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub process: ProcessIdentity,
    pub endpoint: EndpointAddress,
    /// The core's build id (`crate::build_id`, ADE-10r), which starts with its version.
    pub core_version: String,
    pub phase: InstancePhase,
    /// Windows: the core's Remote Desktop Services session (`ProcessIdToSessionId`). None elsewhere.
    pub session: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shutdown_ready: Option<ShutdownReady>,
}

/// Only published once the store is closed, while the core still owns its instance lock.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ShutdownReady {
    /// The client's stable ID, when the core can identify what still runs in an account folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_client: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum InstancePhase {
    Starting,
    Serving,
    Stopping,
    ShutdownComplete,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopCause {
    ServiceManager,
    StopRequest,
    SessionEnding,
    Signal(i32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartWait {
    No,
    ServiceReady(Duration),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Started {
    ServiceManager,
    Detached { pid: u32 },
    AlreadyRunning { record: InstanceRecord },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stopped {
    NotRunning,
    Graceful,
    Forced,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CoreStatus {
    pub pid: Option<u32>,
    pub supervisor: Supervisor,
    pub installed: Installed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Supervisor {
    SystemdUser,
    LaunchAgent,
    Detached,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Installed {
    Yes,
    No,
    NotNeeded,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Autostart {
    On,
    Off,
    NeedsUserApproval,
    Unavailable { reason: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IfCoreRunning {
    Keep,
    StopFirst,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Recorder(Arc<Mutex<Vec<InstancePhase>>>);

    impl InstanceHold for Recorder {
        fn write_record(&self, record: &InstanceRecord) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(record.phase);
            Ok(())
        }
    }

    #[test]
    fn guard_phases() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let record = InstanceRecord {
            process: ProcessIdentity {
                pid: 1,
                started: "2".into(),
                boot: "unknown".into(),
            },
            endpoint: EndpointAddress::UnixSocket("/r/core.sock".into()),
            core_version: "0.1.0".into(),
            phase: InstancePhase::Starting,
            session: None,
            shutdown_ready: None,
        };
        let guard = InstanceGuard::new(record.clone(), Box::new(Recorder(written.clone())));
        assert_eq!(guard.record(), &record);
        guard.set_phase(InstancePhase::Serving).unwrap();
        assert_eq!(guard.record().phase, InstancePhase::Serving);
        assert_eq!(guard.record().process, record.process);
        guard.set_phase(InstancePhase::Stopping).unwrap();
        assert_eq!(guard.record().phase, InstancePhase::Stopping);
        assert_eq!(
            *written.lock().unwrap(),
            vec![InstancePhase::Serving, InstancePhase::Stopping]
        );
        let json = serde_json::to_string(guard.record()).unwrap();
        assert!(json.contains(r#""phase":"Stopping""#), "{json}");
    }

    #[test]
    fn ade_971_an_older_reader_takes_shutdown_ready_as_stopping() {
        #[derive(Debug, Deserialize, PartialEq)]
        enum OldPhase {
            Starting,
            Serving,
            Stopping,
        }
        #[derive(Debug, Deserialize, PartialEq)]
        struct OldRecord {
            process: ProcessIdentity,
            endpoint: EndpointAddress,
            core_version: String,
            phase: OldPhase,
            session: Option<u32>,
        }
        let input = serde_json::json!({
            "process": {"pid": 1, "started": "2", "boot": "unknown"},
            "endpoint": EndpointAddress::UnixSocket("/r/core.sock".into()),
            "core_version": "0.1.0",
            "phase": "Stopping",
            "session": null
        });
        let before: OldRecord = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(before.phase, OldPhase::Stopping);
        let record: InstanceRecord = serde_json::from_value(input).unwrap();
        let guard = InstanceGuard::new(record, Box::new(Recorder(Arc::default())));
        let status = ShutdownReady {
            held_client: Some("claude_code".into()),
        };
        guard.set_shutdown_ready(status.clone()).unwrap();
        assert_eq!(guard.record().shutdown_ready, Some(status));
        let mut written = serde_json::to_value(guard.record()).unwrap();
        assert_eq!(written["shutdown_ready"]["held_client"], "claude_code");
        assert_eq!(
            serde_json::from_value::<OldRecord>(written.clone()).unwrap(),
            before
        );
        written["phase"] = serde_json::json!("ShutdownReady");
        assert!(serde_json::from_value::<OldRecord>(written).is_err());
    }

    #[test]
    fn ade_971_desktop_waits_past_the_old_start_bound_for_the_lock_holder() {
        let root = std::env::temp_dir().join(format!("ade-971-launch-{}", std::process::id()));
        let (platform, machine) =
            crate::fake::platform(crate::fake::FakeConfig::new(&root)).unwrap();
        let old = platform.lifetime.acquire_instance().unwrap();
        old.set_phase(InstancePhase::Stopping).unwrap();
        let previous = old.record().process.clone();
        let launcher = machine.another_instance();
        let (waiting, announced) = std::sync::mpsc::channel();
        let launch = std::thread::spawn(move || {
            launcher
                .lifetime
                .start_for_desktop(StartWait::No, &mut || waiting.send(()).unwrap())
        });
        announced
            .recv_timeout(Duration::from_secs(2))
            .expect("startup announces the previous core");
        std::thread::sleep(START_BOUND + Duration::from_millis(100));
        assert!(
            !launch.is_finished(),
            "the old start bound must not end the wait"
        );
        assert!(matches!(
            machine.another_instance().lifetime.acquire_instance(),
            Err(PlatformError::AlreadyRunning { .. })
        ));
        assert_eq!(
            platform.lifetime.running().unwrap().unwrap().process,
            previous
        );
        drop(old);
        assert!(matches!(
            launch.join().unwrap().unwrap(),
            Started::Detached { .. }
        ));
        let replacement = platform.lifetime.running().unwrap().unwrap();
        assert_ne!(replacement.process, previous);
    }
}
