//! The project threshold compares observed subscription use to its effective setting.

use super::{
    AccountGateStop, AccountLimitGate, AccountPlanGate, AccountRecord, Check, GateKind,
    LimitGateState, Store, StoreError, floor_percent, parse_limit_timestamp, timestamp, unmeasured,
    used_up,
};
use crate::{
    store::limit_policy::{ThresholdStop, ThresholdWindow},
    usage::forecast::RESET_TOLERANCE_MS,
    wire::{
        accounts::{
            AccountKind, AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict,
        },
        projects::ProjectOrigin,
    },
};

pub(super) fn numeric_window(window: &AccountLimitWindow, at: i64) -> Option<f64> {
    if let Some(reset) = window.resets_at.as_deref()
        && parse_limit_timestamp(reset).is_none_or(|end| end <= at)
    {
        return None;
    }
    window.used_percent.as_ref()?.as_f64()
}

pub(super) fn fresh(reading: &AccountLimitReading, at: i64, fresh_ms: i64) -> bool {
    reading
        .age_ms(at)
        .is_some_and(|age| (0..=fresh_ms).contains(&age))
}

fn blocked_windows(
    reading: &AccountLimitReading,
    limit: u8,
    at: i64,
) -> impl Iterator<Item = (&AccountLimitWindow, f64, Option<i64>)> {
    reading.windows.iter().filter_map(move |window| {
        let used = numeric_window(window, at)?;
        (!window.reached && used >= f64::from(limit) && used < 100.0).then(|| {
            (
                window,
                used,
                window.resets_at.as_deref().and_then(parse_limit_timestamp),
            )
        })
    })
}

/// Positive and current evidence that the vendor has exhausted an account window.
pub(crate) fn exhausted(row: &AccountRecord, at: i64, fresh_ms: i64) -> Option<AccountLimitGate> {
    let reading = row.account.limits.as_ref()?;
    super::full_window(row, at, fresh(reading, at, fresh_ms))
}

pub(crate) fn applies(
    store: &Store,
    row: &AccountRecord,
    project: &str,
) -> Result<bool, StoreError> {
    Ok(row.account.kind == AccountKind::Subscription
        && !unmeasured(&row.account)
        && store.project(project)?.is_some_and(|project| {
            project.removed_at.is_none() && project.origin != ProjectOrigin::Sandbox
        }))
}

pub(crate) fn check(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    at: i64,
    fresh_ms: i64,
) -> Result<Option<Check>, StoreError> {
    check_except_stop(store, row, project, at, fresh_ms, None)
}

pub(super) fn check_except_stop(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    at: i64,
    fresh_ms: i64,
    except: Option<&AccountGateStop>,
) -> Result<Option<Check>, StoreError> {
    if !applies(store, row, project)? {
        return Ok(None);
    }

    let limit = store.limit_policy(Some(project))?.effective.used_percent;
    let check = |gate| Check {
        kind: GateKind::ProjectThreshold,
        limit,
        gate,
    };
    let reading = row
        .account
        .limits
        .as_ref()
        .filter(|reading| reading.age_ms(at).is_some_and(|age| age >= 0));
    if used_up(row, at).is_some() {
        return Ok(None);
    }
    let covered =
        |name: Option<&str>, reset| except.is_some_and(|stop| stop_window(stop, name, reset, at));
    if let Some(reading) = reading {
        let blocking = blocked_windows(reading, limit, at)
            .filter(|(window, _, reset)| !covered(Some(&window.name), *reset))
            // An undated sample cannot establish a new stop after it goes stale.
            .filter(|(_, _, reset)| reset.is_some() || fresh(reading, at, fresh_ms))
            .max_by_key(|(_, _, reset)| (reset.is_none(), *reset));
        if let Some((window, used, reset)) = blocking {
            return Ok(Some(check(AccountLimitGate {
                state: LimitGateState::At,
                percent: Some(floor_percent(used)),
                window: Some(window.name.clone()),
                resets_at: reset.map(timestamp),
            })));
        }
    }
    if let Some(hold) = active_hold(store, row, project, limit, at, fresh_ms)? {
        let reset = hold
            .stop
            .resets_at
            .as_deref()
            .and_then(parse_limit_timestamp);
        let (window, reset) = if covered(hold.stop.window.as_deref(), reset) {
            let Some(other) = hold
                .windows
                .iter()
                .find(|window| !covered(Some(&window.name), window.resets_at))
            else {
                return Ok(None);
            };
            (Some(other.name.clone()), other.resets_at)
        } else {
            (hold.stop.window, reset)
        };
        return Ok(Some(check(AccountLimitGate {
            state: LimitGateState::At,
            percent: hold.stop.percent,
            window,
            resets_at: reset.filter(|reset| *reset > at).map(timestamp),
        })));
    }
    Ok(None)
}

