//! What an ended terminal leaves in the core on macOS (contract 1.5.1). A macOS unit is never
//! proved empty, so the core keeps the tree of each ended terminal, and these cases keep it too.
//! They are a program of their own, because the count of open descriptors is the whole process's.
#![cfg(target_os = "macos")]

use std::mem::MaybeUninit;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ade_platform::{ExitStatus, PipedStdio, ProcessTree, Signal, UnitState};
use suite::harness::{
    Collect, Env, WAIT, bounded, marker_pid, native, size, wait_marker, wait_until,
};
use suite::process::unit_past_none_found;

#[path = "../contract/mod.rs"]
mod suite;

/// One case at a time: another one would open descriptors during the count.
static ALONE: Mutex<()> = Mutex::new(());

const GRACE: Duration = Duration::from_secs(1);

/// A terminal whose program ended by itself, closed as the core closes it; only its tree is kept.
fn end_terminal(env: &Env) -> Box<dyn ProcessTree> {
    let (child, _) = env.spawn_pty(&["--exit", "0"]);
    child
        .tree
        .wait(WAIT)
        .expect("wait for the program")
        .expect("the program ended by itself");
    child.control.close(GRACE).expect("close the terminal");
    child.tree
}

/// The same for a child on pipes.
fn end_piped(env: &Env) -> Box<dyn ProcessTree> {
    let nothing = PipedStdio {
        stdin: false,
        stdout: false,
        stderr: false,
    };
    let child = env.spawn_piped(&["--exit", "0"], nothing);
    child
        .tree
        .wait(WAIT)
        .expect("wait for the program")
        .expect("the program ended by itself");
    child
        .tree
        .stop(Signal::Terminate, GRACE)
        .expect("stop the piped child");
    child.tree
}

/// Reading the folder opens one descriptor itself, the same one in every count.
fn open_descriptors() -> usize {
    std::fs::read_dir("/dev/fd").expect("/dev/fd").count()
}

/// The threads that own a piped child, by the name the platform gives them. The number of all
/// threads would take in those of libtest, which come and go with the other cases.
fn child_threads() -> usize {
    /// `sys/proc_info.h`; the libc crate does not have it.
    const PROC_PIDLISTTHREADS: libc::c_int = 6;
    let pid = std::process::id() as libc::pid_t;
    let mut threads = [0_u64; 512];
    // SAFETY: the call writes at most the given size into the array.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDLISTTHREADS,
            0,
            threads.as_mut_ptr().cast(),
            size_of_val(&threads) as libc::c_int,
        )
    };
    let listed = usize::try_from(written).expect("the list of threads") / size_of::<u64>();
    assert!((1..threads.len()).contains(&listed), "{listed} threads");
    let size = size_of::<libc::proc_threadinfo>() as libc::c_int;
    threads[..listed]
        .iter()
        .filter(|&&thread| {
            let mut info = MaybeUninit::<libc::proc_threadinfo>::uninit();
            // SAFETY: the call writes at most the size of the structure into it.
            let read = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDTHREADINFO,
                    thread,
                    info.as_mut_ptr().cast(),
                    size,
                )
            };
            // Anything else is a thread that ended after the list was made.
            read == size && {
                // SAFETY: the call returned the size of the whole structure.
                let name = unsafe { info.assume_init() }.pth_name;
                name.iter()
                    .map(|&byte| byte as u8)
                    .take_while(|&byte| byte != 0)
                    .eq(*b"ade-process")
            }
        })
        .count()
}

/// A child on pipes that ended with an error by itself, as a Git command does. Nobody stops it.
fn fail_piped(env: &Env, more: &[&str]) -> Box<dyn ProcessTree> {
    let nothing = PipedStdio {
        stdin: false,
        stdout: false,
        stderr: false,
    };
    let child = env.spawn_piped(&[&["--exit", "1"][..], more].concat(), nothing);
    let status = child.tree.wait(WAIT).expect("wait for the program");
    assert!(
        matches!(status, Some(ExitStatus::UnixCode { code: 1 })),
        "{status:?}"
    );
    child.tree
}

#[test]
fn a_hundred_ended_terminals_hold_no_descriptor() {
    bounded("a_hundred_ended_terminals_hold_no_descriptor", || {
        let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        let env = native("a_hundred_ended_terminals_hold_no_descriptor");
        // What the process opens once and keeps is open before the count.
        drop((end_terminal(&env), end_piped(&env)));
        let before = open_descriptors();
        let mut kept: Vec<_> = (0..100).map(|_| end_terminal(&env)).collect();
        kept.extend((0..10).map(|_| end_piped(&env)));
        // The control thread lets its own ends go just after it has reported the close.
        let mut after = 0;
        let level = wait_until(WAIT, || {
            after = open_descriptors();
            after <= before
        });
        assert!(
            level,
            "{} kept trees: {before} descriptors before, {after} after",
            kept.len()
        );
    });
}

