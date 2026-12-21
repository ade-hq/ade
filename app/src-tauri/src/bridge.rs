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
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request};
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};
#[cfg(not(feature = "e2e"))]
use {
    ade_platform::{InstancePhase, START_BOUND, StartWait, Started, Stopped},
    std::{sync::atomic::AtomicBool, time::Instant},
};

use crate::frames::{self, EndReason};

/// `LocalIpc::connect`'s bound (core-ipc.md 2.2).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The header that names the connection of a `core_send` body.
const CONNECTION_HEADER: &str = "ade-conn";

type Stream = Box<dyn IpcStream>;
type Writer = Arc<tokio::sync::Mutex<WriteHalf<Stream>>>;

/// A bridge error, outside the protocol: `{code, detail}`.
#[derive(Debug, Serialize)]
pub struct BridgeError {
    code: &'static str,
    detail: String,
}

impl BridgeError {
    pub(crate) fn unreachable(detail: impl Display) -> Self {
        BridgeError {
            code: "core_unreachable",
            detail: detail.to_string(),
        }
    }

    fn closed(detail: impl Display) -> Self {
        BridgeError {
            code: "connection_closed",
            detail: detail.to_string(),
        }
    }

    fn invalid(detail: impl Display) -> Self {
        BridgeError {
            code: "invalid_request",
            detail: detail.to_string(),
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
            .map_err(BridgeError::unreachable)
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
    // A failed close reopens admission with a fresh epoch.
    close_epoch: u64,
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
    },
}

#[cfg(not(feature = "e2e"))]
#[derive(Clone, Copy)]
pub(crate) struct StartAdmission(u64);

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
        self.check_open()?;
        Ok(StartAdmission(slot.close_epoch))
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
        if admission.0 != slot.close_epoch {
            return Err(PlatformError::Closed {
                what: "the prior core start admission",
            });
        }
        Ok(())
    }

    pub(crate) fn start(
        &self,
        admission: StartAdmission,
        prepare: impl FnOnce() -> Result<(), PlatformError>,
        running: impl FnOnce() -> Result<bool, PlatformError>,
        submit: impl FnOnce() -> Result<Started, PlatformError>,
        now: impl Fn() -> Instant,
    ) -> Result<(), PlatformError> {
        self.check(admission)?;
        prepare()?;
        let mut slot = self.lock();
        self.check_admission(&slot, admission)?;
        if matches!(slot.launch, Launch::AwaitingInstance { .. }) {
            let id = slot.launch_id;
            drop(slot);
            let observed = self.observe_launch(admission, id, running)?;
            slot = self.lock();
            self.check_admission(&slot, admission)?;
            if observed && slot.launch_id == id {
                return Ok(());
            }
        }
        match slot.launch {
            Launch::Submitting => {
                return Err(PlatformError::Conflict {
                    what: "core startup",
                    reason: "another start is being submitted".into(),
                });
            }
            Launch::AwaitingInstance { retry_at } if now() < retry_at => {
                return Err(PlatformError::Conflict {
                    what: "core startup",
                    reason: "a previous start is still within its instance observation window"
                        .into(),
                });
            }
            _ => {}
        }
        // The retry window permits another idempotent start. Close must still
        // account for the outstanding submission if the retry is refused.
        let previous = slot.launch;
        slot.launch_id = slot.launch_id.wrapping_add(1);
        slot.launch = Launch::Submitting;
        drop(slot);

        // Close can see this submission before the platform call returns. A
        // manager acknowledgement (or error) need not settle the launch.
        let result = submit();
        self.lock().launch = match &result {
            Ok(Started::AlreadyRunning { .. } | Started::Detached { .. })
                if previous == Launch::Idle =>
            {
                Launch::Idle
            }
            Err(PlatformError::Unsupported { .. }) => previous,
            Ok(_) | Err(_) => Launch::AwaitingInstance {
                retry_at: now() + START_BOUND,
            },
        };
        result.and_then(|_| self.check(admission))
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
        slot.close_epoch = slot.close_epoch.wrapping_add(1);
        Ok(ClosingCore {
            starts: self.clone(),
            reopen: true,
        })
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
    pub(crate) fn stop(&self, platform: &Platform) -> Result<(), PlatformError> {
        self.stop_after_starts(
            START_BOUND,
            || core_has_record(platform),
            || platform.lifetime.stop(ade_platform::DEFAULT_STOP_BUDGET),
        )
    }

    pub(crate) fn stop_after_starts(
        &self,
        wait: Duration,
        mut running: impl FnMut() -> Result<bool, PlatformError>,
        mut stop: impl FnMut() -> Result<Stopped, PlatformError>,
    ) -> Result<(), PlatformError> {
        let deadline = Instant::now() + wait;
        loop {
            let launch = self.starts.lock().launch;
            match launch {
                Launch::Idle => return stop().map(drop),
                // A rendezvous that disappears before stop leaves the launch
                // unresolved, just as an empty rendezvous does.
                Launch::AwaitingInstance { .. } if running()? && stop()? != Stopped::NotRunning => {
                    self.starts.lock().launch = Launch::Idle;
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
    Ok(platform
        .lifetime
        .running()?
        .is_some_and(|record| record.phase != InstancePhase::Stopping))
}

/// An e2e build only connects to the named endpoint of the test core its script started
/// (`scripts/desktop-e2e.sh`): it never installs or starts a core, so it cannot replace that one.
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
) -> Result<(), PlatformError> {
    starts.start(
        admission,
        || {
            match platform
                .paths
                .bundled_exe(ade_platform::portable::names::CORE_EXE)
            {
                Ok(core) => {
                    platform.lifetime.install(&core)?;
                }
                Err(missing) => {
                    if platform.lifetime.running()?.is_none() {
                        return Err(missing);
                    }
                }
            }
            Ok(())
        },
        || core_has_record(platform),
        || platform.lifetime.start(StartWait::No),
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
) -> Result<Opened, BridgeError> {
    #[cfg(not(feature = "e2e"))]
    let admission = bridge
        .core_starts
        .admit()
        .map_err(|_| BridgeError::closed("the window is closing"))?;
    let platform = bridge.platform()?;
    let starter = platform.clone();
    #[cfg(not(feature = "e2e"))]
    let prepare_core = {
        let starts = bridge.core_starts.clone();
        move || start_core(&starter, &starts, admission)
    };
    #[cfg(feature = "e2e")]
    let prepare_core = move || prepare(&starter);
    tauri::async_runtime::spawn_blocking(prepare_core)
        .await
        .map_err(BridgeError::unreachable)?
        .map_err(BridgeError::unreachable)?;
    let connection = platform
        .ipc
        .connect(CONNECT_TIMEOUT)
        .await
        .map_err(BridgeError::unreachable)?;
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
            .map_err(|_| BridgeError::closed("the window is closing"))?;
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
