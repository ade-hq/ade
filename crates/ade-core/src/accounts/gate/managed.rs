//! Managed plan gates shared by admission, safe stops and both account views.

use super::{
    Current, ModelGroup, Usage, attributed_share, bounded, ceiling, floor_percent, gate, largest,
    lifting, unmeasured, window_class, windows,
};
use crate::supervisor::timestamp;
use crate::{
    store::{
        AccountRecord, Store, StoreError,
        account_plan::{AccountPlan, AccountPlanEntry, OverflowMaximum},
    },
    wire::{
        accounts::{
            AccountKind, AccountLimitGate, AccountLimitReading, AccountLimitWindow,
            AccountPlanGate, AccountPlanLimits, AccountPlanUnavailable, LimitGateKind,
            LimitGateState, LimitSource, LimitVerdict, SignInState, parse_limit_timestamp,
        },
        usage::UsageWindowClass,
    },
};

#[derive(Clone, Copy)]
pub(crate) enum Entry<'a> {
    Primary(&'a AccountPlanEntry),
    Overflow(Option<&'a OverflowMaximum>),
}

pub(crate) fn entry<'a>(plan: &'a AccountPlan, account: &str) -> Option<Entry<'a>> {
    plan.allowed
        .iter()
        .find(|row| row.account.account_id == account)
        .map(Entry::Primary)
        .or_else(|| {
            plan.overflow
                .iter()
                .find(|row| row.account_id == account)
                .map(|row| Entry::Overflow(row.maximum.as_ref()))
        })
}

pub(crate) fn entries(plan: &AccountPlan) -> impl Iterator<Item = (&str, Entry<'_>)> {
    plan.allowed
        .iter()
        .map(|row| (row.account.account_id.as_str(), Entry::Primary(row)))
        .chain(plan.overflow.iter().map(|row| {
            (
                row.account_id.as_str(),
                Entry::Overflow(row.maximum.as_ref()),
            )
        }))
}

pub(crate) fn project(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    entry: Entry<'_>,
    at: i64,
    fresh_ms: i64,
) -> Result<AccountPlanLimits, StoreError> {
    let weight = super::output_weight(row.account.client);
    let usage_gap = if matches!(entry, Entry::Primary(_)) {
        store.account_usage_gap(&row.account.id, at)?
    } else {
        None
    };
    evaluate(
        row,
        entry,
        at,
        fresh_ms,
        usage_gap,
        &mut |from, others_from| {
            store.account_usage_weights(&row.account.id, project, (from, others_from), weight)
        },
    )
}

