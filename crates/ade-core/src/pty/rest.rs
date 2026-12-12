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
        if last_write.is_some_and(|at| adapter.last_prompt_submit.is_none_or(|prompt| at > prompt))
        {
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
