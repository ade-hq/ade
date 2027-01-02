//! Process-tree and supervisor rows of 9.3 (contract 1.5, 1.5.1, 1.5.2, 1.6).

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use ade_platform::{
    BootId, Containment, ExitStatus, KillOutcome, PipedStdio, ProcessTree, RecordedTree, Signal,
    UnitState,
};

#[cfg(not(windows))]
use super::harness::describe_members;
use super::harness::{Env, SLACK, WAIT, marker_pid, wait_marker, wait_until};

const ALL: PipedStdio = PipedStdio {
    stdin: true,
    stdout: true,
    stderr: true,
};
const STDIN_ONLY: PipedStdio = PipedStdio {
    stdin: true,
    stdout: false,
    stderr: false,
};

fn arg(path: &std::path::Path) -> String {
    path.display().to_string()
}

fn grandchild(marker: &std::path::Path) -> u32 {
    marker_pid(&wait_marker(marker, WAIT, |l| l.starts_with("grandchild ")).expect("grandchild"))
}

fn session_mode(tree: &dyn ProcessTree) -> bool {
    matches!(tree.containment(), Containment::Session { .. })
}

/// How long a test asks `unit()` again while it answers `NoneFound`. A macOS proof with a step past
/// its bound leaves `NoneFound` (platform.md 1.5.1), so on a loaded machine one such answer is no
/// fault; an answer still `NoneFound` at this deadline is.
pub const SLOW_PROOF_DEADLINE: Duration = WAIT;

/// Asks `unit()` again while it answers `NoneFound`, until `SLOW_PROOF_DEADLINE`. Any other answer
/// returns at once, so a wrong one fails the caller's assertion without waiting; at the deadline
/// the answer is `NoneFound`.
pub fn unit_past_none_found(tree: &dyn ProcessTree) -> UnitState {
    let mut unit = UnitState::NoneFound;
    wait_until(SLOW_PROOF_DEADLINE, || {
        unit = tree.unit().expect("unit");
        unit != UnitState::NoneFound
    });
    unit
}

/// The answer a stop or a close reported, unless it reported `NoneFound`: a slow proof may answer
/// so, and only `unit()` after it, asked by `unit_past_none_found`, tells that from a wrong answer.
pub fn reported_or_unit_after(reported: &UnitState, tree: &dyn ProcessTree) -> UnitState {
    if *reported == UnitState::NoneFound {
        unit_past_none_found(tree)
    } else {
        reported.clone()
    }
}

fn killed(env: &Env) -> ExitStatus {
    if env.windows {
        ExitStatus::WindowsCode { code: 1 }
    } else {
        ExitStatus::UnixSignal {
            signal: 9,
            name: Some("SIGKILL".to_owned()),
            core_dumped: false,
        }
    }
}

pub fn tree_identity_matches_os(env: &Env) {
    let marker = env.marker("m");
    let child = env.spawn_piped(&["--marker", &arg(&marker)], STDIN_ONLY);
    let entry = wait_marker(&marker, WAIT, |l| l.starts_with("entry ")).expect("entry");
    let identity = child.tree.identity().clone();
    assert_eq!(identity.pid, marker_pid(&entry));
    assert!(
        env.containment_ok(child.tree.containment()),
        "{:?}",
        child.tree.containment()
    );
    let record = child.tree.record().expect("record");
    let json = serde_json::to_string(&record).expect("serialize");
    let back: RecordedTree = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, record);
    // Read back from the OS: the restarted view finds the root by its exact identity.
    let survivors = env
        .restart()
        .processes
        .find_survivors(&[record])
        .expect("survivors");
    assert!(
        survivors[0].exact.iter().any(|s| *s.identity() == identity),
        "{survivors:?}"
    );
}

pub fn tree_members_include_grandchild(env: &Env) {
    let marker = env.marker("m");
    let child = env.spawn_piped(&["--grandchild", "--marker", &arg(&marker)], STDIN_ONLY);
    let pid = grandchild(&marker);
    let members = child.tree.members().expect("members");
    assert!(
        members.processes.iter().any(|p| p.pid == pid),
        "{members:?}"
    );
    assert!(
        members
            .processes
            .iter()
            .any(|p| p.pid == child.tree.identity().pid)
    );
}

