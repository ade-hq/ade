//! Native Windows IPC and lifetime rows (card W2; contract 2, 3, 9.3, 10).
//!
//! A row that registers the core's task runs under `Task`, which gives the task a name of its own
//! per run (`ade-core-test-<run>`) and removes it, its core and its `Run` value, also after a
//! failure.
#![cfg(target_os = "windows")]

#[path = "../contract/mod.rs"]
mod suite;

#[path = "acl.rs"]
mod acl;

use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null;
use std::time::{Duration, Instant};

use ade_platform::ShutdownReady;
use ade_platform::portable::core_task::{self, RegisteredTask};
use ade_platform::portable::names::INSTANCE_FILE;
use ade_platform::portable::names::{STOP_EVENT_PREFIX, WINDOWS_TEST_TASK_PREFIX};
use ade_platform::portable::win_cmdline;
use ade_platform::{
    Autostart, EndpointAddress, HANDSHAKE_BOUND, IfCoreRunning, Installed, InstancePhase, PREAMBLE,
    PeerRejection, Platform, PlatformConfig, PlatformError, StartWait, Started, Stopped,
    Supervisor, UserId,
};
use suite::harness::{CoreStart, Env, SLACK, Side, WAIT, bounded, native, runtime, wait_until};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::SE_KERNEL_OBJECT;
use windows_sys::Win32::Security::{
    GetTokenInformation, RevertToSelf, SECURITY_IMPERSONATION_LEVEL, SecurityIdentification,
    TOKEN_QUERY, TokenImpersonationLevel,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING, READ_CONTROL,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, EVENT_ALL_ACCESS, GetCurrentProcess, GetCurrentThread, OpenEventW,
    OpenThreadToken,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SendNotifyMessageW, WM_ENDSESSION,
    WM_QUERYENDSESSION,
};

crate::ipc_tests!(crate::suite::harness::native);
crate::contract_group!(lifetime, crate::suite::harness::native, lifetime:
    instance_second_refused, instance_released_on_kill, instance_record,
    lifetime_stop_request, lifetime_stop_graceful_then_forced, lifetime_stop_budget,
    lifetime_stop_wrong_identity, lifetime_stop_and_hold);

fn publish_while_record_is_open<T>(
    reader: &Platform,
    path: &Path,
    share_delete: bool,
    publish: impl FnOnce() -> T,
) -> T {
    let hold = Duration::from_millis(50);
    std::thread::scope(|scope| {
        let (opened, started) = std::sync::mpsc::sync_channel(0);
        scope.spawn(move || {
            let file = if share_delete {
                std::fs::File::open(path)
            } else {
                std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .open(path)
            }
            .expect("open the old core.instance for reading");
            opened.send(()).expect("start the publication");
            std::thread::sleep(hold);
            drop(file);
        });
        started.recv().expect("the reader holds core.instance");
        scope.spawn(move || {
            let until = Instant::now() + hold;
            loop {
                reader
                    .lifetime
                    .running()
                    .expect("poll the record as adehq does");
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(Duration::from_millis(20)));
            }
        });
        publish()
    })
}

