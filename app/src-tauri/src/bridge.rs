//! The desktop bridge (core-ipc.md 2.2): one local endpoint connection per window. Frames pass
//! through unparsed: each frame from the core becomes one channel message (its type byte and
//! payload), each `core_send` body becomes one frame, and a last 0xFF message ends the channel.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use ade_platform::{IpcStream, Platform, PlatformConfig, PlatformError};
use serde::Serialize;
use tauri::async_runtime::JoinHandle;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, JavaScriptChannelId, Request};
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};
#[cfg(not(feature = "e2e"))]
use {
    ade_platform::{
        CoreLifetime, HostOs, InstancePhase, InstanceRecord, ProcessIdentity, START_BOUND,
        ShutdownReady, StartWait, Started, Stopped, host_os,
    },
    std::{sync::atomic::AtomicBool, time::Instant},
};

use crate::frames::{self, EndReason};
use crate::start_cause;

/// `LocalIpc::connect`'s bound (core-ipc.md 2.2).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The header that names the connection of a `core_send` body.
const CONNECTION_HEADER: &str = "ade-conn";

type Stream = Box<dyn IpcStream>;
type Writer = Arc<tokio::sync::Mutex<WriteHalf<Stream>>>;

/// A bridge error, outside the protocol: `{code, detail}`, with `cause` where a failed open of the
/// core has one of its own (`start_cause`).
#[derive(Debug, Serialize)]
pub struct BridgeError {
    code: &'static str,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<&'static str>,
}

impl BridgeError {
    /// The core did not start or could not be reached.
    fn not_open(error: PlatformError) -> Self {
        BridgeError {
            cause: start_cause::of(&error),
            ..Self::unreachable(error)
        }
    }

    /// The window is closing and takes no new connection.
    #[cfg(not(feature = "e2e"))]
    fn closing() -> Self {
        BridgeError {
            cause: Some(start_cause::STOPPED),
            ..Self::closed("the window is closing")
        }
    }

    pub(crate) fn unreachable(detail: impl Display) -> Self {
        BridgeError {
            code: "core_unreachable",
            detail: detail.to_string(),
            cause: None,
        }
    }

    fn closed(detail: impl Display) -> Self {
        BridgeError {
            code: "connection_closed",
            detail: detail.to_string(),
            cause: None,
        }
    }

    fn invalid(detail: impl Display) -> Self {
        BridgeError {
            code: "invalid_request",
            detail: detail.to_string(),
            cause: None,
        }
    }
}

#[derive(Serialize)]
pub struct Opened {
    conn: u32,
}

struct Connection {
    /// The webview that opened it; a window holds one connection.
    label: String,
    writer: Writer,
    reader: JoinHandle<()>,
}

impl Connection {
    /// Closes the socket from this side; the webview gets no end message after its own close.
    fn shut(self) {
        self.reader.abort();
        let writer = self.writer;
        tauri::async_runtime::spawn(async move {
            let _ = writer.lock().await.shutdown().await;
        });
    }
}

type Connections = Arc<Mutex<HashMap<u32, Connection>>>;

fn lock(connections: &Connections) -> MutexGuard<'_, HashMap<u32, Connection>> {
    connections
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct Bridge {
    config: PlatformConfig,
    /// One platform per process (platform.md 1.1), built when a window first opens the core.
    platform: OnceLock<Result<Arc<Platform>, String>>,
    next: AtomicU32,
    #[cfg(not(feature = "e2e"))]
    pub(crate) core_starts: Arc<CoreStarts>,
    connections: Connections,
}

impl Bridge {
    pub fn new(config: PlatformConfig) -> Self {
        Bridge {
            config,
            platform: OnceLock::new(),
            next: AtomicU32::new(1),
            #[cfg(not(feature = "e2e"))]
            core_starts: Arc::default(),
            connections: Arc::default(),
        }
    }

    pub(crate) fn platform(&self) -> Result<Arc<Platform>, BridgeError> {
        self.platform
            .get_or_init(|| {
                ade_platform::native(self.config.clone())
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            })
            .clone()
            .map_err(|detail| BridgeError {
                cause: Some(start_cause::SESSION),
                ..BridgeError::unreachable(detail)
            })
    }

