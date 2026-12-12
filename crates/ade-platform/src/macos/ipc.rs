//! macOS owner-only local IPC (contract section 2).

use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{SocketAddr, UnixListener as StdListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::UnixStream;
use tokio::time::{Instant, sleep_until, timeout_at};

use super::kqueue::cloexec;
use crate::unix::{process, socket};
use crate::{
    BoxFuture, EndpointAddress, InstanceGuard, IpcConnection, IpcListener, LocalIpc, NativeContext,
    Paths, PeerIdentity, PeerRejection, PlatformError, ProcessSupervisor, UserId,
};

pub(super) fn local_ipc(
    _ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn LocalIpc>, PlatformError> {
    let UserId::Uid(uid) = processes.current_user() else {
        return Err(PlatformError::unsupported("macOS IPC without a Unix user"));
    };
    Ok(Arc::new(MacIpc {
        paths: paths.clone(),
        uid,
    }))
}

struct MacIpc {
    paths: Arc<dyn Paths>,
    uid: u32,
}

fn socket_path(endpoint: EndpointAddress) -> Result<PathBuf, PlatformError> {
    match endpoint {
        EndpointAddress::UnixSocket(path) => Ok(path),
        EndpointAddress::NamedPipe(_) => Err(PlatformError::unsupported("named pipes on macOS")),
    }
}

impl LocalIpc for MacIpc {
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
        socket::remove_stale(&path, self.uid)?;
        let listener = bind(&path).map_err(|e| PlatformError::io("bind the Unix socket", e))?;
        Ok(Box::new(MacListener {
            listener: socket::Listener::Bound(listener),
            uid: self.uid,
        }))
    }

    fn connect(&self, timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let path = socket_path(self.address()?)?;
            let deadline = Instant::now() + timeout;
            let expired = || PlatformError::Timeout {
                what: "connect to the core",
                after: timeout,
            };
            let mut delay = Duration::from_millis(10);
            loop {
                match timeout_at(deadline, UnixStream::connect(&path)).await {
                    Ok(Ok(stream)) => return connection(stream, self.uid),
                    Ok(Err(e))
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound
                                | io::ErrorKind::ConnectionRefused
                                | io::ErrorKind::WouldBlock
                        ) => {}
                    Ok(Err(e)) => return Err(PlatformError::io("connect to the Unix socket", e)),
                    Err(_) => return Err(expired()),
                }
                if Instant::now() >= deadline {
                    return Err(expired());
                }
                sleep_until((Instant::now() + delay).min(deadline)).await;
                delay = (delay * 2).min(Duration::from_millis(100));
            }
        })
    }
}

struct MacListener {
    listener: socket::Listener,
    uid: u32,
}

impl IpcListener for MacListener {
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let stream = self
                .listener
                .accept()
                .await
                .map_err(|e| PlatformError::io("accept a Unix connection", e))?;
            connection(stream, self.uid)
        })
    }
}

fn bind(path: &Path) -> io::Result<StdListener> {
    SocketAddr::from_pathname(path)?;
    let bytes = path.as_os_str().as_bytes();
    let length = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
    // SAFETY: zero initialization provides the terminator and padding for the address.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_len = length as u8;
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
        *slot = *byte as libc::c_char;
    }

    // SAFETY: socket returns a new descriptor on success. The Unix child setup
    // also marks inherited descriptors close-on-exec.
    let raw = process::cvt(unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) })?;
    // SAFETY: raw is a fresh owned descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    cloexec(&fd)?;
    // SAFETY: fd is live and the address covers the path through its terminating NUL.
    unsafe {
        process::cvt(libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK))?;
        process::cvt(libc::bind(
            fd.as_raw_fd(),
            (&raw const address).cast(),
            length as libc::socklen_t,
        ))?;
    }
    let listen = fs::set_permissions(path, fs::Permissions::from_mode(0o600)).and_then(|()| {
        // SAFETY: fd is a bound stream socket.
        process::cvt(unsafe { libc::listen(fd.as_raw_fd(), libc::SOMAXCONN) }).map(drop)
    });
    if let Err(error) = listen {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(StdListener::from(fd))
}

fn connection(stream: UnixStream, expected_uid: u32) -> Result<IpcConnection, PlatformError> {
    let (mut uid, mut gid) = (0, 0);
    let fd = stream.as_raw_fd();
    // SAFETY: the stream is connected and both arguments point to writable scalars.
    if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
        return Err(PlatformError::PeerRejected {
            reason: PeerRejection::NoCredentials,
        });
    }
    if uid != expected_uid {
        return Err(PlatformError::PeerRejected {
            reason: PeerRejection::OtherUser,
        });
    }

    // The peer PID is optional. Tokio's macOS peer_cred requires the PID query
    // to succeed, so read the mandatory UID and the optional PID separately.
    let mut pid: libc::pid_t = 0;
    let mut size = std::mem::size_of_val(&pid) as libc::socklen_t;
    // SAFETY: pid and size have the layout required by LOCAL_PEERPID.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut size,
        )
    };
    let pid = (result == 0 && size as usize == std::mem::size_of_val(&pid) && pid > 0)
        .then_some(pid as u32);
    Ok(IpcConnection {
        stream: Box::new(stream),
        peer: PeerIdentity::new(UserId::Uid(uid), pid),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mismatch_rejects_kernel_authenticated_peer() {
        let dir = std::env::temp_dir().join(format!("ap-{}", std::process::id()));
        fs::create_dir(&dir).expect("create a socket test directory");
        let path = dir.join("s");
        let listener = tokio::net::UnixListener::from_std(bind(&path).expect("bind"))
            .expect("register the listener");
        let first = UnixStream::connect(&path).await.expect("connect");
        let (second, _) = listener.accept().await.expect("accept");
        fs::remove_dir_all(dir).expect("remove the socket test directory");
        // SAFETY: geteuid takes no arguments and cannot fail.
        let uid = unsafe { libc::geteuid() };
        assert!(matches!(
            connection(first, uid ^ 1),
            Err(PlatformError::PeerRejected {
                reason: PeerRejection::OtherUser,
            })
        ));
        assert!(connection(second, uid).is_ok());
    }
}