fn instance_publications_with_reader(env: &Env, share_delete: bool) {
    let reader = env.restart();
    let lifetime = &env.platform.lifetime;
    let rendezvous = env.platform.paths.rendezvous().expect("rendezvous");
    let record = rendezvous.runtime_dir.join(INSTANCE_FILE);
    let mut failures = Vec::new();

    let old = lifetime.acquire_instance().expect("first core lock");
    old.set_phase(InstancePhase::Serving).expect("serving");
    let stopped = publish_while_record_is_open(&reader, &record, share_delete, || {
        old.set_phase(InstancePhase::Stopping)
    });
    if let Err(error) = stopped {
        failures.push(format!("set_phase(Stopping): {error}"));
        // Establish Stopping without the reader so shutdown_ready is tried independently.
        old.set_phase(InstancePhase::Stopping)
            .expect("stopping without a reader");
    } else {
        let seen = reader.lifetime.running().unwrap().unwrap();
        assert_eq!(seen.phase, InstancePhase::Stopping);
    }

    let status = ShutdownReady {
        held_client: Some("claude_code".into()),
    };
    let ready = publish_while_record_is_open(&reader, &record, share_delete, || {
        old.set_shutdown_ready(status.clone())
    });
    if let Err(error) = ready {
        failures.push(format!("set_shutdown_ready: {error}"));
    } else {
        let seen = reader.lifetime.running().unwrap().unwrap();
        assert_eq!(seen.phase, InstancePhase::Stopping);
        assert_eq!(seen.shutdown_ready, Some(status));
    }
    drop(old);

    let CoreStart::Serving(old) = env.start_core(false, None) else {
        panic!("the predecessor core did not start");
    };
    env.kill_core(&old);
    assert!(env.core_exited(&old, WAIT), "the predecessor core exited");
    assert!(reader.lifetime.running().unwrap().is_none());
    let next = env.restart();
    let started = publish_while_record_is_open(&reader, &record, share_delete, || {
        next.lifetime.acquire_instance()
    });
    match started {
        Err(error) => failures.push(format!("next core first record: {error}")),
        Ok(guard) => {
            let seen = reader.lifetime.running().unwrap().unwrap();
            assert_eq!(&seen, guard.record());
            assert_ne!(seen.process.pid, old.pid);
            assert_eq!(seen.phase, InstancePhase::Starting);
            assert!(seen.shutdown_ready.is_none());
        }
    }
    assert!(
        failures.is_empty(),
        "instance publication failed:\n{}",
        failures.join("\n")
    );
}

#[test]
fn ade_971_windows_instance_publications_with_ade_reader() {
    bounded(
        "ade_971_windows_instance_publications_with_ade_reader",
        || {
            let env = native("ade_971_windows_instance_publications_with_ade_reader");
            instance_publications_with_reader(&env, true);
        },
    );
}

#[test]
fn ade_971_windows_instance_publications_with_delete_denied() {
    bounded(
        "ade_971_windows_instance_publications_with_delete_denied",
        || {
            let env = native("ade_971_windows_instance_publications_with_delete_denied");
            instance_publications_with_reader(&env, false);
        },
    );
}

