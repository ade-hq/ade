//! A departure from an account ends before its announced reset where that account's own reading
//! proves that it was reset early (accounts.md 5.3, check 2). One proof for every road.

use super::gate;
use crate::{
    agents::standing::shows_room,
    pick::Purpose,
    store::{Store, StoreError},
    supervisor::{Service, now},
    wire::{
        accounts::{AccountLimitReading, LimitSource, LimitVerdict, parse_limit_timestamp},
        agents::AccountClient,
    },
};

/// How long after a leave a reading can prove an early reset to adehq by itself.
pub(crate) const EARLY_AFTER_MS: i64 = 15 * 60_000;
/// The room it then asks for below the bound, so that an agent does not go to and fro.
const EARLY_MARGIN: u8 = 10;

#[derive(Clone, Copy)]
pub(crate) enum By<'a> {
    /// A person's move: a reading of the account that shows room now. `since`: where the press
    /// has just asked the account, the earliest time of an answer to it.
    Hand { since: Option<i64> },
    /// adehq's own: the reading is taken well after the leave and shows room to spare.
    Itself { project: Option<&'a str> },
}

/// An account's own whole answer since the role left it.
pub(crate) struct SinceLeft<'a> {
    reading: &'a AccountLimitReading,
    verdict: LimitVerdict,
    answer_at: i64,
    /// When the role left, where that time is kept.
    left: Option<i64>,
}

impl Service {
    /// The account's own answer while it still says something, with what it says. A status line
    /// repeats old figures and has no windows of single models.
    pub(crate) fn own_answer<'a>(
        &self,
        reading: Option<&'a AccountLimitReading>,
    ) -> Option<(&'a AccountLimitReading, LimitVerdict)> {
        let reading = reading.filter(|one| one.source != LimitSource::ClaudeStatusline)?;
        let verdict = reading.verdict_at(now(), Some(self.accounts.limits.fresh_ms));
        (verdict != LimitVerdict::Unknown).then_some((reading, verdict))
    }

    /// The account's own whole answer about itself since the role left it.
    /// An answer from before the leave says nothing of an early reset. Where no time of a leave is
    /// kept, any current one counts.
    pub(crate) fn answer_since_left<'a>(
        &self,
        store: &Store,
        role_key: &str,
        account: &str,
        reading: Option<&'a AccountLimitReading>,
    ) -> Result<Option<SinceLeft<'a>>, StoreError> {
        let Some((reading, verdict)) = self.own_answer(reading) else {
            return Ok(None);
        };
        let Some(answer_at) = store.limit_evidence_at(account, reading)? else {
            return Ok(None);
        };
        let left = store.left_at(role_key, account)?;
        let before = left.is_some_and(|left| answer_at < left);
        Ok((!reading.incomplete && !before).then_some(SinceLeft {
            reading,
            verdict,
            answer_at,
            left,
        }))
    }

    /// Whether the account has just answered in full and shows no room, read no earlier than
    /// `since`. The refusal of a person's move says which of the two it found.
    pub(crate) fn answered_full(
        &self,
        store: &Store,
        account: &str,
        since: i64,
    ) -> Result<bool, StoreError> {
        let Some(row) = store.account(account)? else {
            return Ok(false);
        };
        let Some((reading, verdict)) = self.own_answer(row.account.limits.as_ref()) else {
            return Ok(false);
        };
        Ok(row.limit_failure.is_none()
            && verdict == LimitVerdict::Full
            && !reading.incomplete
            && store
                .limit_evidence_at(account, reading)?
                .is_some_and(|at| at >= since))
    }

    /// Whether the account's own reading proves that the window the role left it on was reset.
    pub(crate) fn reset_early(
        &self,
        store: &Store,
        role_key: &str,
        account: &str,
        by: By<'_>,
    ) -> Result<bool, StoreError> {
        let Some(row) = store.account(account)? else {
            return Ok(false);
        };
        let answer =
            self.answer_since_left(store, role_key, account, row.account.limits.as_ref())?;
        let Some(SinceLeft {
            reading,
            verdict,
            answer_at,
            left,
        }) = answer
        else {
            return Ok(false);
        };
        if verdict != LimitVerdict::Room
            || !parse_limit_timestamp(&reading.read_at).is_some_and(|at| shows_room(reading, at))
        {
            return Ok(false);
        }
        let project = match by {
            By::Hand { since } => return Ok(since.is_none_or(|since| answer_at >= since)),
            By::Itself { project } => project,
        };
        let Some(left) = left else {
            return Ok(false);
        };
        if answer_at < left.saturating_add(EARLY_AFTER_MS) {
            return Ok(false);
        }
        let (limits, at) = (&self.accounts.limits, now());
        let move_bound = limits.room_percent.percent(Purpose::Move);
        let share = gate::share_percent(store, &row, project, at, limits.fresh_ms)?;
        let bound = share.map_or(move_bound, |share| share.min(move_bound));
        let bound = f64::from(bound.saturating_sub(EARLY_MARGIN));
        Ok(reading.windows.iter().all(|window| {
            let used = window.used_percent.as_ref().and_then(|used| used.as_f64());
            used.is_some_and(|used| used <= bound)
        }))
    }

    /// The announced reset of a departure that still keeps the role off the account: `Some(None)`
    /// for one of Qwen Code without an end, `None` where nothing keeps it off.
    pub(crate) fn departure_holds(
        &self,
        store: &Store,
        role_key: &str,
        account: &str,
        by: By<'_>,
    ) -> Result<Option<Option<i64>>, StoreError> {
        Ok(match store.departure(role_key, account)? {
            Some(Some(until)) if until > now() => {
                (!self.reset_early(store, role_key, account, by)?).then_some(Some(until))
            }
            // Qwen Code has no reading that could show room.
            Some(None) => store
                .account(account)?
                .filter(|row| row.account.client == AccountClient::QwenCode)
                .map(|_| None),
            _ => None,
        })
    }
}
