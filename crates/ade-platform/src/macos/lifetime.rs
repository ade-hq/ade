//! macOS core lifetime (contract section 3).

use std::fs::OpenOptions;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use tokio::signal::unix::{Signal, SignalKind, signal};

use super::kqueue::ExitWatch;
use super::launchd::Agent;
use super::libproc::{ProcInfo, gone, positive_pid};
use crate::api::lifetime::{InstanceHold, wait_to_start};
use crate::fake::fixture::{TEST_PATHS_ENV, TEST_ROOT_ENV, TEST_SUFFIX_ENV};
use crate::log_file::shorten_core_log;
use crate::portable::names::CORE_EXE;
use crate::unix::{lock, process};
use crate::{
    Autostart, BoxFuture, CORE_LOG_LIMIT, CoreLifetime, CoreStatus, DEFAULT_STOP_BUDGET,
    IfCoreRunning, Installed, InstanceGuard, InstancePhase, InstanceRecord, NativeContext, Paths,
    PlatformError, ProcessIdentity, ProcessSupervisor, Rendezvous, START_BOUND, STOP_EXTRA, Stage,
    StartWait, Started, StopCause, Stopped, Supervisor, Trace, UserId,
};

const SERVICE: &str = "macOS core service";
const POLL_INTERVAL: Duration = Duration::from_millis(20);