pub(crate) fn evaluate(
    row: &AccountRecord,
    entry: Entry<'_>,
    at: i64,
    fresh_ms: i64,
    usage_gap: Option<i64>,
    usage: &mut Usage<'_>,
) -> Result<AccountPlanLimits, StoreError> {
    use AccountPlanUnavailable as Unavailable;
    let account = &row.account;
    let mut result = AccountPlanLimits {
        account_id: account.id.clone(),
        gates: Vec::new(),
        unavailable: match account.sign_in.state {
            SignInState::SignedOut => Some(Unavailable::SignedOut),
            SignInState::Expired => Some(Unavailable::Expired),
            _ if account.is_metered() => Some(Unavailable::Metered),
            _ => None,
        },
    };
    if account.kind != AccountKind::Subscription {
        return Ok(result);
    }

    let reading = account.limits.as_ref();
    let fresh = reading.filter(|reading| {
        reading
            .age_ms(at)
            .is_some_and(|age| (0..=fresh_ms).contains(&age))
    });
    let current = windows(fresh, at);
    let incomplete = current.unknown
        || fresh.is_some_and(|reading| current.current.len() != bounded(reading).count());
    let own: Vec<_> = (current.current.iter())
        .filter(|window| !window.other_group)
        .collect();
    let own_incomplete =
        current.unknown || fresh.is_some_and(|reading| own.len() != reading.windows.len());
    let mut limits = Vec::new();
    if let Some(limit) = account.limit_ceiling_percent
        && let Some(mut value) = ceiling(Some(limit), fresh, at)
    {
        if incomplete && value.state != LimitGateState::At {
            value = gate(LimitGateState::Unknown);
        }
        limits.push(projection(LimitGateKind::Ceiling, Some(limit), value, None));
    }
    let capabilities = &account.client.definition().capabilities;
    let mut vendor = vendor_limit(
        reading,
        &own,
        own_incomplete,
        at,
        capabilities.limit_probe.is_some(),
    );
    if vendor.state == LimitGateState::Unknown && !capabilities.plan_may_choose {
        // ADE never knows what is left there: a reading comes only from a role that runs, and
        // covers one provider. The start was asked for, so the unknown is no reason to refuse it.
        vendor = gate(LimitGateState::None);
    }
    limits.push(projection(
        LimitGateKind::VendorLimit,
        Some(100),
        vendor,
        None,
    ));
    match entry {
        Entry::Primary(row) => {
            // A partial reading may omit an applicable overlapping window.
            let share_windows =
                if fresh.is_some_and(|reading| reading.verdict != LimitVerdict::Unknown) {
                    &current.current[..]
                } else {
                    &[]
                };
            for (scope, limit) in [
                (ShareWindow::Weekly, row.limit_share_percent),
                (ShareWindow::FiveHour, row.five_hour_share_percent),
            ] {
                limits.push(scoped_share(scope, limit, share_windows, usage_gap, usage)?);
            }
        }
        Entry::Overflow(Some(maximum)) => {
            limits.push(overflow_gate(maximum, fresh, at));
        }
        Entry::Overflow(None) => {}
    }
    if unmeasured(account) {
        // A share or a maximum above 0 that can never be measured does not count.
        for item in limits.iter_mut().filter(|item| {
            matches!(
                item.kind,
                LimitGateKind::ProjectShare
                    | LimitGateKind::FiveHourShare
                    | LimitGateKind::OverflowMaximum
            ) && item.limit_percent.is_some_and(|limit| limit > 0)
        }) {
            item.gate = gate(LimitGateState::None);
        }
    }
    result.gates = limits;
    Ok(result)
}

/// `windows`: those whose limit holds the start.
fn vendor_limit(
    reading: Option<&AccountLimitReading>,
    windows: &[&Current<'_>],
    incomplete: bool,
    at: i64,
    can_probe: bool,
) -> AccountLimitGate {
    let quota = reading
        .filter(|reading| reading.source == LimitSource::QwenQuotaError)
        .map(|reading| super::windows(Some(reading), at));
    let windows = match &quota {
        Some(quota) => quota.current.iter().collect(),
        None => windows.to_vec(),
    };
    let mut full = (windows.iter().copied()).filter_map(full_window).peekable();
    if full.peek().is_some() {
        // A Qwen quota error is positive exhaustion evidence until its reset.
        lifting(full)
    } else if !can_probe && (reading.is_none() || quota.is_some()) {
        // Configured shares and maxima still require data. Unattended paths
        // verify room separately.
        gate(LimitGateState::None)
    } else if incomplete || quota.is_some() {
        gate(LimitGateState::Unknown)
    } else {
        largest(
            (windows.iter().copied()).filter_map(|window| window.used.map(|used| (window, used))),
            LimitGateState::Under,
        )
    }
}

fn full_window<'a>(window: &'a Current<'a>) -> Option<(&'a Current<'a>, f64)> {
    window
        .used
        .filter(|used| *used >= 100.0)
        .map(|used| (window, used))
}

#[derive(Clone, Copy)]
enum ShareWindow {
    Weekly,
    FiveHour,
}

impl ShareWindow {
    fn kind(self) -> LimitGateKind {
        match self {
            Self::Weekly => LimitGateKind::ProjectShare,
            Self::FiveHour => LimitGateKind::FiveHourShare,
        }
    }

    fn matches(self, window: &AccountLimitWindow) -> bool {
        let class = match self {
            Self::Weekly => UsageWindowClass::Week,
            Self::FiveHour => UsageWindowClass::FiveHour,
        };
        window_class(window) == class
    }
}