    fn close(&self, conn: u32) {
        let removed = lock(&self.connections).remove(&conn);
        if let Some(connection) = removed {
            connection.shut();
        }
    }

    /// Closes every connection of a webview: when it opens a new one, and when its window goes.
    pub fn close_label(&self, label: &str) {
        let removed: Vec<Connection> = {
            let mut connections = lock(&self.connections);
            let ids: Vec<u32> = connections
                .iter()
                .filter(|(_, connection)| connection.label == label)
                .map(|(id, _)| *id)
                .collect();
            ids.iter().filter_map(|id| connections.remove(id)).collect()
        };
        for connection in removed {
            connection.shut();
        }
    }

    fn writer(&self, conn: u32) -> Option<Writer> {
        lock(&self.connections)
            .get(&conn)
            .map(|connection| connection.writer.clone())
    }
}

#[cfg(not(feature = "e2e"))]
#[derive(Default)]
pub(crate) struct CoreStarts {
    pub(crate) closing_core: AtomicBool,
    slot: Mutex<StartSlot>,
}

#[cfg(not(feature = "e2e"))]
#[derive(Default)]
struct StartSlot {
    epoch: u64,
    replacing: bool,
    launch_id: u64,
    launch: Launch,
}

#[cfg(not(feature = "e2e"))]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Launch {
    #[default]
    Idle,
    Submitting,
    AwaitingInstance {
        retry_at: Instant,
        accepted: bool,
    },
}

#[cfg(not(feature = "e2e"))]
#[derive(Clone, Copy)]
pub(crate) struct StartAdmission {
    epoch: u64,
    replacing: bool,
}

#[cfg(not(feature = "e2e"))]
pub(crate) enum StartAttempt {
    Started(Started),
    Refused(PlatformError),
    Uncertain(PlatformError),
}

#[cfg(not(feature = "e2e"))]
impl StartAttempt {
    pub(crate) fn from_native(os: HostOs, result: Result<Started, PlatformError>) -> Self {
        match result {
            Ok(started) => Self::Started(started),
            // Both Unix implementations emit this timeout before reaching
            // their service-manager or detached submission code.
            Err(
                error @ PlatformError::Timeout {
                    what: "wait for the previous core",
                    ..
                },
            ) => Self::Refused(error),
            Err(error @ PlatformError::Unsupported { .. }) if os == HostOs::Windows => {
                Self::Refused(error)
            }
            // Linux selects one launch path. On macOS even a detached
            // spawn error can follow an attempted launchd kickstart.
            Err(
                error @ PlatformError::Io {
                    op:
                        "start systemctl --user"
                        | "open detached core log"
                        | "inspect detached core log"
                        | "duplicate detached core log"
                        | "start detached core",
                    ..
                },
            ) if os == HostOs::Linux => Self::Refused(error),
            // On this path try_wait has already reaped the child, and Linux
            // never attempts a service-manager launch on the detached path.
            Err(error)
                if os == HostOs::Linux
                    && matches!(&error, PlatformError::Conflict { what: "Linux core service", reason }
                        if reason.starts_with("the detached core exited (")) =>
            {
                Self::Refused(error)
            }
            Err(error) => Self::Uncertain(error),
        }
    }
}

#[cfg(not(feature = "e2e"))]
impl CoreStarts {
    fn lock(&self) -> MutexGuard<'_, StartSlot> {
        self.slot.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn check_open(&self) -> Result<(), PlatformError> {
        if self.closing_core.load(Ordering::Acquire) {
            return Err(PlatformError::Closed {
                what: "the core start admission",
            });
        }
        Ok(())
    }

    pub(crate) fn admit(&self) -> Result<StartAdmission, PlatformError> {
        let slot = self.lock();
        let admission = StartAdmission {
            epoch: slot.epoch,
            replacing: false,
        };
        self.check_admission(&slot, admission)?;
        Ok(admission)
    }

    pub(crate) fn check(&self, admission: StartAdmission) -> Result<(), PlatformError> {
        self.check_admission(&self.lock(), admission)
    }