fn pipe_name(endpoint: &EndpointAddress) -> String {
    match endpoint {
        EndpointAddress::NamedPipe(name) => name.clone(),
        other => panic!("Windows serves a named pipe, not {other:?}"),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The other half of `ipc_bind_private` (2.3): the pipe's descriptor read back from the OS has
/// the user as owner and one entry, the user's, with read and write; no Everyone, no anonymous
/// logon, which the default descriptor would add.
#[test]
fn windows_pipe_descriptor() {
    bounded("windows_pipe_descriptor", || {
        let env = native("windows_pipe_descriptor");
        let guard = env.platform.lifetime.acquire_instance().expect("lock");
        let _listener = env.platform.ipc.bind(&guard).expect("bind");
        let name = wide(&pipe_name(&env.platform.ipc.address().expect("address")));
        // Opening the pipe connects to the listening instance; READ_CONTROL is enough to read its
        // descriptor. The listener drops this client once its handshake time runs out.
        // SAFETY: a NUL-terminated name; the handle is closed below.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                READ_CONTROL,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(
            handle,
            INVALID_HANDLE_VALUE,
            "{}",
            std::io::Error::last_os_error()
        );
        let read = acl::read(handle, SE_KERNEL_OBJECT);
        // SAFETY: the handle opened above.
        unsafe { CloseHandle(handle) };
        let ade_platform::UserId::Sid(user) = env.platform.processes.current_user() else {
            panic!("Windows names users by SID");
        };
        assert_eq!(read.owner, user, "{read:?}");
        assert_eq!(
            read.entries,
            [acl::Entry {
                kind: acl::ALLOWED,
                flags: 0,
                mask: FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                sid: user,
            }]
        );
    });
}

/// A client that connects and says nothing does not hold the listener: another client is
/// accepted at once, and the silent one is dropped with `HandshakeTimeout` after 2 s (2.4).
#[test]
fn windows_silent_client_does_not_block() {
    bounded("windows_silent_client_does_not_block", || {
        let env = native("windows_silent_client_does_not_block");
        let guard = env.platform.lifetime.acquire_instance().expect("lock");
        let mut listener = env.platform.ipc.bind(&guard).expect("bind");
        let name = pipe_name(&env.platform.ipc.address().expect("address"));
        runtime().block_on(async {
            let mut silent = ClientOptions::new().open(&name).expect("a silent client");
            let started = Instant::now();
            let (accepted, client) =
                tokio::join!(listener.accept(), env.platform.ipc.connect(WAIT));
            let mut accepted = accepted.expect("the second client is accepted");
            let mut client = client.expect("the second client connects");
            assert!(
                started.elapsed() < HANDSHAKE_BOUND,
                "accepted after {:?}",
                started.elapsed()
            );
            client.stream.write_all(b"ping").await.expect("write");
            let mut ping = [0u8; 4];
            accepted.stream.read_exact(&mut ping).await.expect("read");
            assert_eq!(&ping, b"ping");

            let rejected = tokio::time::timeout(HANDSHAKE_BOUND + SLACK, listener.accept())
                .await
                .expect("the silent client's handshake ends in time");
            assert!(
                matches!(
                    rejected,
                    Err(PlatformError::PeerRejected {
                        reason: PeerRejection::HandshakeTimeout
                    })
                ),
                "{:?}",
                rejected.err()
            );
            let mut byte = [0u8; 1];
            let gone = tokio::time::timeout(SLACK, silent.read(&mut byte))
                .await
                .expect("the silent client sees the pipe close");
            assert!(matches!(gone, Ok(0) | Err(_)), "{gone:?}");
        });
    });
}

/// The client opens the pipe at identification level (2.4 step 1): a server sees who the client
/// is but cannot act as the client. A test server of the same user reads the level from the
/// token it gets by impersonating.
#[test]
fn windows_client_identification_only() {
    bounded("windows_client_identification_only", || {
        let env = native("windows_client_identification_only");
        let name = pipe_name(&env.platform.ipc.address().expect("address"));
        runtime().block_on(async {
            let server = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&name)
                .expect("a test server");
            let serve = async {
                server.connect().await.expect("a client");
                let mut server = server;
                let mut preamble = [0u8; 4];
                server
                    .read_exact(&mut preamble)
                    .await
                    .expect("the preamble");
                assert_eq!(preamble, PREAMBLE);
                // Impersonation is per thread: no await between it and the revert.
                // SAFETY: a connected server end that has read data; the token is closed and the
                // thread reverted before the block ends.
                unsafe {
                    assert_ne!(
                        ImpersonateNamedPipeClient(server.as_raw_handle()),
                        0,
                        "{}",
                        GetLastError()
                    );
                    let mut token = std::ptr::null_mut();
                    let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
                    let open_error = GetLastError();
                    assert_ne!(RevertToSelf(), 0, "revert");
                    assert_ne!(opened, 0, "OpenThreadToken: {open_error}");
                    let mut level: SECURITY_IMPERSONATION_LEVEL = -1;
                    let mut len = 0u32;
                    let ok = GetTokenInformation(
                        token,
                        TokenImpersonationLevel,
                        (&mut level as *mut SECURITY_IMPERSONATION_LEVEL).cast(),
                        std::mem::size_of::<SECURITY_IMPERSONATION_LEVEL>() as u32,
                        &mut len,
                    );
                    let info_error = GetLastError();
                    CloseHandle(token);
                    assert_ne!(ok, 0, "GetTokenInformation: {info_error}");
                    level
                }
            };
            let (level, client) = tokio::join!(serve, env.platform.ipc.connect(WAIT));
            client.expect("the client accepts a server of its own user");
            assert_eq!(level, SecurityIdentification);
        });
    });
}

/// A platform whose core has a task, or may get one, under this run's own name.
struct Task {
    env: Env,
    task: String,
}

impl Task {
    fn new(name: &'static str) -> Task {
        let env = native(name);
        let task = format!("{WINDOWS_TEST_TASK_PREFIX}{}", suffix(&env));
        Task { env, task }
    }

    /// `schtasks` on this run's task: its output when it succeeded.
    fn schtasks(&self, verb: &str, args: &[&str]) -> Option<Vec<u8>> {
        assert!(self.task.starts_with(r"ADE\ade-core-test-"));
        let output = Command::new("schtasks.exe")
            .args([verb, "/tn", &self.task])
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output()
            .expect("run schtasks");
        output.status.success().then_some(output.stdout)
    }

    fn registered(&self) -> Option<RegisteredTask> {
        self.schtasks("/query", &["/xml"])
            .map(|output| RegisteredTask::read(&output))
    }

