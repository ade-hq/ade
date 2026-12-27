//! Linux single instance, systemd user service and detached lifetime (contract 3).

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::signal::unix::{Signal, SignalKind, signal};

use crate::api::lifetime::{InstanceHold, wait_to_start};
use crate::fake::fixture::{TEST_PATHS_ENV, TEST_ROOT_ENV, TEST_SUFFIX_ENV};
use crate::log_file::shorten_core_log;
use crate::portable::names::{CORE_EXE, SYSTEMD_UNIT_STEM};
use crate::unix::{lock, process};
use crate::{
    Autostart, BoxFuture, CORE_LOG_LIMIT, CoreLifetime, CoreStatus, IfCoreRunning, Installed,
    InstanceGuard, InstancePhase, InstanceRecord, NativeContext, Paths, PlatformError,
    ProcessIdentity, ProcessSupervisor, Rendezvous, START_BOUND, STOP_EXTRA, StartWait, Started,
    StopCause, Stopped, Supervisor, UserId,
};

use super::paths::absolute_env;
use super::pidfd::PidFd;

const CONTROL_BOUND: Duration = Duration::from_secs(5);
const SERVICE: &str = "Linux core service";

pub(super) fn core_lifetime(
    ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn CoreLifetime>, PlatformError> {
    let unit = match &ctx.instance_suffix {
        Some(suffix) => format!("{SYSTEMD_UNIT_STEM}-test-{suffix}.service"),
        None => format!("{SYSTEMD_UNIT_STEM}.service"),
    };
    let runtime = absolute_env("XDG_RUNTIME_DIR");
    let unit_dir = if ctx.root_override.is_some() {
        runtime.as_ref().map(|root| root.join("systemd/user"))
    } else {
        Some(
            absolute_env("XDG_CONFIG_HOME")
                .unwrap_or_else(|| paths.home().join(".config"))
                .join("systemd/user"),
        )
    };
    Ok(Arc::new(LinuxLifetime {
        paths: paths.clone(),
        processes: processes.clone(),
        unit,
        unit_dir,
        root: ctx.root_override.clone(),
        suffix: ctx.instance_suffix.clone(),
        test_paths: ctx.paths_override.is_some(),
        executable: Mutex::new(None),
        term: Mutex::new(None),
    }))
}

struct LinuxLifetime {
    paths: Arc<dyn Paths>,
    processes: Arc<dyn ProcessSupervisor>,
    unit: String,
    unit_dir: Option<PathBuf>,
    root: Option<PathBuf>,
    suffix: Option<String>,
    test_paths: bool,
    executable: Mutex<Option<PathBuf>>,
    term: Mutex<Option<Signal>>,
}

fn timeout(what: &'static str, after: Duration) -> PlatformError {
    PlatformError::Timeout { what, after }
}

fn conflict(reason: impl Into<String>) -> PlatformError {
    PlatformError::Conflict {
        what: SERVICE,
        reason: reason.into(),
    }
}

fn wait_child(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
}

fn reaper(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

fn run_control(args: &[&str], bound: Duration) -> Result<(ExitStatus, String), PlatformError> {
    let mut command = Command::new("systemctl");
    process::inherit_files(&mut command, None);
    let mut child = command
        .args(["--user", "--no-ask-password", "--no-pager"])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| PlatformError::io("start systemctl --user", e))?;
    let status = match wait_child(&mut child, Instant::now() + bound) {
        Ok(Some(status)) => status,
        result => {
            let _ = child.kill();
            reaper(child);
            return Err(match result {
                Ok(None) => timeout("systemctl --user", bound),
                Err(error) => PlatformError::io("wait for systemctl --user", error),
                Ok(Some(_)) => unreachable!(),
            });
        }
    };
    // systemctl owns this pipe and has exited. Only single-property queries use its output.
    let mut output = String::new();
    if let Some(pipe) = child.stdout.take() {
        pipe.take(4096)
            .read_to_string(&mut output)
            .map_err(|e| PlatformError::io("read systemctl --user result", e))?;
    }
    Ok((status, output))
}

fn configured_command(text: &OsStr) -> Result<String, PlatformError> {
    let text = text.to_str().ok_or(PlatformError::UnsupportedPath {
        reason: crate::PathRefusal::NotUtf8,
    })?;
    // ExecStart parses systemd syntax, including percent specifiers and dollar expansions.
    let mut escaped = String::from("\"");
    for ch in text.chars() {
        match ch {
            '%' => escaped.push_str("%%"),
            '$' => escaped.push_str("$$"),
            '\\' | '"' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            ch if ch.is_control() => {
                return Err(PlatformError::InvalidInput {
                    what: "systemd unit value",
                    reason: "contains an unsupported control character".into(),
                });
            }
            ch => escaped.push(ch),
        }
    }
    escaped.push('"');
    Ok(escaped)
}

fn notify(message: &[u8]) -> Result<(), PlatformError> {
    let Some(address) = std::env::var_os("NOTIFY_SOCKET") else {
        return Ok(());
    };
    let address = match address.as_bytes() {
        [b'@', name @ ..] => SocketAddr::from_abstract_name(name),
        _ => SocketAddr::from_pathname(&address),
    }
    .map_err(|e| PlatformError::io("resolve the systemd notify socket", e))?;
    let socket =
        UnixDatagram::unbound().map_err(|e| PlatformError::io("open the notify socket", e))?;
    socket
        .set_nonblocking(true)
        .and_then(|()| socket.send_to_addr(message, &address).map(drop))
        .map_err(|e| PlatformError::io("notify the systemd user manager", e))
}

fn signal_receiver() -> io::Result<Signal> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return signal(SignalKind::terminate());
    }
    // Tokio's signal registration is process-global. Use a reactor for registration
    // even if the caller announces service readiness before creating its runtime.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    let _entered = runtime.enter();
    signal(SignalKind::terminate())
}