    fn check_admission(
        &self,
        slot: &StartSlot,
        admission: StartAdmission,
    ) -> Result<(), PlatformError> {
        self.check_open()?;
        if admission.epoch != slot.epoch || admission.replacing != slot.replacing {
            return Err(PlatformError::Closed {
                what: "the prior core start admission",
            });
        }
        Ok(())
    }

    pub(crate) fn begin_replacement(
        &self,
        admission: StartAdmission,
    ) -> Result<Replacement<'_>, PlatformError> {
        let mut slot = self.lock();
        self.check_admission(&slot, admission)?;
        if slot.replacing {
            return Err(PlatformError::Conflict {
                what: "core replacement",
                reason: "another replacement is in progress".into(),
            });
        }
        slot.epoch = slot.epoch.wrapping_add(1);
        slot.replacing = true;
        let ticket = StartAdmission {
            epoch: slot.epoch,
            replacing: true,
        };
        drop(slot);
        let replacement = Replacement {
            starts: self,
            ticket,
        };
        replacement.wait_for_submission()?;
        Ok(replacement)
    }

    pub(crate) fn start(
        &self,
        admission: StartAdmission,
        prepare: impl FnOnce() -> Result<(), PlatformError>,
        running: impl FnOnce() -> Result<bool, PlatformError>,
        submit: impl FnOnce() -> StartAttempt,
        now: impl Fn() -> Instant,
    ) -> Result<(), PlatformError> {
        let mut slot = self.lock();
        self.check_admission(&slot, admission)?;
        if !admission.replacing && matches!(slot.launch, Launch::AwaitingInstance { .. }) {
            let id = slot.launch_id;
            drop(slot);
            let observed = self.observe_launch(admission, id, running)?;
            slot = self.lock();
            self.check_admission(&slot, admission)?;
            if observed && slot.launch_id == id {
                return Ok(());
            }
        }
        if !Self::should_submit(&slot, admission, now())? {
            return Ok(());
        }
        drop(slot);

        prepare()?;
        let mut slot = self.lock();
        self.check_admission(&slot, admission)?;
        if !Self::should_submit(&slot, admission, now())? {
            return Ok(());
        }
        // Close can see the submission before the platform call returns.
        let previous = slot.launch;
        slot.launch_id = slot.launch_id.wrapping_add(1);
        slot.launch = Launch::Submitting;
        drop(slot);

        let (launch, result) = match submit() {
            StartAttempt::Started(Started::AlreadyRunning { .. } | Started::Detached { .. })
                if previous == Launch::Idle =>
            {
                (Launch::Idle, Ok(()))
            }
            StartAttempt::Started(_) => (
                Launch::AwaitingInstance {
                    retry_at: now() + START_BOUND,
                    accepted: true,
                },
                Ok(()),
            ),
            StartAttempt::Refused(error) => (previous, Err(error)),
            StartAttempt::Uncertain(error) => (
                Launch::AwaitingInstance {
                    retry_at: now() + START_BOUND,
                    accepted: matches!(previous, Launch::AwaitingInstance { accepted: true, .. }),
                },
                Err(error),
            ),
        };
        self.lock().launch = launch;
        result.and_then(|()| self.check(admission))
    }

    fn should_submit(
        slot: &StartSlot,
        admission: StartAdmission,
        now: Instant,
    ) -> Result<bool, PlatformError> {
        match slot.launch {
            Launch::Submitting => Err(PlatformError::Conflict {
                what: "core startup",
                reason: "another start is being submitted".into(),
            }),
            Launch::AwaitingInstance { retry_at, accepted }
                if !admission.replacing && now < retry_at =>
            {
                if accepted {
                    Ok(false)
                } else {
                    Err(PlatformError::Conflict {
                        what: "core startup",
                        reason: "a previous start is still within its instance observation window"
                            .into(),
                    })
                }
            }
            _ => Ok(true),
        }
    }

    fn observe_launch(
        &self,
        admission: StartAdmission,
        id: u64,
        running: impl FnOnce() -> Result<bool, PlatformError>,
    ) -> Result<bool, PlatformError> {
        self.check(admission)?;
        if !running()? {
            return Ok(false);
        }
        let mut slot = self.lock();
        self.check_admission(&slot, admission)?;
        if slot.launch_id != id {
            return Ok(false);
        }
        if matches!(slot.launch, Launch::AwaitingInstance { .. }) {
            slot.launch = Launch::Idle;
        }
        Ok(true)
    }

    fn awaiting_instance(&self) -> Option<u64> {
        let slot = self.lock();
        matches!(slot.launch, Launch::AwaitingInstance { .. }).then_some(slot.launch_id)
    }

    pub(crate) fn begin_close(self: &Arc<Self>) -> Result<ClosingCore, PlatformError> {
        let mut slot = self.lock();
        self.check_open()?;
        self.closing_core.store(true, Ordering::Release);
        slot.epoch = slot.epoch.wrapping_add(1);
        Ok(ClosingCore {
            starts: self.clone(),
            reopen: true,
        })
    }

    fn stop_after_starts(
        &self,
        wait: Duration,
        check: impl Fn() -> Result<(), PlatformError>,
        mut running: impl FnMut() -> Result<Option<InstancePhase>, PlatformError>,
        mut stop: impl FnMut() -> Result<Stopped, PlatformError>,
    ) -> Result<(), PlatformError> {
        let deadline = Instant::now() + wait;
        loop {
            check()?;
            let launch = self.lock().launch;
            match launch {
                Launch::Idle => return stop().map(drop),
                // A stopping record is still a live instance. If it vanishes
                // before stop takes hold, the submission remains unresolved.
                Launch::AwaitingInstance { .. }
                    if running()?.is_some() && stop()? != Stopped::NotRunning =>
                {
                    self.lock().launch = Launch::Idle;
                    return Ok(());
                }
                Launch::Submitting | Launch::AwaitingInstance { .. } => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(PlatformError::Timeout {
                    what: "confirm the outstanding core start before stopping",
                    after: wait,
                });
            }
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
    }
}