    /// What the task runs, as Task Scheduler itself has it. The answer comes as numbers, because
    /// the console's code page loses Cyrillic letters.
    fn command(&self) -> String {
        const ASK: &str = "$ErrorActionPreference = 'Stop'; \
            $service = New-Object -ComObject Schedule.Service; $service.Connect(); \
            $task = $service.GetFolder('\\').GetTask($env:ADE_LIFETIME_TASK); \
            $run = $task.Definition.Actions | ForEach-Object { $_.Path + ' ' + $_.Arguments }; \
            [int[]][char[]]($run -join '|')";
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", ASK])
            .env("ADE_LIFETIME_TASK", &self.task)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output()
            .expect("run Windows PowerShell");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "read the task: {errors}");
        let units: Vec<u16> = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .map(|unit| unit.parse().expect("a code unit"))
            .collect();
        String::from_utf16(&units).expect("the command is text")
    }

    /// The task starts `core` for this run's instance, and its source says the same.
    fn assert_starts(&self, core: &Path) {
        let Side::Native(config) = &self.env.side else {
            unreachable!("the rows here are native")
        };
        let root = config.root_override.as_ref().expect("a test root");
        let root = root.to_str().expect("a text path");
        let mut args = vec!["--service", "--root", root, "--suffix", suffix(&self.env)];
        if config.paths_override.is_some() {
            args.push("--test-paths");
        }
        let args: Vec<Vec<u16>> = args
            .iter()
            .map(|arg| arg.encode_utf16().collect())
            .collect();
        let args: Vec<&[u16]> = args.iter().map(Vec::as_slice).collect();
        let args = String::from_utf16(&win_cmdline::arguments(&args)).expect("text arguments");
        let core = core.to_str().expect("a text path");
        let core = core.strip_prefix(r"\\?\").unwrap_or(core);
        let task = self.registered().expect("the task");
        assert_eq!(task.source, Some(core_task::source(core, &args)));
        assert_eq!(self.command(), format!("{core} {args}"));
    }

    /// The fixture under a folder of its own, as an installed core.
    fn core_in(&self, folder: &str) -> PathBuf {
        let folder = self.env.dir.join(folder);
        std::fs::create_dir_all(&folder).expect("an install folder");
        let core = folder.join("ade core.exe");
        std::fs::copy(&self.env.fixture, &core).expect("copy the fixture");
        core
    }

    fn install(&self, core: &Path) {
        let installed = self.env.platform.lifetime.install(core).expect("install");
        assert_eq!(installed, Installed::Yes, "this user may register the task");
    }

    fn set_autostart(&self, enabled: bool) -> Autostart {
        let lifetime = &self.env.platform.lifetime;
        lifetime
            .set_autostart(enabled, IfCoreRunning::Keep)
            .expect("set start at login")
    }

    fn core_pid(&self) -> Option<u32> {
        let running = self.env.platform.lifetime.running().expect("running");
        running.map(|record| record.process.pid)
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        let lifetime = &self.env.platform.lifetime;
        let _ = lifetime.stop(Duration::ZERO);
        let _ = lifetime.uninstall();
        if self.schtasks("/query", &[]).is_some() {
            let _ = self.schtasks("/delete", &["/f"]);
        }
    }
}

fn suffix(env: &Env) -> &str {
    let Side::Native(config) = &env.side else {
        unreachable!("the rows here are native")
    };
    config.instance_suffix.as_deref().expect("a test suffix")
}

/// The stop event's name, which is also the session window's title.
fn stop_event(env: &Env) -> String {
    let UserId::Sid(user) = env.platform.processes.current_user() else {
        panic!("Windows names users by SID");
    };
    format!("{STOP_EVENT_PREFIX}{user}-{}", suffix(env))
}

fn in_a_job() -> bool {
    let mut inside = 0;
    // SAFETY: this process's pseudo handle, every job, and an output BOOL.
    assert_ne!(
        unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut inside) },
        0
    );
    inside != 0
}

macro_rules! task_rows {
    ($($name:ident),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                bounded(stringify!($name), || {
                    let task = Task::new(stringify!($name));
                    suite::lifetime::$name(&task.env);
                });
            }
        )+
    };
}

task_rows!(
    lifetime_install_uninstall,
    lifetime_start_idempotent,
    lifetime_core_log_bounded,
    autostart_toggle,
    autostart_off_keeps_core
);