pub fn tree_unit_after_root_exit(env: &Env) {
    let marker = env.marker("m");
    let child = env.spawn_piped(
        &["--grandchild", "--exit", "0", "--marker", &arg(&marker)],
        STDIN_ONLY,
    );
    grandchild(&marker);
    assert!(
        child.tree.wait(WAIT).expect("wait").is_some(),
        "the root exits"
    );
    let unit = child.tree.unit().expect("unit");
    assert!(
        matches!(unit, UnitState::Live { .. } | UnitState::Found { .. }),
        "{unit:?}"
    );
}

pub fn tree_normal_end_session(env: &Env) {
    let child = env.spawn_piped(&["--exit", "0"], STDIN_ONLY);
    assert!(child.tree.wait(WAIT).expect("wait").is_some());
    let root_exited = Instant::now();
    // A macOS proof that did not finish in time leaves `NoneFound`, so the test asks again (1.5.1);
    // the fake answers `NoneFound` on every host.
    let unit = if cfg!(target_os = "macos") && !env.is_fake() {
        unit_past_none_found(child.tree.as_ref())
    } else {
        child.tree.unit().expect("unit")
    };
    // macOS proves the session empty, never the unit (1.5.1, Mac-3); Linux session mode cannot.
    let proves = !session_mode(child.tree.as_ref());
    if proves {
        assert_eq!(
            unit,
            UnitState::Empty,
            "root {:?}, exit {:?}, unit read {:?}, {}",
            child.tree.identity(),
            child.tree.try_wait(),
            root_exited.elapsed(),
            describe_normal_end(child.tree.as_ref())
        );
    } else if cfg!(target_os = "macos") && !env.is_fake() {
        assert_eq!(
            unit,
            UnitState::SessionEmpty,
            "root {:?}, exit {:?}, unit read {:?}",
            child.tree.identity(),
            child.tree.try_wait(),
            root_exited.elapsed()
        );
    } else {
        assert_eq!(
            unit,
            UnitState::NoneFound,
            "Linux session mode never proves Empty"
        );
    }
    assert_eq!(unit.proves_empty(), proves);
}

fn describe_normal_end(tree: &dyn ProcessTree) -> String {
    #[cfg(windows)]
    {
        windows_normal_end_details(tree)
    }
    #[cfg(not(windows))]
    {
        describe_members(tree)
    }
}

#[cfg(windows)]
fn windows_normal_end_details(tree: &dyn ProcessTree) -> String {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let Ok(members) = tree.members() else {
        return "could not read members for Windows diagnostics".into();
    };
    let observed = Instant::now();
    // SAFETY: a process-only snapshot takes no target process handle.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return format!(
            "process snapshot failed: {}",
            std::io::Error::last_os_error()
        );
    }
    // SAFETY: the successful snapshot returned an owned handle and the entry is an output buffer.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    let mut details = Vec::new();
    while found != 0 {
        if let Some(member) = members
            .processes
            .iter()
            .find(|p| p.pid == entry.th32ProcessID)
        {
            let name_end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..name_end]);
            let parent = entry.th32ParentProcessID;
            let query = windows_member_details(member, tree.identity(), observed);
            details.push(format!(
                "pid {}, snapshot image {name}, parent {parent}, {query}",
                member.pid
            ));
        }
        // SAFETY: the snapshot is still owned and the entry is initialized with its size.
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    format!(
        "members (complete: {}): {:?}, Windows snapshot matches: {details:?}",
        members.complete, members.processes
    )
}

