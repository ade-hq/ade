//! The local IPC endpoint (contract section 2).

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::BoxFuture;
use crate::api::lifetime::InstanceGuard;
use crate::error::PlatformError;

/// How long `LocalIpc::bind` may block (2.2).
pub const BIND_BOUND: Duration = Duration::from_secs(2);
/// How long the Windows server waits for a client's preamble (2.4).
pub const HANDSHAKE_BOUND: Duration = Duration::from_secs(2);
/// The Windows preamble: "ADE" and a version byte (2.4).
pub const PREAMBLE: [u8; 4] = [0x41, 0x44, 0x45, 0x01];

/// The lock, the endpoint and the runtime directory: one answer for every party (2.1).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rendezvous {
    pub runtime_dir: PathBuf,
    pub lock: PathBuf,
    pub endpoint: EndpointAddress,
}

pub trait LocalIpc: Send + Sync {
    fn address(&self) -> Result<EndpointAddress, PlatformError>;
    /// Core side. Needs the instance guard (3.1). Blocking, bounded by 2 s.
    fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError>;
    /// Client side (the desktop bridge, later the CLI). Retries a missing or busy endpoint with backoff
    /// until `timeout`, then checks the server (2.4).
    fn connect(&self, timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>>;
    /// Blocking, one OS call. Whether every connection this endpoint accepted from `pid`, and
    /// that is still open, came from the process that holds `pid` now (control 3.3). macOS
    /// compares the pid version of each connection's audit token with the live process's; a
    /// gone process answers `false`. Other systems answer `true`.
    fn same_peer_process(&self, _pid: u32) -> bool {
        true
    }
    /// Blocking, bounded by 1 s. Whether the line of `pid` and its parents belongs to one of the
    /// owner's callers (control 3.3): on macOS it runs this installation's desktop program,
    /// reaches the core's own process, or reaches `launchd` through a process `launchd` started.
    /// The core asks it only for a peer outside every role tab. A failed read answers `false`.
    /// Other systems answer `true`.
    fn reaches_owner(&self, _pid: u32) -> bool {
        true
    }
}

pub trait IpcListener: Send {
    /// The next connection whose peer passed the check of 2.4. Err(PeerRejected) concerns that one
    /// connection and the listener stays usable. So it does after an error for which
    /// `accept_error_passes` is true: wait a little, then accept again. Any other error is fatal
    /// for the listener.
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>>;
}

/// Whether an error of `IpcListener::accept` is about this moment and not about the listener
/// (2.2): the process or the system is out of descriptors or memory, or the connection was gone
/// before it was taken.
pub fn accept_error_passes(error: &PlatformError) -> bool {
    let PlatformError::Io { source, .. } = error else {
        return false;
    };
    source.raw_os_error().is_some_and(passes) && false
}

#[cfg(unix)]
fn passes(code: i32) -> bool {
    matches!(
        code,
        libc::EMFILE
            | libc::ENFILE
            | libc::ENOBUFS
            | libc::ENOMEM
            | libc::ECONNABORTED
            | libc::EINTR
    ) || (cfg!(target_os = "linux") && code == libc::EPROTO)
}

/// What making the next pipe instance can answer; a client that left is no error of `accept`.
#[cfg(windows)]
fn passes(code: i32) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_COMMITMENT_LIMIT, ERROR_NO_SYSTEM_RESOURCES, ERROR_NOT_ENOUGH_MEMORY,
        ERROR_NOT_ENOUGH_QUOTA, ERROR_OUTOFMEMORY, ERROR_TOO_MANY_OPEN_FILES,
    };
    [
        ERROR_TOO_MANY_OPEN_FILES,
        ERROR_NOT_ENOUGH_MEMORY,
        ERROR_OUTOFMEMORY,
        ERROR_NO_SYSTEM_RESOURCES,
        ERROR_COMMITMENT_LIMIT,
        ERROR_NOT_ENOUGH_QUOTA,
    ]
    .iter()
    .any(|&passing| i32::try_from(passing) == Ok(code))
}

pub struct IpcConnection {
    pub stream: Box<dyn IpcStream>,
    pub peer: PeerIdentity,
}

pub trait IpcStream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> IpcStream for T {}

#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PeerIdentity {
    /// Already checked equal to `ProcessSupervisor::current_user()`; exposed so the core can show and
    /// compare it without an OS call of its own.
    pub user: UserId,
    /// Linux and Windows: always. macOS: when the audit token answers. For display and audit only.
    pub pid: Option<u32>,
}

impl PeerIdentity {
    /// Only this crate's endpoints make one, after the check of 2.4.
    pub(crate) fn new(user: UserId, pid: Option<u32>) -> Self {
        PeerIdentity { user, pid }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum UserId {
    Uid(u32),
    Sid(String),
}

/// Serialized in the instance record (3.1) as `{"kind":"unix_socket","address":"<path>"}` or
/// `{"kind":"named_pipe","address":"<name>"}`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "address", rename_all = "snake_case")]
pub enum EndpointAddress {
    UnixSocket(PathBuf),
    NamedPipe(String),
}

impl EndpointAddress {
    /// The address as a raw start's exit-3 line carries it (core-ipc.md 2.1): the socket path or the
    /// pipe name, as a plain string. The instance record keeps the tagged serde form above.
    pub fn raw(&self) -> String {
        match self {
            EndpointAddress::UnixSocket(path) => path.to_string_lossy().into_owned(),
            EndpointAddress::NamedPipe(name) => name.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PeerRejection {
    OtherUser,
    Remote,
    NoCredentials,
    HandshakeTimeout,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_passing_system_error_leaves_the_listener_usable() {
        let answer = |code| {
            accept_error_passes(&PlatformError::io(
                "accept",
                std::io::Error::from_raw_os_error(code),
            ))
        };
        #[cfg(unix)]
        let (passing, fatal) = (
            [libc::EMFILE, libc::ENFILE, libc::ENOMEM, libc::ECONNABORTED],
            [libc::EBADF, libc::EINVAL, libc::ENOTSOCK],
        );
        // Too many open files, no memory, no system resources, quota; a wrong handle, access
        // denied, a wrong parameter.
        #[cfg(windows)]
        let (passing, fatal) = ([4, 8, 1450, 1816], [6, 5, 87]);
        for code in passing {
            assert!(answer(code), "{code} passes");
        }
        for code in fatal {
            assert!(!answer(code), "{code} is fatal");
        }
        // Without a system error there is nothing to wait for.
        for error in [
            PlatformError::io("accept", std::io::Error::other("a broken handshake task")),
            PlatformError::Closed { what: "listener" },
        ] {
            assert!(!accept_error_passes(&error), "{error}");
        }
    }

    #[test]
    fn endpoint_json() {
        let unix = EndpointAddress::UnixSocket(PathBuf::from("/run/user/1000/ade/core.sock"));
        assert_eq!(
            serde_json::to_string(&unix).unwrap(),
            r#"{"kind":"unix_socket","address":"/run/user/1000/ade/core.sock"}"#
        );
        let pipe = EndpointAddress::NamedPipe(r"\\.\pipe\ade-core-S-1-5-21-1".into());
        let json = serde_json::to_string(&pipe).unwrap();
        assert_eq!(
            serde_json::from_str::<EndpointAddress>(&json).unwrap(),
            pipe
        );
    }
}