pub(super) fn add_refusal_settings(
    store: &Store,
    project: &str,
    refusal: &mut crate::wire::common::Error<crate::wire::common::ErrorCode>,
) -> Result<(), StoreError> {
    refusal
        .details
        .insert("project_id".into(), serde_json::json!(project));
    refusal
        .details
        .insert("settings".into(), serde_json::json!("account_limit_policy"));
    let saved = store.effective_account_plan(project)?;
    if saved.plan.allowed.is_empty()
        && saved.plan.overflow.is_empty()
        && saved.plan.accounts.is_none()
    {
        refusal
            .details
            .insert("accounts_selected".into(), serde_json::json!(false));
    }
    Ok(())
}

fn active_hold(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    limit: u8,
    at: i64,
    fresh_ms: i64,
) -> Result<Option<ThresholdStop>, StoreError> {
    let Some(hold) = store.threshold_stop(project, &row.account.id)? else {
        return Ok(None);
    };
    if let Some(reading) = &row.account.limits {
        let proof_at = store.limit_evidence_at(&row.account.id, reading)?;
        if relieved(&hold, reading, proof_at, limit, (at, fresh_ms)) {
            return Ok(None);
        }
    }
    Ok(Some(hold))
}

pub(crate) fn room_evidence(
    reading: &AccountLimitReading,
    limit: u8,
    at: i64,
    fresh_ms: i64,
) -> bool {
    fresh(reading, at, fresh_ms)
        && !reading.incomplete
        && reading.verdict != LimitVerdict::Unknown
        && reading
            .windows
            .iter()
            .any(|window| numeric_window(window, at).is_some())
        && reading.windows.iter().all(|window| {
            !window.reached
                && (window.used_percent.is_none()
                    || numeric_window(window, at).is_some_and(|used| used < f64::from(limit)))
        })
}

pub(crate) fn relieved(
    hold: &ThresholdStop,
    reading: &AccountLimitReading,
    proof_at: Option<i64>,
    limit: u8,
    (at, fresh_ms): (i64, i64),
) -> bool {
    let Some(proof_at) = proof_at.filter(|proof| *proof > hold.stopped_at && *proof <= at) else {
        return false;
    };
    if !room_evidence(reading, limit, at, fresh_ms) {
        return false;
    }
    hold.windows.iter().all(|old| {
        reading.windows.iter().any(|window| {
            if old.name != window.name || numeric_window(window, at).is_none() {
                return false;
            }
            let old_window_lifted = old.resets_at.is_none_or(|end| {
                proof_at >= end
                    || window
                        .resets_at
                        .as_deref()
                        .and_then(parse_limit_timestamp)
                        .is_some_and(|reset| {
                            reset > end
                                && reset.abs_diff(end) > RESET_TOLERANCE_MS
                                && matches!(
                                    reading.source,
                                    LimitSource::ClaudeUsageCommand
                                        | LimitSource::ClaudeUsageControl
                                        | LimitSource::CodexAppServer
                                        | LimitSource::AgyUsage
                                )
                        })
            });
            limit > hold.stop.limit_percent || old_window_lifted
        })
    })
}

/// An undated observation can still belong to an admitted dated window.
fn same_window(saved: Option<i64>, observed: Option<i64>) -> bool {
    saved
        .zip(observed)
        .is_none_or(|(saved, observed)| saved.abs_diff(observed) <= RESET_TOLERANCE_MS)
}

/// A Continue can pass only the window that stopped its generation.
pub(super) fn stop_window(
    stop: &AccountGateStop,
    name: Option<&str>,
    reset: Option<i64>,
    at: i64,
) -> bool {
    let stopped_reset = stop.resets_at.as_deref().and_then(parse_limit_timestamp);
    stop.window.is_some()
        && stop.window.as_deref() == name
        && stopped_reset.is_none_or(|end| end > at)
        && same_window(stopped_reset, reset)
}

pub(super) fn counting_percent(row: &AccountRecord, at: i64, fresh_ms: i64) -> Option<u8> {
    let reading = row.account.limits.as_ref()?;
    if !fresh(reading, at, fresh_ms) || reading.verdict == LimitVerdict::Unknown {
        return None;
    }
    reading
        .windows
        .iter()
        .filter_map(|window| numeric_window(window, at))
        .max_by(f64::total_cmp)
        .map(floor_percent)
        .filter(|percent| *percent < 100)
}

/// Permission for a single generation. Only the windows present at a named owner start qualify.
pub(crate) struct Permission {
    account: String,
    windows: Vec<ThresholdWindow>,
    admitted_limit: u8,
}

impl Permission {
    pub(crate) fn retain_stop_window(&mut self, stop: &AccountGateStop, at: i64) {
        self.windows
            .retain(|window| stop_window(stop, Some(&window.name), window.resets_at, at));
    }

