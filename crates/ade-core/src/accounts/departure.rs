//! A departure from an account ends before its announced reset where that account's own reading
//! proves that it was reset early (accounts.md 5.3, check 2). One proof for every road.

use super::gate;
use crate::{
    agents::standing::shows_room,
    pick::Purpose,
    store::{Store, StoreError},
    supervisor::Service,
    terminals::now,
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
    /// A person's move: a reading of the account that shows room now.
    Hand,
    /// adehq's own: the reading is taken well after the leave and shows room to spare.
    Itself { project: Option<&'a str> },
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
        let Some((reading, verdict)) = self.own_answer(row.account.limits.as_ref()) else {
            return Ok(false);
        };
        let Some(read_at) = parse_limit_timestamp(&reading.read_at) else {
            return Ok(false);
        };
        if verdict != LimitVerdict::Room || !shows_room(reading, read_at) {
            return Ok(false);
        }
        let By::Itself { project } = by else {
            return Ok(true);
        };
        let Some(left) = store.left_at(role_key, account)? else {
            return Ok(false);
        };
        if read_at < left.saturating_add(EARLY_AFTER_MS) {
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