#[cfg(windows)]
fn windows_member_details(
    member: &ade_platform::ProcessIdentity,
    root: &ade_platform::ProcessIdentity,
    observed: Instant,
) -> String {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};

    use windows_sys::Win32::Foundation::{FILETIME, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_NAME_NATIVE, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
        WaitForSingleObject,
    };

    // SAFETY: OpenProcess returns a new handle or null. No process memory read is needed.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            member.pid,
        )
    };
    if handle.is_null() {
        return format!("open failed: {}", std::io::Error::last_os_error());
    }
    // SAFETY: the caller owns the handle returned by OpenProcess.
    let _process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the handle has limited query access and all four outputs are writable.
    if unsafe { GetProcessTimes(handle, created, exited, kernel, user) } == 0 {
        return format!(
            "creation time query failed: {}",
            std::io::Error::last_os_error()
        );
    }
    let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    if member.started.parse() != Ok(created) {
        return format!("pid now has a different creation time: {created}");
    }
    let delta = root
        .started
        .parse::<u64>()
        .ok()
        .map(|root| (i128::from(created) - i128::from(root)) * 100);
    let read_image = |flags| {
        let mut buffer = vec![0u16; 32_768];
        let mut len = buffer.len() as u32;
        // SAFETY: the handle has limited query access and the buffer holds len units.
        if unsafe { QueryFullProcessImageNameW(handle, flags, buffer.as_mut_ptr(), &mut len) } != 0
        {
            String::from_utf16_lossy(&buffer[..len as usize])
        } else {
            std::io::Error::last_os_error().to_string()
        }
    };
    let win32 = read_image(PROCESS_NAME_WIN32);
    let native = read_image(PROCESS_NAME_NATIVE);
    // The failed assertion's message measures when the same member signals.
    let remaining = ade_platform::MEMBERS_BOUND.saturating_sub(observed.elapsed());
    // SAFETY: the process handle has synchronize access.
    let wait = unsafe { WaitForSingleObject(handle, remaining.as_millis() as u32) };
    let elapsed = observed.elapsed();
    format!(
        "created {created}, delta from root {delta:?} ns, Win32 image {win32}, native image {native}, signaled {} after {elapsed:?} of diagnostics (wait result {wait})",
        wait == WAIT_OBJECT_0
    )
}

pub fn tree_signal_map(env: &Env) {
    for (signal, name) in [
        (Signal::Interrupt, "SIGINT"),
        (Signal::Hangup, "SIGHUP"),
        (Signal::Terminate, "SIGTERM"),
    ] {
        let marker = env.marker(name);
        let child = env.spawn_piped(&["--marker", &arg(&marker)], STDIN_ONLY);
        wait_marker(&marker, WAIT, |l| l == "ready").expect("ready");
        let result = child.tree.signal(signal);
        if env.windows {
            assert_eq!(
                result.err().map(|e| e.code()),
                Some("unsupported"),
                "{name}"
            );
            continue;
        }
        result.expect("signal");
        wait_marker(&marker, WAIT, |l| *l == format!("signal {name}"))
            .expect("the fixture sees it");
        let status = child.tree.wait(WAIT).expect("wait").expect("ends");
        assert!(
            matches!(&status, ExitStatus::UnixSignal { name: Some(n), .. } if n == name),
            "{status:?}"
        );
    }
    let child = env.spawn_piped(&["--ignore-hup", "--ignore-term"], STDIN_ONLY);
    child.tree.signal(Signal::Kill).expect("kill");
    assert_eq!(child.tree.wait(WAIT).expect("wait"), Some(killed(env)));
    if env.windows {
        // PTY tree: HUP queues the close sequence and returns at once.
        let (pty, _sink) = env.spawn_pty(&["--no-read"]);
        let started = Instant::now();
        pty.tree
            .signal(Signal::Hangup)
            .expect("hangup on a PTY tree");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(pty.tree.wait(WAIT).expect("wait").is_some());
    }
}

pub fn tree_wait_timeout(env: &Env) {
    let child = env.spawn_piped(&["--no-read"], STDIN_ONLY);
    let started = Instant::now();
    assert_eq!(
        child.tree.wait(Duration::from_millis(200)).expect("wait"),
        None
    );
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(200) && took <= Duration::from_millis(200) + SLACK,
        "{took:?}"
    );
    assert_eq!(child.tree.try_wait().expect("try_wait"), None);
}