    pub(crate) fn update(&mut self, row: &AccountRecord, at: i64, fresh_ms: i64) {
        self.windows
            .retain(|old| old.resets_at.is_none_or(|end| end > at));
        let Some(reading) = row
            .account
            .limits
            .as_ref()
            .filter(|reading| fresh(reading, at, fresh_ms))
        else {
            return;
        };
        self.windows.retain_mut(|old| {
            let Some((used, reset)) = reading.windows.iter().find_map(|window| {
                if old.name != window.name {
                    return None;
                }
                Some((
                    numeric_window(window, at)?,
                    window.resets_at.as_deref().and_then(parse_limit_timestamp),
                ))
            }) else {
                return true;
            };
            if !same_window(old.resets_at, reset) {
                return false;
            }
            if old.resets_at.is_none() {
                if !reading.incomplete
                    && reading.verdict == LimitVerdict::Room
                    && used < f64::from(self.admitted_limit)
                {
                    return false;
                }
                old.resets_at = reset;
            }
            true
        });
    }

    fn covers(&self, row: &AccountRecord, window: &AccountLimitWindow, reset: Option<i64>) -> bool {
        self.account == row.account.id
            && self
                .windows
                .iter()
                .any(|old| old.name == window.name && same_window(old.resets_at, reset))
    }
}

pub(crate) fn permission(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    (at, fresh_ms): (i64, i64),
    confirmed_full: bool,
) -> Result<Option<Permission>, StoreError> {
    let Some(project) = project else {
        return Ok(None);
    };
    if !applies(store, row, project)? {
        return Ok(None);
    }
    let limit = store.limit_policy(Some(project))?.effective.used_percent;
    let mut windows: Vec<_> = active_hold(store, row, project, limit, at, fresh_ms)?
        .into_iter()
        .flat_map(|hold| hold.windows)
        .filter(|window| window.resets_at.is_none_or(|end| end > at))
        .collect();
    if let Some(reading) = &row.account.limits {
        for window in &reading.windows {
            let reset = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            if (reset.is_some() || fresh(reading, at, fresh_ms))
                && numeric_window(window, at).is_some_and(|used| {
                    used >= f64::from(limit)
                        && (confirmed_full || (!window.reached && used < 100.0))
                })
                && !windows
                    .iter()
                    .any(|old| old.name == window.name && same_window(old.resets_at, reset))
            {
                windows.push(ThresholdWindow {
                    name: window.name.clone(),
                    resets_at: reset,
                });
            }
        }
    }
    Ok((!windows.is_empty()).then(|| Permission {
        account: row.account.id.clone(),
        windows,
        admitted_limit: limit,
    }))
}

/// A running generation needs a fresh crossing. A standing hold alone only blocks admission.
pub(crate) fn running(
    row: &AccountRecord,
    limit: u8,
    (at, fresh_ms): (i64, i64),
    permission: Option<&Permission>,
) -> Option<Check> {
    let reading = row
        .account
        .limits
        .as_ref()
        .filter(|reading| fresh(reading, at, fresh_ms))?;
    if exhausted(row, at, fresh_ms).is_some() {
        return None;
    }
    let (window, used, reset) = blocked_windows(reading, limit, at)
        .filter(|(window, _, reset)| {
            !permission.is_some_and(|right| right.covers(row, window, *reset))
        })
        .max_by_key(|(_, _, reset)| (reset.is_none(), *reset))?;
    Some(Check {
        kind: GateKind::ProjectThreshold,
        limit,
        gate: AccountLimitGate {
            state: LimitGateState::At,
            percent: Some(floor_percent(used)),
            window: Some(window.name.clone()),
            resets_at: reset.map(timestamp),
        },
    })
}

pub(crate) fn live(row: &AccountRecord, limit: u8, at: i64, fresh_ms: i64) -> bool {
    running(row, limit, (at, fresh_ms), None).is_some()
}

pub(crate) fn remember(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    check: &Check,
    at: i64,
    permission: Option<&Permission>,
) -> Result<(), StoreError> {
    let Some(reading) = &row.account.limits else {
        return Ok(());
    };
    let windows = blocked_windows(reading, check.limit, at)
        .filter(|(window, _, reset)| {
            !permission.is_some_and(|right| right.covers(row, window, *reset))
        })
        .map(|(window, _, resets_at)| ThresholdWindow {
            name: window.name.clone(),
            resets_at,
        })
        .collect();
    store.put_threshold_stop(
        project,
        &row.account.id,
        &ThresholdStop {
            stopped_at: at,
            stop: check.stop_record(),
            windows,
        },
    )
}

// When the project threshold participates, compare all configured bounds on the same
// scale. Vendor exhaustion is handled before adding a threshold gate.
pub(super) fn order(gates: &mut [Check]) {
    gates.sort_by_key(|check| (check.kind == GateKind::VendorLimit, check.limit));
}

pub(super) fn insert(gates: &mut Vec<AccountPlanGate>, check: Check) {
    gates.push(AccountPlanGate {
        kind: check.kind,
        limit_percent: Some(check.limit),
        gate: check.gate,
        vendor_percent: None,
    });
    gates.sort_by_key(|gate| (gate.kind == GateKind::VendorLimit, gate.limit_percent));
}