/// Owns desktop replacement admission until the offline child or upgrade
/// finishes, including its one opportunity to submit the replacement start.
#[cfg(not(feature = "e2e"))]
pub(crate) struct Replacement<'a> {
    starts: &'a CoreStarts,
    ticket: StartAdmission,
}

#[cfg(not(feature = "e2e"))]
impl Replacement<'_> {
    pub(crate) fn check(&self) -> Result<(), PlatformError> {
        self.starts.check(self.ticket)
    }

    fn wait_for_submission(&self) -> Result<(), PlatformError> {
        let deadline = Instant::now() + START_BOUND;
        loop {
            self.check()?;
            if self.starts.lock().launch != Launch::Submitting {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(PlatformError::Timeout {
                    what: "finish submitting the previous core start before replacement",
                    after: START_BOUND,
                });
            }
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
    }

    pub(crate) fn stop(
        &self,
        platform: &Platform,
        target: StopTarget,
    ) -> Result<(), PlatformError> {
        self.stop_after_starts(
            START_BOUND,
            || core_phase(platform),
            target.stopper(&*platform.lifetime),
        )
    }

    pub(crate) fn stop_after_starts(
        &self,
        wait: Duration,
        running: impl FnMut() -> Result<Option<InstancePhase>, PlatformError>,
        stop: impl FnMut() -> Result<Stopped, PlatformError>,
    ) -> Result<(), PlatformError> {
        self.starts
            .stop_after_starts(wait, || self.check(), running, stop)
    }

    pub(crate) fn start(self, platform: &Platform) -> Result<(), PlatformError> {
        self.start_with(|starts, admission| start_core(platform, starts, admission, None))
    }

    pub(crate) fn start_with(
        self,
        start: impl FnOnce(&CoreStarts, StartAdmission) -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        self.check()?;
        start(self.starts, self.ticket)
    }
}

#[cfg(not(feature = "e2e"))]
impl Drop for Replacement<'_> {
    fn drop(&mut self) {
        self.starts.lock().replacing = false;
    }
}

/// Keeps start admission closed through the stop and window destruction.
#[cfg(not(feature = "e2e"))]
pub(crate) struct ClosingCore {
    starts: Arc<CoreStarts>,
    reopen: bool,
}

