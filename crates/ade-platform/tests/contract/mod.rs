//! The platform contract suite (contract 9.3). Every function takes an `Env`, so the same test
//! runs against the fakes (`tests/contract.rs`, card P0) and against this OS's native platform (the
//! OS cards' files under `tests/<os>/`), unchanged.
//!
//! An OS card mounts the suite and instantiates the groups it owns. The paths and shell groups take
//! `native_own_paths` (this OS's own `Paths`, with a scratch home); every other group takes `native`,
//! whose `Paths` is the shared test one, so no card waits on another card's paths (decisions 25, 26):
//!
//! ```ignore
//! #![cfg(target_os = "linux")]
//! #[path = "../contract/mod.rs"]
//! mod suite;
//! crate::pty_tests!(crate::suite::harness::native);
//! crate::process_tests!(crate::suite::harness::native);
//! crate::paths_tests!(crate::suite::harness::native_own_paths);
//! crate::shell_tests!(crate::suite::harness::native_own_paths);
//! ```
//!
//! The module must be named `suite`; each macro expands to a `mod` (`pty`, `process`, ...) of
//! `#[test]` functions named after the rows of 9.3. The `fake` group runs only in
//! `tests/contract.rs`.

#![allow(dead_code, reason = "each test crate instantiates only some groups")]

pub mod fake;
pub mod harness;
pub mod ipc;
pub mod lifetime;
pub mod paths;
pub mod process;
pub mod pty;
pub mod secrets;
pub mod shell;

/// `#[test]` functions in a `mod $group`, each calling `crate::suite::$module::$name` with a fresh
/// `Env` from `$make(name)`, under the hang limit of `harness::bounded`.
#[macro_export]
macro_rules! contract_group {
    ($group:ident, $make:path, $module:ident: $($name:ident),* $(,)?) => {
        mod $group {
            $(
                #[test]
                fn $name() {
                    let path = concat!(module_path!(), "::", stringify!($name));
                    let (_, name) = path.split_once("::").expect("test module in the crate");
                    $crate::suite::harness::bounded(name, || {
                        let env = $make(stringify!($name));
                        $crate::suite::$module::$name(&env);
                    });
                }
            )*
        }
    };
}

/// PTY rows (cards L1, W1, M1).
#[macro_export]
macro_rules! pty_tests {
    ($make:path) => {
        $crate::contract_group!(pty, $make, pty:
            pty_round_trip, pty_spawn_bad_cwd, pty_ten_terminals, pty_eof_after_exit,
            pty_output_order, pty_input_backpressure, pty_input_closed, pty_resize_reported,
            pty_resize_while_flooding, pty_size_range, pty_interrupt_foreground, pty_close_bounded,
            pty_close_keeps_root_status, pty_drop_closes, child_fds_only_stdio);
    };
}

/// Process-tree and survivor rows (cards L1, W1, M1).
#[macro_export]
macro_rules! process_tests {
    ($make:path) => {
        $crate::contract_group!(process, $make, process:
            tree_identity_matches_os, tree_members_include_grandchild, tree_unit_after_root_exit,
            tree_normal_end_session, tree_signal_map, tree_wait_timeout, exit_code_round_trip,
            tree_wait_concurrent, tree_stop_graceful, tree_stop_forced, tree_stop_escaped,
            tree_drop_kills, piped_round_trip, survivors_match_identity, survivors_session_mode,
            survivors_live_tree_populated, survivors_skip_own_units, survivors_kill_live,
            current_identity, boot_id_matches_os);
    };
}

/// IPC rows (cards L2, W2, M2).
#[macro_export]
macro_rules! ipc_tests {
    ($make:path) => {
        $crate::contract_group!(ipc, $make, ipc:
            rendezvous_one_answer, ipc_bind_private, ipc_stale_socket_replaced,
            ipc_foreign_file_refused, ipc_same_user_accepted, current_user_matches_peer,
            ipc_other_user_rejected, ipc_connect_waits_for_server, ipc_connect_timeout,
            ipc_server_identity_checked);
    };
}

/// Core lifetime rows (cards L2, W2, M2).
#[macro_export]
macro_rules! lifetime_tests {
    ($make:path) => {
        $crate::contract_group!(lifetime, $make, lifetime:
            instance_second_refused, instance_released_on_kill, instance_record,
            lifetime_stop_request, lifetime_install_uninstall, lifetime_start_idempotent,
            lifetime_stop_graceful_then_forced, lifetime_stop_budget, lifetime_stop_wrong_identity,
            lifetime_stop_and_hold, autostart_toggle, autostart_off_keeps_core);
    };
}

/// Paths rows (cards L2, W3, M3).
#[macro_export]
macro_rules! paths_tests {
    ($make:path) => {
        $crate::contract_group!(paths, $make, paths:
            paths_dirs_private, paths_root_override, git_hooks_path_empty, paths_canonical_links,
            paths_file_id_aliases, paths_case_probe, paths_durable_rename,
            paths_durable_rename_directory);
    };
}

/// Shell rows (cards L2, W3, M3).
#[macro_export]
macro_rules! shell_tests {
    ($make:path) => {
        $crate::contract_group!(shell, $make, shell:
            shell_default_found, shell_env_has_login_path, shell_env_noisy_profile,
            shell_env_hanging_profile, shell_env_locale_fallback, shell_resolve_program);
    };
}

/// Secret store, sandbox and trace rows (cards L2, W3, M3; the trace rows with L1, W1).
#[macro_export]
macro_rules! secrets_tests {
    ($make:path) => {
        $crate::contract_group!(secrets, $make, secrets:
            secrets_status_silent, secrets_round_trip, secrets_locked_not_allowed,
            secrets_prompt_dismissed, secrets_size_cap, secrets_list_partial,
            secrets_canary_not_in_errors_or_traces, sandbox_none_in_s1, trace_file_lines,
            trace_never_blocks);
    };
}