/// The registered task as Windows keeps it: no time limit, no battery conditions, normal priority,
/// a login trigger only when asked for; and an update moves it without losing that choice.
#[test]
fn windows_task_follows_an_update() {
    bounded("windows_task_follows_an_update", || {
        let task = Task::new("windows_task_follows_an_update");
        let (old, new) = (task.core_in("Папка ядра 1"), task.core_in("Папка ядра 2"));
        task.install(&old);
        let xml = task.schtasks("/query", &["/xml"]).expect("the task");
        let kept: Vec<u8> = xml.into_iter().filter(|&byte| byte != 0).collect();
        let text = String::from_utf8_lossy(&kept);
        for setting in [
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<Priority>5</Priority>",
        ] {
            assert!(text.contains(setting), "{setting} in {text}");
        }
        task.assert_starts(&old);
        let first = task.registered().expect("the task");
        assert!(!first.login_trigger, "{first:?}");

        assert_eq!(task.set_autostart(true), Autostart::On);
        assert!(task.registered().expect("the task").at_login);
        task.install(&new);
        task.assert_starts(&new);
        let moved = task.registered().expect("the task");
        assert!(moved.at_login, "the update kept start at login");

        assert_eq!(task.set_autostart(false), Autostart::Off);
        task.install(&old);
        task.assert_starts(&old);
        assert_eq!(
            task.registered(),
            Some(first),
            "the update kept it off as well"
        );
    });
}

/// `start` with the wait for a bound endpoint. Which way it went depends on whether this machine
/// runs the tests in a job, so the line on stderr says it.
#[test]
fn windows_start_waits_for_the_endpoint() {
    bounded("windows_start_waits_for_the_endpoint", || {
        let task = Task::new("windows_start_waits_for_the_endpoint");
        task.install(&task.core_in("Ядро и пробел"));
        let lifetime = &task.env.platform.lifetime;
        let started = lifetime.start(StartWait::ServiceReady(WAIT));
        eprintln!("ADE-469 in a job: {}, started: {started:?}", in_a_job());
        let started = started.expect("start");
        let record = lifetime.running().expect("running").expect("a live core");
        assert_eq!(record.phase, InstancePhase::Serving);
        match started {
            Started::Detached { pid } => assert_eq!(pid, record.process.pid),
            other => assert!(in_a_job() && other == Started::ServiceManager, "{other:?}"),
        }
        let status = lifetime.status().expect("status");
        assert_eq!(status.pid, Some(record.process.pid));
        assert_eq!(status.supervisor, Supervisor::Detached);
        assert_eq!(status.installed, Installed::Yes);
        assert_eq!(lifetime.stop(WAIT).expect("stop"), Stopped::Graceful);
    });
}

const STARTER_ROOT: &str = "ADE_LIFETIME_STARTER_ROOT";
const STARTER_SUFFIX: &str = "ADE_LIFETIME_STARTER_SUFFIX";
const STARTER_CORE: &str = "ADE_LIFETIME_STARTER_CORE";

/// The platform of the test that started this process.
fn starter_platform(root: PathBuf) -> Platform {
    let suffix = std::env::var(STARTER_SUFFIX).expect("the suffix");
    ade_platform::native(PlatformConfig {
        paths_override: Some(ade_platform::fake::test_paths(&root, &suffix).expect("test paths")),
        root_override: Some(root),
        instance_suffix: Some(suffix),
        ..PlatformConfig::default()
    })
    .expect("native platform")
}

/// The starter's half of the next row: this test binary again, in a job that lets nothing out.
fn start_from_a_closed_job(root: PathBuf) {
    assert!(
        wait_until(WAIT, || root.join("in-the-job").exists()),
        "the test puts this process in its job"
    );
    let core = PathBuf::from(std::env::var_os(STARTER_CORE).expect("the core"));
    let platform = starter_platform(root);
    let lifetime = &platform.lifetime;
    assert_eq!(lifetime.install(&core).expect("install"), Installed::Yes);
    assert_eq!(
        lifetime.start(StartWait::No).expect("start"),
        Started::ServiceManager
    );
    assert!(matches!(
        lifetime.start(StartWait::No).expect("start again"),
        Started::AlreadyRunning { .. }
    ));
}

