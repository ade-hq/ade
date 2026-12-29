//! The writer and adapter evidence for a role's rest state.

use serde_json::json;

use crate::{
    claude::Generation,
    ipc::error,
    wire::{
        agents::{AccountClient, AdapterState, AdapterVerification},
        common::ErrorCode,
    },
};

use super::{Failure, Manager, input::Writer};

pub(crate) enum Rest<'a> {
    /// `last_write` is the tab's last input when rest was checked.
    Ready {
        at: &'a str,
        last_write: Option<i64>,
    },
    Working,
    DraftPossible,
    NeedsOwner,
    NoSource,
}

impl Manager {
    /// Every open generation of this account must have proved its rest.
    pub(crate) fn claude_account_idle(
        &self,
        store: &crate::store::Store,
        account: &str,
    ) -> Result<bool, crate::store::StoreError> {
        for (id, generation) in store.live_account_generations(account)? {
            let Some(adapter) = store.claude_generation(&id, generation)? else {
                return Ok(false);
            };
            if !matches!(self.role_rest(&id, &adapter), Rest::Ready { .. }) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Inspect under the caller's store lock.
    pub(crate) fn role_rest<'a>(&self, id: &str, adapter: &'a Generation) -> Rest<'a> {
        if adapter.binding.client != AccountClient::ClaudeCode {
            return Rest::NoSource;
        }
        let Some(session) = self.get(id) else {
            return Rest::Working;
        };
        let Some(process) = session
            .running()
            .filter(|p| p.generation == adapter.generation)
        else {
            return Rest::Working;
        };
        if process.ownership_waits()
            || matches!(
                adapter.binding.state,
                AdapterState::WaitingApproval | AdapterState::AtLimit
            )
        {
            return Rest::NeedsOwner;
        }
        let last_write = process.writer.last_write();
        if process.writer.line_stands() {
            return Rest::DraftPossible;
        }
        if process.managed_busy()
            || session.moving().is_some()
            || !process.writer.resting_since(last_write)
            || adapter.binding.session.verification != AdapterVerification::Verified
            || !adapter.confirmed_idle(last_write)
        {
            return Rest::Working;
        }
        let Some(at) = adapter.binding.idle_confirmed_at.as_deref() else {
            return Rest::Working;
        };
        Rest::Ready { at, last_write }
    }
}

/// Whether the agent is confirmed idle and no unsent line may go with its tab (control.md 7.1).
/// Whatever ends a tab because it stands asks this.
pub(super) fn stands(adapter: &Generation, writer: &Writer, last_write: Option<i64>) -> bool {
    adapter.confirmed_idle(last_write) && !writer.line_stands()
}

/// Whether an Antigravity turn is over (accounts.md 4.4): the client's `Stop` says so, no Enter came
/// since, which begins a turn before the client reports it, and no unsent line may go with the tab.
/// An open dialog takes the end back (adapters.md 6.5).
pub(super) fn antigravity_stands(adapter: &Generation, writer: &Writer) -> bool {
    adapter
        .turn
        .reported_end()
        .is_some_and(|end| writer.entered().is_none_or(|at| at < end))
        && !writer.line_stands()
}

/// The refusal of a stop that waited for the agent to stand. It names the draft when that alone
/// kept the tab.
pub(super) fn not_idle(adapter: &Generation, writer: &Writer) -> Failure {
    refused(adapter.confirmed_idle(writer.last_write()) && writer.line_stands())
}

pub(super) fn refused(drafted: bool) -> Failure {
    let details = if drafted {
        json!({"reason": "draft_possible"})
    } else {
        json!({})
    };
    error(
        ErrorCode::NotIdle,
        "The agent did not confirm idle",
        true,
        details,
    )
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    use ade_platform::{PlatformError, PtyInput, fake};

    use crate::pty::input::Writer;

    /// What reached the tab, byte for byte.
    #[derive(Clone, Default)]
    struct Tab(Arc<Mutex<Vec<u8>>>);

    impl PtyInput for Tab {
        fn write(&mut self, bytes: &[u8], _: Duration) -> Result<usize, PlatformError> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
    }

    impl Tab {
        /// Exactly `expected` arrives, and nothing follows it.
        #[track_caller]
        fn holds(&self, expected: &[u8]) {
            let end = Instant::now() + Duration::from_secs(5);
            while self.0.lock().unwrap().len() < expected.len() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(*self.0.lock().unwrap(), expected);
        }
    }

    fn writer() -> (Arc<Writer>, Tab) {
        let root = tempfile::tempdir().unwrap();
        let config = fake::FakeConfig::new(root.path().canonicalize().unwrap());
        let (platform, _machine) = fake::platform(config).unwrap();
        let tab = Tab::default();
        let writer = Writer::start(
            Box::new(tab.clone()),
            1024,
            "fixture".into(),
            platform.trace.clone(),
            Arc::default(),
        );
        (writer, tab)
    }

    #[test]
    fn a_handover_hold_refuses_terminal_input() {
        let (writer, tab) = writer();
        let pending = writer.reserve_input(1).unwrap();
        writer.hold_for_handover();
        assert!(!writer.resting_since(None));
        assert!(writer.reserve_input(1).is_err());
        assert!(pending.submit(b"x".to_vec()).is_err());
        tab.holds(b"");
        let reply = b"\x1b[1;1R";
        assert!(writer.priority(reply.to_vec()).is_ok());
        tab.holds(reply);
        writer.release_handover_hold();
        assert!(writer.resting_since(writer.last_write()));
        let _ = writer.reserve_input(1).unwrap().submit(b"x".to_vec());
        tab.holds(b"\x1b[1;1Rx");
        writer.stop();
    }

    #[test]
    fn a_pending_reservation_keeps_the_writer_from_rest() {
        let (writer, tab) = writer();
        let pending = writer.reserve_input(1).unwrap();
        assert!(!writer.resting_since(None));
        tab.holds(b"");
        drop(pending);
        assert!(writer.resting_since(None));
        writer.stop();
    }

    #[test]
    fn input_invalidates_the_previous_rest_check() {
        let (writer, tab) = writer();
        let judged = writer.last_write();
        let _ = writer.reserve_input(1).unwrap().submit(b"x".to_vec());
        tab.holds(b"x");
        assert!(!writer.resting_since(judged));
        assert!(writer.resting_since(writer.last_write()));
        writer.stop();
    }
    #[test]
    fn a_key_written_after_the_idle_check_fences_the_return_stop() {
        let (writer, tab) = writer();
        let seen = writer.owner_input().position;
        assert!(writer.resting_since(None));
        let completion = writer
            .reserve_input(1)
            .unwrap()
            .submit(b"x".to_vec())
            .unwrap();
        assert_eq!(completion.blocking_recv().unwrap().unwrap(), 1);
        assert!(writer.resting_since(writer.last_write()));
        assert_eq!(writer.owner_input().position, seen + 1);
        assert!(
            !writer.stop_after_return(seen),
            "a newer key must fence the stop"
        );
        tab.holds(b"x");
        writer.stop();
    }
}
