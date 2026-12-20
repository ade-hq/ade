//! Unix spawn setup and control-thread wakeups (contract 0, 1.5).
#![cfg_attr(target_os = "macos", allow(dead_code, reason = "used by M1"))]

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::{LaunchSpec, PlatformError, Signal};

pub(crate) fn command(spec: &LaunchSpec) -> Result<Command, PlatformError> {
    spec.check()?;
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(spec.env.iter());
    #[cfg(target_os = "linux")]
    inherit_files(&mut command, spec.sandbox.clone());
    Ok(command)
}

#[cfg(target_os = "linux")]
pub(crate) fn inherit_files(command: &mut Command, launch: Option<crate::SandboxLaunch>) {
    // SAFETY: only async-signal-safe descriptor operations after fork. Keep the
    // files alive in Command, including while the PTY worker owns it.
    unsafe {
        command.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == -1
            {
                return Err(io::Error::last_os_error());
            }
            if let Some(launch) = &launch {
                for file in &launch.files {
                    cvt(libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0))?;
                }
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn detached_session(command: &mut Command) -> Result<(), PlatformError> {
    inherit_files(command, None);
    session(command, false, || Ok(()))
}

pub(crate) fn spawn_error(error: io::Error) -> PlatformError {
    match error.kind() {
        io::ErrorKind::NotFound => PlatformError::NotFound {
            what: "program or working directory",
            detail: error.to_string(),
        },
        io::ErrorKind::PermissionDenied => PlatformError::PermissionDenied {
            what: "start process",
            detail: error.to_string(),
        },
        io::ErrorKind::InvalidInput => PlatformError::InvalidInput {
            what: "launch specification",
            reason: "the OS refused the program, working directory, arguments or environment"
                .into(),
        },
        _ => PlatformError::io("start process", error),
    }
}

pub(crate) fn session(
    command: &mut Command,
    controlling_tty: bool,
    join: impl Fn() -> io::Result<()> + Send + Sync + 'static,
) -> Result<(), PlatformError> {
    #[cfg(target_os = "macos")]
    let descriptor_limit = {
        let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        // SAFETY: getrlimit initializes limit on success.
        cvt(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) })
            .map_err(|error| PlatformError::io("getrlimit", error))?;
        // SAFETY: getrlimit succeeded.
        i32::try_from(unsafe { limit.assume_init() }.rlim_cur).unwrap_or(i32::MAX)
    };

    // SAFETY: The child uses only async-signal-safe operations, with stack storage and already
    // opened descriptors. Command has installed the child's standard descriptors before pre_exec.
    unsafe {
        command.pre_exec(move || {
            cvt(libc::setsid())?;
            if controlling_tty {
                #[cfg(target_os = "macos")]
                let request = libc::c_ulong::from(libc::TIOCSCTTY);
                #[cfg(target_os = "linux")]
                let request = libc::TIOCSCTTY;
                cvt(libc::ioctl(libc::STDIN_FILENO, request, 0))?;
            }
            join()?;
            reset_signals()?;
            #[cfg(target_os = "macos")]
            for fd in 3..descriptor_limit {
                if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == -1 {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() != Some(libc::EBADF) {
                        return Err(error);
                    }
                }
            }
            Ok(())
        });
    }
    Ok(())
}

fn reset_signals() -> io::Result<()> {
    // SAFETY: a zeroed sigaction gets an empty mask and the default action. The child has one
    // thread. The loop skips unchangeable dispositions and ignores unused signal slots.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        cvt(libc::sigemptyset(&mut action.sa_mask))?;
        for signal in 1..=64 {
            if signal == libc::SIGKILL || signal == libc::SIGSTOP {
                continue;
            }
            if libc::sigaction(signal, &action, std::ptr::null_mut()) == -1 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::EINVAL) {
                    return Err(error);
                }
            }
        }
        let code = libc::pthread_sigmask(libc::SIG_SETMASK, &action.sa_mask, std::ptr::null_mut());
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
    }
    Ok(())
}

pub(crate) fn signal_number(signal: Signal) -> libc::c_int {
    match signal {
        Signal::Interrupt => libc::SIGINT,
        Signal::Hangup => libc::SIGHUP,
        Signal::Terminate => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    }
}

pub(crate) fn signal_name(signal: libc::c_int) -> Option<String> {
    let name = match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        libc::SIGXCPU => "SIGXCPU",
        libc::SIGXFSZ => "SIGXFSZ",
        libc::SIGVTALRM => "SIGVTALRM",
        libc::SIGPROF => "SIGPROF",
        libc::SIGSYS => "SIGSYS",
        _ => return None,
    };
    Some(name.into())
}