/// A core started by a process whose job forbids breakaway comes from the task, and lives on when
/// that job ends with everything in it; changing or deleting the task leaves it alone too.
#[test]
fn windows_core_outlives_the_job_that_started_it() {
    const NAME: &str = "windows_core_outlives_the_job_that_started_it";
    if let Some(root) = std::env::var_os(STARTER_ROOT) {
        return start_from_a_closed_job(root.into());
    }
    bounded(NAME, || {
        let task = Task::new(NAME);
        let Side::Native(config) = &task.env.side else {
            unreachable!()
        };
        let root = config.root_override.clone().expect("a test root");
        std::fs::create_dir_all(&root).expect("the test root");
        let core = task.core_in("Ядро в задании");

        // SAFETY: an unnamed job; the handle is checked and owned.
        let job = unsafe {
            let job = CreateJobObjectW(null(), null());
            assert!(!job.is_null(), "{}", std::io::Error::last_os_error());
            OwnedHandle::from_raw_handle(job)
        };
        // SAFETY: an all-zero limit structure is valid; only the one flag is set.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure and its size match the information class.
        let limited = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        assert_ne!(limited, 0, "{}", std::io::Error::last_os_error());

        let mut starter = Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--exact", NAME, "--nocapture"])
            .env(STARTER_ROOT, &root)
            .env(STARTER_SUFFIX, suffix(&task.env))
            .env(STARTER_CORE, &core)
            .stdin(Stdio::null())
            .spawn()
            .expect("start the starter");
        // SAFETY: both handles live through the call.
        let assigned =
            unsafe { AssignProcessToJobObject(job.as_raw_handle(), starter.as_raw_handle()) };
        let assign_error = std::io::Error::last_os_error();
        std::fs::write(root.join("in-the-job"), b"").expect("tell the starter");
        let mut status = None;
        let ended = wait_until(Duration::from_secs(60), || {
            status = starter.try_wait().expect("wait for the starter");
            status.is_some()
        });
        drop(job);
        let _ = starter.wait();
        assert_ne!(assigned, 0, "{assign_error}");
        assert!(ended, "the starter ended in time");
        assert!(status.is_some_and(|status| status.success()), "{status:?}");

        let pid = task.core_pid().expect("the core outlives the job");
        task.install(&core);
        assert_eq!(task.set_autostart(true), Autostart::On);
        assert_eq!(task.set_autostart(false), Autostart::Off);
        task.install(&task.core_in("Ядро после обновления"));
        assert_eq!(task.core_pid(), Some(pid), "changing the task leaves it");
        let lifetime = &task.env.platform.lifetime;
        // Seen just before, so that the empty answer after it means the task is gone.
        assert!(task.registered().is_some(), "the task is there");
        lifetime.uninstall().expect("uninstall");
        assert_eq!(task.registered(), None, "uninstall deleted the task");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(task.core_pid(), Some(pid), "deleting the task leaves it");
        assert_eq!(lifetime.stop(WAIT).expect("stop"), Stopped::Graceful);
    });
}

/// The core's half of the next row: this test binary again, as a core whose shutdown lasts until
/// the test lets it end.
fn drain_until_told(root: PathBuf) {
    let platform = starter_platform(root.clone());
    let guard = platform.lifetime.acquire_instance().expect("lock");
    runtime().block_on(async {
        tokio::time::timeout(WAIT, platform.lifetime.stop_requested())
            .await
            .expect("a stop request")
    });
    std::fs::write(root.join("draining"), b"").expect("tell the test");
    assert!(
        wait_until(WAIT, || root.join("drained").exists()),
        "the test ends the drain"
    );
    drop(guard);
}