#[cfg(not(feature = "e2e"))]
impl ClosingCore {
    pub(crate) fn stopper(
        &self,
    ) -> impl FnOnce(&Platform, StopTarget) -> Result<(), PlatformError> + use<> {
        let starts = self.starts.clone();
        move |platform, target| {
            starts.stop_after_starts(
                START_BOUND,
                || Ok(()),
                || core_phase(platform),
                target.stopper(&*platform.lifetime),
            )
        }
    }

    #[cfg(test)]
    pub(crate) fn stop_after_starts(
        &self,
        wait: Duration,
        running: impl FnMut() -> Result<Option<InstancePhase>, PlatformError>,
        stop: impl FnMut() -> Result<Stopped, PlatformError>,
    ) -> Result<(), PlatformError> {
        self.starts
            .stop_after_starts(wait, || Ok(()), running, stop)
    }

    pub(crate) fn keep_closed(mut self) {
        self.reopen = false;
    }
}

#[cfg(not(feature = "e2e"))]
impl Drop for ClosingCore {
    fn drop(&mut self) {
        if self.reopen {
            self.starts.closing_core.store(false, Ordering::Release);
        }
    }
}

#[cfg(not(feature = "e2e"))]
fn core_has_record(platform: &Platform) -> Result<bool, PlatformError> {
    Ok(core_phase(platform)?.is_some_and(|phase| phase != InstancePhase::Stopping))
}

#[cfg(not(feature = "e2e"))]
fn core_phase(platform: &Platform) -> Result<Option<InstancePhase>, PlatformError> {
    Ok(platform.lifetime.running()?.map(|record| record.phase))
}

#[cfg(not(feature = "e2e"))]
pub(crate) struct StopTarget(tokio::sync::oneshot::Sender<ProcessIdentity>);

#[cfg(not(feature = "e2e"))]
impl StopTarget {
    pub(crate) fn watch() -> (Self, tokio::sync::oneshot::Receiver<ProcessIdentity>) {
        let (send, receive) = tokio::sync::oneshot::channel();
        (Self(send), receive)
    }

    pub(crate) fn stopper(
        self,
        lifetime: &dyn CoreLifetime,
    ) -> impl FnMut() -> Result<Stopped, PlatformError> + '_ {
        let mut target = Some(self.0);
        move || {
            lifetime.stop_for_desktop(ade_platform::DEFAULT_STOP_BUDGET, &mut |identity| {
                if let Some(target) = target.take() {
                    let _ = target.send(identity.clone());
                }
            })
        }
    }
}

/// The record belongs to the old process even if a new instance starts while the window waits.
#[cfg(not(feature = "e2e"))]
pub(crate) async fn shutdown_ready(
    lifetime: Arc<dyn CoreLifetime>,
    target: tokio::sync::oneshot::Receiver<ProcessIdentity>,
) -> Option<ShutdownReady> {
    let target = target.await.ok()?;
    poll_shutdown_ready(target, || {
        let lifetime = lifetime.clone();
        tokio::task::spawn_blocking(move || lifetime.running())
    })
    .await
}