fn scoped_share(
    scope: ShareWindow,
    limit: Option<u8>,
    windows: &[Current<'_>],
    usage_gap: Option<i64>,
    usage: &mut Usage<'_>,
) -> Result<AccountPlanGate, StoreError> {
    let kind = scope.kind();
    if limit == Some(0) {
        return Ok(projection(kind, limit, gate(LimitGateState::At), None));
    }
    let mut known = Vec::new();
    let mut blocking = Vec::new();
    let mut missing = false;
    for window in windows.iter().filter(|window| scope.matches(window.window)) {
        let Some((used, start)) = window.used.zip(window.start).filter(|(_, start)| {
            usage_gap.is_none_or(|gap| gap < *start) && valid_reset(window.window)
        }) else {
            missing = true;
            continue;
        };
        let (value, reached) = attributed_share(used, start, limit, usage)?;
        known.push((window, value));
        if reached {
            blocking.push((window, value));
        }
    }
    let state = if limit.is_some() {
        LimitGateState::Under
    } else {
        LimitGateState::None
    };
    let mut value = if !blocking.is_empty() {
        lifting(blocking.into_iter())
    } else if known.is_empty() || missing {
        gate(if limit.is_some() {
            LimitGateState::Unknown
        } else {
            LimitGateState::None
        })
    } else {
        largest(known.iter().copied(), state)
    };
    let matched = chosen_window(&known, &value);
    let total = matched.and_then(|window| window.used).map(floor_percent);
    value.resets_at = matched.and_then(|window| window.end).map(timestamp);
    Ok(projection(kind, limit, value, total))
}

fn chosen_window<'a>(
    windows: &[(&'a Current<'a>, f64)],
    gate: &AccountLimitGate,
) -> Option<&'a Current<'a>> {
    windows
        .iter()
        .map(|(window, _)| *window)
        .find(|window| Some(window.window.name.as_str()) == gate.window.as_deref())
}

fn valid_reset(window: &AccountLimitWindow) -> bool {
    window
        .resets_at
        .as_deref()
        .is_none_or(|reset| parse_limit_timestamp(reset).is_some())
}

/// The maximum of an overflow entry over a fresh reading, as an admission checks it.
pub(crate) fn overflow_gate(
    maximum: &OverflowMaximum,
    fresh: Option<&AccountLimitReading>,
    at: i64,
) -> AccountPlanGate {
    // A maximum on the week of one model holds no other: it shows the use and does not count.
    let aside = fresh.and_then(|reading| {
        let mut aside = reading.set_aside.iter();
        aside
            .find(|window| window.name == maximum.window && ModelGroup::of_window(window).is_none())
    });
    match aside {
        Some(window) => projection(
            LimitGateKind::OverflowMaximum,
            Some(maximum.max_percent),
            AccountLimitGate {
                percent: super::percent(window).map(floor_percent),
                window: Some(maximum.window.clone()),
                ..gate(LimitGateState::None)
            },
            None,
        ),
        None => overflow_maximum(maximum, &windows(fresh, at).current),
    }
}

fn overflow_maximum(maximum: &OverflowMaximum, windows: &[Current<'_>]) -> AccountPlanGate {
    let observed = windows
        .iter()
        .find(|window| window.window.name == maximum.window && valid_reset(window.window))
        .and_then(|window| {
            let used = window.window.used_percent.as_ref()?.as_f64()?;
            let state = if used > f64::from(maximum.max_percent) {
                LimitGateState::At
            } else {
                LimitGateState::Under
            };
            Some(AccountLimitGate {
                state,
                percent: Some(floor_percent(used)),
                window: Some(maximum.window.clone()),
                resets_at: window.end.map(timestamp),
            })
        });
    let mut value = observed.unwrap_or_else(|| gate(LimitGateState::Unknown));
    value.window = Some(maximum.window.clone());
    projection(
        LimitGateKind::OverflowMaximum,
        Some(maximum.max_percent),
        value,
        None,
    )
}

fn projection(
    kind: LimitGateKind,
    limit_percent: Option<u8>,
    gate: AccountLimitGate,
    vendor_percent: Option<u8>,
) -> AccountPlanGate {
    AccountPlanGate {
        kind,
        limit_percent,
        gate,
        vendor_percent,
    }
}
