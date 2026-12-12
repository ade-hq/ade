//! The current writer and adapter evidence required by idle-gated input.

use crate::{
    claude::Generation,
    wire::agents::{AccountClient, AdapterState, AdapterVerification},
};

use super::Manager;

pub(crate) enum Rest<'a> {
    Ready { at: &'a str },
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
        let last_write = process.writer.last_write();
        if drafted(last_write, adapter.last_turn()) {
            return Rest::DraftPossible;
        }
        if session.moving().is_some()
            || !process.writer.resting_since(last_write)
            || adapter.binding.session.verification != AdapterVerification::Verified
            || !adapter.confirmed_idle(last_write)
        {
            return Rest::Working;
        }
        let Some(at) = adapter.binding.idle_confirmed_at.as_deref() else {
            return Rest::Working;
        };
        Rest::Ready { at }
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
    use super::drafted;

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
