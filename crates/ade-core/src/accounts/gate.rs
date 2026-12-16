//! The owner's subscription ceilings and project shares (accounts.md 4.4).
//!
//! Gates are computed from the stored reading and the usage ledger whenever
//! they are needed. Nothing here is stored.

use serde_json::{Number, json};

use super::{Result, get, store_error};
use crate::{
    ipc::error,
    store::{AccountRecord, Store, StoreError},
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            AccountClient, AccountGateStop, AccountKind, AccountLimitGate, AccountLimitReading,
            AccountLimitWindow, AccountProjectShare, LimitGateKind, LimitGateState, LimitVerdict,
            parse_limit_timestamp,
        },
        common::{Error, ErrorCode},
        projects::ProjectOrigin,
    },
};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;

/// The gates every start and every running generation passes, in order.
/// Team shares (vision 35) join this list as a third kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateKind {
    Ceiling,
    ProjectShare,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Check {
    pub(crate) kind: GateKind,
    pub(crate) limit: u8,
    pub(crate) gate: AccountLimitGate,
}

impl Check {
    /// The refusal reason of a gate that is reached or unknown (accounts.md 6.4).
    pub(crate) fn reason(&self) -> Option<&'static str> {
        match (self.kind, self.gate.state) {
            (GateKind::Ceiling, LimitGateState::At) => Some("ceiling_reached"),
            (GateKind::Ceiling, LimitGateState::Unknown) => Some("ceiling_unknown"),
            (GateKind::ProjectShare, LimitGateState::At) => Some("share_reached"),
            (GateKind::ProjectShare, LimitGateState::Unknown) => Some("share_unknown"),
            _ => None,
        }
    }

    /// The refusal of a start (accounts.md 4.4, 6.4).
    fn refusal(&self, account: &str) -> Option<Error<ErrorCode>> {
        let reason = self.reason()?;
        let mut details = json!({
            "account_id": account,
            "reason": reason,
            "limit_percent": self.limit,
        });
        if self.gate.state == LimitGateState::At {
            if let Some(percent) = self.gate.percent {
                details["percent"] = json!(percent);
            }
            if let Some(window) = &self.gate.window {
                details["window"] = json!(window);
            }
            if let Some(resets_at) = &self.gate.resets_at {
                details["resets_at"] = json!(resets_at);
            }
        }
        Some(error(
            ErrorCode::AccountUnusable,
            match reason {
                "ceiling_reached" => "The account reached its subscription ceiling",
                "ceiling_unknown" => {
                    "The account's limits are unknown, so its ceiling cannot be checked"
                }
                "share_reached" => "The project reached its share of this subscription",
                _ => "The account's limits are unknown, so the project's share cannot be checked",
            },
            false,
            details,
        ))
    }

    /// The stop as the generation's binding records it for the role header.
    pub(crate) fn stop_record(&self) -> AccountGateStop {
        AccountGateStop {
            gate: match self.kind {
                GateKind::Ceiling => LimitGateKind::Ceiling,
                GateKind::ProjectShare => LimitGateKind::ProjectShare,
            },
            limit_percent: self.limit,
            percent: self.gate.percent,
            window: self.gate.window.clone(),
            resets_at: self.gate.resets_at.clone(),
        }
    }

    /// A one-line reason for the owner's notification.
    pub(crate) fn describe(&self, label: &str) -> String {
        match self.kind {
            GateKind::Ceiling => format!(
                "Stopped at the end of its turn: {label} reached its {}% ceiling",
                self.limit
            ),
            GateKind::ProjectShare => format!(
                "Stopped at the end of its turn: the project reached its {}% share of {label}",
                self.limit
            ),
        }
    }
}

/// A window that has not reset by the time of the check.
struct Current<'a> {
    window: &'a AccountLimitWindow,
    /// The used percent, 100 for a reached window without one; `None` is unknown.
    used: Option<f64>,
    /// When the window resets; `None` when no end is known.
    end: Option<i64>,
    /// When the window started; `None` when it cannot be told.
    start: Option<i64>,
}

struct Windows<'a> {
    current: Vec<Current<'a>>,
    unknown: bool,
}

