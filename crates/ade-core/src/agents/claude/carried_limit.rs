//! The limit that a session stood at when its generation ended. The next generation of the same
//! session on the same account that nobody told anything still stands at it (docs/contracts/recovery.md,
//! a role that stands at its limit).
use serde::{Deserialize, Serialize};

use super::Generation;
use crate::{
    agents::waits::limit_reset_id,
    supervisor::timestamp,
    wire::agents::{AdapterLimit, AdapterLimitKind, AdapterLimitSource, AdapterNote, AdapterState},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CarriedLimit {
    /// The generation whose turn the limit cut, and when.
    pub(crate) generation: u64,
    pub(crate) since: i64,
    pub(crate) resets_at: Option<i64>,
    /// A person stopped it since, so adehq does not make it go on by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) by_person: bool,
}

/// A stop of this generation that it has left since, with the time adehq saw it and its named reset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LeftLimit {
    pub(crate) since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resets_at: Option<i64>,
}

impl Generation {
    /// The stop that this generation has left, until a turn after it has ended well.
    pub(crate) fn left_limit(&self) -> Option<&LeftLimit> {
        self.left_limit
            .as_ref()
            .filter(|left| self.ended_well_at().is_none_or(|at| at <= left.since))
    }

    /// The rollout can show a stop that the display never stood at.
    pub(in crate::agents) fn remember_left_limit(&mut self, since: i64) {
        if self.left_limit().is_none_or(|left| since > left.since) {
            self.left_limit = Some(LeftLimit {
                since,
                resets_at: None,
            });
        }
    }

    /// Keep the stop that this generation stands at, before anything of it changes. An earlier
    /// generation keeps its own.
    pub(crate) fn leaves_limit(&mut self) {
        self.left_limit = self.left_limit().cloned();
        if self.binding.state == AdapterState::AtLimit
            && self.carried().is_none()
            && self.left_limit.is_none()
        {
            let time = crate::wire::accounts::parse_limit_timestamp;
            let limit = self.binding.limit.as_ref();
            let resets_at = limit
                .and_then(|limit| limit.resets_at.as_deref())
                .and_then(time);
            self.left_limit =
                time(&self.binding.state_since).map(|since| LeftLimit { since, resets_at });
        }
    }

    /// The limit that it left was the one of an earlier generation.
    pub(in crate::agents) fn forgets_left_limit(&mut self) {
        self.left_limit = None;
    }

    /// The client has gone on from its limit, or adehq no longer knows where it is.
    pub(in crate::agents) fn clears_limit(&mut self) {
        self.leaves_limit();
        self.binding.limit = None;
    }

    pub(crate) fn unfinished_undated_carry(&self) -> Option<&CarriedLimit> {
        self.carried_limit.as_ref().filter(|limit| {
            limit.resets_at.is_none() && self.turn.done_at.is_none_or(|at| at <= limit.since)
        })
    }

    /// Show the saved limit while the resumed generation has had no message.
    pub(crate) fn takes_up_limit(&mut self, at: i64) {
        let Some(carried) = self.carried_limit.clone() else {
            return;
        };
        self.binding.limit = Some(AdapterLimit {
            kind: AdapterLimitKind::UsageLimit,
            resets_at: carried.resets_at.map(timestamp),
            source: AdapterLimitSource::Forwarder,
        });
        self.state(AdapterState::AtLimit, at);
        self.binding.state_since = timestamp(carried.since);
        // With `--print` the client says nothing of being idle, and it has no wait of its own.
        if self.binding.notes.contains(&AdapterNote::ManagedDialogue) {
            self.binding.idle_confirmed_at = Some(timestamp(at));
        }
    }

    /// The limit of an earlier generation, while this one still stands at it.
    pub(crate) fn carried(&self) -> Option<&CarriedLimit> {
        self.carried_limit.as_ref().filter(|carried| {
            self.binding.state == AdapterState::AtLimit
                && self.binding.state_since == timestamp(carried.since)
        })
    }

    /// The resumed client has said nothing yet of a session that stood at its limit.
    pub(crate) fn takes_up_limit_soon(&self) -> bool {
        self.carried_limit.is_some()
            && !self.began_turn()
            && matches!(
                self.binding.state,
                AdapterState::Starting | AdapterState::Unknown
            )
    }

    /// Whether this ended generation only stood at a limit where a person had stopped the agent.
    pub(crate) fn stood_where_a_person_stopped(&self) -> bool {
        self.ended_in == Some(AdapterState::AtLimit)
            && !self.began_turn()
            && self.carried_limit.as_ref().is_some_and(|one| one.by_person)
    }

    /// The id of the wait `limit_reset` at the limit it came to at `since`. One limit has one id,
    /// however often the session is resumed at it.
    pub(crate) fn limit_reset_id(&self, since: i64) -> String {
        let generation = self
            .carried()
            .map_or(self.generation, |carried| carried.generation);
        limit_reset_id(generation, since)
    }
}
