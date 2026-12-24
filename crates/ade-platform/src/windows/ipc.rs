//! Windows local IPC (contract section 2): a named pipe with an owner-only descriptor, a 4-byte
//! preamble, and the user checks of 2.4 on both sides.

use std::ffi::c_void;
use std::future::{Future, poll_fn};
use std::os::windows::io::{AsRawHandle, IntoRawHandle, OwnedHandle};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, sleep_until};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY};

use super::pipe;
use super::security::{self, Descriptor, Sid};
use super::win::is_code;
use crate::{
    BoxFuture, EndpointAddress, HANDSHAKE_BOUND, InstanceGuard, IpcConnection, IpcListener,
    LocalIpc, NativeContext, PREAMBLE, Paths, PeerIdentity, PeerRejection, PlatformError,
    ProcessSupervisor, UserId,
};

/// Handshakes running at once (2.4 step 5).
const MAX_HANDSHAKES: usize = 16;

pub(crate) fn local_ipc(
    _ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn LocalIpc>, PlatformError> {
    let user = security::current_user().map_err(|e| PlatformError::io("read the user SID", e))?;
    Ok(Arc::new(WinIpc {
        paths: paths.clone(),
        user,
        user_id: processes.current_user(),
    }))
}

struct WinIpc {
    paths: Arc<dyn Paths>,
    user: Sid,
    user_id: UserId,
}

fn pipe_name(endpoint: EndpointAddress) -> Result<String, PlatformError> {
    match endpoint {
        EndpointAddress::NamedPipe(name) => Ok(name),
        EndpointAddress::UnixSocket(_) => Err(PlatformError::unsupported(
            "Unix sockets as the Windows endpoint",
        )),
    }
}

fn rejected(reason: PeerRejection) -> PlatformError {
    PlatformError::PeerRejected { reason }
}

impl LocalIpc for WinIpc {
    fn address(&self) -> Result<EndpointAddress, PlatformError> {
        Ok(self.paths.rendezvous()?.endpoint)
    }

    fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError> {
        let rendezvous = self.paths.rendezvous()?;
        if guard.record().endpoint != rendezvous.endpoint {
            return Err(PlatformError::Conflict {
                what: "local pipe",
                reason: "the instance guard is for a different endpoint".into(),
            });
        }
        self.paths.ensure_private_dir(&rendezvous.runtime_dir)?;
        let name = pipe_name(rendezvous.endpoint)?;
        let descriptor = Arc::new(
            pipe::descriptor(&self.user)
                .map_err(|e| PlatformError::io("build the pipe's descriptor", e))?,
        );
        let first = pipe::first_instance(&name, &descriptor)?;
        Ok(Box::new(WinListener {
            name,
            descriptor,
            first: Some(first),
            next: None,
            handshakes: JoinSet::new(),
            user: self.user.clone(),
            user_id: self.user_id.clone(),
        }))
    }

    fn connect(&self, timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let name = pipe_name(self.address()?)?;
            let deadline = Instant::now() + timeout;
            let mut delay = Duration::from_millis(10);
            loop {
                match ClientOptions::new().open(&name) {
                    Ok(mut client) => {
                        let pid = pipe::check_server(client.as_raw_handle(), &self.user)?;
                        client
                            .write_all(&PREAMBLE)
                            .await
                            .map_err(|e| PlatformError::io("write the preamble", e))?;
                        return Ok(IpcConnection {
                            stream: Box::new(client),
                            peer: PeerIdentity::new(self.user_id.clone(), Some(pid)),
                        });
                    }
                    Err(e) if is_code(&e, ERROR_PIPE_BUSY) || is_code(&e, ERROR_FILE_NOT_FOUND) => {
                    }
                    Err(e) => return Err(PlatformError::io("open the named pipe", e)),
                }
                if Instant::now() >= deadline {
                    return Err(PlatformError::Timeout {
                        what: "connect to the core",
                        after: timeout,
                    });
                }
                sleep_until((Instant::now() + delay).min(deadline)).await;
                delay = (delay * 2).min(Duration::from_millis(100));
            }
        })
    }
}

type Handshake = Result<IpcConnection, PlatformError>;

