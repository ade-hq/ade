//! Linux local IPC (contract 2).
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::UnixStream;
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::unix::socket;
use crate::{
    BoxFuture, EndpointAddress, InstanceGuard, IpcConnection, IpcListener, LocalIpc, NativeContext,
    Paths, PlatformError, ProcessSupervisor, UserId,
};

pub(super) fn local_ipc(
    _ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn LocalIpc>, PlatformError> {
    Ok(Arc::new(LinuxIpc {
        paths: paths.clone(),
        user: processes.current_user(),
    }))
}

struct LinuxIpc {
    paths: Arc<dyn Paths>,
    user: UserId,
}

fn socket_path(endpoint: EndpointAddress) -> Result<PathBuf, PlatformError> {
    match endpoint {
        EndpointAddress::UnixSocket(path) => Ok(path),
        EndpointAddress::NamedPipe(_) => Err(PlatformError::unsupported("named pipes on Linux")),
    }
}

impl LocalIpc for LinuxIpc {
    fn address(&self) -> Result<EndpointAddress, PlatformError> {
        Ok(self.paths.rendezvous()?.endpoint)
    }

    fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError> {
        let rendezvous = self.paths.rendezvous()?;
        if guard.record().endpoint != rendezvous.endpoint {
            return Err(PlatformError::Conflict {
                what: "local socket",
                reason: "the instance guard is for a different endpoint".into(),
            });
        }
        self.paths.ensure_private_dir(&rendezvous.runtime_dir)?;
        let path = socket_path(rendezvous.endpoint)?;
        let UserId::Uid(uid) = self.user else {
            return Err(PlatformError::unsupported("Linux IPC without a Unix user"));
        };
        socket::remove_stale(&path, uid)?;
        let listener =
            socket::bind(&path).map_err(|e| PlatformError::io("bind the Unix socket", e))?;
        Ok(Box::new(LinuxListener {
            listener: socket::Listener::Bound(listener),
            user: self.user.clone(),
        }))
    }

    fn connect(&self, timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let path = socket_path(self.address()?)?;
            let deadline = Instant::now() + timeout;
            let timed_out = || PlatformError::Timeout {
                what: "connect to the core",
                after: timeout,
            };
            let mut delay = Duration::from_millis(10);
            loop {
                match timeout_at(deadline, UnixStream::connect(&path)).await {
                    Ok(Ok(stream)) => return socket::client_connection(stream, &self.user),
                    Ok(Err(e))
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound
                                | io::ErrorKind::ConnectionRefused
                                | io::ErrorKind::WouldBlock
                        ) => {}
                    Ok(Err(e)) => return Err(PlatformError::io("connect to the Unix socket", e)),
                    Err(_) => return Err(timed_out()),
                }
                if Instant::now() >= deadline {
                    return Err(timed_out());
                }
                sleep_until((Instant::now() + delay).min(deadline)).await;
                delay = (delay * 2).min(Duration::from_millis(100));
            }
        })
    }
}

struct LinuxListener {
    listener: socket::Listener,
    user: UserId,
}

impl IpcListener for LinuxListener {
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let stream = self
                .listener
                .accept()
                .await
                .map_err(|e| PlatformError::io("accept a Unix connection", e))?;
            socket::connection(stream, &self.user)
        })
    }
}