fn gone(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH)
}

fn wait_pid(fd: &PidFd, after: Duration) -> Result<bool, PlatformError> {
    process::poll(&mut [process::poll_fd(fd.fd(), libc::POLLIN)], Some(after))
        .map_err(|e| PlatformError::io("wait for core exit", e))
}

fn pid_signal(fd: &PidFd, signal: i32) -> Result<(), PlatformError> {
    match fd.signal(signal, 0) {
        Err(e) if gone(&e) => Ok(()),
        result => result.map_err(|e| PlatformError::io("signal the recorded core", e)),
    }
}

impl LinuxLifetime {
    fn uid(&self) -> Result<u32, PlatformError> {
        match self.processes.current_user() {
            UserId::Uid(uid) => Ok(uid),
            UserId::Sid(_) => Err(PlatformError::unsupported(
                "Linux lifetime without a Unix user",
            )),
        }
    }

    fn checked_pid(&self, identity: &ProcessIdentity) -> Result<Option<PidFd>, PlatformError> {
        if identity.boot != self.processes.boot_id().as_str() {
            return Ok(None);
        }
        let fd = match PidFd::open(identity.pid) {
            Ok(fd) => fd,
            Err(e) if gone(&e) => return Ok(None),
            Err(e) => return Err(PlatformError::io("open recorded core pidfd", e)),
        };
        let stat = match fs::read(format!("/proc/{}/stat", identity.pid)) {
            Ok(stat) => stat,
            Err(e) if gone(&e) => return Ok(None),
            Err(e) => return Err(PlatformError::io("read recorded core identity", e)),
        };
        // comm can contain spaces and parentheses. starttime is field 22.
        let fields = stat.rsplit(|&byte| byte == b')').next().unwrap_or_default();
        let started = fields
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty())
            .nth(19);
        if started != Some(identity.started.as_bytes()) || wait_pid(&fd, Duration::ZERO)? {
            return Ok(None);
        }
        Ok(Some(fd))
    }

    fn live(
        &self,
        rendezvous: &Rendezvous,
    ) -> Result<Option<(InstanceRecord, PidFd)>, PlatformError> {
        let Some(record) = lock::read_record(rendezvous, self.uid()?)? else {
            return Ok(None);
        };
        Ok(self.checked_pid(&record.process)?.map(|fd| (record, fd)))
    }

    fn manager_available(&self, bound: Duration) -> Result<bool, PlatformError> {
        match run_control(&["show", "--property=Version", "--value"], bound) {
            Ok((status, _)) => Ok(status.success()),
            Err(PlatformError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    fn unit_path(&self) -> Result<PathBuf, PlatformError> {
        self.unit_dir
            .as_ref()
            .map(|dir| dir.join(&self.unit))
            .ok_or_else(|| PlatformError::RuntimeDirUnavailable {
                reason: "a test unit requires XDG_RUNTIME_DIR for the systemd user manager".into(),
            })
    }

    fn unit_control(&self, args: &[&str], bound: Duration) -> Result<(), PlatformError> {
        let mut args = args.to_vec();
        args.push(&self.unit);
        let (status, _) = run_control(&args, bound)?;
        if status.success() {
            Ok(())
        } else {
            Err(conflict(format!(
                "systemctl --user {} failed ({status})",
                args[0]
            )))
        }
    }

    fn in_unit(&self, pid: u32) -> Result<bool, PlatformError> {
        match fs::read_to_string(format!("/proc/{pid}/cgroup")) {
            Ok(cgroups) => Ok(cgroups.lines().any(|line| {
                line.strip_prefix("0::")
                    .is_some_and(|path| path.split('/').any(|part| part == self.unit))
            })),
            Err(e) if gone(&e) => Ok(false),
            Err(e) => Err(PlatformError::io("read the recorded core cgroup", e)),
        }
    }

    fn managed_control(
        &self,
        pid: u32,
        fd: &PidFd,
        args: &[&str],
        bound: Duration,
    ) -> Result<(), PlatformError> {
        let started = Instant::now();
        let (_, main) = run_control(
            &["show", "--property=MainPID", "--value", &self.unit],
            bound,
        )?;
        if main.trim().parse() != Ok(pid) {
            return Err(conflict(
                "the recorded process is no longer the main PID of the unit",
            ));
        }
        if wait_pid(fd, Duration::ZERO)? {
            return Err(conflict(
                "the recorded core exited before systemd received the request",
            ));
        }
        self.unit_control(args, bound.saturating_sub(started.elapsed()))
    }

    fn detached(&self, wait: StartWait, deadline: Instant) -> Result<Started, PlatformError> {
        let exe = self
            .executable
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .map(Ok)
            .unwrap_or_else(|| self.paths.bundled_exe(CORE_EXE))?;
        self.paths.ensure_private_dir(&self.paths.dirs().state)?;
        self.paths.ensure_private_dir(&self.paths.dirs().logs)?;
        let path = self.paths.dirs().logs.join("core.log");
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(|e| PlatformError::io("open detached core log", e))?;
        if !log
            .metadata()
            .map_err(|e| PlatformError::io("inspect detached core log", e))?
            .is_file()
        {
            return Err(conflict("detached core log is not a regular file"));
        }
        shorten_core_log(&log, &path, CORE_LOG_LIMIT);
        let stderr = log
            .try_clone()
            .map_err(|e| PlatformError::io("duplicate detached core log", e))?;
        let mut command = Command::new(exe);
        command
            .arg("--service")
            .env_remove("NOTIFY_SOCKET")
            .env_remove("INVOCATION_ID")
            .env_remove(TEST_ROOT_ENV)
            .env_remove(TEST_SUFFIX_ENV)
            .env_remove(TEST_PATHS_ENV)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(stderr);
        if let (Some(root), Some(suffix)) = (&self.root, &self.suffix) {
            command
                .env(TEST_ROOT_ENV, root)
                .env(TEST_SUFFIX_ENV, suffix);
            if self.test_paths {
                command.env(TEST_PATHS_ENV, "1");
            }
        }
        process::detached_session(&mut command)?;
        let mut child = command
            .spawn()
            .map_err(|e| PlatformError::io("start detached core", e))?;
        let pid = child.id();
        let limit = match wait {
            StartWait::No => deadline,
            StartWait::ServiceReady(after) => deadline + after,
        };
        let result = (|| {
            loop {
                if let Some(record) = self.running()? {
                    if record.process.pid != pid {
                        return Ok(Started::AlreadyRunning { record });
                    }
                    if wait == StartWait::No || record.phase == InstancePhase::Serving {
                        return Ok(Started::Detached { pid });
                    }
                }
                if let Some(status) = child
                    .try_wait()
                    .map_err(|e| PlatformError::io("wait for detached core", e))?
                    && status.code() != Some(3)
                {
                    return Err(conflict(format!("the detached core exited ({status})")));
                }
                if Instant::now() >= limit {
                    return Err(timeout("start detached core", START_BOUND));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })();
        if !matches!(result, Ok(Started::Detached { .. })) {
            let _ = child.kill();
        }
        reaper(child);
        result
    }

    fn take_instance(&self, publish: bool) -> Result<InstanceGuard, PlatformError> {
        let rendezvous = self.paths.rendezvous()?;
        self.paths.ensure_private_dir(&rendezvous.runtime_dir)?;
        let Some(hold) = lock::Lock::try_acquire(&rendezvous, self.uid()?)? else {
            let live = self.live(&rendezvous)?;
            return Err(PlatformError::AlreadyRunning {
                pid: live.map(|(record, _)| record.process.pid),
                endpoint: rendezvous.endpoint,
            });
        };
        let record = InstanceRecord {
            process: self.processes.current()?,
            endpoint: rendezvous.endpoint,
            core_version: crate::build_id().into(),
            phase: InstancePhase::Starting,
            session: None,
            shutdown_ready: None,
        };
        if publish {
            hold.write_record(&record)?;
        }
        Ok(InstanceGuard::new(record, Box::new(hold)))
    }
}

impl LinuxLifetime {
    fn start_waiting(
        &self,
        wait: StartWait,
        waiting: Option<&mut dyn FnMut()>,
    ) -> Result<Started, PlatformError> {
        let (record, deadline) = wait_to_start(self, waiting)?;
        if let Some(record) = record {
            return Ok(Started::AlreadyRunning { record });
        }
        if self.manager_available(
            CONTROL_BOUND.min(deadline.saturating_duration_since(Instant::now())),
        )? {
            match wait {
                StartWait::No => self.unit_control(
                    &["start", "--no-block"],
                    deadline.saturating_duration_since(Instant::now()),
                )?,
                StartWait::ServiceReady(after) => self.unit_control(&["start"], after)?,
            }
            Ok(Started::ServiceManager)
        } else {
            self.detached(wait, deadline)
        }
    }
}

impl CoreLifetime for LinuxLifetime {
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
        self.take_instance(true)
    }

    fn notify_ready(&self) -> Result<(), PlatformError> {
        let mut term = self.term.lock().unwrap_or_else(|p| p.into_inner());
        if term.is_none() {
            *term =
                Some(signal_receiver().map_err(|e| PlatformError::io("listen for SIGTERM", e))?);
        }
        notify(b"READY=1")
    }

    fn notify_stopping(&self) -> Result<(), PlatformError> {
        notify(b"STOPPING=1")
    }

    fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
        Box::pin(async move {
            let registered = self.term.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(mut receiver) = registered.or_else(|| signal_receiver().ok()) {
                receiver.recv().await;
                if std::env::var_os("INVOCATION_ID").is_some() {
                    StopCause::ServiceManager
                } else {
                    StopCause::Signal(libc::SIGTERM)
                }
            } else {
                std::future::pending().await
            }
        })
    }

    fn install(&self, core_exe: &Path) -> Result<Installed, PlatformError> {
        if !core_exe.is_absolute() {
            return Err(PlatformError::InvalidInput {
                what: "core executable",
                reason: "the path must be absolute".into(),
            });
        }
        if !self.manager_available(CONTROL_BOUND)? {
            *self.executable.lock().unwrap_or_else(|p| p.into_inner()) = Some(core_exe.into());
            return Ok(Installed::NotNeeded);
        }
        let path = self.unit_path()?;
        let mut exec = configured_command(core_exe.as_os_str())?;
        exec.push_str(" --service");
        if let (Some(root), Some(suffix)) = (&self.root, &self.suffix) {
            exec.push_str(" --root ");
            exec.push_str(&configured_command(root.as_os_str())?);
            exec.push_str(" --suffix ");
            exec.push_str(suffix);
            if self.test_paths {
                exec.push_str(" --test-paths");
            }
        }
        let contents = include_str!("ade-core.service.in").replace("@EXEC_START@", &exec);
        fs::create_dir_all(path.parent().expect("unit file has a parent"))
            .map_err(|e| PlatformError::io("create the systemd user unit directory", e))?;
        lock::atomic_write(&path, contents.as_bytes())
            .map_err(|e| PlatformError::io("install the core user unit", e))?;
        let (status, _) = run_control(&["daemon-reload"], CONTROL_BOUND)?;
        if !status.success() {
            return Err(conflict(
                "the systemd user manager could not reload the new unit",
            ));
        }
        *self.executable.lock().unwrap_or_else(|p| p.into_inner()) = Some(core_exe.into());
        Ok(Installed::Yes)
    }

    fn uninstall(&self) -> Result<(), PlatformError> {
        let Ok(path) = self.unit_path() else {
            return Ok(());
        };
        if !path.exists() {
            return Ok(());
        }
        if self.manager_available(CONTROL_BOUND)? {
            self.set_autostart(false, IfCoreRunning::Keep)?;
        }
        fs::remove_file(path).map_err(|e| PlatformError::io("remove the core user unit", e))?;
        if self.manager_available(CONTROL_BOUND)? {
            let (status, _) = run_control(&["daemon-reload"], CONTROL_BOUND)?;
            if !status.success() {
                return Err(conflict(
                    "the systemd user manager could not reload after uninstall",
                ));
            }
        }
        Ok(())
    }

    fn start(&self, wait: StartWait) -> Result<Started, PlatformError> {
        self.start_waiting(wait, None)
    }

    fn start_for_desktop(
        &self,
        wait: StartWait,
        waiting: &mut dyn FnMut(),
    ) -> Result<Started, PlatformError> {
        self.start_waiting(wait, Some(waiting))
    }

    fn running(&self) -> Result<Option<InstanceRecord>, PlatformError> {
        self.live(&self.paths.rendezvous()?)
            .map(|live| live.map(|(record, _)| record))
    }

    fn stop(&self, budget: Duration) -> Result<Stopped, PlatformError> {
        self.stop_for_desktop(budget, &mut |_| {})
    }

    fn stop_for_desktop(
        &self,
        budget: Duration,
        target: &mut dyn FnMut(&ProcessIdentity),
    ) -> Result<Stopped, PlatformError> {
        let started = Instant::now();
        let Some((record, fd)) = self.live(&self.paths.rendezvous()?)? else {
            return Ok(Stopped::NotRunning);
        };
        target(&record.process);
        let pid = record.process.pid;
        let managed = self.in_unit(pid)?;
        if managed {
            self.managed_control(
                pid,
                &fd,
                &["stop", "--no-block"],
                CONTROL_BOUND.min(budget.max(Duration::from_millis(250))),
            )?;
        } else {
            pid_signal(&fd, libc::SIGTERM)?;
        }
        if wait_pid(&fd, budget.saturating_sub(started.elapsed()))? {
            return Ok(Stopped::Graceful);
        }
        let remaining = || (budget + STOP_EXTRA).saturating_sub(started.elapsed());
        if managed {
            self.managed_control(
                pid,
                &fd,
                &["kill", "--kill-whom=all", "--signal=SIGKILL"],
                remaining().min(Duration::from_secs(1)),
            )?;
        } else {
            pid_signal(&fd, libc::SIGKILL)?;
        }
        if wait_pid(&fd, remaining().min(Duration::from_secs(2)))? {
            Ok(Stopped::Forced)
        } else {
            Err(timeout("wait for the killed core", budget + STOP_EXTRA))
        }
    }

    fn stop_and_hold(&self, budget: Duration) -> Result<InstanceGuard, PlatformError> {
        self.stop(budget)?;
        let deadline = Instant::now() + START_BOUND;
        loop {
            // The maintenance caller holds the lock without advertising itself as a live core.
            match self.take_instance(false) {
                Err(PlatformError::AlreadyRunning { pid: None, .. })
                    if Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(PlatformError::AlreadyRunning { .. }) => {
                    return Err(conflict("another core holds the instance lock"));
                }
                result => return result,
            }
        }
    }

    fn status(&self) -> Result<CoreStatus, PlatformError> {
        let pid = self.running()?.map(|record| record.process.pid);
        let installed = if self.unit_path().is_ok_and(|path| path.is_file()) {
            Installed::Yes
        } else {
            Installed::No
        };
        let supervisor = match pid {
            Some(pid) if self.in_unit(pid)? => Supervisor::SystemdUser,
            Some(_) => Supervisor::Detached,
            None if installed == Installed::Yes => Supervisor::SystemdUser,
            None => Supervisor::None,
        };
        Ok(CoreStatus {
            pid,
            supervisor,
            installed,
        })
    }

    fn autostart(&self) -> Result<Autostart, PlatformError> {
        if !self.manager_available(CONTROL_BOUND)? {
            return Ok(Autostart::Unavailable {
                reason: "the systemd user manager is unavailable".into(),
            });
        }
        let (_, state) = run_control(&["is-enabled", &self.unit], CONTROL_BOUND)?;
        match state.trim() {
            "enabled" | "enabled-runtime" => Ok(Autostart::On),
            "disabled" | "static" | "not-found" | "" => Ok(Autostart::Off),
            _ => Ok(Autostart::Unavailable {
                reason: "the core unit is unavailable for autostart".into(),
            }),
        }
    }

    fn set_autostart(
        &self,
        enabled: bool,
        _if_running: IfCoreRunning,
    ) -> Result<Autostart, PlatformError> {
        let verb = if enabled { "enable" } else { "disable" };
        let args = if self.root.is_some() {
            vec![verb, "--runtime"]
        } else {
            vec![verb]
        };
        self.unit_control(&args, CONTROL_BOUND)?;
        Ok(if enabled {
            Autostart::On
        } else {
            Autostart::Off
        })
    }
}
