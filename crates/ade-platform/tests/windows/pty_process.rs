//! Native Windows PTY, process-tree and spawn rows (card W1; contract 1.4 to 1.6, 9.3, 10).
//!
//! Contract rows left out here, each because ConPTY or the console host works differently and
//! the row's observation does not exist on Windows (contract 1.4, "Windows rows"):
//! - `pty_output_order`, `pty_resize_while_flooding`: ConPTY passes on what it rendered, not the
//!   child's bytes; a scrolled or redrawn region comes out repainted, so the byte order the rows
//!   compare is not the child's.
//! - `pty_input_backpressure`, `pty_input_closed`: the console host reads the input pipe into its
//!   own input buffer while the child does not read, so a write neither stalls on a full pipe nor
//!   fails while the host lives; there is no backpressure to see.
//! - `pty_close_bounded`: `ClosePseudoConsole` sends `CTRL_CLOSE_EVENT`, and Windows ends a
//!   process after that event even when its handler returns TRUE, so the fixture's
//!   `--ignore-hup` cannot outlast the grace and the forced half never runs.
//! - `survivors_session_mode`: Job Objects contain every tree; there is no session mode.
//! - `child_fds_only_stdio` returns at once on Windows; `windows_children_inherit_no_other_handle`
//!   below checks section 0 there.
#![cfg(target_os = "windows")]

#[path = "../contract/mod.rs"]
mod suite;

use std::ffi::OsString;
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ade_platform::{ExitStatus, LaunchSpec, PipedStdio};
use suite::harness::{Env, WAIT, bounded, native};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

crate::contract_group!(pty, crate::suite::harness::native, pty:
    pty_round_trip, pty_spawn_bad_cwd, pty_ten_terminals, pty_eof_after_exit, pty_resize_reported,
    pty_size_range, pty_interrupt_foreground, pty_close_keeps_root_status, pty_drop_closes);
crate::contract_group!(process, crate::suite::harness::native, process:
    tree_identity_matches_os, tree_members_include_grandchild, tree_unit_after_root_exit,
    tree_normal_end_session, tree_signal_map, tree_wait_timeout, exit_code_round_trip,
    tree_wait_concurrent, tree_stop_graceful, tree_stop_forced, tree_stop_escaped,
    tree_drop_kills, piped_round_trip, survivors_match_identity, survivors_live_tree_populated,
    survivors_skip_own_units, survivors_kill_live, current_identity, boot_id_matches_os);
crate::contract_group!(trace, crate::suite::harness::native, secrets:
    trace_file_lines, trace_never_blocks);

const STDOUT: PipedStdio = PipedStdio {
    stdin: false,
    stdout: true,
    stderr: false,
};

/// Prints its first three arguments in brackets. Delayed expansion prints them as text, so a
/// `&` in one is not a command separator here either.
const ECHO_ARGS: &str = "@echo off\r\n\
setlocal EnableDelayedExpansion\r\n\
set \"one=%~1\"\r\n\
set \"two=%~2\"\r\n\
set \"three=%~3\"\r\n\
echo [!one!] [!two!] [!three!]\r\n";

/// `env.dir` is canonical, which on Windows means `\\?\C:\...`; cmd.exe takes a verbatim path
/// for a UNC one, so the batch rows use the plain drive form.
fn plain(path: &Path) -> PathBuf {
    let text = path.to_str().expect("a UTF-8 scratch path");
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text))
}

fn batch(env: &Env, args: &[&str]) -> LaunchSpec {
    let dir = plain(&env.dir);
    let script = dir.join("echo args.cmd");
    std::fs::write(&script, ECHO_ARGS).expect("write the batch file");
    let mut spec = env.spec(&[]);
    spec.program = script;
    spec.cwd = dir;
    spec.args = args.iter().map(OsString::from).collect();
    spec
}

/// A `.cmd` file runs through `cmd.exe /d /s /c` with each argument quoted for cmd (1.5): a
/// space, a `&` and the script's own path with a space arrive as written.
#[test]
fn windows_batch_file_runs_through_cmd() {
    bounded("windows_batch_file_runs_through_cmd", || {
        let env = native("windows_batch_file_runs_through_cmd");
        let spec = batch(&env, &["two words", "a&b", "plain"]);
        let mut child = env
            .platform
            .processes
            .spawn_piped(&spec, STDOUT)
            .expect("spawn the batch file");
        let mut out = String::new();
        child
            .stdout
            .take()
            .expect("stdout")
            .read_to_string(&mut out)
            .expect("read the output");
        assert_eq!(out.trim_end(), "[two words] [a&b] [plain]");
        assert_eq!(
            child.tree.wait(WAIT).expect("wait"),
            Some(ExitStatus::WindowsCode { code: 0 })
        );
    });
}

/// cmd expands `%` and, with delayed expansion, `!` even inside quotes, and a quote or a line
/// break in an argument would end it early; such arguments are refused before anything runs.
#[test]
fn windows_batch_refuses_what_cmd_would_expand() {
    bounded("windows_batch_refuses_what_cmd_would_expand", || {
        let env = native("windows_batch_refuses_what_cmd_would_expand");
        for arg in ["%PATH%", "bang!", "quote\"d", "line\nbreak"] {
            let spec = batch(&env, &[arg]);
            let refused = env.platform.processes.spawn_piped(&spec, STDOUT);
            assert_eq!(
                refused.err().map(|e| e.code()),
                Some("invalid_input"),
                "{arg:?}"
            );
        }
    });
}

/// Section 0 on Windows: a child gets no handle of ADE's but its own standard ones. The test holds
/// an inheritable pipe end while it starts a terminal and a piped child, then closes it; the read
/// end sees the end of file at once, which a copy leaked into either child (or its console host)
/// would hold off until that child ends.
#[test]
fn windows_children_inherit_no_other_handle() {
    bounded("windows_children_inherit_no_other_handle", || {
        let env = native("windows_children_inherit_no_other_handle");
        let (mut reader, writer) = std::io::pipe().expect("a pipe");
        // SAFETY: a handle this test owns; only its inherit flag changes.
        let marked = unsafe {
            SetHandleInformation(
                writer.as_raw_handle(),
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            )
        };
        assert_ne!(marked, 0, "{}", std::io::Error::last_os_error());
        let (terminal, _sink) = env.spawn_pty(&["--no-read"]);
        let piped = env.spawn_piped(
            &["--no-read"],
            PipedStdio {
                stdin: true,
                stdout: true,
                stderr: true,
            },
        );
        drop(writer);
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut byte = [0u8; 1];
            let _ = done.send(reader.read(&mut byte).map_err(|e| e.kind()));
        });
        let end = ended.recv_timeout(Duration::from_secs(2));
        assert_eq!(end, Ok(Ok(0)), "a child holds a copy of the pipe end");
        assert_eq!(terminal.tree.try_wait().expect("try_wait"), None);
        assert_eq!(piped.tree.try_wait().expect("try_wait"), None);
    });
}
