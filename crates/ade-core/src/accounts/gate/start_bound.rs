//! The start bound for work that nobody pressed for (pick.md, "The two bounds of room").
//!
//! A person's press and an agent's own start go on to the vendor's stop. What the queue gives by
//! itself for somebody other than a person, a task or a return, waits below it, where the vendor
//! may charge extra. A letter that wakes an agent does not keep the bound yet.

use serde_json::json;

use super::{
    AccountLimitGate, AccountRecord, LimitGateState, floor_percent, parse_limit_timestamp,
    threshold, timestamp, unmeasured, used_up,
};
use crate::{
    accounts::limits::Policy,
    ipc::error,
    pick::Purpose,
    supervisor::Service,
    wire::{
        accounts::{AccountKind, Payer},
        common::{Error, ErrorCode},
    },
};

pub(crate) const REACHED: &str = "start_bound_reached";

/// Whether a start is held at the start bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum StartBound {
    /// A person's press, an agent's own start and what adehq brings back go as before.
    #[default]
    Open,
    /// Automatic work: a queued task or return that no person gave.
    AutomaticWork,
}

/// The window that holds automatic work, with the bound that it is held at.
pub(crate) struct Held {
    pub(crate) limit: u8,
    pub(crate) gate: AccountLimitGate,
}

/// The window at the start bound and below the vendor's stop, by the stored reading: of several
/// the one that resets last, an undated one before a dated. `Room` decides with the proof of this
/// very moment that the vendor charges no extra, and the bound on the record is the one it decided
/// by.
pub(crate) fn held(service: &Service, row: &AccountRecord, at: i64) -> Option<Held> {
    held_under(&service.accounts.limits, row, at)
}

/// The same by the settings alone, for a reader that has no service at hand.
pub(crate) fn held_under(limits: &Policy, row: &AccountRecord, at: i64) -> Option<Held> {
    let account = &row.account;
    if account.kind != AccountKind::Subscription
        || account.payer() == Payer::Key
        || unmeasured(account)
        || used_up(row, at).is_some()
    {
        return None;
    }
    let reading = account
        .limits
        .as_ref()
        .filter(|reading| reading.age_ms(at).is_some_and(|age| age >= 0))?;
    let proved_off = row.vendor_off(at).is_some();
    let room = limits.room_percent;
    let (window, used, reset) = reading
        .windows
        .iter()
        .filter_map(|window| {
            let used = threshold::numeric_window(window, at)?;
            let reset = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            // A full window is the vendor's own stop.
            (!window.reached && used < 100.0 && room.full_for(Purpose::Start, used, proved_off))
                .then_some((window, used, reset))
        })
        // An undated sample cannot hold a start after it goes stale.
        .filter(|(_, _, reset)| reset.is_some() || threshold::fresh(reading, at, limits.fresh_ms))
        .max_by_key(|(_, _, reset)| (reset.is_none(), *reset))?;
    Some(Held {
        limit: room.percent_for(Purpose::Start, proved_off),
        gate: AccountLimitGate {
            state: LimitGateState::At,
            percent: Some(floor_percent(used)),
            window: Some(window.name.clone()),
            resets_at: reset.map(timestamp),
        },
    })
}

/// The refusal of a start that keeps the bound, with the account, the window and its reset.
pub(crate) fn refusal(
    service: &Service,
    row: &AccountRecord,
    at: i64,
    bound: StartBound,
) -> Option<Error<ErrorCode>> {
    if bound == StartBound::Open {
        return None;
    }
    let held = held(service, row, at)?;
    let mut details = json!({
        "account_id": row.account.id,
        "reason": REACHED,
        "limit_percent": held.limit,
    });
    if let Some(percent) = held.gate.percent {
        details["percent"] = json!(percent);
    }
    if let Some(window) = &held.gate.window {
        details["window"] = json!(window);
    }
    if let Some(resets_at) = &held.gate.resets_at {
        details["resets_at"] = json!(resets_at);
    }
    Some(error(
        ErrorCode::AccountUnusable,
        "The account is almost at its subscription limit",
        false,
        details,
    ))
}
