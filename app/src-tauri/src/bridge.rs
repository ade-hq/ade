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
    pub(crate) closing_core: std::sync::atomic::AtomicBool,
    connections: Connections,
}

impl Bridge {
    pub fn new(config: PlatformConfig) -> Self {
        Bridge {
            config,
            platform: OnceLock::new(),
            next: AtomicU32::new(1),
            closing_core: Default::default(),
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

/// What `core_open` does before it connects: install and start the core beside this executable.
#[cfg(not(feature = "e2e"))]
fn prepare(platform: &Platform) -> Result<(), PlatformError> {
    start_core(platform)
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
pub(crate) fn start_core(platform: &Platform) -> Result<(), PlatformError> {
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
    platform
        .lifetime
        .start(ade_platform::StartWait::No)
        .map(drop)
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
    if bridge.closing_core.load(Ordering::Acquire) {
        return Err(BridgeError::closed("the window is closing"));
    }
    let platform = bridge.platform()?;
    let starter = platform.clone();
    tauri::async_runtime::spawn_blocking(move || prepare(&starter))
        .await
        .map_err(BridgeError::unreachable)?
        .map_err(BridgeError::unreachable)?;
    let connection = platform
        .ipc
        .connect(CONNECT_TIMEOUT)
        .await
        .map_err(BridgeError::unreachable)?;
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
