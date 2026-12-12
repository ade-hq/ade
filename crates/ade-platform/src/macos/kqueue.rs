//! One EVFILT_PROC watcher and one waiter for an owned child (contract 1.5).
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Child;
use std::ptr;
use std::time::{Duration, Instant};

use crate::unix::process::{cvt, poll, poll_fd};

pub(super) fn cloexec(fd: &impl AsRawFd) -> io::Result<()> {
    // SAFETY: the caller holds the live descriptor, and FD_CLOEXEC is the only descriptor flag.
    cvt(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) }).map(drop)
}

pub(super) struct ExitWatch(OwnedFd);

impl ExitWatch {
    pub(super) fn new() -> io::Result<Self> {
        // SAFETY: kqueue has no preconditions and returns an owned descriptor on success.
        let fd = cvt(unsafe { libc::kqueue() })?;
        // SAFETY: kqueue just transferred ownership.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        cloexec(&fd)?;
        Ok(Self(fd))
    }

    pub(super) fn register(&self, child: &Child) -> io::Result<()> {
        self.register_pid(child.id())
    }

    pub(super) fn register_pid(&self, pid: u32) -> io::Result<()> {
        let event = libc::kevent {
            ident: pid as libc::uintptr_t,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: ptr::null_mut(),
        };
        // SAFETY: event is initialized. This is a change-only call on an open kqueue.
        cvt(unsafe {
            libc::kevent(
                self.0.as_raw_fd(),
                &event,
                1,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        })
        .map(drop)
    }

    /// A kqueue descriptor is readable when its event is pending. The only event we register
    /// is this child's exit, so the caller can reap it without consuming the event separately.
    pub(super) fn wait(&self, wake: i32, timeout: Option<Duration>) -> io::Result<bool> {
        let mut fds = [
            poll_fd(wake, libc::POLLIN),
            poll_fd(self.0.as_raw_fd(), libc::POLLIN),
        ];
        poll(&mut fds, timeout)?;
        if fds[1].revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err(io::Error::other("poll process kqueue"));
        }
        Ok(fds[1].revents & libc::POLLIN != 0)
    }
}

/// A NOTE_EXIT can arrive before waitpid sees the zombie. Recheck on the control thread
/// within its existing budget so the caller's stop or close deadline still applies.
pub(super) fn wait_to_reap(
    child: &mut Child,
    until: Option<Instant>,
) -> io::Result<Option<std::process::ExitStatus>> {
    if until.is_none() {
        return child.wait().map(Some);
    }
    loop {
        let status = child.try_wait()?;
        if status.is_some() || until.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(status);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
