//! Windows core lifetime (contract section 3): the instance lock and record, the core as a
//! detached process of the user's session, its Task Scheduler task as the second way to start it
//! and as start at login, and the stop event.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::io::OwnedHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, ERROR_SHARING_VIOLATION, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::SE_KERNEL_OBJECT;
use windows_sys::Win32::Storage::FileSystem::READ_CONTROL;
use windows_sys::Win32::System::Console::{
    FreeConsole, GetConsoleMode, GetConsoleProcessList, GetStdHandle, STD_ERROR_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    EVENT_ALL_ACCESS, EVENT_MODIFY_STATE, GetExitCodeProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

use super::pipes::null_device;
use super::process::{creation_time, identity, live_identity, open_process};
use super::schtasks::{self, Schtasks};
use super::security::{self, Allow, Descriptor, Sid};
use super::session_window::StopListener;
use super::win::{Event, check, is_code, millis, raw, signaled, units};
use super::{run_value, spawn};
use crate::api::lifetime::{InstanceHold, wait_to_start};
use crate::fake::fixture::{TEST_PATHS_ENV, TEST_ROOT_ENV, TEST_SUFFIX_ENV};
use crate::log_file::shorten_core_log;
use crate::portable::core_task::{self, CoreTask, RUN_VALUE_MAX, RegisteredTask};
use crate::portable::names::{
    CORE_EXE, INSTANCE_FILE, STOP_EVENT_PREFIX, WINDOWS_RUN_VALUE, WINDOWS_TASK_PREFIX,
    WINDOWS_TEST_RUN_VALUE_PREFIX, WINDOWS_TEST_TASK_PREFIX, with_suffix,
};
use crate::portable::paths::{PathStyle, check_input};
use crate::portable::win_cmdline;
use crate::{
    Autostart, BoxFuture, CORE_LOG_LIMIT, CoreLifetime, CoreStatus, Environment, IfCoreRunning,
    Installed, InstanceGuard, InstancePhase, InstanceRecord, LaunchSpec, NativeContext,
    PathRefusal, Paths, PlatformError, ProcessIdentity, ProcessSupervisor, Rendezvous, START_BOUND,
    STOP_EXTRA, Stage, StartWait, Started, StopCause, Stopped, Supervisor, Trace,
};

const SERVICE: &str = "Windows core";
const POLL_INTERVAL: Duration = Duration::from_millis(20);
/// The exit code of a core that found the lock held (3.3, "Second raw start").
const EXIT_ALREADY_RUNNING: u32 = 3;
/// Before another core is started over a lock its dead holder has not lost yet.
const RELOCK_PAUSE: Duration = Duration::from_millis(250);
/// Before the task is run again: a run asked for while its last one is still ending is ignored.
const RERUN_PAUSE: Duration = Duration::from_secs(2);

pub(crate) fn core_lifetime(
    ctx: &Arc<NativeContext>,
    paths: &Arc<dyn Paths>,
    processes: &Arc<dyn ProcessSupervisor>,
) -> Result<Arc<dyn CoreLifetime>, PlatformError> {
    Ok(Arc::new(WinLifetime::new(ctx, paths, processes)?))
}

struct WinLifetime {
    paths: Arc<dyn Paths>,
    processes: Arc<dyn ProcessSupervisor>,
    trace: Arc<Trace>,
    user: Sid,
    user_text: String,
    root: Option<PathBuf>,
    suffix: Option<String>,
    test_paths: bool,
    stop_event: String,
    task: Schtasks,
    run_value: String,
    executable: Mutex<Option<PathBuf>>,
    stop: watch::Sender<Option<StopCause>>,
}

/// The locked `core.lock`; released on drop and when the process dies (3.1).
struct Hold {
    record_path: PathBuf,
    paths: Arc<dyn Paths>,
    published: AtomicBool,
    /// Ends before the lock goes, so the next core makes a stop event of its own.
    _listener: Option<StopListener>,
    _file: File,
}

impl InstanceHold for Hold {
    fn write_record(&self, record: &InstanceRecord) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec(record)
            .map_err(|e| PlatformError::io("encode the instance record", io::Error::other(e)))?;
        atomic_write(&*self.paths, &self.record_path, &bytes)?;
        self.published.store(true, Ordering::Release);
        Ok(())
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if self.published.load(Ordering::Acquire) {
            let _ = fs::remove_file(&self.record_path);
        }
    }
}

