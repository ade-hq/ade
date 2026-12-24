//! macOS owner-only local IPC (contract section 2).

use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{SocketAddr, UnixListener as StdListener};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::UnixStream;
use tokio::time::{Instant, sleep_until, timeout_at};

use super::identity::unique_ids;
use super::kqueue::cloexec;
use super::libproc::{ProcInfo, positive_pid};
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
        open: Arc::default(),
        first_window: Mutex::default(),
        owners: Owners {
            core: std::process::id(),
            desktop: desktop_program(),
            launchd: unique_ids(1).map(|ids| ids.own),
        },
    }))
}

struct MacIpc {
    paths: Arc<dyn Paths>,
    uid: u32,
    open: OpenPeers,
    owners: Owners,
    first_window: Mutex<Option<Option<(u64, u64)>>>,
}

/// What tells the owner's callers apart (control 3.3), read once at start-up.
struct Owners {
    /// The core's own process.
    core: u32,
    /// The desktop program of the same installation: `ade-desktop` beside the core's program.
    /// `None` when the core's folder cannot be read.
    desktop: Option<PathBuf>,
    /// The unique id of `launchd`. `None` when it cannot be read; then no line reaches the
    /// owner through `launchd`.
    launchd: Option<u64>,
}

/// The bound of one walk of a peer's line.
const LINE_BOUND: Duration = Duration::from_secs(1);

/// `proc_pidpath` names a program's real path, so the folder is resolved once here.
fn desktop_program() -> Option<PathBuf> {
    let core = crate::portable::paths::own_exe().ok()?;
    let folder = core.parent()?.canonicalize().ok()?;
    Some(folder.join(crate::portable::names::DESKTOP_EXE))
}

/// The audit token of every connection the listener accepted and the core still holds
/// (control 3.3). One entry per connection, so a process with two connections has two.
type OpenPeers = Arc<Mutex<Vec<ProcessVersion>>>;

/// `TASK_AUDIT_TOKEN` of `<mach/task_info.h>`.
const TASK_AUDIT_TOKEN: libc::task_flavor_t = 15;

/// `audit_token_t` of `<mach/message.h>`, read only through libbsm.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AuditToken {
    val: [u32; 8],
}

#[link(name = "bsm")]
unsafe extern "C" {
    fn audit_token_to_pid(token: AuditToken) -> libc::pid_t;
    fn audit_token_to_pidversion(token: AuditToken) -> libc::c_int;
}

unsafe extern "C" {
    /// What the `mach_task_self()` macro of `<mach/mach_init.h>` reads.
    static mach_task_self_: libc::mach_port_t;
    fn task_name_for_pid(
        target: libc::mach_port_t,
        pid: libc::pid_t,
        name: *mut libc::mach_port_t,
    ) -> libc::kern_return_t;
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

/// One process: its pid and the pid version the kernel gave it at its fork or its last exec
/// (control 3.3). Another process that later gets the same pid has another version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ProcessVersion {
    pid: u32,
    version: libc::c_int,
}

impl ProcessVersion {
    fn from_token(token: AuditToken) -> Option<Self> {
        // SAFETY: both functions only read the token passed by value.
        let (pid, version) =
            unsafe { (audit_token_to_pid(token), audit_token_to_pidversion(token)) };
        let pid = u32::try_from(pid).ok().filter(|&pid| pid > 0)?;
        Some(Self { pid, version })
    }

    /// Blocking, two Mach calls. The process that holds `pid` now. `None`: no process, a zombie,
    /// or a process this user cannot name.
    fn live(pid: u32) -> Option<Self> {
        let raw = positive_pid(pid).ok()?;
        let mut name: libc::mach_port_t = 0;
        // SAFETY: mach_task_self_ is set before main and never written again; name points to a
        // writable port name.
        let found = unsafe { task_name_for_pid(mach_task_self_, raw, &mut name) };
        if found != libc::KERN_SUCCESS {
            return None;
        }
        let mut token = AuditToken::default();
        let mut count = (size_of::<AuditToken>() / size_of::<libc::natural_t>())
            as libc::mach_msg_type_number_t;
        // SAFETY: token has room for count words, the length TASK_AUDIT_TOKEN writes.
        let read =
            unsafe { libc::task_info(name, TASK_AUDIT_TOKEN, (&raw mut token).cast(), &mut count) };
        // SAFETY: name is the send right task_name_for_pid gave this process.
        unsafe { mach_port_deallocate(mach_task_self_, name) };
        if read != libc::KERN_SUCCESS {
            return None;
        }
        Self::from_token(token).filter(|live| live.pid == pid)
    }
}

