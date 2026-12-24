//! What an ended terminal leaves in the core on macOS (contract 1.5.1). A macOS unit is never
//! proved empty, so the core keeps the tree of each ended terminal, and these cases keep it too.
//! They are a program of their own, because the count of open descriptors is the whole process's.
#![cfg(target_os = "macos")]

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ade_platform::{PipedStdio, ProcessTree, Signal, UnitState};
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
