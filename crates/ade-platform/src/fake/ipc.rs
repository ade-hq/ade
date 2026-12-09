//! The fake endpoint (contract section 2): one per address on the fake machine, reached through
//! in-memory duplex streams. Connections carry the connecting instance's user; one of another user is
//! rejected by `accept`, which stays usable (2.4).

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use super::Instance;
use super::world::{Endpoint, PendingConn, World};
use crate::BoxFuture;
use crate::api::ipc::{
    EndpointAddress, IpcConnection, IpcListener, LocalIpc, PeerIdentity, PeerRejection, UserId,
};
use crate::api::lifetime::InstanceGuard;
use crate::api::paths::Paths;
use crate::error::PlatformError;

/// What a fake stream buffers in each direction.
const STREAM_BUFFER: usize = 64 * 1024;

pub(crate) fn key(address: &EndpointAddress) -> String {
    match address {
        EndpointAddress::UnixSocket(path) => path.display().to_string(),
        EndpointAddress::NamedPipe(name) => name.clone(),
    }
}

pub(crate) struct FakeIpc {
    inst: Arc<Instance>,
    paths: Arc<dyn Paths>,
}

impl FakeIpc {
    pub(crate) fn new(inst: Arc<Instance>, paths: Arc<dyn Paths>) -> Self {
        FakeIpc { inst, paths }
    }
}

/// Registers an endpoint for `instance` at `address`; returns the receiving side.
/// Registers an endpoint served by `user` (the machine's own user unless a test says otherwise).
pub(crate) fn register(
    world: &World,
    instance: u64,
    address: &EndpointAddress,
    user: Option<UserId>,
) -> (u64, mpsc::UnboundedReceiver<PendingConn>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let mut state = world.lock();
    let id = state.next_id();
    let user = user.unwrap_or_else(|| state.user.clone());
    state.endpoints.insert(
        key(address),
        Endpoint {
            instance,
            id,
            user,
            sender,
        },
    );
    (id, receiver)
}

/// A connection from a process of `user` to the endpoint, if one is bound. Returns the client's
/// stream, the server's pid and the server's user.
fn dial(
    world: &World,
    address: &str,
    user: UserId,
    client_pid: u32,
) -> Option<(tokio::io::DuplexStream, u32, UserId)> {
    let state = world.lock();
    let endpoint = state.endpoints.get(address)?;
    let server_pid = state.cores.get(&endpoint.instance).copied().unwrap_or(0);
    let server_user = endpoint.user.clone();
    let (client, server) = tokio::io::duplex(STREAM_BUFFER);
    endpoint
        .sender
        .send(PendingConn {
            stream: server,
            user,
            pid: client_pid,
        })
        .ok()?;
    Some((client, server_pid, server_user))
}

/// `FakeHandle::serve_as_other_user`: an endpoint at `address` served by `user`, until dropped.
pub struct OtherUserServer {
    world: Arc<World>,
    key: String,
    id: u64,
    _receiver: mpsc::UnboundedReceiver<PendingConn>,
}

impl Drop for OtherUserServer {
    fn drop(&mut self) {
        let mut state = self.world.lock();
        if state
            .endpoints
            .get(&self.key)
            .is_some_and(|e| e.id == self.id)
        {
            state.endpoints.remove(&self.key);
        }
    }
}

pub(crate) fn serve_as(
    world: &Arc<World>,
    address: &EndpointAddress,
    user: UserId,
) -> OtherUserServer {
    let (id, receiver) = register(world, 0, address, Some(user));
    OtherUserServer {
        world: world.clone(),
        key: key(address),
        id,
        _receiver: receiver,
    }
}

/// `FakeHandle::connect_as_other_user`: a connection from another OS user to every bound endpoint.
pub(crate) fn connect_as(world: &World, user: UserId) -> bool {
    let addresses: Vec<String> = world.lock().endpoints.keys().cloned().collect();
    let mut any = false;
    for address in addresses {
        any |= dial(world, &address, user.clone(), 1).is_some();
    }
    any
}

impl LocalIpc for FakeIpc {
    fn address(&self) -> Result<EndpointAddress, PlatformError> {
        Ok(self.paths.rendezvous()?.endpoint)
    }

    fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError> {
        let address = self.address()?;
        {
            let state = self.inst.world.lock();
            let mine = state.procs[&self.inst.core_pid].identity.clone();
            let holds = state
                .core
                .lock
                .is_some_and(|(instance, _)| instance == self.inst.id);
            if guard.record().process != mine || !holds {
                return Err(PlatformError::Conflict {
                    what: "endpoint",
                    reason: "bind needs this process's own live instance guard (2.2)".into(),
                });
            }
        }
        if let EndpointAddress::UnixSocket(path) = &address {
            if let Some(dir) = path.parent() {
                self.paths.ensure_private_dir(dir)?;
            }
            // 2.3: a leftover socket of ours is replaced; anything else is refused and kept.
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                #[cfg(unix)]
                let ours = {
                    use std::os::unix::fs::FileTypeExt;
                    meta.file_type().is_socket()
                };
                #[cfg(not(unix))]
                let ours = {
                    let _ = meta;
                    false
                };
                if !ours {
                    return Err(PlatformError::Conflict {
                        what: "endpoint",
                        reason: format!("{} exists and is not a socket", path.display()),
                    });
                }
                std::fs::remove_file(path)
                    .map_err(|e| PlatformError::io("remove a stale socket", e))?;
            }
        }
        let (id, receiver) = register(&self.inst.world, self.inst.id, &address, None);
        Ok(Box::new(FakeListener {
            world: self.inst.world.clone(),
            key: key(&address),
            id,
            user: self.inst.world.lock().user.clone(),
            receiver,
        }))
    }

    fn connect(&self, timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let address = key(&self.address()?);
            let deadline = Instant::now() + timeout;
            let user = self.inst.world.lock().user.clone();
            loop {
                if let Some((stream, server_pid, server_user)) =
                    dial(&self.inst.world, &address, user.clone(), self.inst.core_pid)
                {
                    // The client's server check (2.4): another user's server is refused.
                    if server_user != user {
                        return Err(PlatformError::PeerRejected {
                            reason: PeerRejection::OtherUser,
                        });
                    }
                    return Ok(IpcConnection {
                        stream: Box::new(stream),
                        peer: PeerIdentity::new(user, Some(server_pid)),
                    });
                }
                if Instant::now() >= deadline {
                    return Err(PlatformError::Timeout {
                        what: "IPC connect",
                        after: timeout,
                    });
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    }
}

struct FakeListener {
    world: Arc<World>,
    key: String,
    id: u64,
    user: UserId,
    receiver: mpsc::UnboundedReceiver<PendingConn>,
}

impl IpcListener for FakeListener {
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let Some(conn) = self.receiver.recv().await else {
                return Err(PlatformError::Closed { what: "listener" });
            };
            if conn.user != self.user {
                return Err(PlatformError::PeerRejected {
                    reason: PeerRejection::OtherUser,
                });
            }
            Ok(IpcConnection {
                stream: Box::new(conn.stream),
                peer: PeerIdentity::new(conn.user, Some(conn.pid)),
            })
        })
    }
}

impl Drop for FakeListener {
    fn drop(&mut self) {
        let mut state = self.world.lock();
        if state
            .endpoints
            .get(&self.key)
            .is_some_and(|e| e.id == self.id)
        {
            state.endpoints.remove(&self.key);
        }
    }
}
