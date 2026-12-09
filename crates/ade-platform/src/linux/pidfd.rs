//! Linux pidfds pin the signal target across PID reuse.
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

use crate::ExitStatus;
use crate::unix::process::{cvt, poll, poll_fd, signal_name};

pub(super) struct PidFd(OwnedFd);

impl PidFd {
    pub(super) fn open(pid: u32) -> io::Result<Self> {
        let pid = libc::pid_t::try_from(pid)
            .ok()
            .filter(|&pid| pid > 0)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ESRCH))?;
        // SAFETY: pidfd_open takes a PID and zero flags, returning a fresh owned descriptor.
        let fd = cvt(unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) } as libc::c_int)?;
        // SAFETY: successful pidfd_open transferred ownership.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    pub(super) fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    pub(super) fn exited(&self) -> io::Result<bool> {
        poll(
            &mut [poll_fd(self.fd(), libc::POLLIN)],
            Some(Duration::ZERO),
        )
    }

    pub(super) fn signal(&self, signal: libc::c_int, flags: u32) -> io::Result<()> {
        // SAFETY: this descriptor pins the target. A null siginfo requests a normal signal.
        cvt(unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                flags,
            )
        } as libc::c_int)
        .map(drop)
    }

    /// Only the control thread calls this, after poll reports the child exited.
    pub(super) fn reap(&self) -> io::Result<ExitStatus> {
        // SAFETY: waitid fills this siginfo when the child identified by the pidfd has exited.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        loop {
            // SAFETY: info is writable and P_PIDFD interprets the id as our open descriptor.
            match cvt(unsafe {
                libc::waitid(
                    libc::P_PIDFD,
                    self.fd() as libc::id_t,
                    &mut info,
                    libc::WEXITED,
                )
            }) {
                Ok(_) => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        // SAFETY: WEXITED selects the child-status variant of siginfo.
        let status = unsafe { info.si_status() };
        Ok(match info.si_code {
            libc::CLD_EXITED => ExitStatus::UnixCode { code: status as u8 },
            libc::CLD_KILLED | libc::CLD_DUMPED => ExitStatus::UnixSignal {
                signal: status,
                name: signal_name(status),
                core_dumped: info.si_code == libc::CLD_DUMPED,
            },
            _ => ExitStatus::Unknown,
        })
    }
}
