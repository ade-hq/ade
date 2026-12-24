//! Native macOS PTY, process tree and recovery rows (contract 9.3).
#![cfg(target_os = "macos")]

#[path = "../contract/mod.rs"]
mod suite;

use std::ffi::CStr;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use std::time::Duration;

use ade_platform::{BootId, Containment, PipedStdio, RecordedTree, Signal, UnitState, UserId};
use suite::harness::{WAIT, bounded, marker_pid, native, wait_marker, wait_until};
use suite::process::{reported_or_unit_after, unit_past_none_found};

crate::pty_tests!(crate::suite::harness::native);
crate::contract_group!(process, crate::suite::harness::native, process:
    tree_identity_matches_os, tree_members_include_grandchild, tree_unit_after_root_exit,
    tree_normal_end_session, tree_signal_map, tree_wait_timeout, exit_code_round_trip,
    tree_wait_concurrent, tree_stop_graceful, tree_stop_forced, tree_stop_escaped,
    tree_drop_kills, piped_round_trip, survivors_match_identity, survivors_live_tree_populated,
    survivors_skip_own_units, survivors_kill_live, current_identity, boot_id_matches_os);

crate::contract_group!(trace, crate::suite::harness::native, secrets: trace_file_lines, trace_never_blocks);

#[test]
fn survivors_session_mode() {
    bounded("survivors_session_mode", || {
        let env = native("survivors_session_mode");
        let escape_marker = env.marker("escape");
        let child = env.spawn_piped(
            &[
                "--grandchild",
                "--setsid",
                "--marker",
                escape_marker.to_str().unwrap(),
            ],
            PipedStdio {
                stdin: true,
                stdout: false,
                stderr: false,
            },
        );
        let escapee = marker_pid(
            &wait_marker(&escape_marker, WAIT, |line| line.starts_with("grandchild "))
                .expect("escapee"),
        );
        let escaped = child.tree.record().expect("record escapee");
        assert!(
            escaped
                .members
                .iter()
                .any(|identity| identity.pid == escapee)
        );

        // Darwin recovery relates unknown processes by the controlling device of a PTY.
        let marker = env.marker("tty");
        let (terminal, _) = env.spawn_pty(&["--grandchild", "--marker", marker.to_str().unwrap()]);
        let tied = marker_pid(
            &wait_marker(&marker, WAIT, |line| line.starts_with("grandchild "))
                .expect("PTY grandchild"),
        );
        let mut root_only = terminal.tree.record().expect("record PTY");
        let Containment::Session { tty: Some(_), .. } = root_only.containment else {
            panic!("PTY record has a device");
        };
        root_only.members.clear();
        let restarted = env.restart();
        let records = [
            escaped,
            root_only.clone(),
            RecordedTree {
                tag: "previous:1".into(),
                ..root_only
            },
        ];
        let found = restarted
            .processes
            .find_survivors(&records[..2])
            .expect("restart recovery");
        assert!(
            found[0]
                .exact
                .iter()
                .any(|entry| entry.identity().pid == escapee),
            "{found:?}"
        );
        assert!(
            found[1]
                .exact
                .iter()
                .any(|entry| entry.identity() == &records[1].root),
            "{found:?}"
        );
        assert!(
            found[1].related.iter().any(|identity| identity.pid == tied),
            "{found:?}"
        );
        assert!(found.iter().all(|answer| !answer.complete));

        let found = env
            .platform
            .processes
            .find_survivors(&records[2..])
            .expect("own unit fence");
        assert!(found[0].related.is_empty(), "{found:?}");
    });
}