/// A second `stop()`, from another window, during a slow shutdown waits for it like the first.
#[test]
fn windows_second_stop_waits_for_the_drain() {
    const NAME: &str = "windows_second_stop_waits_for_the_drain";
    if let Some(root) = std::env::var_os(STARTER_ROOT) {
        return drain_until_told(root.into());
    }
    bounded(NAME, || {
        let env = native(NAME);
        let Side::Native(config) = &env.side else {
            unreachable!()
        };
        let root = config.root_override.clone().expect("a test root");
        std::fs::create_dir_all(&root).expect("the test root");
        let mut core = Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--exact", NAME, "--nocapture"])
            .env(STARTER_ROOT, &root)
            .env(STARTER_SUFFIX, suffix(&env))
            .stdin(Stdio::null())
            .spawn()
            .expect("start the core");
        let lifetime = &env.platform.lifetime;
        let live = wait_until(WAIT, || matches!(lifetime.running(), Ok(Some(_))));
        let (draining, returned_early, first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| lifetime.stop(WAIT));
            let draining = wait_until(WAIT, || root.join("draining").exists());
            let second = scope.spawn(|| lifetime.stop(WAIT));
            // Long enough for a second stop that does not wait to have ended the core.
            std::thread::sleep(Duration::from_secs(1));
            let returned_early = second.is_finished();
            std::fs::write(root.join("drained"), b"").expect("end the drain");
            (draining, returned_early, first.join(), second.join())
        });
        let status = core.wait().expect("the core's end");
        assert!(live && draining, "live: {live}, draining: {draining}");
        assert!(!returned_early, "the second stop waits for the drain");
        let stopped = [first, second].map(|stop| stop.expect("no panic").expect("stop"));
        assert_eq!(stopped, [Stopped::Graceful, Stopped::Graceful]);
        assert!(status.success(), "the core ended by itself: {status}");
    });
}

/// The two messages Windows sends every top-level window when the user signs out. A cancelled end
/// leaves the core running.
#[test]
fn windows_session_end_stops_the_core() {
    bounded("windows_session_end_stops_the_core", || {
        let env = native("windows_session_end_stops_the_core");
        let CoreStart::Serving(core) = env.start_core(false, None) else {
            panic!("the core was refused");
        };
        let title = wide(&stop_event(&env));
        // SAFETY: a NUL-terminated title.
        let window = unsafe { FindWindowW(null(), title.as_ptr()) };
        assert!(!window.is_null(), "the core has its session window");
        let ask = |message: u32, wparam: usize| {
            let mut answer = 0usize;
            // SAFETY: the window found above and an output value.
            let sent = unsafe {
                SendMessageTimeoutW(
                    window,
                    message,
                    wparam,
                    0,
                    SMTO_ABORTIFHUNG,
                    5_000,
                    &mut answer,
                )
            };
            assert_ne!(sent, 0, "{}", std::io::Error::last_os_error());
            answer
        };
        assert_eq!(ask(WM_QUERYENDSESSION, 0), 1, "the core agrees to the end");
        assert_eq!(ask(WM_ENDSESSION, 0), 0);
        assert!(
            !env.core_exited(&core, Duration::from_millis(500)),
            "a cancelled end stops nothing"
        );
        // SAFETY: as above; this call does not wait for the core to handle the message.
        assert_ne!(
            unsafe { SendNotifyMessageW(window, WM_ENDSESSION, 1, 0) },
            0
        );
        assert!(env.core_exited(&core, WAIT));
        let heard = std::fs::read_dir(&env.dir)
            .expect("the scratch directory")
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|e| e == "marker"))
            .flat_map(|entry| suite::harness::markers(&entry.path()))
            .collect::<Vec<_>>();
        for line in ["stop-requested SessionEnding", "stopping", "exit 0"] {
            assert!(heard.iter().any(|mark| mark == line), "{line}: {heard:?}");
        }
    });
}

/// The stop event belongs to the user and lets nobody else in (3.3).
#[test]
fn windows_stop_event_descriptor() {
    bounded("windows_stop_event_descriptor", || {
        let env = native("windows_stop_event_descriptor");
        let _guard = env.platform.lifetime.acquire_instance().expect("lock");
        let name = wide(&stop_event(&env));
        // SAFETY: a NUL-terminated name; the handle is checked and owned.
        let event = unsafe {
            let event = OpenEventW(READ_CONTROL, 0, name.as_ptr());
            assert!(!event.is_null(), "{}", std::io::Error::last_os_error());
            OwnedHandle::from_raw_handle(event)
        };
        let read = acl::read(event.as_raw_handle(), SE_KERNEL_OBJECT);
        let UserId::Sid(user) = env.platform.processes.current_user() else {
            panic!("Windows names users by SID");
        };
        assert_eq!(read.owner, user, "{read:?}");
        assert_eq!(
            read.entries,
            [acl::Entry {
                kind: acl::ALLOWED,
                flags: 0,
                mask: EVENT_ALL_ACCESS,
                sid: user,
            }]
        );
    });
}
