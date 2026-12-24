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
    let mut descriptors = Descriptors::new()?;

    // SAFETY: The child uses only async-signal-safe operations, and on macOS one more that
    // `close_on_exec` explains, with stack storage, a list made before the fork and already opened
    // descriptors. Command has installed the child's standard descriptors before pre_exec.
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
            descriptors.close_on_exec()?;
            Ok(())
        });
    }
    Ok(())
}

/// Marks the descriptors of a forked child close-on-exec on macOS, which has no `close_range`. The
/// work follows the descriptors that are open: a walk up to the limit took 0.2 s a start at 1048576,
/// the limit Node gives everything it starts. Made before the fork, because the child must not
/// allocate.
#[cfg(target_os = "macos")]
struct Descriptors {
    list: Vec<libc::proc_fdinfo>,
    limit: RawFd,
}

#[cfg(target_os = "macos")]
impl Descriptors {
    fn new() -> Result<Self, PlatformError> {
        let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        // SAFETY: getrlimit initializes limit on success.
        cvt(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) })
            .map_err(|error| PlatformError::io("getrlimit", error))?;
        // SAFETY: getrlimit succeeded.
        let limit = i32::try_from(unsafe { limit.assume_init() }.rlim_cur).unwrap_or(i32::MAX);
        // SAFETY: without a buffer the call writes nothing and names the size it needs.
        let size = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                std::ptr::null_mut(),
                0,
            )
        };
        let open = usize::try_from(size).unwrap_or(0) / size_of::<libc::proc_fdinfo>();
        let entry = libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        // With room for what other threads open before the fork.
        let list = vec![entry; 2 * open + 64];
        Ok(Self { list, limit })
    }

    /// In the child. Its table is its own since the fork, and it has one thread: no descriptor can
    /// come after the list, and one opened by another thread before the fork is in it.
    fn close_on_exec(&mut self) -> io::Result<()> {
        let size = size_of_val(self.list.as_slice());
        // SAFETY: the list has room for size bytes. POSIX does not list proc_pidinfo as
        // async-signal-safe; it may stand here because it is a bare wrapper of one system call,
        // with no lock and no allocation (Apple's xnu, libsyscall/wrappers/libproc/libproc.c), and
        // `new` has called it, so its symbol is bound before the fork.
        let written = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                self.list.as_mut_ptr().cast(),
                libc::c_int::try_from(size).unwrap_or(libc::c_int::MAX),
            )
        };
        let written = usize::try_from(written).unwrap_or(0);
        // Nothing is a failure, since the standard library's own pipe is open, and a full list can
        // be a cut one. Then every number that the limit allows is marked.
        if written == 0 || written >= size {
            return (3..self.limit).try_for_each(mark_close_on_exec);
        }
        self.list
            .iter()
            .take(written / size_of::<libc::proc_fdinfo>())
            .map(|open| open.proc_fd)
            .filter(|&fd| fd > libc::STDERR_FILENO)
            .try_for_each(mark_close_on_exec)
    }
}

/// A number that is not open is no error.
#[cfg(target_os = "macos")]
fn mark_close_on_exec(fd: RawFd) -> io::Result<()> {
    // SAFETY: fcntl refuses a number that is not open, and FD_CLOEXEC is the only descriptor flag.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EBADF) {
            return Err(error);
        }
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::fs::File;

    use super::*;

    /// Runs `case` in a process of its own with this soft open-file limit, which belongs to a whole
    /// process: other cases run beside this one.
    fn with_open_file_limit(name: &str, limit: RawFd, case: fn()) {
        const INSIDE: &str = "ADE_TEST_OPEN_FILE_LIMIT";
        if std::env::var_os(INSIDE).is_some_and(|inside| inside == name) {
            return case();
        }
        let set = r#"ulimit -S -n "$1" || {
            echo "the hard open-file limit is $(ulimit -Hn), this case needs $1"
            exit 1
        }
        shift
        exec "$@""#;
        let output = Command::new("/bin/sh")
            .args(["-c", set, "sh", &limit.to_string()])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(INSIDE, name)
            .output()
            .unwrap();
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8_lossy(&said);
        // A name that matches no case would end well too.
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }

    #[test]
    fn a_start_on_macos_does_not_grow_with_the_open_file_limit() {
        const LIMIT: RawFd = 1_048_576;
        with_open_file_limit(
            "unix::process::tests::a_start_on_macos_does_not_grow_with_the_open_file_limit",
            LIMIT,
            || {
                let mut starts: Vec<_> = (0..9)
                    .map(|_| {
                        let begun = Instant::now();
                        let mut command = Command::new("/usr/bin/true");
                        session(&mut command, false, || Ok(())).unwrap();
                        let mut child = command.spawn().unwrap();
                        let took = begun.elapsed();
                        assert!(child.wait().unwrap().success());
                        took
                    })
                    .collect();
                starts.sort();
                let begun = Instant::now();
                (3..LIMIT).try_for_each(mark_close_on_exec).unwrap();
                let all_numbers = begun.elapsed();
                assert!(
                    starts[4] * 5 < all_numbers,
                    "a start took {:?}, a walk over all numbers {all_numbers:?}",
                    starts[4]
                );
            },
        );
    }

    #[test]
    fn a_child_on_macos_inherits_neither_a_low_nor_a_high_descriptor() {
        with_open_file_limit(
            "unix::process::tests::a_child_on_macos_inherits_neither_a_low_nor_a_high_descriptor",
            10_000,
            || {
                let unrelated = File::open("/dev/null").unwrap();
                let low = unrelated.as_raw_fd();
                let high = 9_000;
                let seen = |ours: bool| {
                    let mut command = Command::new("/bin/sh");
                    command.arg("-c").arg(format!(
                        "for fd in {low} {high}; do test ! -e /dev/fd/$fd || echo $fd; done"
                    ));
                    // SAFETY: both become inheritable in the forked child alone, before `session`
                    // marks its descriptors, so no other start can take them along.
                    unsafe {
                        command.pre_exec(move || {
                            cvt(libc::fcntl(low, libc::F_SETFD, 0))?;
                            cvt(libc::dup2(low, high))?;
                            Ok(())
                        });
                    }
                    if ours {
                        session(&mut command, false, || Ok(())).unwrap();
                    }
                    let output = command.output().unwrap();
                    assert!(output.status.success());
                    String::from_utf8(output.stdout).unwrap()
                };
                assert_eq!(seen(false), format!("{low}\n{high}\n"));
                assert_eq!(seen(true), "");
            },
        );
    }
}
