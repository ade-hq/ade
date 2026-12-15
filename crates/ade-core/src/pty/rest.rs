//! The current writer and adapter evidence required by idle-gated input.

use crate::{
    claude::Generation,
    wire::agents::{AccountClient, AdapterState, AdapterVerification},
};

use super::Manager;

pub(crate) enum Rest<'a> {
    /// `last_write` is the tab's last input as judged here: whoever types
    /// does so only while it is still that.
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
    /// Inspect under the caller's store lock. A caller that queues input must
    /// check for intervening input under the writer lock before enqueueing.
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
        if matches!(
            adapter.binding.state,
            AdapterState::WaitingApproval | AdapterState::AtLimit
        ) {
            return Rest::NeedsOwner;
        }
        if session.moving().is_some() || process.writer.handover_held() {
            return Rest::Working;
        }
        let last_write = process.writer.last_write();
        if drafted(last_write, adapter.last_turn()) {
            return Rest::DraftPossible;
        }
        if !process.writer.resting_since(last_write)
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

/// Input may be an unsent draft only if it came after the later of the last
/// prompt and the last turn end: keys typed during a turn, such as the answer
/// to a dialog, are not one once that turn ended (control.md 7.1).
fn drafted(last_write: Option<i64>, last_turn: Option<i64>) -> bool {
    last_write.is_some_and(|at| last_turn.is_none_or(|turn| at > turn))
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    use ade_platform::{PlatformError, PtyInput, fake};

    use super::drafted;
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

    /// `type_if_unchanged` as `type_line` calls it, with the stamp the rest
    /// check judged.
    fn nudge(writer: &Writer, judged: Option<i64>) -> bool {
        writer.type_if_unchanged(
            judged,
            b"line".to_vec(),
            Duration::from_millis(100),
            b"\r".to_vec(),
        )
    }

    #[test]
    fn nothing_is_typed_into_a_tab_a_handover_holds() {
        let (writer, tab) = writer();
        writer.hold_for_handover();
        assert!(!writer.resting_since(None));
        assert!(!nudge(&writer, None));
        tab.holds(b"");
    }

    #[test]
    fn nothing_is_typed_while_input_is_pending() {
        let (writer, tab) = writer();
        let pending = writer.reserve_input(1).unwrap();
        assert!(!writer.resting_since(None));
        assert!(!nudge(&writer, None));
        tab.holds(b"");
        drop(pending);
        assert!(nudge(&writer, None));
        tab.holds(b"line\r");
    }

    #[test]
    fn input_between_the_rest_check_and_the_line_leaves_the_draft_alone() {
        let (writer, tab) = writer();
        let judged = writer.last_write();
        let _ = writer.reserve_input(1).unwrap().submit(b"x".to_vec());
        tab.holds(b"x");
        assert!(!nudge(&writer, judged));
        // The draft stays a draft: no line and no Enter.
        tab.holds(b"x");
        assert!(nudge(&writer, writer.last_write()));
        tab.holds(b"xline\r");
    }

    #[test]
    fn input_during_the_line_waits_behind_its_return() {
        let (writer, tab) = writer();
        assert!(nudge(&writer, None));
        let _ = writer.reserve_input(1).unwrap().submit(b"y".to_vec());
        tab.holds(b"line\ry");
    }

    #[test]
    fn only_input_after_the_latest_prompt_or_turn_end_is_a_draft() {
        // A prompt at 10, a dialog answer at 20, the turn's end at 30.
        assert!(drafted(Some(20), Some(10)));
        assert!(!drafted(Some(20), Some(30)));
        // A line typed after the turn ended.
        assert!(drafted(Some(40), Some(30)));
        // Input into a tab that never had a turn.
        assert!(drafted(Some(5), None));
        assert!(!drafted(None, None));
    }
}