/// A private temporary file beside `destination`, then a rename over it.
fn atomic_write(paths: &dyn Paths, destination: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = destination.parent().ok_or(PlatformError::InvalidInput {
        what: "instance record",
        reason: "the record path has no directory".into(),
    })?;
    let temp = parent.join(format!(
        ".ade-publish-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = paths.create_private_file(&temp)?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| PlatformError::io("write the instance record", e))?;
        drop(file);
        // A reader that denies delete sharing can briefly block replacement.
        retry_record_io(|| fs::rename(&temp, destination))
            .map_err(|e| PlatformError::io("publish the instance record", e))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// Another process can hold the record for a moment while it is replaced (a virus scanner reads
/// each new file), so a refused open is tried again before it counts.
fn open_record(path: &Path) -> io::Result<File> {
    retry_record_io(|| File::open(path))
}

fn retry_record_io<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut tries = 0;
    loop {
        match operation() {
            Err(e)
                if tries < 10
                    && (is_code(&e, ERROR_ACCESS_DENIED)
                        || is_code(&e, ERROR_SHARING_VIOLATION)) =>
            {
                tries += 1;
                thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

fn read_record(rendezvous: &Rendezvous) -> Result<Option<InstanceRecord>, PlatformError> {
    let file = match open_record(&rendezvous.runtime_dir.join(INSTANCE_FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(PlatformError::io("open the instance record", e)),
    };
    let mut bytes = Vec::new();
    file.take(16 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| PlatformError::io("read the instance record", e))?;
    let record: InstanceRecord = serde_json::from_slice(&bytes)
        .map_err(|e| PlatformError::io("decode the instance record", io::Error::other(e)))?;
    if record.endpoint != rendezvous.endpoint {
        return Err(PlatformError::Conflict {
            what: "instance record",
            reason: "the recorded endpoint differs from the resolved endpoint".into(),
        });
    }
    Ok(Some(record))
}

fn session_id() -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: this process's id and an output slot.
    let ok = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    (ok != 0).then_some(session)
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

fn pause(deadline: Instant, step: Duration) {
    thread::sleep(deadline.saturating_duration_since(Instant::now()).min(step));
}

/// Whether the process ended by `deadline`. Never early: a Win32 wait may return a tick too soon.
fn ended_by(process: &OwnedHandle, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        // SAFETY: a bounded wait on a process handle the caller holds.
        if unsafe { WaitForSingleObject(raw(process), millis(left)) } == WAIT_OBJECT_0 {
            return true;
        }
        if left.is_zero() {
            return false;
        }
    }
}

fn terminate(process: &OwnedHandle) -> io::Result<()> {
    // SAFETY: a process handle with terminate access.
    check(unsafe { TerminateProcess(raw(process), 1) })
}

fn exit_code(process: &OwnedHandle) -> io::Result<u32> {
    let mut code = 0;
    // SAFETY: a process handle with query access and an output u32.
    check(unsafe { GetExitCodeProcess(raw(process), &mut code) })?;
    Ok(code)
}

/// `path` as Task Scheduler and the `Run` key take it: text, without the `\\?\` prefix.
fn plain(path: &Path) -> Result<&str, PlatformError> {
    let text = path.to_str().ok_or(PlatformError::UnsupportedPath {
        reason: PathRefusal::NotUtf8,
    })?;
    Ok(check_input(text, PathStyle::Windows).unwrap_or(text))
}

/// Leaves a console that Windows opened for this process alone: `ade-core.exe` is a console
/// program, because `ade.exe` is a copy of it, and Task Scheduler and the `Run` key start it in a
/// console window that would stay open and end the core when closed.
fn leave_own_console() {
    let mut attached = [0u32; 2];
    // SAFETY: a buffer of the length passed. The count is 0 without a console.
    if unsafe { GetConsoleProcessList(attached.as_mut_ptr(), attached.len() as u32) } != 1 {
        return;
    }
    // SAFETY: plain calls on this process's own standard handles. Those of the console are
    // cleared, because their values can later name another object, which a write would reach.
    unsafe {
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let mut mode = 0;
            if GetConsoleMode(GetStdHandle(id), &mut mode) != 0 {
                SetStdHandle(id, std::ptr::null_mut());
            }
        }
        FreeConsole();
    }
}

/// A started core this process still holds.
type Launched = spawn::Started;

/// What the task and the `Run` value start.
struct Startup {
    core_exe: String,
    arguments: String,
}

impl Startup {
    fn command_line(&self) -> String {
        format!("\"{}\" {}", self.core_exe, self.arguments)
    }

    fn is_in(&self, task: &RegisteredTask) -> bool {
        task.source.as_deref() == Some(&core_task::source(&self.core_exe, &self.arguments))
    }
}

impl WinLifetime {
    fn new(
        ctx: &Arc<NativeContext>,
        paths: &Arc<dyn Paths>,
        processes: &Arc<dyn ProcessSupervisor>,
    ) -> Result<WinLifetime, PlatformError> {
        let user =
            security::current_user().map_err(|e| PlatformError::io("read the user SID", e))?;
        let user_text = user
            .to_text()
            .map_err(|e| PlatformError::io("format the user SID", e))?;
        let suffix = ctx.instance_suffix.clone();
        let (task, run_value) = match &suffix {
            Some(suffix) => (
                format!("{WINDOWS_TEST_TASK_PREFIX}{suffix}"),
                format!("{WINDOWS_TEST_RUN_VALUE_PREFIX}{suffix}"),
            ),
            None => (
                format!("{WINDOWS_TASK_PREFIX}{user_text}"),
                WINDOWS_RUN_VALUE.to_owned(),
            ),
        };
        Ok(WinLifetime {
            paths: paths.clone(),
            processes: processes.clone(),
            trace: ctx.trace.clone(),
            stop_event: with_suffix(
                &format!("{STOP_EVENT_PREFIX}{user_text}"),
                suffix.as_deref(),
            ),
            user,
            user_text,
            root: ctx.root_override.clone(),
            suffix,
            test_paths: ctx.paths_override.is_some(),
            task: Schtasks::new(task).map_err(|e| PlatformError::io("find schtasks", e))?,
            run_value,
            executable: Mutex::new(None),
            stop: watch::Sender::new(None),
        })
    }

    fn mark(&self, marker: &'static str) {
        self.trace.emit("core", None, Stage::Core(marker));
    }

    /// The record, if the process it names is alive and is that process (pid and creation time).
    fn live(&self, rendezvous: &Rendezvous) -> Result<Option<InstanceRecord>, PlatformError> {
        let Some(record) = read_record(rendezvous)? else {
            return Ok(None);
        };
        let live = live_identity(record.process.pid)
            .map_err(|e| PlatformError::io("check the recorded core", e))?;
        Ok((live.as_ref() == Some(&record.process)).then_some(record))
    }

    fn take_instance(&self, publish: bool) -> Result<InstanceGuard, PlatformError> {
        let rendezvous = self.paths.rendezvous()?;
        self.paths.ensure_private_dir(&rendezvous.runtime_dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&rendezvous.lock)
            .map_err(|e| PlatformError::io("open the instance lock", e))?;
        self.paths.ensure_private_file(&file)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(PlatformError::AlreadyRunning {
                    pid: self.live(&rendezvous)?.map(|record| record.process.pid),
                    endpoint: rendezvous.endpoint,
                });
            }
            Err(fs::TryLockError::Error(e)) => {
                return Err(PlatformError::io("lock the instance", e));
            }
        }
        // Before the record: another process can stop a core as soon as it reads one.
        let listener = if publish {
            leave_own_console();
            Some(self.listen()?)
        } else {
            None
        };
        let hold = Hold {
            record_path: rendezvous.runtime_dir.join(INSTANCE_FILE),
            paths: self.paths.clone(),
            published: AtomicBool::new(false),
            _listener: listener,
            _file: file,
        };
        let record = InstanceRecord {
            process: self.processes.current()?,
            endpoint: rendezvous.endpoint,
            core_version: crate::build_id().into(),
            phase: InstancePhase::Starting,
            session: session_id(),
            shutdown_ready: None,
        };
        if publish {
            hold.write_record(&record)?;
        }
        Ok(InstanceGuard::new(record, Box::new(hold)))
    }

    fn listen(&self) -> Result<StopListener, PlatformError> {
        self.stop.send_replace(None);
        let event = self
            .own_stop_event()
            .map_err(|e| PlatformError::io("create the stop event", e))?;
        if event.is_none() {
            self.mark("stop_event_taken_by_another_user");
            // Only `stop()`'s force path can end this core (platform 3.3, logging.md 3).
            tracing::warn!("stop event unavailable");
        }
        let stop = self.stop.clone();
        let (listener, window) = StopListener::start(&self.stop_event, event, move |cause| {
            stop.send_if_modified(|asked| {
                let first = asked.is_none();
                asked.get_or_insert(cause);
                first
            });
        })
        .map_err(|e| PlatformError::io("listen for a stop request", e))?;
        if !window {
            self.mark("session_window_unavailable");
        }
        Ok(listener)
    }

    /// The core's stop event, for this user only; None when another user already has the name.
    fn own_stop_event(&self) -> io::Result<Option<Event>> {
        let descriptor = Descriptor::new(
            &self.user,
            &[Allow {
                sid: &self.user,
                mask: EVENT_ALL_ACCESS,
                flags: 0,
            }],
        )?;
        let event = match Event::named(&self.stop_event, &descriptor.attributes()) {
            Ok(event) => event,
            // The second is the name of an object that is not an event.
            Err(e) if is_code(&e, ERROR_ACCESS_DENIED) || is_code(&e, ERROR_INVALID_HANDLE) => {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        if !self.owns(&event)? {
            return Ok(None);
        }
        // A caller of `stop()` can still hold the event it set for the previous core.
        event.reset();
        Ok(Some(event))
    }

    fn owns(&self, event: &Event) -> io::Result<bool> {
        Ok(security::read(event.raw(), SE_KERNEL_OBJECT)?.owner == self.user)
    }

    /// Sets the stop event of the core behind `process`. False when no core of ours listens.
    fn ask_to_stop(&self, process: &OwnedHandle) -> bool {
        let Ok(event) = Event::open(&self.stop_event, EVENT_MODIFY_STATE | READ_CONTROL) else {
            return false;
        };
        if !self.owns(&event).unwrap_or(false) {
            return false;
        }
        // A core that has ended by now may have a successor, which this request is not for.
        if !signaled(raw(process)) {
            event.set();
        }
        true
    }

    /// The live recorded core, open for a wait, a query and `access`; None when none lives.
    fn recorded_process(
        &self,
        access: u32,
    ) -> Result<Option<(OwnedHandle, ProcessIdentity)>, PlatformError> {
        let Some(record) = self.running()? else {
            return Ok(None);
        };
        let pid = record.process.pid;
        let access = access | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = match open_process(pid, access) {
            Ok(Some(process)) => process,
            Ok(None) => return Ok(None),
            Err(e) if is_code(&e, ERROR_ACCESS_DENIED) => {
                return Err(PlatformError::PermissionDenied {
                    what: "stop the core",
                    detail: e.to_string(),
                });
            }
            Err(e) => return Err(PlatformError::io("open the recorded core", e)),
        };
        // From here the handle, not the pid, says which process this is.
        let created = creation_time(raw(&process))
            .map_err(|e| PlatformError::io("check the recorded core", e))?;
        let ours = identity(pid, created) == record.process && !signaled(raw(&process));
        Ok(ours.then_some((process, record.process)))
    }

    fn core_exe(&self) -> Result<PathBuf, PlatformError> {
        let installed = self
            .executable
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        match installed {
            Some(exe) => Ok(exe),
            None => self.paths.bundled_exe(CORE_EXE),
        }
    }

    fn startup(&self, core_exe: &Path) -> Result<Startup, PlatformError> {
        let mut args: Vec<OsString> = vec!["--service".into()];
        if let (Some(root), Some(suffix)) = (&self.root, &self.suffix) {
            args.extend(["--root".into(), root.into()]);
            args.extend(["--suffix".into(), suffix.into()]);
            if self.test_paths {
                args.push("--test-paths".into());
            }
        }
        let args: Vec<Vec<u16>> = args.iter().map(|arg| units(arg)).collect();
        let args: Vec<&[u16]> = args.iter().map(Vec::as_slice).collect();
        Ok(Startup {
            core_exe: plain(core_exe)?.to_owned(),
            arguments: String::from_utf16_lossy(&win_cmdline::arguments(&args)),
        })
    }

    /// Registers the task, over an older one. False when this user may not.
    fn register(&self, startup: &Startup, at_login: bool) -> Result<bool, PlatformError> {
        let xml = CoreTask {
            core_exe: &startup.core_exe,
            arguments: &startup.arguments,
            user_sid: &self.user_text,
            at_login,
        }
        .xml()?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let state = &self.paths.dirs().state;
        self.paths.ensure_private_dir(state)?;
        let path = state.join(format!(
            ".ade-task-{}-{}.xml",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let registered = (|| {
            let mut file = self.paths.create_private_file(&path)?;
            file.write_all(&core_task::file_bytes(&xml))
                .map_err(|e| PlatformError::io("write the core task", e))?;
            drop(file);
            self.task.create(plain(&path)?.as_ref())
        })();
        let _ = fs::remove_file(&path);
        registered
    }

    /// Registers the task for `startup` unless it is there, keeping the choice of start at login.
    fn install_task(&self, startup: &Startup) -> Result<bool, PlatformError> {
        let task = self.task.query()?;
        let run = run_value::read(&self.run_value).unwrap_or(None);
        if run.is_none() && task.as_ref().is_some_and(|task| startup.is_in(task)) {
            return Ok(true);
        }
        let at_login = run.is_some() || task.is_some_and(|task| task.at_login);
        if self.register(startup, at_login)? {
            if run.is_some() {
                self.delete_run_value()?;
            }
            return Ok(true);
        }
        if run.is_some_and(|run| run != startup.command_line()) {
            self.write_run_value(startup)?;
        }
        Ok(false)
    }

    /// The reason when the command line does not fit a `Run` value.
    fn write_run_value(&self, startup: &Startup) -> Result<Option<String>, PlatformError> {
        let command_line = startup.command_line();
        if command_line.encode_utf16().count() > RUN_VALUE_MAX {
            return Ok(Some(format!(
                "Task Scheduler refused the task, and the core's command line is longer than the \
                 {RUN_VALUE_MAX} characters Windows starts at login"
            )));
        }
        run_value::write(&self.run_value, &command_line)
            .map_err(|e| PlatformError::io("write the Run value", e))?;
        Ok(None)
    }

    fn delete_run_value(&self) -> Result<(), PlatformError> {
        run_value::delete(&self.run_value).map_err(|e| PlatformError::io("delete the Run value", e))
    }

    /// Starts the core outside this process's job; None when the job lets nothing out.
    fn launch(&self, core_exe: &Path) -> Result<Option<Launched>, PlatformError> {
        let dirs = self.paths.dirs();
        self.paths.ensure_private_dir(&dirs.state)?;
        self.paths.ensure_private_dir(&dirs.logs)?;
        let path = dirs.logs.join("core.log");
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| PlatformError::io("open the core log", e))?;
        self.paths.ensure_private_file(&log)?;
        shorten_core_log(&log, &path, CORE_LOG_LIMIT);
        // A list of inherited handles may not name one twice, so stderr gets a handle of its own.
        let stderr = log
            .try_clone()
            .map_err(|e| PlatformError::io("duplicate the core log", e))?;
        let null = null_device().map_err(|e| PlatformError::io("open the null device", e))?;
        let mut env = Environment::new();
        for (name, value) in std::env::vars_os() {
            env.set(name, value);
        }
        for name in [TEST_ROOT_ENV, TEST_SUFFIX_ENV, TEST_PATHS_ENV] {
            env.remove(OsStr::new(name));
        }
        if let (Some(root), Some(suffix)) = (&self.root, &self.suffix) {
            env.set(TEST_ROOT_ENV, root);
            env.set(TEST_SUFFIX_ENV, suffix);
            if self.test_paths {
                env.set(TEST_PATHS_ENV, "1");
            }
        }
        let spec = LaunchSpec {
            program: core_exe.to_owned(),
            args: vec!["--service".into()],
            // A process keeps its working directory from being moved or removed; this one is ADE's.
            cwd: dirs.state.clone(),
            env,
            tag: "core".into(),
            sandbox: None,
        };
        spawn::create_detached(&spec, [raw(&null), raw(&log), raw(&stderr)])
    }

    /// None when only the task can start the core.
    fn start_detached(
        &self,
        wait: StartWait,
        deadline: Instant,
    ) -> Result<Option<Started>, PlatformError> {
        let core_exe = self.core_exe()?;
        let limit = limit(wait, deadline);
        let Some(mut core) = self.launch(&core_exe)? else {
            return Ok(None);
        };
        let result = (|| {
            loop {
                if let Some(record) = self.started()? {
                    if record.process.pid != core.pid {
                        return Ok(Some(Started::AlreadyRunning { record }));
                    }
                    if is_ready(&record, wait) {
                        return Ok(Some(Started::Detached { pid: core.pid }));
                    }
                }
                if Instant::now() >= limit {
                    return Err(timeout("start detached core", START_BOUND));
                }
                if signaled(raw(&core.process)) {
                    let code = exit_code(&core.process)
                        .map_err(|e| PlatformError::io("read the core's exit code", e))?;
                    if code != EXIT_ALREADY_RUNNING {
                        return Err(conflict(format!("the detached core exited ({code})")));
                    }
                    // Another core has the lock, or Windows has not taken it from a dead one yet.
                    pause(limit, RELOCK_PAUSE);
                    if self.started()?.is_none() {
                        match self.launch(&core_exe)? {
                            Some(next) => core = next,
                            None => return Ok(None),
                        }
                    }
                }
                pause(limit, POLL_INTERVAL);
            }
        })();
        if !matches!(result, Ok(Some(Started::Detached { .. }))) {
            let _ = terminate(&core.process);
        }
        result
    }

    fn start_task(&self, wait: StartWait, deadline: Instant) -> Result<Started, PlatformError> {
        let limit = limit(wait, deadline);
        let mut last_run: Option<Instant> = None;
        loop {
            let record = self.started()?;
            if record.as_ref().is_some_and(|record| is_ready(record, wait)) {
                return Ok(Started::ServiceManager);
            }
            let now = Instant::now();
            if now >= limit {
                return Err(timeout("start the core through its task", START_BOUND));
            }
            if record.is_none() && last_run.is_none_or(|at| now >= at + RERUN_PAUSE) {
                let bound = schtasks::BOUND.min(limit - now);
                if !self.task.run(bound)? && last_run.is_none() {
                    return Err(conflict("the app runs in a job that forbids breakaway"));
                }
                last_run = Some(Instant::now());
            }
            pause(limit, POLL_INTERVAL);
        }
    }

    /// The live core, unless it is on its way out.
    fn started(&self) -> Result<Option<InstanceRecord>, PlatformError> {
        Ok(self
            .running()?
            .filter(|record| record.phase != InstancePhase::Stopping))
    }
}

fn limit(wait: StartWait, deadline: Instant) -> Instant {
    match wait {
        StartWait::No => deadline,
        StartWait::ServiceReady(after) => deadline + after,
    }
}

fn is_ready(record: &InstanceRecord, wait: StartWait) -> bool {
    wait == StartWait::No || record.phase == InstancePhase::Serving
}

impl WinLifetime {
    fn start_waiting(
        &self,
        wait: StartWait,
        waiting: Option<&mut dyn FnMut()>,
    ) -> Result<Started, PlatformError> {
        let (record, deadline) = wait_to_start(self, waiting)?;
        if let Some(record) = record {
            return Ok(Started::AlreadyRunning { record });
        }
        if let Some(started) = self.start_detached(wait, deadline)? {
            return Ok(started);
        }
        self.mark("core_started_through_its_task");
        self.start_task(wait, deadline)
    }
}

impl CoreLifetime for WinLifetime {
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
        self.take_instance(true)
    }

    /// Nothing to tell: no service manager watches the core on Windows.
    fn notify_ready(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn notify_stopping(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
        let mut asked = self.stop.subscribe();
        Box::pin(async move {
            let cause = asked
                .wait_for(Option::is_some)
                .await
                .ok()
                .and_then(|cause| *cause);
            match cause {
                Some(cause) => cause,
                None => std::future::pending().await,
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
        let startup = self.startup(core_exe)?;
        *self.executable.lock().unwrap_or_else(|p| p.into_inner()) = Some(core_exe.into());
        match self.install_task(&startup) {
            Ok(true) => Ok(Installed::Yes),
            // The task is only the second way to start the core, so its absence stops nothing.
            Ok(false) | Err(PlatformError::Timeout { .. }) => {
                self.mark("core_task_not_registered");
                Ok(Installed::No)
            }
            Err(e) => Err(e),
        }
    }

    fn uninstall(&self) -> Result<(), PlatformError> {
        self.delete_run_value()?;
        if self.task.query()?.is_some() && !self.task.delete()? {
            return Err(conflict("Task Scheduler could not delete the core's task"));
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
        let Some((process, identity)) = self.recorded_process(PROCESS_TERMINATE)? else {
            return Ok(Stopped::NotRunning);
        };
        target(&identity);
        // A core that cannot hear the request is not waited for.
        if self.ask_to_stop(&process) && ended_by(&process, deadline) {
            return Ok(Stopped::Graceful);
        }
        if let Err(e) = terminate(&process) {
            if signaled(raw(&process)) {
                return Ok(Stopped::Graceful);
            }
            return Err(PlatformError::io("end the recorded core", e));
        }
        if ended_by(&process, Instant::now() + Duration::from_secs(2)) {
            Ok(Stopped::Forced)
        } else {
            Err(timeout("wait for the ended core", budget + STOP_EXTRA))
        }
    }

    fn stop_in_order(&self, budget: Duration) -> Result<Stopped, PlatformError> {
        let deadline = Instant::now() + budget;
        let Some((process, _)) = self.recorded_process(0)? else {
            return Ok(Stopped::NotRunning);
        };
        let asked = self.ask_to_stop(&process);
        // A core that was ending by itself has no event left to hear with.
        if (asked && ended_by(&process, deadline)) || signaled(raw(&process)) {
            Ok(Stopped::Graceful)
        } else if asked {
            Err(timeout("wait for the core to stop", budget))
        } else {
            Err(conflict("the core cannot be asked to stop"))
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
                    pause(deadline, POLL_INTERVAL);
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
        let installed = if self.task.query()?.is_some() {
            Installed::Yes
        } else {
            Installed::No
        };
        Ok(CoreStatus {
            pid,
            // Task Scheduler only starts the core; nothing supervises it afterwards.
            supervisor: match pid {
                Some(_) => Supervisor::Detached,
                None => Supervisor::None,
            },
            installed,
        })
    }

    fn autostart(&self) -> Result<Autostart, PlatformError> {
        let run = run_value::read(&self.run_value)
            .map_err(|e| PlatformError::io("read the Run value", e))?;
        if run.is_some() || self.task.query()?.is_some_and(|task| task.at_login) {
            Ok(Autostart::On)
        } else {
            Ok(Autostart::Off)
        }
    }

    /// Neither way touches a running core, so `if_running` has nothing to decide.
    fn set_autostart(
        &self,
        enabled: bool,
        _if_running: IfCoreRunning,
    ) -> Result<Autostart, PlatformError> {
        let startup = self.startup(&self.core_exe()?)?;
        if enabled {
            if self.register(&startup, true)? {
                self.delete_run_value()?;
                return Ok(Autostart::On);
            }
            self.mark("core_task_not_registered");
            return Ok(match self.write_run_value(&startup)? {
                None => Autostart::On,
                Some(reason) => Autostart::Unavailable { reason },
            });
        }
        let triggered = self.task.query()?.is_some_and(|task| task.login_trigger);
        if triggered && !self.register(&startup, false)? {
            return Err(conflict("Task Scheduler could not change the core's task"));
        }
        self.delete_run_value()?;
        Ok(Autostart::Off)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlatformConfig, fake};

    /// A lifetime whose `schtasks.exe` is missing, as where a policy forbids it, under a `Run`
    /// value of this run. Dropping it removes the value and the scratch directory.
    struct Refused {
        lifetime: WinLifetime,
        root: PathBuf,
    }

    impl Refused {
        fn new(name: &str) -> Refused {
            let suffix = format!("{name}{}", std::process::id());
            let root = std::env::temp_dir().join(format!("ade-lifetime-{suffix}"));
            let paths = fake::test_paths(&root, &suffix).expect("test paths");
            let config = PlatformConfig {
                root_override: Some(root.clone()),
                instance_suffix: Some(suffix.clone()),
                paths_override: Some(paths.clone()),
                ..PlatformConfig::default()
            };
            let platform = crate::native(config).expect("native platform");
            let ctx = Arc::new(NativeContext {
                root_override: Some(root.clone()),
                instance_suffix: Some(suffix),
                paths_override: Some(paths.clone()),
                probe_exe: None,
                trace: platform.trace.clone(),
                shared: Mutex::default(),
            });
            let mut lifetime =
                WinLifetime::new(&ctx, &paths, &platform.processes).expect("lifetime");
            lifetime.task.program = root.join("no-schtasks.exe");
            Refused { lifetime, root }
        }

        fn value(&self) -> Option<String> {
            run_value::read(&self.lifetime.run_value).expect("read the Run value")
        }
    }

    impl Drop for Refused {
        fn drop(&mut self) {
            assert!(self.lifetime.run_value.starts_with("ade-core-test-"));
            let _ = run_value::delete(&self.lifetime.run_value);
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// The fallback of 3.3 with a path that has spaces and Cyrillic letters: written, read back,
    /// moved with the core by an update, and removed.
    #[test]
    fn a_refused_task_leaves_start_at_login_to_the_run_key() {
        let mut test = Refused::new("run");
        // The production form: a test root in the arguments would not fit the value.
        test.lifetime.root = None;
        let old = Path::new(r"C:\Program Files\Мои программы\ade-core.exe");
        let new = Path::new(r"C:\Program Files\Мои программы 2\ade-core.exe");
        let lifetime = &test.lifetime;
        assert_eq!(lifetime.install(old).expect("install"), Installed::No);
        assert_eq!(test.value(), None, "install never turns on start at login");
        assert_eq!(lifetime.autostart().expect("autostart"), Autostart::Off);

        let on = lifetime
            .set_autostart(true, IfCoreRunning::Keep)
            .expect("on");
        assert_eq!(on, Autostart::On);
        assert_eq!(lifetime.autostart().expect("autostart"), Autostart::On);
        assert_eq!(
            test.value().as_deref(),
            Some(r#""C:\Program Files\Мои программы\ade-core.exe" --service"#)
        );

        assert_eq!(lifetime.install(new).expect("update"), Installed::No);
        assert_eq!(
            test.value().as_deref(),
            Some(r#""C:\Program Files\Мои программы 2\ade-core.exe" --service"#)
        );
        assert_eq!(lifetime.autostart().expect("autostart"), Autostart::On);

        let off = lifetime
            .set_autostart(false, IfCoreRunning::Keep)
            .expect("off");
        assert_eq!(off, Autostart::Off);
        assert_eq!(test.value(), None);
    }

    #[test]
    fn a_command_line_too_long_for_the_run_key_is_reported() {
        let mut test = Refused::new("long");
        test.lifetime.root = None;
        let deep = PathBuf::from(format!(r"C:\{}\ade-core.exe", "я".repeat(RUN_VALUE_MAX)));
        test.lifetime.install(&deep).expect("install");
        let state = test
            .lifetime
            .set_autostart(true, IfCoreRunning::Keep)
            .expect("an answer");
        assert!(matches!(state, Autostart::Unavailable { .. }), "{state:?}");
        assert_eq!(test.value(), None);
    }

    /// The installer's stop: a core that outlives the budget is asked and left alone. The core is
    /// this test's own process, so a stop that forced would end the whole run.
    #[test]
    fn a_stop_in_order_never_ends_a_slow_core() {
        let test = Refused::new("order");
        let lifetime = &test.lifetime;
        let budget = Duration::from_millis(300);
        let none = lifetime.stop_in_order(budget).expect("no core");
        assert_eq!(none, Stopped::NotRunning);

        let guard = lifetime.acquire_instance().expect("lock");
        let slow = lifetime.stop_in_order(budget);
        assert!(
            matches!(slow, Err(PlatformError::Timeout { .. })),
            "{slow:?}"
        );
        assert_eq!(*lifetime.stop.borrow(), Some(StopCause::StopRequest));
        drop(guard);
        let gone = lifetime.stop_in_order(budget).expect("no core again");
        assert_eq!(gone, Stopped::NotRunning);
    }

    /// A program that is alone in its console is one Windows opened the console for.
    #[test]
    fn a_shared_console_is_kept() {
        let count = || {
            let mut attached = [0u32; 2];
            // SAFETY: a buffer of the length passed.
            unsafe { GetConsoleProcessList(attached.as_mut_ptr(), attached.len() as u32) }
        };
        let before = count();
        if before != 1 {
            leave_own_console();
            assert_eq!(count() == 0, before == 0);
        }
    }
}