#[cfg(not(feature = "e2e"))]
async fn poll_shutdown_ready(
    target: ProcessIdentity,
    mut read: impl FnMut() -> tokio::task::JoinHandle<Result<Option<InstanceRecord>, PlatformError>>,
) -> Option<ShutdownReady> {
    let deadline = Instant::now() + ade_platform::DEFAULT_STOP_BUDGET;
    loop {
        match read().await {
            Ok(Ok(Some(record))) if record.process == target => {
                if record.phase == InstancePhase::Stopping && record.shutdown_ready.is_some() {
                    return record.shutdown_ready;
                }
            }
            Ok(Ok(_)) => return None,
            _ => {}
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        tokio::time::sleep(left.min(Duration::from_millis(50))).await;
    }
}

#[cfg(all(test, not(feature = "e2e")))]
#[tokio::test]
async fn ade_971_shutdown_observer_recovers_from_one_unreadable_record() {
    let record: InstanceRecord = serde_json::from_value(serde_json::json!({
        "process": {"pid": 1, "started": "2", "boot": "test"},
        "endpoint": ade_platform::EndpointAddress::UnixSocket("/test/core.sock".into()),
        "core_version": "0.1.0",
        "phase": "Stopping",
        "session": null,
        "shutdown_ready": {"held_client": "claude_code"}
    }))
    .unwrap();
    let target = record.process.clone();
    let expected = record.shutdown_ready.clone();
    let unreadable = PlatformError::Io {
        op: "open the instance record",
        source: std::io::ErrorKind::PermissionDenied.into(),
    };
    let mut readings = [Err(unreadable), Ok(Some(record))].into_iter();
    let ready = poll_shutdown_ready(target, || {
        let reading = readings.next().expect("two reads suffice");
        tokio::task::spawn_blocking(move || reading)
    })
    .await;
    assert_eq!(
        ready, expected,
        "one unreadable record must not end the poll"
    );
}

/// The e2e window only connects to the endpoint of the test core its script started.
#[cfg(feature = "e2e")]
fn prepare(_platform: &Platform) -> Result<(), PlatformError> {
    Ok(())
}

/// Makes the core startable and starts it without waiting for it (platform.md 3, 9.4): the core
/// is the executable beside this one. A build without it can still reach a core that runs.
#[cfg(not(feature = "e2e"))]
pub(crate) fn start_core(
    platform: &Platform,
    starts: &CoreStarts,
    admission: StartAdmission,
    waiting: Option<&mut dyn FnMut()>,
) -> Result<(), PlatformError> {
    starts.start(
        admission,
        || {
            let missing = match platform
                .paths
                .bundled_exe(ade_platform::portable::names::CORE_EXE)
            {
                Ok(core) => {
                    platform.lifetime.install(&core)?;
                    None
                }
                Err(missing) => Some(missing),
            };
            // A rendezvous lookup failure here occurs before native startup.
            let phase = core_phase(platform)?;
            if let Some(missing) = missing
                && phase.is_none()
            {
                return Err(missing);
            }
            Ok(())
        },
        || core_has_record(platform),
        || {
            let result = match waiting {
                Some(announce) => platform.lifetime.start_for_desktop(StartWait::No, announce),
                None => platform.lifetime.start(StartWait::No),
            };
            StartAttempt::from_native(host_os(), result)
        },
        Instant::now,
    )
}

/// Forwards the core's frames to the channel until the stream ends, then sends the end message.
async fn pump(mut reader: ReadHalf<Stream>, channel: Channel, conn: u32, connections: Connections) {
    let end = loop {
        match frames::read_frame(&mut reader).await {
            Ok(Some(frame)) => {
                if channel.send(InvokeResponseBody::Raw(frame)).is_err() {
                    // The webview is gone; nobody reads an end message.
                    break None;
                }
            }
            Ok(None) => break Some((EndReason::Eof, None)),
            Err(error) => break Some((EndReason::Error, Some(error.to_string()))),
        }
    };
    let removed = lock(&connections).remove(&conn);
    if let Some((reason, detail)) = end {
        let message = frames::end_message(reason, detail.as_deref());
        let _ = channel.send(InvokeResponseBody::Raw(message));
    }
    if let Some(connection) = removed {
        // This task is ending by itself; only the write half needs closing.
        let _ = connection.writer.lock().await.shutdown().await;
    }
}

#[tauri::command]
pub async fn core_open(
    webview: tauri::Webview,
    bridge: tauri::State<'_, Bridge>,
    channel: Channel,
    waiting: Option<JavaScriptChannelId>,
) -> Result<Opened, BridgeError> {
    #[cfg(not(feature = "e2e"))]
    let admission = bridge
        .core_starts
        .admit()
        .map_err(|_| BridgeError::closing())?;
    let platform = bridge.platform()?;
    let starter = platform.clone();
    #[cfg(not(feature = "e2e"))]
    let prepare_core = {
        let starts = bridge.core_starts.clone();
        let waiting = waiting.map(|id| id.channel_on::<_, bool>(webview.clone()));
        move || {
            let mut announced = false;
            let mut announce = || {
                if !announced && let Some(waiting) = &waiting {
                    let _ = waiting.send(true);
                    announced = true;
                }
            };
            if matches!(core_phase(&starter), Ok(Some(InstancePhase::Stopping))) {
                announce();
            }
            let started = start_core(&starter, &starts, admission, Some(&mut announce));
            if announced && let Some(waiting) = &waiting {
                let _ = waiting.send(false);
            }
            started
        }
    };
    #[cfg(feature = "e2e")]
    let prepare_core = move || {
        let _ = waiting;
        prepare(&starter)
    };
    tauri::async_runtime::spawn_blocking(prepare_core)
        .await
        .map_err(BridgeError::unreachable)?
        .map_err(BridgeError::not_open)?;
    let connection = platform
        .ipc
        .connect(CONNECT_TIMEOUT)
        .await
        .map_err(BridgeError::not_open)?;
    #[cfg(not(feature = "e2e"))]
    {
        let starts = bridge.core_starts.clone();
        if let Some(id) = starts.awaiting_instance() {
            // Let a successful connection settle its launch before callers can
            // act on the connected core, including a later upgrade restart.
            let _ = tauri::async_runtime::spawn_blocking(move || {
                starts.observe_launch(admission, id, || core_has_record(&platform))
            })
            .await;
        }
        bridge
            .core_starts
            .check(admission)
            .map_err(|_| BridgeError::closing())?;
    }
    let (reader, writer) = tokio::io::split(connection.stream);
    let label = webview.label().to_owned();
    bridge.close_label(&label);
    let conn = bridge.next.fetch_add(1, Ordering::Relaxed);
    let connections = bridge.connections.clone();
    {
        // Spawn under the lock, so the pump cannot remove the entry before it is inserted.
        let mut entries = lock(&connections);
        let reader = tauri::async_runtime::spawn(pump(reader, channel, conn, connections.clone()));
        entries.insert(
            conn,
            Connection {
                label,
                writer: Arc::new(tokio::sync::Mutex::new(writer)),
                reader,
            },
        );
    }
    Ok(Opened { conn })
}

#[tauri::command]
pub async fn core_send(
    request: Request<'_>,
    bridge: tauri::State<'_, Bridge>,
) -> Result<(), BridgeError> {
    let conn = request
        .headers()
        .get(CONNECTION_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(|| BridgeError::invalid("the ade-conn header names no connection"))?;
    let frame = match request.body() {
        InvokeBody::Raw(body) => frames::request_frame(body),
        // Tauri's postMessage fallback sends a byte array as a JSON array of numbers.
        InvokeBody::Json(serde_json::Value::Array(items)) => items
            .iter()
            .map(|item| item.as_u64().and_then(|byte| u8::try_from(byte).ok()))
            .collect::<Option<Vec<u8>>>()
            .ok_or("core_send takes bytes")
            .and_then(|body| frames::request_frame(&body)),
        InvokeBody::Json(_) => Err("core_send takes a raw body"),
    }
    .map_err(BridgeError::invalid)?;
    let writer = bridge
        .writer(conn)
        .ok_or_else(|| BridgeError::closed(format!("connection {conn} is closed")))?;
    let mut writer = writer.lock().await;
    writer
        .write_all(&frame)
        .await
        .map_err(BridgeError::closed)?;
    writer.flush().await.map_err(BridgeError::closed)
}

#[tauri::command]
pub fn core_close(conn: u32, bridge: tauri::State<'_, Bridge>) {
    bridge.close(conn);
}

#[cfg(all(test, feature = "e2e"))]
mod e2e_tests {
    use ade_platform::fake::{self, FakeConfig};

    use super::prepare;

    #[test]
    fn an_e2e_build_neither_installs_nor_starts_a_core() {
        let root = std::env::temp_dir().join(format!("ade-desktop-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (platform, _handle) = fake::platform(FakeConfig::new(&root)).unwrap();
        // No core runs here: an e2e window has nothing to start, only an endpoint to connect to.
        prepare(&platform).unwrap();
        assert!(platform.lifetime.running().unwrap().is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