pub(crate) fn length_ms(window: &AccountLimitWindow) -> Option<i64> {
    let minutes = match window.window_minutes {
        Some(minutes) => i64::try_from(minutes).ok()?,
        None => match window.name.as_str() {
            "five_hour" => 300,
            name if name == "seven_day" || name.starts_with("seven_day_scoped.") => 10_080,
            _ => return None,
        },
    };
    minutes.checked_mul(MINUTE_MS)
}

fn percent(window: &AccountLimitWindow) -> Option<f64> {
    let used = window.used_percent.as_ref().and_then(Number::as_f64);
    if window.reached {
        Some(used.map_or(100.0, |used| used.max(100.0)))
    } else {
        used
    }
}

/// The windows of the stored reading that still count at `at`. A window whose
/// end has passed has reset and drops out (accounts.md 4.4).
fn windows(reading: Option<&AccountLimitReading>, at: i64) -> Windows<'_> {
    let Some(reading) = reading.filter(|reading| !reading.windows.is_empty()) else {
        return Windows {
            current: Vec::new(),
            unknown: true,
        };
    };
    let read_at = parse_limit_timestamp(&reading.read_at);
    let mut unknown = reading.verdict == LimitVerdict::Unknown;
    let mut current = Vec::new();
    for window in &reading.windows {
        let length = length_ms(window);
        let reset = match window.resets_at.as_deref() {
            Some(reset) => {
                let parsed = parse_limit_timestamp(reset);
                unknown |= parsed.is_none();
                parsed
            }
            None => None,
        };
        let end = reset.or_else(|| read_at.zip(length).map(|(read, length)| read + length));
        if end.is_some_and(|end| end <= at) {
            continue;
        }
        let used = percent(window);
        unknown |= used.is_none();
        // Without a reset time the window may have started a whole length
        // before the reading (accounts.md 4.4).
        let start = length.and_then(|length| reset.or(read_at).map(|from| from - length));
        current.push(Current {
            window,
            used,
            end,
            start,
        });
    }
    Windows { current, unknown }
}

fn floor_percent(value: f64) -> u8 {
    // Shares and percentages lie in 0..=100; the cast saturates otherwise.
    value.clamp(0.0, 100.0).floor() as u8
}

fn gate(state: LimitGateState) -> AccountLimitGate {
    AccountLimitGate {
        state,
        percent: None,
        window: None,
        resets_at: None,
    }
}

/// The blocking window that lifts last: one without a known end never lifts by time.
fn lifting<'a>(blocking: impl Iterator<Item = (&'a Current<'a>, f64)>) -> AccountLimitGate {
    let mut last: Option<(&Current<'_>, f64)> = None;
    for (window, value) in blocking {
        let later = match last {
            None => true,
            Some((previous, _)) => match (previous.end, window.end) {
                (None, _) => false,
                (Some(_), None) => true,
                (Some(previous), Some(end)) => end > previous,
            },
        };
        if later {
            last = Some((window, value));
        }
    }
    let (window, value) = last.expect("lifting needs a blocking window");
    AccountLimitGate {
        state: LimitGateState::At,
        percent: Some(floor_percent(value)),
        window: Some(window.window.name.clone()),
        resets_at: window.end.map(timestamp),
    }
}