struct WinListener {
    name: String,
    descriptor: Arc<Descriptor>,
    /// The instance `bind` made, until `accept` gives it to tokio.
    first: Option<OwnedHandle>,
    /// The instance waiting for the next client.
    next: Option<NamedPipeServer>,
    handshakes: JoinSet<Handshake>,
    user: Sid,
    user_id: UserId,
}

enum Event {
    Connected(std::io::Result<()>),
    Finished(Result<Handshake, JoinError>),
}

impl WinListener {
    fn instance(&mut self) -> Result<NamedPipeServer, PlatformError> {
        if let Some(first) = self.first.take() {
            // SAFETY: the first instance's handle, owned until here and given to tokio.
            return unsafe { NamedPipeServer::from_raw_handle(first.into_raw_handle()) }
                .map_err(|e| PlatformError::io("register the named pipe", e));
        }
        let mut attributes = self.descriptor.attributes();
        // SAFETY: valid security attributes whose descriptor lives in `self`.
        unsafe {
            ServerOptions::new().create_with_security_attributes_raw(
                &self.name,
                &mut attributes as *mut _ as *mut c_void,
            )
        }
        .map_err(|e| PlatformError::io("create a named pipe instance", e))
    }

    async fn next_connection(&mut self) -> Result<IpcConnection, PlatformError> {
        loop {
            if self.next.is_none() {
                self.next = Some(self.instance()?);
            }
            let event = {
                let Some(server) = self.next.as_ref() else {
                    unreachable!("an instance was just made");
                };
                let handshakes = &mut self.handshakes;
                let mut connect = pin!(server.connect());
                poll_fn(|cx| {
                    if let Poll::Ready(Some(done)) = handshakes.poll_join_next(cx) {
                        return Poll::Ready(Event::Finished(done));
                    }
                    if handshakes.len() < MAX_HANDSHAKES
                        && let Poll::Ready(connected) = connect.as_mut().poll(cx)
                    {
                        return Poll::Ready(Event::Connected(connected));
                    }
                    Poll::Pending
                })
                .await
            };
            match event {
                Event::Finished(Ok(result)) => return result,
                Event::Finished(Err(error)) => {
                    return Err(PlatformError::io(
                        "run a pipe handshake",
                        std::io::Error::other(error),
                    ));
                }
                Event::Connected(connected) => {
                    // The next instance exists before this one is handed on, so the name never
                    // disappears (2.3). When it cannot be made, this one stays with its client,
                    // and the next call takes both up again.
                    let next = self.instance()?;
                    let server = self.next.replace(next);
                    match (connected, server) {
                        (Ok(()), Some(server)) => {
                            self.handshakes.spawn(handshake(
                                server,
                                self.user.clone(),
                                self.user_id.clone(),
                            ));
                        }
                        // A client that left before the connect completed: its instance goes.
                        (Err(_), _) | (_, None) => {}
                    }
                }
            }
        }
    }
}

impl IpcListener for WinListener {
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(self.next_connection())
    }
}

/// 2.4 step 4: the preamble within 2 s, then the client's user from its token.
async fn handshake(mut server: NamedPipeServer, user: Sid, user_id: UserId) -> Handshake {
    let mut preamble = [0u8; 4];
    match tokio::time::timeout(HANDSHAKE_BOUND, server.read_exact(&mut preamble)).await {
        Err(_) => return Err(rejected(PeerRejection::HandshakeTimeout)),
        Ok(Err(_)) => return Err(rejected(PeerRejection::NoCredentials)),
        Ok(Ok(_)) if preamble != PREAMBLE => return Err(rejected(PeerRejection::NoCredentials)),
        Ok(Ok(_)) => {}
    }
    // The server end goes with the blocking call, so its handle stays open while the call runs.
    let checked = tokio::task::spawn_blocking(move || {
        let identity = pipe::client_identity(server.as_raw_handle());
        (server, identity)
    })
    .await;
    let (server, (found, pid)) = match checked {
        Ok((server, Ok(identity))) => (server, identity),
        _ => return Err(rejected(PeerRejection::NoCredentials)),
    };
    if found != user {
        return Err(rejected(PeerRejection::OtherUser));
    }
    Ok(IpcConnection {
        stream: Box::new(server),
        peer: PeerIdentity::new(user_id, pid),
    })
}