pub(super) fn core_lifetime(
    ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn CoreLifetime>, PlatformError> {
    let UserId::Uid(uid) = processes.current_user() else {
        return Err(PlatformError::unsupported(
            "macOS lifetime without a Unix user",
        ));
    };
    Ok(Arc::new(MacLifetime {
        paths: paths.clone(),
        processes: processes.clone(),
        trace: ctx.trace.clone(),
        uid,
        agent: Agent::new(uid, ctx.instance_suffix.is_some()),
        root: ctx.root_override.clone(),
        suffix: ctx.instance_suffix.clone(),
        test_paths: ctx.paths_override.is_some(),
        executable: Mutex::new(None),
        term: OnceLock::new(),
    }))
}

struct MacLifetime {
    paths: Arc<dyn Paths>,
    processes: Arc<dyn ProcessSupervisor>,
    trace: Arc<Trace>,
    uid: u32,
    agent: Agent,
    root: Option<PathBuf>,
    suffix: Option<String>,
    test_paths: bool,
    executable: Mutex<Option<PathBuf>>,
    term: OnceLock<tokio::sync::Mutex<Signal>>,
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

fn pause(deadline: Instant) {
    thread::sleep(
        deadline
            .saturating_duration_since(Instant::now())
            .min(POLL_INTERVAL),
    );
}

fn signal_receiver() -> io::Result<Signal> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return signal(SignalKind::terminate());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    let _entered = runtime.enter();
    signal(SignalKind::terminate())
}

fn send_signal(pid: libc::pid_t, signal: i32) -> Result<(), PlatformError> {
    // SAFETY: pid is a positive, identity-checked PID. Darwin has no pidfd, so
    // the identity check and this call cannot be atomic.
    match process::cvt(unsafe { libc::kill(pid, signal) }) {
        Ok(_) => Ok(()),
        Err(e) if gone(&e) => Ok(()),
        Err(e) => Err(PlatformError::io("signal the recorded core", e)),
    }
}

impl MacLifetime {
    fn term_receiver(&self) -> io::Result<&tokio::sync::Mutex<Signal>> {
        if let Some(receiver) = self.term.get() {
            return Ok(receiver);
        }
        let receiver = signal_receiver()?;
        Ok(self.term.get_or_init(|| tokio::sync::Mutex::new(receiver)))
    }

    fn checked_pid(
        &self,
        identity: &ProcessIdentity,
    ) -> Result<Option<libc::pid_t>, PlatformError> {
        let Ok(pid) = positive_pid(identity.pid) else {
            return Ok(None);
        };
        let boot = self.processes.boot_id();
        if identity.boot != boot.as_str() {
            return Ok(None);
        }
        match ProcInfo::read(identity.pid) {
            Ok(info) => Ok((info.alive
                && info.uid == self.uid
                && info.identity(&boot) == *identity)
                .then_some(pid)),
            Err(error) if gone(&error) => Ok(None),
            Err(error) => Err(PlatformError::io("read the recorded core identity", error)),
        }
    }

    fn live(&self, rendezvous: &Rendezvous) -> Result<Option<InstanceRecord>, PlatformError> {
        let Some(record) = lock::read_record(rendezvous, self.uid)? else {
            return Ok(None);
        };
        Ok(self.checked_pid(&record.process)?.map(|_| record))
    }

    fn same_instance(&self, record: &InstanceRecord) -> Result<bool, PlatformError> {
        Ok(self
            .running()?
            .is_some_and(|live| live.process == record.process))
    }

    fn take_instance(&self, publish: bool) -> Result<InstanceGuard, PlatformError> {
        let rendezvous = self.paths.rendezvous()?;
        self.paths.ensure_private_dir(&rendezvous.runtime_dir)?;
        let Some(hold) = lock::Lock::try_acquire(&rendezvous, self.uid)? else {
            return Err(PlatformError::AlreadyRunning {
                pid: self.live(&rendezvous)?.map(|record| record.process.pid),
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
            // Register before publishing the record: another process can stop a Starting core.
            self.term_receiver()
                .map_err(|e| PlatformError::io("listen for SIGTERM", e))?;
            hold.write_record(&record)?;
        }
        Ok(InstanceGuard::new(record, Box::new(hold)))
    }

    fn detached(&self, deadline: Instant) -> Result<Started, PlatformError> {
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
            .map_err(|e| PlatformError::io("open the detached core log", e))?;
        if !log
            .metadata()
            .map_err(|e| PlatformError::io("inspect the detached core log", e))?
            .is_file()
        {
            return Err(conflict("the detached core log is not a regular file"));
        }
        self.paths.ensure_private_file(&log)?;
        shorten_core_log(&log, &path, CORE_LOG_LIMIT);
        let stderr = log
            .try_clone()
            .map_err(|e| PlatformError::io("duplicate the detached core log", e))?;
        let mut command = Command::new(exe);
        command
            .arg("--service")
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
        process::session(&mut command, false, || Ok(()))?;
        let mut child = command
            .spawn()
            .map_err(|e| PlatformError::io("start detached core", e))?;
        let pid = child.id();
        let result = (|| {
            loop {
                if let Some(record) = self.running()?
                    && record.phase != InstancePhase::Stopping
                {
                    return if record.process.pid == pid {
                        Ok(Started::Detached { pid })
                    } else {
                        Ok(Started::AlreadyRunning { record })
                    };
                }
                if let Some(status) = child
                    .try_wait()
                    .map_err(|e| PlatformError::io("wait for detached core", e))?
                    && status.code() != Some(3)
                {
                    return Err(conflict(format!("the detached core exited ({status})")));
                }
                if Instant::now() >= deadline {
                    return Err(timeout("start detached core", START_BOUND));
                }
                pause(deadline);
            }
        })();
        if !matches!(result, Ok(Started::Detached { .. })) {
            let _ = child.kill();
        }
        thread::spawn(move || {
            let _ = child.wait();
        });
        result
    }

    fn stop_instance(
        &self,
        record: &InstanceRecord,
        deadline: Instant,
        budget: Duration,
    ) -> Result<Stopped, PlatformError> {
        let Some(pid) = self.checked_pid(&record.process)? else {
            return Ok(Stopped::NotRunning);
        };
        let watch =
            ExitWatch::new().map_err(|e| PlatformError::io("open the core exit queue", e))?;
        match watch.register_pid(record.process.pid) {
            Ok(()) => {}
            Err(e) if gone(&e) => return Ok(Stopped::NotRunning),
            Err(e) => return Err(PlatformError::io("watch the recorded core for exit", e)),
        }
        // poll ignores a negative descriptor. This caller waits only for the exit event.
        let wait = |until: Instant| {
            watch
                .wait(-1, Some(until.saturating_duration_since(Instant::now())))
                .map_err(|e| PlatformError::io("wait for the recorded core", e))
        };
        if !self.same_instance(record)? {
            return Err(conflict("the core changed before the stop request"));
        }
        // A service name can point to a successor by the time launchctl handles a request.
        send_signal(pid, libc::SIGTERM)?;
        if wait(deadline)? || self.checked_pid(&record.process)?.is_none() {
            return Ok(Stopped::Graceful);
        }
        send_signal(pid, libc::SIGKILL)?;
        if wait(deadline + STOP_EXTRA)? {
            Ok(Stopped::Forced)
        } else {
            Err(timeout("wait for the killed core", budget + STOP_EXTRA))
        }
    }

    fn trace_fallback(&self, marker: &'static str) {
        self.trace.emit("core", None, Stage::Core(marker));
    }
}

impl MacLifetime {
    fn start_waiting(
        &self,
        _wait: StartWait,
        waiting: Option<&mut dyn FnMut()>,
    ) -> Result<Started, PlatformError> {
        let (record, deadline) = wait_to_start(self, waiting)?;
        if let Some(record) = record {
            return Ok(Started::AlreadyRunning { record });
        }
        match self.agent.autostart() {
            Autostart::On => {
                if self
                    .agent
                    .kickstart(deadline.saturating_duration_since(Instant::now()))
                    .is_ok()
                {
                    return Ok(Started::ServiceManager);
                }
                self.trace_fallback("launchagent_kickstart_refused_detached");
            }
            Autostart::NeedsUserApproval => {
                self.trace_fallback("launchagent_needs_approval_detached")
            }
            Autostart::Unavailable { .. } => {
                self.trace_fallback("launchagent_unavailable_detached")
            }
            Autostart::Off => {}
        }
        self.detached(deadline)
    }
}

impl CoreLifetime for MacLifetime {
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
        self.take_instance(true)
    }

    fn notify_ready(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn notify_stopping(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
        Box::pin(async move {
            if let Ok(receiver) = self.term_receiver()
                && receiver.lock().await.recv().await.is_some()
            {
                return StopCause::Signal(libc::SIGTERM);
            }
            std::future::pending().await
        })
    }

    fn install(&self, core_exe: &Path) -> Result<Installed, PlatformError> {
        *self.executable.lock().unwrap_or_else(|p| p.into_inner()) = Some(core_exe.to_path_buf());
        Ok(Installed::NotNeeded)
    }

    fn uninstall(&self) -> Result<(), PlatformError> {
        self.set_autostart(false, IfCoreRunning::StopFirst)?;
        *self.executable.lock().unwrap_or_else(|p| p.into_inner()) = None;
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
    }

    fn stop(&self, budget: Duration) -> Result<Stopped, PlatformError> {
        self.stop_for_desktop(budget, &mut |_| {})
    }

    fn stop_for_desktop(
        &self,
        budget: Duration,
        target: &mut dyn FnMut(&ProcessIdentity),
    ) -> Result<Stopped, PlatformError> {
        let deadline = Instant::now() + budget;
        let Some(record) = self.running()? else {
            return Ok(Stopped::NotRunning);
        };
        target(&record.process);
        self.stop_instance(&record, deadline, budget)
    }

    fn stop_and_hold(&self, budget: Duration) -> Result<InstanceGuard, PlatformError> {
        self.stop(budget)?;
        let deadline = Instant::now() + START_BOUND;
        loop {
            match self.take_instance(false) {
                Err(PlatformError::AlreadyRunning { pid: None, .. })
                    if Instant::now() < deadline =>
                {
                    pause(deadline);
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
        let registered = self.agent.autostart() == Autostart::On;
        let supervisor = match pid {
            Some(pid) if registered && self.agent.pid(STOP_EXTRA)? == Some(pid) => {
                Supervisor::LaunchAgent
            }
            Some(_) => Supervisor::Detached,
            None if registered => Supervisor::LaunchAgent,
            None => Supervisor::None,
        };
        Ok(CoreStatus {
            pid,
            supervisor,
            installed: Installed::NotNeeded,
        })
    }

    fn autostart(&self) -> Result<Autostart, PlatformError> {
        Ok(self.agent.autostart())
    }

    fn set_autostart(
        &self,
        enabled: bool,
        if_running: IfCoreRunning,
    ) -> Result<Autostart, PlatformError> {
        let state = self.agent.autostart();
        if matches!(
            (&state, enabled),
            (Autostart::On | Autostart::NeedsUserApproval, true) | (Autostart::Off, false)
        ) {
            return Ok(state);
        }
        if !enabled
            && state == Autostart::On
            && let Some(pid) = self.agent.pid(STOP_EXTRA)?
        {
            if if_running == IfCoreRunning::Keep {
                return Err(PlatformError::AutostartWouldStopCore);
            }
            let record = self
                .running()?
                .filter(|record| record.process.pid == pid)
                .ok_or_else(|| conflict("the LaunchAgent PID does not match the recorded core"))?;
            self.stop_instance(
                &record,
                Instant::now() + DEFAULT_STOP_BUDGET,
                DEFAULT_STOP_BUDGET,
            )?;
            if self.agent.pid(STOP_EXTRA)?.is_some() {
                return Err(conflict(
                    "a LaunchAgent is still running after the stop request",
                ));
            }
        }
        let result = self.agent.set_registered(enabled);
        if enabled && result.is_err() {
            self.trace_fallback("launchagent_registration_refused");
        }
        result
    }
}