/// Mac-3: a member that left the session stays evidence after its parent, the root, has ended,
/// because a check saw it (platform.md 1.5.1, step 2).
#[test]
fn unit_not_empty_while_a_seen_member_lives_outside_the_session() {
    bounded(
        "unit_not_empty_while_a_seen_member_lives_outside_the_session",
        || {
            let env = native("unit_not_empty_while_a_seen_member_lives_outside_the_session");
            let marker = env.marker("escape");
            let mut child = env.spawn_piped(
                &[
                    "--grandchild",
                    "--setsid",
                    "--marker",
                    marker.to_str().unwrap(),
                ],
                PipedStdio {
                    stdin: true,
                    stdout: false,
                    stderr: false,
                },
            );
            let escapee = marker_pid(
                &wait_marker(&marker, WAIT, |line| line.starts_with("grandchild "))
                    .expect("escapee"),
            );
            let members = child.tree.members().expect("members while the root lives");
            assert!(
                members.processes.iter().any(|member| member.pid == escapee),
                "{members:?}"
            );
            drop(child.stdin.take());
            assert!(
                child.tree.wait(WAIT).expect("wait").is_some(),
                "the root exits"
            );
            let unit = child.tree.unit().expect("unit");
            assert!(
                !matches!(unit, UnitState::Empty | UnitState::SessionEmpty),
                "the escapee lives: {unit:?}"
            );
            // SAFETY: the pid is the fixture's escapee, which ignores HUP and TERM and still lives.
            assert_eq!(
                unsafe { libc::kill(escapee as libc::pid_t, libc::SIGKILL) },
                0
            );
            let mut last = unit;
            assert!(
                wait_until(WAIT, || {
                    last = child.tree.unit().expect("unit after the kill");
                    last == UnitState::SessionEmpty
                }),
                "the session clears once the escapee is reaped: {last:?}"
            );
        },
    );
}

/// Mac-3: the close of a PTY whose root ended cleanly proves its session empty, never the unit
/// (platform.md 1.5.1).
#[test]
fn pty_close_proves_the_session_empty_after_a_clean_exit() {
    bounded(
        "pty_close_proves_the_session_empty_after_a_clean_exit",
        || {
            let env = native("pty_close_proves_the_session_empty_after_a_clean_exit");
            let (child, _sink) = env.spawn_pty(&["--exit", "0"]);
            assert!(
                child.tree.wait(WAIT).expect("wait").is_some(),
                "the root exits"
            );
            let report = child.control.close(Duration::from_secs(1)).expect("close");
            assert_eq!(
                reported_or_unit_after(&report.unit, child.tree.as_ref()),
                UnitState::SessionEmpty,
                "{report:?}"
            );
            assert!(!report.unit.proves_empty(), "{report:?}");
            assert!(!report.forced, "{report:?}");
        },
    );
}

/// Mac-3: a process no check saw, which left the session and whose parent ended, is outside the
/// proof, so neither `unit()` nor the stop reports `Empty` while it lives (platform.md 1.5.1, "The
/// scope of `SessionEmpty`").
#[test]
fn an_unseen_detached_process_keeps_a_macos_unit_from_empty() {
    bounded(
        "an_unseen_detached_process_keeps_a_macos_unit_from_empty",
        || {
            let env = native("an_unseen_detached_process_keeps_a_macos_unit_from_empty");
            let marker = env.marker("detached");
            // The child leaves the session, starts the grandchild and exits; the root exits once
            // the grandchild is ready. No check of the tree runs before the root has exited.
            let child = env.spawn_piped(
                &[
                    "--grandchild",
                    "--setsid",
                    "--double-fork",
                    "--exit",
                    "0",
                    "--marker",
                    marker.to_str().unwrap(),
                ],
                PipedStdio {
                    stdin: true,
                    stdout: false,
                    stderr: false,
                },
            );
            assert!(
                child.tree.wait(WAIT).expect("wait").is_some(),
                "the root exits"
            );
            let detached = marker_pid(
                &wait_marker(&marker, WAIT, |line| line.starts_with("grandchild "))
                    .expect("the detached grandchild"),
            );
            let not_empty =
                |unit: &UnitState| matches!(unit, UnitState::SessionEmpty | UnitState::NoneFound);
            let unit = child.tree.unit().expect("unit");
            assert!(not_empty(&unit), "the grandchild lives: {unit:?}");
            assert!(!unit.proves_empty(), "{unit:?}");
            let report = child
                .tree
                .stop(Signal::Terminate, Duration::from_secs(1))
                .expect("stop");
            assert!(not_empty(&report.unit), "the grandchild lives: {report:?}");
            assert!(!report.unit.proves_empty(), "{report:?}");
            // SAFETY: the pid is the fixture's grandchild, which ignores HUP and TERM and still
            // lives, since nothing above signalled it.
            assert_eq!(
                unsafe { libc::kill(detached as libc::pid_t, libc::SIGKILL) },
                0
            );
        },
    );
}

