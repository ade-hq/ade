//! Native macOS PTY, process tree and recovery rows (contract 9.3).
#![cfg(target_os = "macos")]

#[path = "../contract/mod.rs"]
mod suite;

use std::ffi::CStr;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use ade_platform::{BootId, Containment, PipedStdio, RecordedTree, UserId};
use suite::harness::{WAIT, bounded, marker_pid, native, wait_marker};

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
