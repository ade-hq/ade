//! Non-blocking operations on the Unix PTY master (contract 1.4.2).
#![cfg_attr(target_os = "macos", allow(dead_code, reason = "used by M1"))]

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::time::{Duration, Instant};

use crate::unix::process::{cvt, poll, poll_fd};
use crate::{PlatformError, PtySize};

pub(crate) fn resize(master: BorrowedFd<'_>, size: PtySize) -> io::Result<()> {
    let (ws_xpixel, ws_ypixel) = size.pixels();
    let winsize = libc::winsize {
        ws_row: size.rows(),
        ws_col: size.cols(),
        ws_xpixel,
        ws_ypixel,
    };
    // SAFETY: the ioctl reads the initialized winsize for this PTY.
    cvt(unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &winsize) }).map(drop)
}

pub(crate) fn set_nonblocking(master: BorrowedFd<'_>) -> io::Result<()> {
    // SAFETY: both fcntls operate on a borrowed open descriptor.
    unsafe {
        let flags = cvt(libc::fcntl(master.as_raw_fd(), libc::F_GETFL))?;
        cvt(libc::fcntl(
            master.as_raw_fd(),
            libc::F_SETFL,
            flags | libc::O_NONBLOCK,
        ))?;
    }
    Ok(())
}

pub(crate) fn write(
    master: &impl AsFd,
    close: BorrowedFd<'_>,
    bytes: &[u8],
    wait: Duration,
) -> Result<usize, PlatformError> {
    let started = Instant::now();
    let master = master.as_fd().as_raw_fd();
    let mut cancellation = [poll_fd(close.as_raw_fd(), libc::POLLIN)];
    loop {
        if poll(&mut cancellation, Some(Duration::ZERO))
            .map_err(|error| PlatformError::io("check PTY cancellation", error))?
        {
            return Err(PlatformError::Closed {
                what: "terminal input",
            });
        }

        // SAFETY: master is non-blocking and the kernel may read at most bytes.len() from bytes.
        let n = unsafe { libc::write(master, bytes.as_ptr().cast(), bytes.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EIO) {
            return Err(PlatformError::Closed {
                what: "terminal input",
            });
        }
        let left = wait.saturating_sub(started.elapsed());
        match error.kind() {
            io::ErrorKind::Interrupted if !left.is_zero() => continue,
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => {}
            _ => return Err(PlatformError::io("write PTY input", error)),
        }
        let mut fds = [poll_fd(master, libc::POLLOUT), cancellation[0]];
        if left.is_zero()
            || !poll(&mut fds, Some(left))
                .map_err(|error| PlatformError::io("poll PTY input", error))?
        {
            return Ok(0);
        }
        if fds[1].revents != 0 {
            return Err(PlatformError::Closed {
                what: "terminal input",
            });
        }
        if fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return Err(PlatformError::Closed {
                what: "terminal input",
            });
        }
    }
}
/// Native clients, including Claude's versioned native installer.
pub(crate) fn foreground_client(path: &std::path::Path) -> Option<crate::ForegroundClient> {
    use crate::ForegroundClient;
    match path.file_name()?.to_str()? {
        "codex" => Some(ForegroundClient::Codex),
        "claude" => Some(ForegroundClient::ClaudeCode),
        version
            if path.parent()?.ends_with("claude/versions")
                && version.split('.').count() == 3
                && version
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.') =>
        {
            Some(ForegroundClient::ClaudeCode)
        }
        _ => None,
    }
}