/// Mac-3: the same detached process, started with the terminal's variables by a program that is
/// not an Apple one, is found by them, so the answer is `Found`, not `SessionEmpty` (platform.md
/// 1.5.1, "A detached helper").
#[test]
fn a_detached_helper_with_the_terminals_variables_is_found() {
    bounded(
        "a_detached_helper_with_the_terminals_variables_is_found",
        || {
            let env = native("a_detached_helper_with_the_terminals_variables_is_found");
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
            spec.env.set(
                "ADE_TERMINAL_ID",
                format!("term_variables_{}", std::process::id()),
            );
            spec.env.set("ADE_GENERATION", "1");
            let child = env
                .platform
                .processes
                .spawn_piped(
                    &spec,
                    PipedStdio {
                        stdin: true,
                        stdout: false,
                        stderr: false,
                    },
                )
                .expect("piped spawn");
            assert!(
                child.tree.wait(WAIT).expect("wait").is_some(),
                "the root exits"
            );
            let helper = marker_pid(
                &wait_marker(&marker, WAIT, |line| line.starts_with("grandchild "))
                    .expect("the detached helper"),
            );
            let found = |unit: &UnitState| {
                matches!(unit, UnitState::Found { members }
                    if members.iter().any(|member| member.pid == helper))
            };
            let unit = unit_past_none_found(child.tree.as_ref());
            assert!(found(&unit), "the helper carries the variables: {unit:?}");
            let report = child
                .tree
                .stop(Signal::Terminate, Duration::from_secs(1))
                .expect("stop");
            assert!(
                found(&reported_or_unit_after(&report.unit, child.tree.as_ref())),
                "{report:?}"
            );
            assert!(
                !report.forced,
                "the helper is reported, not killed: {report:?}"
            );
            // SAFETY: the pid is the fixture's grandchild, which ignores HUP and TERM and still
            // lives, since nothing above signalled it.
            assert_eq!(
                unsafe { libc::kill(helper as libc::pid_t, libc::SIGKILL) },
                0
            );
        },
    );
}

#[test]
fn boot_id_matches_darwin_sysctl() {
    let env = native("boot_id_matches_darwin_sysctl");
    let mut bytes = [0; 64];
    let mut len = bytes.len();
    // SAFETY: the sysctl name and output buffer are valid for a read.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(result, 0, "read kern.bootsessionuuid");
    let uuid = CStr::from_bytes_with_nul(&bytes[..len])
        .unwrap()
        .to_str()
        .unwrap();
    assert!(matches!(BootId::parse(uuid), BootId::Known(_)));
    assert_eq!(env.platform.processes.boot_id(), BootId::parse(uuid));
}

#[test]
fn current_user_matches_peer() {
    let env = native("current_user_matches_peer");
    let (peer, _client) = UnixStream::pair().expect("Unix peer connection");
    let mut uid = 0;
    let mut gid = 0;
    // SAFETY: peer is connected and the output pointers refer to live uid and gid storage.
    assert_eq!(
        unsafe { libc::getpeereid(peer.as_raw_fd(), &mut uid, &mut gid) },
        0
    );
    assert_eq!(env.platform.processes.current_user(), UserId::Uid(uid));
}