pub fn exit_code_round_trip(env: &Env) {
    let mut codes = vec![0u32, 1, 255];
    if env.windows {
        codes.push(70_000);
    }
    for code in codes {
        let text = code.to_string();
        let child = env.spawn_piped(&["--exit", &text], STDIN_ONLY);
        let status = child.tree.wait(WAIT).expect("wait").expect("exits");
        let expected = if env.windows {
            ExitStatus::WindowsCode { code }
        } else {
            ExitStatus::UnixCode { code: code as u8 }
        };
        assert_eq!(status, expected);
        assert_eq!(child.tree.try_wait().expect("try_wait"), Some(expected));
    }
    if !env.windows {
        let child = env.spawn_piped(&["--no-read"], STDIN_ONLY);
        child.tree.signal(Signal::Terminate).expect("terminate");
        let status = child.tree.wait(WAIT).expect("wait");
        assert_eq!(
            status,
            Some(ExitStatus::UnixSignal {
                signal: 15,
                name: Some("SIGTERM".to_owned()),
                core_dumped: false,
            })
        );
    }
}

pub fn tree_wait_concurrent(env: &Env) {
    let child = env.spawn_piped(&["--exit", "3"], STDIN_ONLY);
    let tree = &child.tree;
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| tree.wait(WAIT).expect("wait"));
        let b = scope.spawn(|| tree.wait(WAIT).expect("wait"));
        (a.join().expect("a"), b.join().expect("b"))
    });
    assert!(a.is_some());
    assert_eq!(a, b, "one status for every waiter");
}

pub fn tree_stop_graceful(env: &Env) {
    let mut child = env.spawn_piped(&["--echo"], ALL);
    let mut ready = [0u8; 6];
    child
        .stdout
        .as_mut()
        .expect("stdout")
        .read_exact(&mut ready)
        .expect("ready");
    drop(child.stdin.take());
    let report = child
        .tree
        .stop(Signal::Terminate, Duration::from_secs(5))
        .expect("stop");
    assert!(!report.forced, "{report:?}");
    assert_ne!(report.root, ExitStatus::Unknown);
    if !session_mode(child.tree.as_ref()) {
        assert!(report.unit.proves_empty(), "{report:?}");
    }
}

pub fn tree_stop_forced(env: &Env) {
    let marker = env.marker("m");
    let child = env.spawn_piped(
        &[
            "--ignore-term",
            "--ignore-hup",
            "--no-read",
            "--marker",
            &arg(&marker),
        ],
        STDIN_ONLY,
    );
    // Before `ready` the fixture has not set up its handlers yet and TERM would end it normally.
    wait_marker(&marker, WAIT, |l| l == "ready").expect("ready");
    let grace = Duration::from_secs(1);
    let started = Instant::now();
    let report = child.tree.stop(Signal::Terminate, grace).expect("stop");
    assert!(started.elapsed() <= grace + ade_platform::CLOSE_EXTRA + SLACK);
    assert!(report.forced);
    assert_eq!(report.root, killed(env));
    // Idempotent.
    let again = child
        .tree
        .stop(Signal::Terminate, grace)
        .expect("stop again");
    assert_eq!(again.root, report.root);
}

pub fn tree_stop_escaped(env: &Env) {
    let modes: &[&str] = if env.windows {
        &["--breakaway"]
    } else {
        &["--setsid", "--double-fork"]
    };
    for mode in modes {
        let marker = env.marker(mode.trim_start_matches('-'));
        let child = env.spawn_piped(
            &["--grandchild", mode, "--marker", &arg(&marker)],
            STDIN_ONLY,
        );
        let line = wait_marker(&marker, WAIT, |l| {
            l.starts_with("grandchild ") || l.starts_with("grandchild-error ")
        })
        .expect("grandchild or its error");
        if line.starts_with("grandchild-error ") {
            continue; // breakaway refused by the job: the expected Windows outcome.
        }
        let pid = marker_pid(&line);
        let session = session_mode(child.tree.as_ref());
        if session && *mode == "--setsid" {
            let members = child.tree.members().expect("members");
            assert!(
                members.processes.iter().any(|p| p.pid == pid),
                "a setsid grandchild is reported while its parent lives"
            );
            assert!(!members.complete);
            let _ = child.tree.stop(Signal::Hangup, Duration::from_secs(1));
            continue;
        }
        let report = child
            .tree
            .stop(Signal::Hangup, Duration::from_secs(1))
            .expect("stop");
        let record = child.tree.record().expect("record");
        assert!(
            !record.members.iter().any(|p| p.pid == pid),
            "{mode}: the grandchild outlived the stop: {report:?}"
        );
        if !session {
            assert!(report.unit.proves_empty(), "{mode}: {report:?}");
        }
    }
}

