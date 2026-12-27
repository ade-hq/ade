//! ADE-1015 diagnostic on the probe branch only.
use std::{
    backtrace::Backtrace,
    ffi::OsString,
    path::Path,
    sync::{Condvar, LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Trace,
    Force,
}

static MODE: LazyLock<Mode> = LazyLock::new(|| match std::env::var("ADE_1015_PROBE").as_deref() {
    Ok("trace") => Mode::Trace,
    Ok("force") => Mode::Force,
    _ => Mode::Off,
});

#[derive(Default)]
struct State {
    armed: bool,
    parked: bool,
    closed: bool,
    submit_git: bool,
    first_command: bool,
    git_ready: bool,
    release: bool,
    poll_done: bool,
    next_call: usize,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
static CHANGE: Condvar = Condvar::new();
const BOUND: Duration = Duration::from_secs(15);

pub(super) struct Probe;

impl Probe {
    pub(super) fn before_close(&self) {
        if *MODE != Mode::Force {
            return;
        }
        STATE.lock().unwrap().armed = true;
        assert!(wait_for(|state| state.parked), "ADE-1015 poll never parked");
    }

    pub(super) fn closed(&self) {
        if *MODE == Mode::Off {
            return;
        }
        let mut state = STATE.lock().unwrap();
        state.closed = true;
        eprintln!("ADE-1015 close committed at={}", time());
        if *MODE == Mode::Force && cfg!(windows) {
            state.submit_git = true;
            CHANGE.notify_all();
            drop(state);
            assert!(
                wait_for(|state| state.git_ready || state.poll_done),
                "ADE-1015 released poll did not answer"
            );
        }
    }

    pub(super) fn sampled_count(&self, count: usize) {
        if *MODE == Mode::Off {
            return;
        }
        eprintln!("ADE-1015 closed read sampled count={count} at={}", time());
        if *MODE == Mode::Force && cfg!(target_os = "linux") {
            STATE.lock().unwrap().submit_git = true;
            CHANGE.notify_all();
            assert!(
                wait_for(|state| state.git_ready || state.poll_done),
                "ADE-1015 released poll did not answer"
            );
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        if *MODE != Mode::Force {
            return;
        }
        let mut state = STATE.lock().unwrap();
        state.release = true;
        CHANGE.notify_all();
        if state.parked {
            drop(state);
            if !wait_for(|state| state.poll_done) {
                eprintln!("ADE-1015 poll did not finish during probe cleanup");
            }
        }
    }
}

pub(super) fn poll_allowed() -> bool {
    if *MODE != Mode::Force {
        return true;
    }
    let state = STATE.lock().unwrap();
    state.armed && !state.parked && !state.release
}

pub(super) fn before_git(background: bool, project: &str, head: &str) {
    if *MODE != Mode::Force || !background {
        return;
    }
    let mut state = STATE.lock().unwrap();
    state.parked = true;
    eprintln!(
        "ADE-1015 poll selected open head project={project} head={head} at={}",
        time()
    );
    CHANGE.notify_all();
    drop(state);
    assert!(
        wait_for(|state| state.submit_git || state.release),
        "ADE-1015 close did not release the selected poll"
    );
}

pub(super) fn poll_finished() {
    if *MODE == Mode::Force {
        eprintln!("ADE-1015 selected poll finished");
        STATE.lock().unwrap().poll_done = true;
        CHANGE.notify_all();
    }
}

fn wait_for(predicate: impl Fn(&State) -> bool) -> bool {
    let (state, _) = CHANGE
        .wait_timeout_while(STATE.lock().unwrap(), BOUND, |state| !predicate(state))
        .unwrap();
    predicate(&state)
}

fn time() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros()
}

pub(crate) struct GitCall(Option<usize>);

impl GitCall {
    pub(crate) fn start(cwd: &Path, args: &[OsString]) -> Self {
        if *MODE == Mode::Off {
            return Self(None);
        }
        let mut state = STATE.lock().unwrap();
        if !state.closed {
            return Self(None);
        }
        state.next_call += 1;
        let id = state.next_call;
        drop(state);
        eprintln!(
            "ADE-1015 git start id={id} at={} cwd={cwd:?} args={args:?}\n{}",
            time(),
            Backtrace::force_capture()
        );
        Self(Some(id))
    }
}

impl Drop for GitCall {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            eprintln!("ADE-1015 git end id={id} at={}", time());
        }
    }
}

pub(super) fn first_poll_command(args: &[String]) -> bool {
    if *MODE != Mode::Force
        || !args.ends_with(&[
            "rev-parse".to_owned(),
            "--path-format=absolute".to_owned(),
            "--show-toplevel".to_owned(),
        ])
    {
        return false;
    }
    let mut state = STATE.lock().unwrap();
    if !state.parked || !state.closed || state.first_command {
        return false;
    }
    state.first_command = true;
    true
}

pub(super) fn hold_first_command() {
    STATE.lock().unwrap().git_ready = true;
    CHANGE.notify_all();
    assert!(
        wait_for(|state| state.release),
        "ADE-1015 case did not release its Git child"
    );
}

#[cfg(windows)]
pub(super) fn hold_live_git(
    ctx: &ade_platform::fake::ProcCtx,
    args: &[String],
    cwd: &Path,
    config: &Path,
) {
    use std::{
        io::{BufRead, BufReader, Read},
        process::{Command, Stdio},
    };

    // Stop draining Git's trace pipe after its start event. Git stays in its original cwd
    // while writing the trace parameters. The test's unwind releases and drains the pipe.
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TRACE2_EVENT", "2")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
        .env("ADE_1015_TRACE_PADDING", "x".repeat(16 * 1024))
        .env("GIT_TRACE2_ENV_VARS", "ADE_1015_TRACE_PADDING");

    let mut child = command.spawn().expect("ADE-1015 spawn real Git");
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(
            stderr.read_line(&mut line).unwrap(),
            0,
            "ADE-1015 Git ended without a trace start"
        );
        if line.contains("\"event\":\"start\"") {
            break;
        }
    }
    assert!(
        child.try_wait().unwrap().is_none(),
        "ADE-1015 Git left before the rename"
    );
    eprintln!(
        "ADE-1015 real git live pid={} at={} cwd={cwd:?} args={args:?}",
        child.id(),
        time()
    );
    hold_first_command();

    std::io::copy(&mut stderr, &mut std::io::sink()).unwrap();
    let mut stdout = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    let status = child.wait().unwrap();
    eprintln!(
        "ADE-1015 real git exit pid={} at={} status={status}",
        child.id(),
        time()
    );
    ctx.write_out(&stdout).unwrap();
    ctx.exit(u32::try_from(status.code().unwrap_or(128)).unwrap());
}