/// The largest use among the windows, for `under` and `none`.
fn largest<'a>(
    values: impl Iterator<Item = (&'a Current<'a>, f64)>,
    state: LimitGateState,
) -> AccountLimitGate {
    let mut top: Option<(&Current<'_>, f64)> = None;
    for (window, value) in values {
        if top.is_none_or(|(_, best)| value > best) {
            top = Some((window, value));
        }
    }
    AccountLimitGate {
        state,
        percent: Some(top.map_or(0, |(_, value)| floor_percent(value))),
        window: top.map(|(window, _)| window.window.name.clone()),
        resets_at: None,
    }
}

/// The subscription ceiling's gate (accounts.md 4.4); `None` without a ceiling.
pub(crate) fn ceiling(
    limit: Option<u8>,
    reading: Option<&AccountLimitReading>,
    at: i64,
) -> Option<AccountLimitGate> {
    let limit = f64::from(limit?);
    if limit == 0.0 {
        return Some(gate(LimitGateState::At));
    }
    let windows = windows(reading, at);
    let used = || {
        windows
            .current
            .iter()
            .filter_map(|window| window.used.map(|used| (window, used)))
    };
    if used().any(|(_, used)| used >= limit) {
        return Some(lifting(used().filter(|(_, used)| *used >= limit)));
    }
    if windows.unknown {
        return Some(gate(LimitGateState::Unknown));
    }
    Some(largest(used(), LimitGateState::Under))
}

/// Weighted tokens on the account: the project's own from the first bucket
/// hour onwards and the other projects' from the second (accounts.md 4.4).
pub(crate) type Usage<'a> = dyn FnMut(i64, i64) -> std::result::Result<(i64, i64), StoreError> + 'a;

/// A project's share of a subscription (accounts.md 4.4). The share of a window
/// is U × P / A; the comparison U × P ≥ S × A is exact up to `f64` rounding of
/// whole token counts below 2^53. Without ADE use on the account in the window,
/// all of U was used outside ADE and each project carries the whole of it.
pub(crate) fn share(
    limit: Option<u8>,
    reading: Option<&AccountLimitReading>,
    at: i64,
    usage: &mut Usage<'_>,
) -> std::result::Result<AccountLimitGate, StoreError> {
    if limit == Some(0) {
        return Ok(gate(LimitGateState::At));
    }
    let windows = windows(reading, at);
    let mut unknown = windows.unknown;
    let mut shares = Vec::new();
    let mut at_share = Vec::new();
    for window in &windows.current {
        let Some(used) = window.used else {
            continue;
        };
        let Some(start) = window.start else {
            unknown = true;
            continue;
        };
        // The bucket hour that holds the start counts whole for this project
        // and not at all for the others, so the share errs high: a project
        // may stop early, never late.
        let hour = start.div_euclid(HOUR_MS) * HOUR_MS;
        let others_from = if hour == start { hour } else { hour + HOUR_MS };
        let (project, others) = usage(hour, others_from)?;
        let (project, all) = match project.saturating_add(others) {
            0 => (1.0, 1.0),
            all => (project as f64, all as f64),
        };
        let value = used * project / all;
        if let Some(limit) = limit
            && used * project >= f64::from(limit) * all
        {
            at_share.push((window, value));
        }
        shares.push((window, value));
    }
    if !at_share.is_empty() {
        return Ok(lifting(at_share.into_iter()));
    }
    if unknown {
        let state = if limit.is_some() {
            LimitGateState::Unknown
        } else {
            LimitGateState::None
        };
        return Ok(gate(state));
    }
    let state = if limit.is_some() {
        LimitGateState::Under
    } else {
        LimitGateState::None
    };
    Ok(largest(shares.into_iter(), state))
}

/// Output tokens weigh 5 input tokens for Claude Code and 8 for Codex and
/// other clients, scaled by 20 like the store's other weights.
pub(crate) fn output_weight(client: AccountClient) -> i64 {
    match client {
        AccountClient::ClaudeCode => 100,
        _ => 160,
    }
}

/// The project's share gate on one account, computed from the ledger.
pub(crate) fn project_share(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    limit: Option<u8>,
    at: i64,
) -> std::result::Result<AccountLimitGate, StoreError> {
    let weight = output_weight(row.account.client);
    share(
        limit,
        row.account.limits.as_ref(),
        at,
        &mut |from, others_from| {
            store.account_usage_weights(&row.account.id, project, (from, others_from), weight)
        },
    )
}

/// The gates a start or a running generation of `project` on `row` passes,
/// ceiling first (accounts.md 4.4). Only subscriptions outside sandbox
/// projects have gates.
pub(crate) fn checks(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
) -> std::result::Result<Vec<Check>, StoreError> {
    let mut checks = Vec::new();
    if row.account.kind != AccountKind::Subscription {
        return Ok(checks);
    }
    if let Some(project) = project
        && store
            .project(project)?
            .is_some_and(|row| row.origin == ProjectOrigin::Sandbox)
    {
        return Ok(checks);
    }
    if let Some(limit) = row.account.limit_ceiling_percent
        && let Some(gate) = ceiling(Some(limit), row.account.limits.as_ref(), at)
    {
        checks.push(Check {
            kind: GateKind::Ceiling,
            limit,
            gate,
        });
    }
    if let Some(project) = project
        && let Some(limit) = store.project_share_percent(project)?
    {
        checks.push(Check {
            kind: GateKind::ProjectShare,
            limit,
            gate: project_share(store, row, project, Some(limit), at)?,
        });
    }
    Ok(checks)
}

/// The first gate that stops a running generation: only `at` stops one.
pub(crate) fn stopping(checks: Vec<Check>) -> Option<Check> {
    checks
        .into_iter()
        .find(|check| check.gate.state == LimitGateState::At)
}

/// The refusal of a start of `project` on `row` with the gates as they stand
/// now, without a fresh read: the check right before a spawn (accounts.md 4.4).
pub(crate) fn start_refusal(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    Ok(checks(store, row, project, at)?
        .into_iter()
        .find_map(|check| check.refusal(&row.account.id)))
}

/// Every reached or unknown gate of a start, each with its reason and the
/// reset it names, for a wait that has to see all of its blockers
/// (recovery.md, account eligibility).
pub(crate) fn start_blockers(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
) -> std::result::Result<Vec<(&'static str, Option<i64>)>, StoreError> {
    Ok(checks(store, row, project, at)?
        .into_iter()
        .filter_map(|check| {
            let reason = check.reason()?;
            let reset = (check.gate.state == LimitGateState::At)
                .then(|| {
                    check
                        .gate
                        .resets_at
                        .as_deref()
                        .and_then(parse_limit_timestamp)
                })
                .flatten();
            Some((reason, reset))
        })
        .collect())
}

impl Service {
    /// Refuse a start on an account whose ceiling or project share is reached
    /// or unknown, after one fresh read for an unknown gate (accounts.md 4.4).
    pub(crate) fn check_start_gates(&self, id: &str, project: Option<&str>) -> Result<()> {
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let mut first = true;
        loop {
            let refusal = {
                let store = handle.lock().expect("store poisoned");
                let row = get(&store, id)?;
                let checks = checks(&store, &row, project, now()).map_err(store_error)?;
                let Some(check) = checks.into_iter().find(|check| check.reason().is_some()) else {
                    return Ok(());
                };
                if first && check.gate.state == LimitGateState::Unknown {
                    None
                } else {
                    check.refusal(id)
                }
            };
            if let Some(refusal) = refusal {
                return Err(refusal);
            }
            first = false;
            // The read stores what it finds; its own errors leave the gate unknown.
            let _ = self.read_account_limits(id);
        }
    }

    /// The gates of a start as the store holds them, for the read-only plan (projects.md 2.1): a
    /// reached ceiling or share refuses, an unknown one does not, since the launch reads it then.
    /// Nothing is read from a vendor and nothing is stored.
    pub(crate) fn plan_start_gates(&self, id: &str, project: Option<&str>) -> Result<()> {
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let store = handle.lock().expect("store poisoned");
        let row = get(&store, id)?;
        let refusal = checks(&store, &row, project, now())
            .map_err(store_error)?
            .into_iter()
            .filter(|check| check.gate.state != LimitGateState::Unknown)
            .find_map(|check| check.refusal(id));
        refusal.map_or(Ok(()), Err)
    }

    /// The project's current share of every live subscription (accounts.md 4.4).
    pub(crate) fn project_shares(
        &self,
        store: &Store,
        project: &str,
    ) -> std::result::Result<Vec<AccountProjectShare>, StoreError> {
        let limit = store.project_share_percent(project)?;
        let at = now();
        store
            .accounts()?
            .into_iter()
            .filter(|row| row.account.kind == AccountKind::Subscription)
            .map(|row| {
                Ok(AccountProjectShare {
                    gate: project_share(store, &row, project, limit, at)?,
                    account_id: row.account.id,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