pub fn tree_drop_kills(env: &Env) {
    let marker = env.marker("m");
    let child = env.spawn_piped(&["--grandchild", "--marker", &arg(&marker)], STDIN_ONLY);
    grandchild(&marker);
    let record = child.tree.record().expect("record");
    drop(child);
    let gone = wait_until(WAIT, || {
        let found = env
            .platform
            .processes
            .find_survivors(std::slice::from_ref(&record))
            .expect("survivors");
        found[0].exact.is_empty()
    });
    assert!(gone, "dropping the tree kills it");
}

pub fn piped_round_trip(env: &Env) {
    let mut child = env.spawn_piped(&["--echo"], ALL);
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = child.stdout.take().expect("stdout");
    let mut ready = [0u8; 6];
    stdout.read_exact(&mut ready).expect("ready");
    assert_eq!(&ready, b"ready\n");
    stdin.write_all(b"abc\n").expect("write");
    let mut echo = [0u8; 4];
    stdout.read_exact(&mut echo).expect("echo");
    assert_eq!(&echo, b"abc\n");
    drop(stdin);
    let status = child.tree.wait(WAIT).expect("wait").expect("exits on EOF");
    assert!(matches!(
        status,
        ExitStatus::UnixCode { code: 0 } | ExitStatus::WindowsCode { code: 0 }
    ));
}

pub fn survivors_match_identity(env: &Env) {
    let child = env.spawn_piped(&["--no-read"], STDIN_ONLY);
    let record = child.tree.record().expect("record");
    let found = env
        .platform
        .processes
        .find_survivors(std::slice::from_ref(&record))
        .expect("survivors");
    let exact = found.into_iter().next().expect("one answer").exact;
    let survivor = exact
        .into_iter()
        .find(|s| *s.identity() == record.root)
        .expect("the live root is exact");
    child.tree.signal(Signal::Kill).expect("kill");
    child.tree.wait(WAIT).expect("wait").expect("ends");
    match env.reuse_pid(record.root.pid) {
        Some(other) => {
            assert_ne!(other, record.root);
            let again = env
                .platform
                .processes
                .find_survivors(&[record])
                .expect("survivors");
            assert!(again[0].exact.is_empty(), "the reused pid is not reported");
            assert_eq!(
                env.platform
                    .processes
                    .kill_survivor(&survivor)
                    .expect("kill_survivor"),
                KillOutcome::NotSameProcess
            );
            assert!(
                env.fake_handle()
                    .and_then(|h| h.identity_of(other.pid))
                    .is_some(),
                "it lives on"
            );
        }
        None => {
            let outcome = env
                .platform
                .processes
                .kill_survivor(&survivor)
                .expect("kill_survivor");
            assert!(matches!(
                outcome,
                KillOutcome::AlreadyGone | KillOutcome::NotSameProcess
            ));
        }
    }
}

pub fn survivors_session_mode(env: &Env) {
    let marker = env.marker("escape");
    let escaped = env.spawn_piped(
        &["--grandchild", "--setsid", "--marker", &arg(&marker)],
        STDIN_ONLY,
    );
    if !session_mode(escaped.tree.as_ref()) {
        ade_platform::fixture_fs::left_out("the fixture needs Unix session containment");
        return;
    }
    let escapee = grandchild(&marker);
    let record = escaped.tree.record().expect("record");
    assert!(record.members.iter().any(|p| p.pid == escapee));
    let tied_marker = env.marker("tied");
    let tied = env.spawn_piped(
        &["--grandchild", "--marker", &arg(&tied_marker)],
        STDIN_ONLY,
    );
    let tied_child = grandchild(&tied_marker);
    let mut root_only = tied.tree.record().expect("record");
    root_only.members.retain(|p| p.pid != tied_child);
    let restarted = env.restart();
    let found = restarted
        .processes
        .find_survivors(&[record, root_only])
        .expect("survivors");
    assert!(
        found[0].exact.iter().any(|s| s.identity().pid == escapee),
        "{found:?}"
    );
    assert!(!found[0].complete);
    assert!(
        found[1].related.iter().any(|p| p.pid == tied_child),
        "{found:?}"
    );
    assert!(
        !found[1]
            .exact
            .iter()
            .any(|s| s.identity().pid == tied_child)
    );
    assert!(!found[1].complete);
}