/// ADE-645: the core keeps the tree of a Git write that failed and never asks it to stop.
#[test]
fn failed_children_nobody_stops_hold_no_descriptor_and_no_thread() {
    bounded(
        "failed_children_nobody_stops_hold_no_descriptor_and_no_thread",
        || {
            let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
            let env = native("failed_children_nobody_stops_hold_no_descriptor_and_no_thread");
            let waiting = PipedStdio {
                stdin: true,
                stdout: false,
                stderr: false,
            };
            let running = env.spawn_piped(&[], waiting);
            // This also shows that the count sees such a thread at all.
            assert!(
                wait_until(WAIT, || child_threads() == 1),
                "a running child has its thread"
            );
            drop(running);
            assert!(
                wait_until(WAIT, || child_threads() == 0),
                "the thread of a dropped child ends"
            );
            let before = open_descriptors();
            let kept: Vec<_> = (0..10).map(|_| fail_piped(&env, &[])).collect();
            let mut after = (0, 0);
            let level = wait_until(WAIT, || {
                after = (open_descriptors(), child_threads());
                after.0 <= before && after.1 == 0
            });
            assert!(
                level,
                "{} kept trees: {before} descriptors before, {} after, and {} threads",
                kept.len(),
                after.0,
                after.1
            );
        },
    );
}

/// The stop of a tree whose thread has ended reaches the member the root left behind.
#[test]
fn a_late_stop_of_a_failed_child_ends_the_member_it_left() {
    bounded(
        "a_late_stop_of_a_failed_child_ends_the_member_it_left",
        || {
            let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
            let env = native("a_late_stop_of_a_failed_child_ends_the_member_it_left");
            let marker = env.marker("left");
            let tree = fail_piped(
                &env,
                &["--grandchild", "--marker", marker.to_str().unwrap()],
            );
            let left = marker_pid(
                &wait_marker(&marker, WAIT, |line| line.starts_with("grandchild "))
                    .expect("the member"),
            );
            assert!(
                wait_until(WAIT, || child_threads() == 0),
                "the child's thread ends with the child"
            );
            assert_eq!(tree.contains(left), Some(true), "the member runs");
            // It ignores TERM, so the stop has to go on to KILL.
            let report = tree
                .stop(Signal::Terminate, Duration::from_millis(200))
                .expect("a stop after the thread has ended");
            assert!(report.forced, "{report:?}");
            // `None`: no such process runs.
            assert!(
                wait_until(WAIT, || tree.contains(left).is_none()),
                "the member still runs: {report:?}"
            );
        },
    );
}

/// Control 3.3: the tree lets its descriptors go and nothing else. A helper that left the tab by a
/// double fork is still found by the variables it was started with, and is never the owner.
#[test]
fn a_closed_terminal_still_finds_its_detached_helper() {
    struct Helper(u32);

    impl Drop for Helper {
        fn drop(&mut self) {
            // SAFETY: kill has no memory effects; the pid names the fixture this case started,
            // which ignores HUP and TERM.
            unsafe { libc::kill(self.0 as libc::pid_t, libc::SIGKILL) };
        }
    }

    bounded("a_closed_terminal_still_finds_its_detached_helper", || {
        let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        let env = native("a_closed_terminal_still_finds_its_detached_helper");
        let terminal = format!("terminal-{}", std::process::id());
        let marker = env.marker("helper");
        let mut spec = env.spec(&[
            "--grandchild",
            "--setsid",
            "--double-fork",
            "--exit",
            "0",
            "--marker",
            marker.to_str().unwrap(),
        ]);
        spec.env.set("ADE_TERMINAL_ID", &terminal);
        spec.env.set("ADE_GENERATION", "3");
        let child = env
            .platform
            .pty
            .spawn(&spec, size(80, 24), Arc::new(Collect::default()))
            .expect("PTY spawn");
        let helper = Helper(marker_pid(
            &wait_marker(&marker, WAIT, |line| line.starts_with("grandchild "))
                .expect("the detached helper"),
        ));
        child
            .tree
            .wait(WAIT)
            .expect("wait for the program")
            .expect("the program ended by itself");
        child.control.close(GRACE).expect("close the terminal");
        let tree = child.tree;
        drop((child.control, child.input));

        let started_with = |generation| {
            let variables = [
                ("ADE_TERMINAL_ID", terminal.as_str()),
                ("ADE_GENERATION", generation),
            ];
            tree.contains_started_with(helper.0, &variables)
        };
        assert_eq!(started_with("3"), Some(true), "the helper is the role's");
        assert_eq!(started_with("2"), Some(false), "of this generation alone");
        let unit = unit_past_none_found(tree.as_ref());
        assert!(
            matches!(&unit, UnitState::Found { members }
                if members.iter().any(|member| member.pid == helper.0)),
            "the closed terminal still names its helper: {unit:?}"
        );
        assert!(
            !env.platform.ipc.reaches_owner(helper.0),
            "the helper is not the owner"
        );
    });
}
