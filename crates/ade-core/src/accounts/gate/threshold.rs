//! The project threshold compares observed subscription use to its effective setting.

use super::{
    AccountLimitGate, AccountPlanGate, AccountRecord, Check, GateKind, LimitGateState, Store,
    StoreError, floor_percent, parse_limit_timestamp, timestamp, unmeasured,
};
use crate::{
    store::limit_policy::{ThresholdStop, ThresholdWindow},
    wire::{
        accounts::{
            AccountKind, AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict,
        },
        projects::ProjectOrigin,
    },
};

fn numeric_window(window: &AccountLimitWindow, at: i64) -> Option<f64> {
    if let Some(reset) = window.resets_at.as_deref()
        && parse_limit_timestamp(reset).is_none_or(|end| end <= at)
    {
        return None;
    }
    window.used_percent.as_ref()?.as_f64()
}

fn fresh(reading: &AccountLimitReading, at: i64, fresh_ms: i64) -> bool {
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
        (used >= f64::from(limit)).then(|| {
            (
                window,
                used,
                window.resets_at.as_deref().and_then(parse_limit_timestamp),
            )
        })
    })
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
    let account = &row.account;
    if !applies(store, row, project)? {
        return Ok(None);
    }

    let limit = store.limit_policy(Some(project))?.effective.used_percent;
    let check = |gate| Check {
        kind: GateKind::ProjectThreshold,
        limit,
        gate,
    };
    let reading = account
        .limits
        .as_ref()
        .filter(|reading| reading.age_ms(at).is_some_and(|age| age >= 0));
    if let Some(reading) = reading {
        let blocking = blocked_windows(reading, limit, at)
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
    if let Some(hold) = store.threshold_stop(project, &account.id)?
        && !relieved(store, row, &hold, limit, at, fresh_ms)?
    {
        let reset = hold
            .stop
            .resets_at
            .as_deref()
            .and_then(parse_limit_timestamp);
        return Ok(Some(check(AccountLimitGate {
            state: LimitGateState::At,
            percent: hold.stop.percent,
            window: hold.stop.window,
            resets_at: reset.filter(|reset| *reset > at).map(timestamp),
        })));
    }
    Ok(None)
}

pub(crate) fn refusal(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    fresh_ms: i64,
) -> Result<Option<crate::wire::common::Error<crate::wire::common::ErrorCode>>, StoreError> {
    let Some(project) = project else {
        return Ok(None);
    };
    let mut refusal =
        check(store, row, project, at, fresh_ms)?.and_then(|check| check.refusal(&row.account.id));
    if let Some(refusal) = &mut refusal {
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
    }
    Ok(refusal)
}

fn relieved(
    store: &Store,
    row: &AccountRecord,
    hold: &ThresholdStop,
    limit: u8,
    at: i64,
    fresh_ms: i64,
) -> Result<bool, StoreError> {
    let Some(reading) = row.account.limits.as_ref().filter(|reading| {
        fresh(reading, at, fresh_ms)
            && !reading.incomplete
            && reading.verdict != LimitVerdict::Unknown
            && !reading.windows.is_empty()
    }) else {
        return Ok(false);
    };
    let Some(proof_at) = store.limit_evidence_at(&row.account.id, reading)? else {
        return Ok(false);
    };
    if proof_at <= hold.stopped_at
        || proof_at > at
        || reading.windows.iter().any(|window| {
            window.reached || numeric_window(window, at).is_none_or(|used| used >= f64::from(limit))
        })
    {
        return Ok(false);
    }
    Ok(hold.windows.iter().all(|old| {
        reading.windows.iter().any(|window| {
            if old.name != window.name {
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
    }))
}

/// A running generation needs a fresh crossing. A standing hold alone only blocks admission.
pub(crate) fn live(row: &AccountRecord, limit: u8, at: i64, fresh_ms: i64) -> bool {
    row.account.limits.as_ref().is_some_and(|reading| {
        fresh(reading, at, fresh_ms) && blocked_windows(reading, limit, at).next().is_some()
    })
}

pub(crate) fn remember(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    check: &Check,
    at: i64,
) -> Result<(), StoreError> {
    let Some(reading) = &row.account.limits else {
        return Ok(());
    };
    let windows = blocked_windows(reading, check.limit, at)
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

pub(super) fn insert(gates: &mut Vec<AccountPlanGate>, check: Check) {
    let position = gates
        .iter()
        .position(|existing| {
            existing.kind == GateKind::VendorLimit
                || existing.kind == GateKind::Ceiling
                    && existing
                        .limit_percent
                        .is_some_and(|limit| check.limit < limit)
        })
        .unwrap_or(gates.len());
    gates.insert(
        position,
        AccountPlanGate {
            kind: check.kind,
            limit_percent: Some(check.limit),
            gate: check.gate,
            vendor_percent: None,
        },
    );
}