pub fn survivors_live_tree_populated(env: &Env) {
    let marker = env.marker("m");
    let child = env.spawn_piped(
        &["--grandchild", "--exit", "0", "--marker", &arg(&marker)],
        STDIN_ONLY,
    );
    let pid = grandchild(&marker);
    child
        .tree
        .wait(WAIT)
        .expect("wait")
        .expect("the root exits");
    let record = child.tree.record().expect("record");
    let found = env
        .platform
        .processes
        .find_survivors(&[record])
        .expect("survivors");
    let answer = &found[0];
    let listed = answer.exact.iter().any(|s| s.identity().pid == pid)
        || answer.related.iter().any(|p| p.pid == pid);
    assert!(listed, "{answer:?}");
    assert!(!(answer.complete && answer.exact.is_empty() && answer.related.is_empty()));
}

pub fn survivors_skip_own_units(env: &Env) {
    let child = env.spawn_piped(&["--no-read"], STDIN_ONLY);
    let Containment::Session { sid, tty } = child.tree.containment().clone() else {
        ade_platform::fixture_fs::left_out("the fixture needs Unix session containment");
        return;
    };
    let live = child.tree.identity().clone();
    let old = RecordedTree {
        tag: "old:1".to_owned(),
        containment: Containment::Session { sid, tty },
        root: ade_platform::ProcessIdentity {
            pid: sid,
            started: "1".to_owned(),
            boot: live.boot.clone(),
        },
        members: Vec::new(),
    };
    let found = env
        .platform
        .processes
        .find_survivors(&[old])
        .expect("survivors");
    assert!(!found[0].related.contains(&live), "{found:?}");
    assert!(found[0].exact.is_empty());
}

pub fn survivors_kill_live(env: &Env) {
    let child = env.spawn_piped(&["--no-read", "--ignore-term", "--ignore-hup"], STDIN_ONLY);
    let record = child.tree.record().expect("record");
    let restarted = env.restart();
    let found = restarted
        .processes
        .find_survivors(std::slice::from_ref(&record))
        .expect("survivors");
    let survivor = found
        .into_iter()
        .next()
        .and_then(|s| s.exact.into_iter().find(|e| *e.identity() == record.root))
        .expect("the live root");
    assert_eq!(
        restarted.processes.kill_survivor(&survivor).expect("kill"),
        KillOutcome::Killed
    );
    assert!(child.tree.wait(WAIT).expect("wait").is_some(), "it exits");

    let other = env.spawn_piped(&["--no-read"], STDIN_ONLY);
    let mut wrong = other.tree.record().expect("record");
    wrong.root.started = format!("{}0", wrong.root.started);
    wrong.members.clear();
    let found = restarted
        .processes
        .find_survivors(&[wrong])
        .expect("survivors");
    assert!(
        found[0].exact.is_empty(),
        "another start time is not that process"
    );
    assert_eq!(
        other.tree.try_wait().expect("try_wait"),
        None,
        "it lives on"
    );
}

pub fn current_identity(env: &Env) {
    let me = env.platform.processes.current().expect("current");
    let containment = if env.windows {
        Containment::Job
    } else {
        Containment::Session { sid: 0, tty: None }
    };
    let record = RecordedTree {
        tag: "self:1".to_owned(),
        containment,
        root: me.clone(),
        members: Vec::new(),
    };
    let found = env
        .platform
        .processes
        .find_survivors(&[record])
        .expect("survivors");
    assert!(
        found[0].exact.iter().any(|s| *s.identity() == me),
        "{found:?}"
    );
}

pub fn boot_id_matches_os(env: &Env) {
    let boot = env.platform.processes.boot_id();
    let me = env.platform.processes.current().expect("current");
    assert_eq!(BootId::parse(&me.boot), boot);
    if env.windows {
        assert_eq!(boot, BootId::Unknown);
    }
    if let Some(os) = env.os_boot_id() {
        assert_eq!(boot, BootId::Known(os));
    }
    assert!(!boot.proves_reboot_since(&BootId::Unknown));
    assert!(!BootId::Unknown.proves_reboot_since(&boot));
}
