//! Core lifetime rows of 9.3 (contract 3).

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::{Duration, Instant, SystemTime};

use ade_platform::{
    Autostart, CORE_LOG_LIMIT, IfCoreRunning, Installed, InstancePhase, STOP_EXTRA, StartWait,
    Started, Stopped,
};

use super::harness::{CoreStart, Env, SLACK, TestCore, WAIT, runtime, wait_until};

fn serving(start: CoreStart) -> TestCore {
    match start {
        CoreStart::Serving(core) => core,
        CoreStart::Refused { code, line } => panic!("the core was refused: {code} {line}"),
    }
}

pub fn instance_second_refused(env: &Env) {
    let first = serving(env.start_core(false, None));
    let endpoint = env.platform.ipc.address().expect("address");
    match env.start_core(false, None) {
        CoreStart::Refused { code, line } => {
            assert_eq!(code, 3);
            let json: serde_json::Value = serde_json::from_str(&line).expect("one JSON line");
            assert_eq!(json["error"], "already_running", "{line}");
            assert_eq!(json["pid"], serde_json::json!(first.pid), "{line}");
            // core-ipc.md 2.1: the socket path or the pipe name as a plain string.
            let raw = match &endpoint {
                ade_platform::EndpointAddress::UnixSocket(path) => {
                    path.to_str().expect("a UTF-8 socket path").to_owned()
                }
                ade_platform::EndpointAddress::NamedPipe(name) => name.clone(),
            };
            assert_eq!(json["endpoint"], serde_json::Value::String(raw), "{line}");
        }
        CoreStart::Serving(_) => panic!("a second core started"),
    }
    let record = env
        .platform
        .lifetime
        .running()
        .expect("running")
        .expect("the first core");
    assert_eq!(record.process.pid, first.pid, "the record is untouched");
    let rt = runtime();
    assert!(
        rt.block_on(env.platform.ipc.connect(WAIT)).is_ok(),
        "the endpoint still serves"
    );
    env.kill_core(&first);
}

