//! Unix socket setup and Tokio hand-off (contract 2.3 and 2.4).
#![cfg_attr(
    target_os = "macos",
    allow(dead_code, reason = "used by the macOS IPC card")
)]

use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixListener as StdListener;
use std::path::Path;

use tokio::net::{UnixListener, UnixStream};

use crate::{IpcConnection, PeerIdentity, PeerRejection, PlatformError, UserId};

pub(crate) fn remove_stale(path: &Path, uid: u32) -> Result<(), PlatformError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() && meta.uid() == uid => {
            fs::remove_file(path).map_err(|e| PlatformError::io("remove the stale socket", e))
        }
        Ok(_) => Err(PlatformError::Conflict {
            what: "local socket",
            reason: "the endpoint is occupied by something other than our socket".into(),
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PlatformError::io("inspect the socket path", e)),
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn bind(path: &Path) -> io::Result<StdListener> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::SocketAddr;

    // Validate length, NULs and the address kind before building the kernel address.
    SocketAddr::from_pathname(path)?;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: zero initializes the unused part and terminator of sun_path.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
        *slot = *byte as libc::c_char;
    }
    let length = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
    // SAFETY: socket returns a new descriptor on success.
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: raw is a fresh owned descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: the address is initialized and length covers the bytes through the terminating NUL.
    if unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&raw const address).cast(),
            length as libc::socklen_t,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    let listen = fs::set_permissions(path, fs::Permissions::from_mode(0o600)).and_then(|()| {
        // SAFETY: fd is a bound stream socket.
        if unsafe { libc::listen(fd.as_raw_fd(), libc::SOMAXCONN) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });
    if let Err(error) = listen {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(StdListener::from(fd))
}

/// The blocking bind can run before the application creates its runtime.
pub(crate) enum Listener {
    Bound(StdListener),
    Registered(UnixListener),
}

impl Listener {
    pub(crate) async fn accept(&mut self) -> io::Result<UnixStream> {
        if let Self::Bound(socket) = self {
            *self = Self::Registered(UnixListener::from_std(socket.try_clone()?)?);
        }
        let Self::Registered(socket) = self else {
            unreachable!()
        };
        socket.accept().await.map(|(stream, _)| stream)
    }
}

/// On the accepting side the core always needs the caller's host PID.
pub(crate) fn connection(
    stream: UnixStream,
    expected: &UserId,
) -> Result<IpcConnection, PlatformError> {
    checked_connection(stream, expected, false)
}

#[cfg(target_os = "linux")]
pub(crate) fn client_connection(
    stream: UnixStream,
    expected: &UserId,
) -> Result<IpcConnection, PlatformError> {
    checked_connection(stream, expected, true)
}

fn checked_connection(
    stream: UnixStream,
    expected: &UserId,
    client: bool,
) -> Result<IpcConnection, PlatformError> {
    let cred = stream
        .peer_cred()
        .map_err(|_| PlatformError::PeerRejected {
            reason: PeerRejection::NoCredentials,
        })?;
    // The host has no PID in a descendant namespace. Linux reports exactly
    // zero in this case. Never infer this from a missing credential or env.
    let outside = client
        && cred.pid() == Some(0)
        && fs::read("/proc/1/comm").is_ok_and(|comm| comm == b"bwrap\n");
    let peer = checked_identity(expected, cred.uid(), cred.pid(), outside)?;
    Ok(IpcConnection {
        stream: Box::new(stream),
        peer,
    })
}

fn checked_identity(
    expected: &UserId,
    uid: u32,
    raw_pid: Option<i32>,
    outside: bool,
) -> Result<PeerIdentity, PlatformError> {
    if &UserId::Uid(uid) != expected {
        return Err(PlatformError::PeerRejected {
            reason: PeerRejection::OtherUser,
        });
    }
    let pid = raw_pid
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|&pid| pid != 0);
    if cfg!(target_os = "linux") && pid.is_none() && !(outside && raw_pid == Some(0)) {
        return Err(PlatformError::PeerRejected {
            reason: PeerRejection::NoCredentials,
        });
    }
    Ok(PeerIdentity::new(expected.clone(), pid))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn server_rejects_zero_missing_and_wrong_user_peers() {
        let user = UserId::Uid(1000);
        for pid in [Some(0), None, Some(-1)] {
            assert!(matches!(
                checked_identity(&user, 1000, pid, false),
                Err(PlatformError::PeerRejected {
                    reason: PeerRejection::NoCredentials
                })
            ));
        }
        assert!(matches!(
            checked_identity(&user, 1001, Some(42), false),
            Err(PlatformError::PeerRejected {
                reason: PeerRejection::OtherUser
            })
        ));
        assert_eq!(
            checked_identity(&user, 1000, Some(42), false).unwrap().pid,
            Some(42)
        );
    }

    #[test]
    fn sandbox_client_accepts_only_zero_from_same_user_outside_namespace() {
        let user = UserId::Uid(1000);
        assert_eq!(
            checked_identity(&user, 1000, Some(0), true).unwrap().pid,
            None
        );
        assert!(checked_identity(&user, 1000, None, true).is_err());
        assert!(checked_identity(&user, 1001, Some(0), true).is_err());
    }
}
