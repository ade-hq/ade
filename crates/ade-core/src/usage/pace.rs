//! What an account near its limits keeps back from new agents (usage.md 2.8). The rules are the
//! ones an account is chosen by (`pick::ForNewWorkers`).

use serde_json::Number;

use crate::{
    pick::{ForNewWorkers, PlanAccount, Pool, SlowReason},
    store::{AccountRecord, Store, StoreError},
    supervisor::timestamp,
    wire::{
        accounts::{AccountKind, AccountLimitReading, parse_limit_timestamp},
        usage::{
            UsageLimitsReading, UsageLimitsResult, UsagePace, UsagePaceMode, UsagePaceReason,
            UsagePaceReasonCode, UsageWindowState,
        },
    },
};

/// Add the pace of every subscription and the room of its windows.
pub(super) fn add(
    store: &Store,
    rules: &ForNewWorkers<'_>,
    result: &mut UsageLimitsResult,
) -> Result<(), StoreError> {
    let records = store.accounts()?;
    let marks = store.account_paces();
    for shown in &mut result.accounts {
        if shown.kind != AccountKind::Subscription {
            continue;
        }
        let mut pace = UsagePace {
            mode: UsagePaceMode::Slowed,
            until: None,
            reasons: Vec::new(),
        };
        let record = (records.iter()).find(|record| record.account.id == shown.account_id);
        let full_until = record.and_then(|row| marks.until(row, rules.at));
        if let Some(end) = full_until {
            pace.mode = UsagePaceMode::Full;
            pace.until = Some(timestamp(end));
            if result
                .next_change_at
                .as_deref()
                .and_then(parse_limit_timestamp)
                .is_none_or(|next| end < next)
            {
                result.next_change_at.clone_from(&pace.until);
            }
        }
        if let Some((record, reading)) =
            record.and_then(|record| Some((record, record.account.limits.as_ref()?)))
            && let UsageLimitsReading::Fresh(body) | UsageLimitsReading::Stale(body) =
                &mut shown.reading
            // The Qwen console is for display: an account is chosen by the stored reading.
            && body.source == reading.source
        {
            let mut account = plan_account(record, reading, rules.at);
            account.full_until = full_until;
            let current = |name: &str| {
                (body.windows.iter())
                    .any(|window| window.name == name && window.state == UsageWindowState::Current)
            };
            if let Some(reading) = &mut account.reading {
                reading.windows.retain(|window| current(&window.name));
            }
            for window in &mut body.windows {
                let stored = (reading.windows.iter())
                    .find(|stored| stored.name == window.name && stored.used_percent.is_some());
                if window.state == UsageWindowState::Current
                    && let Some(stored) = stored
                {
                    window.room_percent = if full_until.is_some() && stored.reached {
                        Some(Number::from(0))
                    } else if full_until.is_some() && reading.incomplete {
                        None
                    } else {
                        Number::from_f64(rules.room_left(&account, stored))
                    };
                }
            }
            if matches!(shown.reading, UsageLimitsReading::Fresh(_))
                && rules.follows_pace(account.client)
            {
                // An outdated reading says nothing about the rate now.
                account.history = store.account_limit_history(&account.id)?;
            }
            pace.reasons = (rules.slowed(&account).into_iter())
                .filter_map(|slowed| {
                    Some(UsagePaceReason {
                        reason: code(slowed.reason)?,
                        window: slowed.window,
                        some_models: slowed.some_models,
                        used_percent: Number::from_f64(slowed.used_percent)?,
                        until: slowed.until.map(timestamp),
                        runs_out_at: slowed.runs_out_at.map(timestamp),
                    })
                })
                .collect();
        }
        shown.pace = Some(pace);
    }
    Ok(())
}

/// The account as the choice sees it, without what belongs to one project.
fn plan_account(record: &AccountRecord, reading: &AccountLimitReading, at: i64) -> PlanAccount {
    PlanAccount {
        id: record.account.id.clone(),
        client: record.account.client,
        pool: Pool::Primary,
        unavailable: None,
        vendor_off: record.vendor_off(at).is_some(),
        ceiling: record.account.limit_ceiling_percent,
        full_until: None,
        hold_until: None,
        starts: Vec::new(),
        reading: Some(reading.clone()),
        gates: Vec::new(),
        history: Vec::new(),
    }
}

/// The Claude reserve compares the accounts of one project, so it is not shown here.
fn code(reason: SlowReason) -> Option<UsagePaceReasonCode> {
    Some(match reason {
        SlowReason::NoRoom => UsagePaceReasonCode::NoRoom,
        SlowReason::ReserveReached => UsagePaceReasonCode::ReserveReached,
        SlowReason::NewWorkerRoom => UsagePaceReasonCode::NewWorkerRoom,
        SlowReason::HighRiskMargin => UsagePaceReasonCode::HighRiskMargin,
        SlowReason::ClaudeWeekSpare => UsagePaceReasonCode::ClaudeWeekSpare,
        SlowReason::WeeklyPace => UsagePaceReasonCode::WeeklyPace,
        SlowReason::ClaudeReserve => return None,
    })
}

#[cfg(test)]
mod tests;