pub fn instance_released_on_kill(env: &Env) {
    let core = serving(env.start_core(false, None));
    env.kill_core(&core);
    assert!(env.core_exited(&core, WAIT));
    let restarted = env.restart();
    let deadline = Instant::now() + ade_platform::START_BOUND;
    loop {
        match restarted.lifetime.acquire_instance() {
            Ok(_guard) => break,
            Err(e) if Instant::now() < deadline => {
                assert_eq!(e.code(), "already_running");
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("the lock was not released: {e}"),
        }
    }
}

pub fn instance_record(env: &Env) {
    let guard = env.platform.lifetime.acquire_instance().expect("lock");
    let me = env.platform.processes.current().expect("current");
    assert_eq!(guard.record().phase, InstancePhase::Starting);
    assert_eq!(guard.record().process, me);
    assert_eq!(
        guard.record().endpoint,
        env.platform.ipc.address().expect("address")
    );
    let reader = env.restart();
    let seen = reader
        .lifetime
        .running()
        .expect("running")
        .expect("a live core");
    assert_eq!(seen.phase, InstancePhase::Starting);
    let _listener = env.platform.ipc.bind(&guard).expect("bind");
    guard.set_phase(InstancePhase::Serving).expect("serving");
    assert_eq!(guard.record().phase, InstancePhase::Serving);
    let seen = reader
        .lifetime
        .running()
        .expect("running")
        .expect("a live core");
    assert_eq!(seen.phase, InstancePhase::Serving);
    assert_eq!(seen.process, me);
    drop(_listener);
    drop(guard);

    let core = serving(env.start_core(false, None));
    let seen = reader
        .lifetime
        .running()
        .expect("running")
        .expect("a live core");
    assert_eq!(seen.process.pid, core.pid);
    env.kill_core(&core);
    assert!(env.core_exited(&core, WAIT));
    assert!(
        wait_until(WAIT, || reader
            .lifetime
            .running()
            .expect("running")
            .is_none()),
        "a stale record reads as no core"
    );
    // No reader took the lock: a new core starts.
    let next = serving(env.start_core(false, None));
    env.kill_core(&next);
}

pub fn lifetime_stop_request(env: &Env) {
    let core = serving(env.start_core(false, None));
    let stopped = env
        .platform
        .lifetime
        .stop(Duration::from_secs(10))
        .expect("stop");
    assert_eq!(stopped, Stopped::Graceful);
    assert!(env.core_exited(&core, WAIT));
}

pub fn lifetime_install_uninstall(env: &Env) {
    let installed = env
        .platform
        .lifetime
        .install(&env.fixture)
        .expect("install");
    assert!(matches!(installed, Installed::Yes | Installed::NotNeeded));
    assert_eq!(
        env.platform
            .lifetime
            .install(&env.fixture)
            .expect("idempotent"),
        installed
    );
    assert_eq!(
        env.platform.lifetime.autostart().expect("autostart"),
        Autostart::Off
    );
    let status = env.platform.lifetime.status().expect("status");
    assert_eq!(status.installed, installed);
    env.platform.lifetime.uninstall().expect("uninstall");
    if installed == Installed::Yes {
        assert_eq!(
            env.platform.lifetime.status().expect("status").installed,
            Installed::No
        );
    }
}

pub fn lifetime_start_idempotent(env: &Env) {
    env.platform
        .lifetime
        .install(&env.fixture)
        .expect("install");
    let first = env.platform.lifetime.start(StartWait::No).expect("start");
    assert!(
        !matches!(first, Started::AlreadyRunning { .. }),
        "{first:?}"
    );
    let record = wait_until(
        WAIT,
        || matches!(env.platform.lifetime.running(), Ok(Some(r)) if r.phase == InstancePhase::Serving),
    );
    assert!(record, "the started core serves");
    match env
        .platform
        .lifetime
        .start(StartWait::No)
        .expect("start again")
    {
        Started::AlreadyRunning { record } => {
            let running = env
                .platform
                .lifetime
                .running()
                .expect("running")
                .expect("live");
            assert_eq!(record.process, running.process, "one core");
        }
        other => panic!("a second core: {other:?}"),
    }
    assert_eq!(
        env.platform
            .lifetime
            .stop(Duration::from_secs(10))
            .expect("stop"),
        Stopped::Graceful
    );

    // A lock held by a core that binds 2 s later: AlreadyRunning with its record.
    let late = serving(env.start_core(false, Some(Duration::from_secs(2))));
    match env.platform.lifetime.start(StartWait::No).expect("start") {
        Started::AlreadyRunning { record } => assert_eq!(record.process.pid, late.pid),
        other => panic!("a second core: {other:?}"),
    }
    env.kill_core(&late);
    env.platform.lifetime.uninstall().expect("uninstall");
}

/// What a start leaves of the `core.log` it gives the core (logging.md 2.5). The fixture core writes
/// nothing there. For native platforms only: the fakes have no log. The file is read through a
/// handle from before the start, which would show the old file if a new one took its place.
pub fn lifetime_core_log_bounded(env: &Env) {
    fn read(log: &mut File) -> Vec<u8> {
        let mut bytes = Vec::new();
        log.rewind().expect("rewind the log");
        log.read_to_end(&mut bytes).expect("read the log");
        bytes
    }
    let paths = &env.platform.paths;
    let lifetime = &env.platform.lifetime;
    let path = paths.dirs().logs.join("core.log");
    lifetime.install(&env.fixture).expect("install");
    let start = || {
        let started = lifetime.start(StartWait::ServiceReady(WAIT));
        let stopped = lifetime.stop(Duration::from_secs(10));
        started.expect("start");
        assert_eq!(stopped.expect("stop"), Stopped::Graceful);
    };

    assert!(!path.exists());
    start();
    let mut log = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .expect("the first start makes the log");
    assert_eq!(log.metadata().expect("the log").len(), 0);

    const LINE: usize = 64;
    let limit = usize::try_from(CORE_LOG_LIMIT).expect("a limit that fits memory");
    let mut old = Vec::with_capacity(limit + LINE);
    for number in 0..limit / LINE {
        writeln!(old, "{number:063}").expect("a line of 64 bytes");
    }
    assert_eq!(old.len(), limit);
    log.write_all(&old).expect("fill the log to its limit");
    log.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .expect("date the log");
    let before = log.metadata().expect("the log");
    start();
    let after = log.metadata().expect("the log");
    assert!(read(&mut log) == old, "a log at its limit changed");
    assert_eq!(
        after.modified().expect("a time"),
        before.modified().expect("a time"),
        "a log at its limit was written"
    );

    old.extend_from_slice(b"the newest line\n");
    log.seek(SeekFrom::End(0)).expect("the end of the log");
    log.write_all(b"the newest line\n").expect("pass the limit");
    start();
    let kept = read(&mut log);
    let half = limit / 2;
    assert!(
        kept.len() <= half && kept.len() + LINE > half,
        "{} bytes stay of {}",
        kept.len(),
        old.len()
    );
    let gone = old.len() - kept.len();
    assert!(old[gone..] == kept, "other lines than the newest stay");
    assert_eq!(old[gone - 1], b'\n', "the log begins inside a line");
    assert_eq!(
        log.metadata().expect("the log").permissions(),
        before.permissions()
    );
    lifetime.uninstall().expect("uninstall");
}

pub fn lifetime_stop_graceful_then_forced(env: &Env) {
    let polite = serving(env.start_core(false, None));
    assert_eq!(
        env.platform
            .lifetime
            .stop(Duration::from_secs(10))
            .expect("stop"),
        Stopped::Graceful
    );
    assert!(env.core_exited(&polite, WAIT));
    let stubborn = serving(env.start_core(true, None));
    assert_eq!(
        env.platform
            .lifetime
            .stop(Duration::from_secs(2))
            .expect("stop"),
        Stopped::Forced
    );
    assert!(env.core_exited(&stubborn, WAIT));
    assert_eq!(
        env.platform
            .lifetime
            .stop(Duration::from_secs(2))
            .expect("stop"),
        Stopped::NotRunning
    );
}

pub fn lifetime_stop_budget(env: &Env) {
    let core = serving(env.start_core(true, None));
    let budget = Duration::from_secs(5);
    let started = Instant::now();
    assert_eq!(
        env.platform.lifetime.stop(budget).expect("stop"),
        Stopped::Forced
    );
    let took = started.elapsed();
    assert!(
        took >= budget && took <= budget + STOP_EXTRA + SLACK,
        "{took:?}"
    );
    assert!(env.core_exited(&core, WAIT));
}

pub fn lifetime_stop_wrong_identity(env: &Env) {
    let core = serving(env.start_core(false, None));
    env.kill_core(&core);
    assert!(env.core_exited(&core, WAIT));
    let other = env.reuse_pid(core.pid);
    assert_eq!(
        env.platform
            .lifetime
            .stop(Duration::from_secs(2))
            .expect("stop"),
        Stopped::NotRunning
    );
    if let (Some(other), Some(handle)) = (other, env.fake_handle()) {
        assert!(
            handle.identity_of(other.pid).is_some(),
            "the process that took the pid lives on"
        );
    }
}

pub fn lifetime_stop_and_hold(env: &Env) {
    let core = serving(env.start_core(false, None));
    let guard = env
        .platform
        .lifetime
        .stop_and_hold(Duration::from_secs(10))
        .expect("stop and hold");
    assert!(env.core_exited(&core, WAIT));
    match env.start_core(false, None) {
        CoreStart::Refused { code, .. } => assert_eq!(code, 3),
        CoreStart::Serving(_) => panic!("a core started while the guard lives"),
    }
    drop(guard);
    let next = serving(env.start_core(false, None));
    env.kill_core(&next);
}

pub fn autostart_toggle(env: &Env) {
    env.platform
        .lifetime
        .install(&env.fixture)
        .expect("install");
    match env
        .platform
        .lifetime
        .set_autostart(true, IfCoreRunning::Keep)
    {
        Ok(state) => {
            assert!(
                matches!(state, Autostart::On | Autostart::NeedsUserApproval),
                "{state:?}"
            );
            assert_eq!(env.platform.lifetime.autostart().expect("autostart"), state);
            assert_eq!(
                env.platform
                    .lifetime
                    .set_autostart(false, IfCoreRunning::Keep)
                    .expect("off"),
                Autostart::Off
            );
            assert_eq!(
                env.platform.lifetime.autostart().expect("autostart"),
                Autostart::Off
            );
        }
        Err(e) => assert_eq!(e.code(), "unsupported", "{e}"),
    }
    env.platform.lifetime.uninstall().expect("uninstall");
}

pub fn autostart_off_keeps_core(env: &Env) {
    env.platform
        .lifetime
        .install(&env.fixture)
        .expect("install");
    if env
        .platform
        .lifetime
        .set_autostart(true, IfCoreRunning::Keep)
        .is_err()
    {
        env.platform.lifetime.uninstall().expect("uninstall");
        return;
    }
    let core = serving(env.start_core(false, None));
    match env
        .platform
        .lifetime
        .set_autostart(false, IfCoreRunning::Keep)
    {
        Ok(state) => assert_eq!(state, Autostart::Off),
        Err(e) => {
            assert_eq!(e.code(), "autostart_would_stop_core", "{e}");
            assert_ne!(
                env.platform.lifetime.autostart().expect("autostart"),
                Autostart::Off
            );
        }
    }
    assert!(
        !env.core_exited(&core, Duration::from_millis(500)),
        "the core keeps running"
    );
    env.kill_core(&core);
    env.platform.lifetime.uninstall().expect("uninstall");
}
