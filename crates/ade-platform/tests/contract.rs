//! The platform contract suite against the fakes (contract 9.3, card P0): every portable row on the
//! fakes as Linux under systemd (cgroup), as Linux without a user manager or macOS (session), and
//! as Windows (job, pseudoconsole close, `AsInput` interrupts), plus the `fake/` rows that need an
//! injected fault. The OS cards run the same rows against `native()` from `tests/<os>/`.

#[path = "contract/mod.rs"]
mod suite;

use ade_platform::fake::FakeContainment;
use suite::harness::{Env, fake_with};

fn cgroup(name: &'static str) -> Env {
    fake_with(name, FakeContainment::Cgroup, |_| {})
}

fn session(name: &'static str) -> Env {
    fake_with(name, FakeContainment::Session, |_| {})
}

fn job(name: &'static str) -> Env {
    fake_with(name, FakeContainment::Job, |_| {})
}

mod cgroup {
    crate::pty_tests!(crate::cgroup);
    crate::process_tests!(crate::cgroup);
    crate::ipc_tests!(crate::cgroup);
    crate::lifetime_tests!(crate::cgroup);
    crate::paths_tests!(crate::cgroup);
    crate::shell_tests!(crate::cgroup);
    crate::secrets_tests!(crate::cgroup);
}

mod session {
    crate::pty_tests!(crate::session);
    crate::process_tests!(crate::session);
}

mod job {
    crate::pty_tests!(crate::job);
    crate::process_tests!(crate::job);
    crate::ipc_tests!(crate::job);
}

mod fake {
    #[test]
    fn pty_output_fence() {
        crate::suite::harness::bounded("pty_output_fence", crate::suite::fake::pty_output_fence);
    }

    #[test]
    fn pty_sink_after_spawn() {
        crate::suite::harness::bounded(
            "pty_sink_after_spawn",
            crate::suite::fake::pty_sink_after_spawn,
        );
    }

    #[test]
    fn pty_spawn_timeout_abandons() {
        crate::suite::harness::bounded(
            "pty_spawn_timeout_abandons",
            crate::suite::fake::pty_spawn_timeout_abandons,
        );
    }

    #[test]
    fn pty_input_cancel_races() {
        crate::suite::harness::bounded(
            "pty_input_cancel_races",
            crate::suite::fake::pty_input_cancel_races,
        );
    }

    #[test]
    fn pty_resize_settled() {
        crate::suite::harness::bounded(
            "pty_resize_settled",
            crate::suite::fake::pty_resize_settled,
        );
    }

    #[test]
    fn pty_close_hung_pseudoconsole() {
        crate::suite::harness::bounded(
            "pty_close_hung_pseudoconsole",
            crate::suite::fake::pty_close_hung_pseudoconsole,
        );
    }

    #[test]
    fn tree_unit_unknown() {
        crate::suite::harness::bounded("tree_unit_unknown", crate::suite::fake::tree_unit_unknown);
    }

    #[test]
    fn backup_publish_outcomes() {
        crate::suite::harness::bounded(
            "backup_publish_outcomes",
            crate::suite::fake::backup_publish_outcomes,
        );
    }

    #[test]
    fn trace_flush_after_failed_write() {
        crate::suite::harness::bounded(
            "trace_flush_after_failed_write",
            crate::suite::fake::trace_flush_after_failed_write,
        );
    }
}