pub(crate) fn cvt(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

pub(crate) fn poll_fd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

/// A large finite timeout is chunked to keep it finite even where poll takes a 32-bit count.
pub(crate) fn poll(fds: &mut [libc::pollfd], timeout: Option<Duration>) -> io::Result<bool> {
    let started = Instant::now();
    loop {
        let left = timeout.map(|bound| bound.saturating_sub(started.elapsed()));
        match poll_once(fds, left) {
            Ok(n) if n > 0 => return Ok(true),
            Ok(_) if timeout.is_some_and(|bound| started.elapsed() >= bound) => return Ok(false),
            Err(error) if error.kind() != io::ErrorKind::Interrupted => return Err(error),
            _ => {}
        }
    }
}

#[cfg(target_os = "linux")]
fn poll_once(fds: &mut [libc::pollfd], timeout: Option<Duration>) -> io::Result<libc::c_int> {
    let limit = timeout.map(|left| libc::timespec {
        tv_sec: libc::time_t::try_from(left.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_nsec: left.subsec_nanos().into(),
    });
    let limit = limit.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
    // SAFETY: fds and the optional timeout point to initialized, live storage. Null keeps
    // the thread's signal mask unchanged.
    cvt(unsafe {
        libc::ppoll(
            fds.as_mut_ptr(),
            fds.len() as libc::nfds_t,
            limit,
            std::ptr::null(),
        )
    })
}

#[cfg(target_os = "macos")]
fn poll_once(fds: &mut [libc::pollfd], timeout: Option<Duration>) -> io::Result<libc::c_int> {
    let millis = timeout.map_or(-1, |left| {
        i32::try_from(left.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX)
    });
    // SAFETY: fds points to exactly the number of pollfd records specified.
    cvt(unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) })
}

pub(crate) struct Mailbox<T> {
    tx: Sender<T>,
    wake: Arc<UnixStream>,
}

impl<T> Clone for Mailbox<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            wake: self.wake.clone(),
        }
    }
}

impl<T> Mailbox<T> {
    pub(crate) fn send(&self, value: T) -> Result<(), mpsc::SendError<T>> {
        self.tx.send(value)?;
        loop {
            match (&*self.wake).write(&[1]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                // A full socket already has a wake pending. A closed peer has finished.
                _ => break,
            }
        }
        Ok(())
    }
}

pub(crate) struct Inbox<T> {
    pub(crate) rx: Receiver<T>,
    wake: UnixStream,
}

impl<T> Inbox<T> {
    pub(crate) fn fd(&self) -> RawFd {
        self.wake.as_raw_fd()
    }

    pub(crate) fn clear_wake(&self) {
        let mut bytes = [0; 256];
        loop {
            match (&self.wake).read(&mut bytes) {
                Ok(1..) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
    }
}

pub(crate) fn mailbox<T>() -> io::Result<(Mailbox<T>, Inbox<T>)> {
    let (sender, receiver) = UnixStream::pair()?;
    sender.set_nonblocking(true)?;
    receiver.set_nonblocking(true)?;
    let (tx, rx) = mpsc::channel();
    Ok((
        Mailbox {
            tx,
            wake: Arc::new(sender),
        },
        Inbox { rx, wake: receiver },
    ))
}

/// Dropping the only writer makes every poll of the read end wake, including later polls.
pub(crate) fn cancellation() -> io::Result<(OwnedFd, OwnedFd)> {
    let (reader, writer) = io::pipe()?;
    Ok((reader.into(), writer.into()))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn detached_and_sandbox_children_inherit_only_explicit_files() {
    use std::fs::File;
    for wrapped in [false, true] {
        let unrelated = File::open("/dev/null").unwrap();
        let extra = unrelated.as_raw_fd();
        let allowed = Arc::new(File::open("/dev/null").unwrap());
        let fd = allowed.as_raw_fd();
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!(
            "test ! -e /proc/self/fd/{extra} && test {} -e /proc/self/fd/{fd}",
            if wrapped { "" } else { "!" }
        ));
        // SAFETY: simulate an unrelated inheritable descriptor only in the
        // forked child, before ADE sanitizes it. No other spawn can inherit it.
        unsafe {
            command.pre_exec(move || {
                cvt(libc::fcntl(extra, libc::F_SETFD, 0))?;
                Ok(())
            });
        }
        if wrapped {
            inherit_files(
                &mut command,
                Some(crate::SandboxLaunch {
                    files: vec![allowed.clone()],
                }),
            );
            session(&mut command, false, || Ok(())).unwrap();
        } else {
            detached_session(&mut command).unwrap();
        }
        assert!(command.status().unwrap().success());
    }
}