/// Control 3.3: the start-up test. This process can read its own audit token through
/// `task_name_for_pid`, so it can read a peer's.
pub(super) fn audit_token_works() -> bool {
    ProcessVersion::live(std::process::id()).is_some()
}

/// An accepted stream whose audit token stays in `open` until the core drops it.
struct Tracked {
    stream: UnixStream,
    peer: Option<ProcessVersion>,
    open: OpenPeers,
}

impl Tracked {
    fn new(stream: UnixStream, peer: Option<ProcessVersion>, open: OpenPeers) -> Self {
        if let Some(peer) = peer {
            open.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(peer);
        }
        Self { stream, peer, open }
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        let Some(peer) = self.peer else {
            return;
        };
        let mut open = self
            .open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(index) = open.iter().position(|entry| *entry == peer) {
            open.swap_remove(index);
        }
    }
}

impl AsyncRead for Tracked {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_read(context, buffer)
    }
}

impl AsyncWrite for Tracked {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write(context, bytes)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffers: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write_vectored(context, buffers)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_flush(context)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_shutdown(context)
    }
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
            open: self.open.clone(),
        }))
    }

    fn same_peer_process(&self, pid: u32) -> bool {
        let Some(live) = ProcessVersion::live(pid) else {
            return true;
        };
        self.open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|peer| peer.pid == pid)
            .all(|peer| *peer == live)
    }

    /// Control 3.3. Each step first asks whether the process is the core or runs the desktop
    /// program, which needs no unique id: the window is known by its path, also when the old
    /// window started it and exited. At `launchd` the line belongs to the owner only when
    /// `launchd` started the last process; one it adopted names the parent that ended.
    fn reaches_owner(&self, pid: u32) -> bool {
        let deadline = std::time::Instant::now() + LINE_BOUND;
        let Some(mut current) = ProcInfo::read(pid).ok().filter(|info| info.alive) else {
            return false;
        };
        loop {
            if current.pid == self.owners.core {
                return false;
            }
            if self.owners.desktop.is_some() && current.executable() == self.owners.desktop {
                use std::os::unix::fs::MetadataExt;
                let file = current
                    .executable()
                    .and_then(|path| fs::metadata(path).ok())
                    .map(|meta| (meta.dev(), meta.ino()));
                let mut first = self
                    .first_window
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                return *first.get_or_insert(file) == file;
            }
            if current.parent <= 1 {
                return self
                    .owners
                    .launchd
                    .is_some_and(|_| unique_ids(current.pid).is_some());
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            let Ok(parent) = ProcInfo::read(current.parent) else {
                return false;
            };
            // A parent younger than its child holds a pid that its real parent gave up
            // during the walk.
            if parent.started > current.started {
                return false;
            }
            current = parent;
        }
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
    open: OpenPeers,
}

impl IpcListener for MacListener {
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        Box::pin(async move {
            let stream = self
                .listener
                .accept()
                .await
                .map_err(|e| PlatformError::io("accept a Unix connection", e))?;
            let (peer, token) = identify(&stream, self.uid)?;
            Ok(IpcConnection {
                stream: Box::new(Tracked::new(stream, token, self.open.clone())),
                peer,
            })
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
    let (peer, _) = identify(&stream, expected_uid)?;
    Ok(IpcConnection {
        stream: Box::new(stream),
        peer,
    })
}

fn identify(
    stream: &UnixStream,
    expected_uid: u32,
) -> Result<(PeerIdentity, Option<ProcessVersion>), PlatformError> {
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
    // to succeed, so read the mandatory UID and the optional audit token separately.
    // The token carries the pid and its version, the identity control 3.3 checks.
    let mut token = AuditToken::default();
    let mut size = size_of::<AuditToken>() as libc::socklen_t;
    // SAFETY: token and size have the layout required by LOCAL_PEERTOKEN.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            (&raw mut token).cast(),
            &mut size,
        )
    };
    let process = (result == 0 && size as usize == size_of::<AuditToken>())
        .then(|| ProcessVersion::from_token(token))
        .flatten();
    Ok((
        PeerIdentity::new(UserId::Uid(uid), process.map(|process| process.pid)),
        process,
    ))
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
