//! The owner's subscription ceilings and project shares (accounts.md 4.4).
//!
//! Gates are computed from the stored reading and the usage ledger whenever
//! they are needed. Nothing here is stored.

use ade_platform::Platform;
use serde_json::{Number, json};

pub(crate) mod managed;
mod model;

pub(crate) use model::{
    APPS_WEEK, Model, StartOn, Unsure, for_everyone, is_apps_week, named_models, names_one_model,
    narrow, narrowed, of_apps, of_everyone, of_one_model, stands_apart,
};

use super::{
    Result, claude_usage, get,
    model_catalog::{ClaudeModelPolicy, LimitPolicy},
    store_error,
};
use crate::{
    ipc::error,
    pick::Hold,
    store::{AccountRecord, Store, StoreError},
    supervisor::{Service, duty, now, timestamp},
    wire::{
        accounts::{
            Account, AccountClient, AccountGateStop, AccountKind, AccountLimitGate,
            AccountLimitReading, AccountLimitWindow, AccountPlanGate, AccountProjectShare,
            LimitGateState, LimitVerdict, parse_limit_timestamp,
        },
        common::{Error, ErrorCode},
        projects::ProjectOrigin,
        usage::UsageWindowClass,
    },
};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;

pub(crate) use crate::wire::accounts::LimitGateKind as GateKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Check {
    pub(crate) kind: GateKind,
    pub(crate) limit: u8,
    pub(crate) gate: AccountLimitGate,
}

/// Nothing says whether the vendor has room.
pub(crate) const VENDOR_UNKNOWN: &str = "vendor_limit_unknown";

/// How a start passes the gates (accounts.md 4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gates {
    Skipped,
    Strict,
    /// Somebody asked for this start (`asked_checks`).
    Asked,
}

impl Gates {
    /// What a window means for such a start when adehq cannot tell whether it is of its model.
    pub(crate) fn unsure(self) -> Unsure {
        match self {
            Self::Asked => Unsure::Passes,
            Self::Strict | Self::Skipped => Unsure::Counts,
        }
    }
}

impl Check {
    /// The refusal reason of a gate that is reached or unknown (accounts.md 6.4).
    pub(crate) fn reason(&self) -> Option<&'static str> {
        match (self.kind, self.gate.state) {
            (GateKind::Ceiling, LimitGateState::At) => Some("ceiling_reached"),
            (GateKind::Ceiling, LimitGateState::Unknown) => Some("ceiling_unknown"),
            (GateKind::ProjectShare | GateKind::FiveHourShare, LimitGateState::At) => {
                Some("share_reached")
            }
            (GateKind::ProjectShare | GateKind::FiveHourShare, LimitGateState::Unknown) => {
                Some("share_unknown")
            }
            (GateKind::OverflowMaximum, LimitGateState::At) => Some("overflow_maximum_exceeded"),
            (GateKind::OverflowMaximum, LimitGateState::Unknown) => {
                Some("overflow_maximum_unknown")
            }
            (GateKind::VendorLimit, LimitGateState::At) => Some("vendor_limit_reached"),
            (GateKind::VendorLimit, LimitGateState::Unknown) => Some(VENDOR_UNKNOWN),
            _ => None,
        }
    }

    /// The refusal of a start on the account of `row`, with the model whose window it is.
    fn refusal_on(&self, row: &AccountRecord) -> Option<Error<ErrorCode>> {
        let mut refusal = self.refusal(&row.account.id)?;
        let window =
            (self.gate.window.as_deref()).filter(|_| self.gate.state == LimitGateState::At);
        if let Some(model) = window.and_then(|window| model_of(row, window)) {
            refusal.details.insert("model".into(), json!(model));
        }
        Some(refusal)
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
                "share_reached" => "The project reached its limit on this subscription",
                "overflow_maximum_exceeded" => "The account exceeded the plan's overflow maximum",
                "overflow_maximum_unknown" => "The account's usage in the chosen period is unknown",
                "vendor_limit_reached" => "The account reached its vendor limit",
                VENDOR_UNKNOWN => "The account's current vendor limit is unknown",
                _ => "The account's limits are unknown, so the project's limit cannot be checked",
            },
            false,
            details,
        ))
    }

    /// The stop as the generation's binding records it for the role header.
    pub(crate) fn stop_record(&self) -> AccountGateStop {
        AccountGateStop {
            gate: self.kind,
            limit_percent: self.limit,
            percent: self.gate.percent,
            window: self.gate.window.clone(),
            resets_at: self.gate.resets_at.clone(),
        }
    }
}

/// Whether a window of the record was read before `at` and only kept since.
pub(crate) fn taken_over_before(row: &AccountRecord, at: i64) -> bool {
    let mut windows = row
        .account
        .limits
        .iter()
        .flat_map(|reading| &reading.windows);
    windows.any(|window| {
        let read = window.read_at.as_deref().and_then(parse_limit_timestamp);
        read.is_some_and(|read| read < at)
    })
}

/// Whether the gate is reached by a window that no newer source tells: the vendor may have reset it
/// ahead of time since.
fn taken_over(row: &AccountRecord, check: &Check) -> bool {
    check.gate.state == LimitGateState::At
        && row.account.limits.iter().any(|reading| {
            (reading.windows.iter()).any(|window| {
                window.read_at.is_some() && Some(&window.name) == check.gate.window.as_ref()
            })
        })
}

/// The model that a window of the record limits, as the vendor calls it.
pub(crate) fn model_of<'a>(row: &'a AccountRecord, window: &str) -> Option<&'a str> {
    let windows = &row.account.limits.as_ref()?.windows;
    (windows.iter().find(|one| one.name == window))?
        .model
        .as_deref()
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

/// When the window was read, in a reading taken at `reading`. One that a newer reading only took
/// over is older than that reading, and its length runs from its own time.
pub(crate) fn read_time(window: &AccountLimitWindow, reading: Option<i64>) -> Option<i64> {
    let own = window.read_at.as_deref().and_then(parse_limit_timestamp);
    own.or(reading)
}

/// Classify the normalized windows using the same names and lengths as the gates.
pub(crate) fn window_class(window: &AccountLimitWindow) -> UsageWindowClass {
    match length_ms(window) {
        Some(18_000_000) => UsageWindowClass::FiveHour,
        Some(604_800_000) => UsageWindowClass::Week,
        _ => UsageWindowClass::Other,
    }
}

/// The used percent, at least 100 for a reached window.
pub(crate) fn percent(window: &AccountLimitWindow) -> Option<f64> {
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
        let read_at = read_time(window, read_at);
        let length = length_ms(window);
        let reset = match window.resets_at.as_deref() {
            Some(reset) => {
                let parsed = parse_limit_timestamp(reset);
                unknown |= parsed.is_none();
                parsed
            }
            None => None,
        };
        let end = reset.or_else(|| {
            read_at
                .zip(length)
                .and_then(|(read, length)| read.checked_add(length))
        });
        if end.is_some_and(|end| end <= at) {
            continue;
        }
        let used = percent(window);
        unknown |= used.is_none();
        // Without a reset time the window may have started a whole length
        // before the reading (accounts.md 4.4).
        let start = length.and_then(|length| reset.or(read_at)?.checked_sub(length));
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
        let (value, reached) = attributed_share(used, start, limit, usage)?;
        if reached {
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

fn attributed_share(
    used: f64,
    start: i64,
    limit: Option<u8>,
    usage: &mut Usage<'_>,
) -> std::result::Result<(f64, bool), StoreError> {
    // The boundary bucket counts whole for this project and only counts for
    // others when it starts exactly on the window boundary.
    let hour = start.div_euclid(HOUR_MS) * HOUR_MS;
    let others_from = if hour == start { hour } else { hour + HOUR_MS };
    let (project, others) = usage(hour, others_from)?;
    let (project, all) = match project.saturating_add(others) {
        0 => (1.0, 1.0),
        all => (project as f64, all as f64),
    };
    let attributed = used * project;
    Ok((
        attributed / all,
        limit.is_some_and(|limit| attributed >= f64::from(limit) * all),
    ))
}

/// Output tokens weigh 5 input tokens for Claude Code and 8 for Codex and
/// other clients, scaled by 20 like the store's other weights.
pub(crate) fn output_weight(client: AccountClient) -> i64 {
    match client {
        AccountClient::ClaudeCode => 100,
        _ => 160,
    }
}

/// Whether ADE can never tell how much of the account's subscription is used: a Qwen Code or an
/// OpenCode subscription (accounts.md 4.4).
pub(crate) fn unmeasured(account: &Account) -> bool {
    account.kind == AccountKind::Subscription
        && !account.client.definition().capabilities.use_measured
}

/// The gate of a share that can never be measured: it does not count. A share of 0 needs no
/// reading and holds.
pub(crate) fn uncounted_share(account: &Account, limit: Option<u8>) -> Option<AccountLimitGate> {
    (limit != Some(0) && unmeasured(account)).then(|| gate(LimitGateState::None))
}

/// The bound above 0 that `project` sets on the account, if any: a share of its entry in the
/// project's plan or the maximum of its overflow entry, or the one share of a project without a
/// plan. They are the bounds that `checks` reads.
pub(crate) fn project_limit(
    store: &Store,
    row: &AccountRecord,
    project: &str,
) -> std::result::Result<Option<GateKind>, StoreError> {
    // Which bounds stand depends on neither the reading nor the time of the check.
    Ok(checks(store, row, Some(project), now(), 0)?
        .into_iter()
        .find(|check| {
            check.limit > 0
                && matches!(
                    check.kind,
                    GateKind::ProjectShare | GateKind::FiveHourShare | GateKind::OverflowMaximum
                )
        })
        .map(|check| check.kind))
}

/// The project's share gate on one account, computed from the ledger.
pub(crate) fn project_share(
    store: &Store,
    row: &AccountRecord,
    project: &str,
    limit: Option<u8>,
    at: i64,
) -> std::result::Result<AccountLimitGate, StoreError> {
    if let Some(uncounted) = uncounted_share(&row.account, limit) {
        return Ok(uncounted);
    }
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
    fresh_ms: i64,
) -> std::result::Result<Vec<Check>, StoreError> {
    let mut checks = Vec::new();
    if row.account.kind != AccountKind::Subscription {
        return Ok(checks);
    }
    let saved_project = project.map(|id| store.project(id)).transpose()?.flatten();
    if saved_project
        .as_ref()
        .is_some_and(|row| row.origin == ProjectOrigin::Sandbox)
    {
        return Ok(checks);
    }
    let managed = match project.filter(|_| {
        saved_project
            .as_ref()
            .is_some_and(|row| row.removed_at.is_none())
    }) {
        Some(project) => {
            let plan = store.effective_account_plan(project)?;
            (plan.source == crate::store::account_plan::AccountPlanSource::Project)
                .then_some((project, plan))
        }
        _ => None,
    };
    if let Some((project, saved)) = &managed
        && let Some(entry) = managed::entry(&saved.plan, &row.account.id)
    {
        return Ok(managed::project(store, row, project, entry, at, fresh_ms)?
            .gates
            .into_iter()
            .filter_map(|gate| {
                Some(Check {
                    kind: gate.kind,
                    limit: gate.limit_percent?,
                    gate: gate.gate,
                })
            })
            .collect());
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
        && managed.is_none()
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
    fresh_ms: i64,
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    Ok(checks(store, row, project, at, fresh_ms)?
        .into_iter()
        .find_map(|check| check.refusal_on(row)))
}

/// Stands in a pick's view for the vendor gate that holds nothing: nobody can ask the account, and
/// somebody asked for the start. No gate of the core has no limit here.
pub(crate) fn waived() -> AccountPlanGate {
    AccountPlanGate {
        kind: GateKind::VendorLimit,
        limit_percent: None,
        gate: gate(LimitGateState::None),
        vendor_percent: None,
    }
}

pub(crate) fn is_waived(item: &AccountPlanGate) -> bool {
    item.kind == GateKind::VendorLimit && item.limit_percent.is_none()
}

/// The gates of a start that somebody asked for. Nobody can ask some accounts for their limits
/// (`duty::cannot_be_asked`): there the vendor's unknown limit holds no such start, a window known
/// as used up holds until its reset, and the record is judged as `judged` gives it. A share, a
/// ceiling and a maximum hold as ever. Any other account is judged by `checks`.
fn asked_checks(
    platform: &Platform,
    limits: &super::limits::Policy,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    policy: LimitPolicy<'_>,
) -> std::result::Result<Vec<Check>, StoreError> {
    if !cannot_be_asked_using(platform, limits, row, policy) {
        return checks(store, row, project, at, limits.fresh_ms);
    }
    let judged = judged(limits, row, at);
    let held = used_up(&judged, at);
    let mut found = checks(store, &judged, project, at, limits.fresh_ms)?;
    found.retain_mut(|check| {
        if check.kind != GateKind::VendorLimit || check.gate.state != LimitGateState::Unknown {
            return true;
        }
        let Some(held) = &held else {
            return false;
        };
        check.gate = held.clone();
        true
    });
    Ok(found)
}

fn cannot_be_asked_using(
    platform: &Platform,
    limits: &super::limits::Policy,
    row: &AccountRecord,
    policy: LimitPolicy<'_>,
) -> bool {
    match policy {
        LimitPolicy::Road(policy) => {
            duty::cannot_be_asked_with_policy(platform, limits, row, Some(policy))
        }
        LimitPolicy::View if ade_platform::host_os() == ade_platform::HostOs::Windows => {
            #[cfg(test)]
            if duty::ASKABLE
                .lock()
                .expect("askable accounts poisoned")
                .contains(&row.account.id)
            {
                return false;
            }
            claude_usage::platform_refusal(row).is_some()
                || row.limit_failure.is_some_and(|(why, _)| {
                    why == crate::wire::usage::UsageNoneWhy::ClaudePlanUnsupported
                })
        }
        LimitPolicy::View => duty::cannot_be_asked(platform, limits, row),
    }
}

/// The record as a start that somebody asked for judges an account that nobody can ask: what was
/// last known of it counts at any age, since no question would give a newer number, and a window
/// that has ended is empty (`duty::as_after_reset`). Never stored.
pub(crate) fn judged(
    limits: &super::limits::Policy,
    row: &AccountRecord,
    at: i64,
) -> AccountRecord {
    duty::as_after_reset(limits, row, at)
}

/// The vendor gate of a record with a window that is known as used up and has not reset. It names
/// no end when a window of those names none.
pub(crate) fn used_up(row: &AccountRecord, at: i64) -> Option<AccountLimitGate> {
    let windows = row.account.limits.as_ref()?.windows.iter();
    let end =
        |window: &AccountLimitWindow| window.resets_at.as_deref().and_then(parse_limit_timestamp);
    let full = |window: &&AccountLimitWindow| {
        let used = window.used_percent.as_ref().and_then(Number::as_f64);
        (window.reached || used.is_some_and(|used| used >= 100.0))
            && end(window).is_none_or(|end| end > at)
    };
    let full: Vec<_> = windows.filter(full).collect();
    let last = full.iter().max_by_key(|window| end(window))?;
    let named = full.iter().all(|window| end(window).is_some());
    Some(AccountLimitGate {
        state: LimitGateState::At,
        percent: Some(100),
        window: Some(last.name.clone()),
        resets_at: end(last).filter(|_| named).map(timestamp),
    })
}

/// `start_refusal` for a start that somebody asked for.
pub(crate) fn asked_refusal(
    platform: &Platform,
    limits: &super::limits::Policy,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    policy: Option<&ClaudeModelPolicy>,
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    let policy = policy.into();
    let refusal = asked_checks(platform, limits, store, row, project, at, policy)?
        .into_iter()
        .find_map(|check| check.refusal_on(row))
        .map(|refusal| says_unaskable(platform, limits, row, refusal, policy));
    refusal
        .map(|refusal| says_others((platform, limits), store, row, project, at, refusal, policy))
        .transpose()
}

/// A refusal by the window of one model says when the account's other models can start.
fn says_others(
    context: (&Platform, &super::limits::Policy),
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    mut refusal: Error<ErrorCode>,
    policy: LimitPolicy<'_>,
) -> std::result::Result<Error<ErrorCode>, StoreError> {
    let model = refusal
        .details
        .get("model")
        .and_then(|model| model.as_str());
    if let Some(model) = model
        && other_models_using(context, store, row, model, project, at, policy)?
    {
        refusal.details.insert("other_models".into(), json!(true));
    }
    Ok(refusal)
}

/// Whether nothing but the windows of `model` holds the account: every gate passes without them,
/// and none is unknown. A window of another model that would hold counts against it. `row` is the
/// record as the start sees it.
pub(crate) fn other_models(
    platform: &Platform,
    limits: &super::limits::Policy,
    store: &Store,
    row: &AccountRecord,
    model: &str,
    project: Option<&str>,
    at: i64,
) -> std::result::Result<bool, StoreError> {
    other_models_using(
        (platform, limits),
        store,
        row,
        model,
        project,
        at,
        LimitPolicy::View,
    )
}

fn other_models_using(
    (platform, limits): (&Platform, &super::limits::Policy),
    store: &Store,
    row: &AccountRecord,
    model: &str,
    project: Option<&str>,
    at: i64,
    policy: LimitPolicy<'_>,
) -> std::result::Result<bool, StoreError> {
    let Some(reading) = &row.account.limits else {
        return Ok(false);
    };
    let read = parse_limit_timestamp(&reading.read_at);
    let over =
        |window: &AccountLimitWindow| duty::window_end(window, read).is_some_and(|end| end <= at);
    let windows: Vec<_> = (reading.windows.iter().chain(&reading.set_aside))
        .filter(|window| {
            window.model.as_deref() != Some(model)
                && !of_apps(window)
                && !(of_one_model(window) && over(window))
        })
        .cloned()
        .collect();
    // Without a plan no gate looks at the vendor's own limit. A window that has ended is empty.
    let open = |window: &AccountLimitWindow| {
        over(window) || percent(window).is_some_and(|used| used < 100.0)
    };
    if windows.is_empty() || !windows.iter().all(open) {
        return Ok(false);
    }
    let mut others = row.clone();
    others.account.limits = Some(AccountLimitReading {
        windows,
        set_aside: Vec::new(),
        ..reading.clone()
    });
    let checks = asked_checks(platform, limits, store, &others, project, at, policy)?;
    Ok(checks.iter().all(|check| check.reason().is_none()))
}

/// A refusal for a share or a ceiling that cannot be checked says so where the account can never
/// be asked: the window then says what the person can do (accounts.md 6.4).
fn says_unaskable(
    platform: &Platform,
    limits: &super::limits::Policy,
    row: &AccountRecord,
    mut refusal: Error<ErrorCode>,
    policy: LimitPolicy<'_>,
) -> Error<ErrorCode> {
    let reason = refusal
        .details
        .get("reason")
        .and_then(|reason| reason.as_str());
    if matches!(reason, Some("share_unknown" | "ceiling_unknown"))
        && cannot_be_asked_using(platform, limits, row, policy)
    {
        refusal.details.insert("unaskable".into(), json!(true));
    }
    refusal
}

/// The same for a role that goes on after a restart by numbers of an unknown time. They say that
/// the vendor has room, and they settle no bound that the owner set.
pub(crate) fn undated_refusal(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    fresh_ms: i64,
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    Ok(checks(store, row, project, at, fresh_ms)?
        .into_iter()
        .filter(|check| check.reason() != Some(VENDOR_UNKNOWN))
        .find_map(|check| check.refusal_on(row)))
}

/// Refuse a new start on an account on hold (pick.md, holds). It stays out of
/// `checks`, which also stop running work: a hold lets that go on.
pub(crate) fn refuse_held(store: &Store, account: &str) -> Result<()> {
    let hold = Hold::on(store, account, now()).map_err(store_error)?;
    hold.map_or(Ok(()), |hold| {
        Err(error(
            ErrorCode::AccountUnusable,
            "The account is on hold",
            false,
            json!({
                "account_id": hold.account_id,
                "reason": "account_held",
                "until": timestamp(hold.until),
            }),
        ))
    })
}

/// Every reached or unknown gate of a start, each with its reason and the
/// reset it names, for a wait that has to see all of its blockers
/// (recovery.md, account eligibility).
pub(crate) fn start_blockers(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    fresh_ms: i64,
) -> std::result::Result<Vec<(&'static str, Option<i64>)>, StoreError> {
    Ok(checks(store, row, project, at, fresh_ms)?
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
    /// The record as a start sees it, or by the windows of everyone where nothing is said of its
    /// model.
    fn as_start_sees(
        &self,
        store: &Store,
        row: &AccountRecord,
        start: Option<&StartOn<'_>>,
        policy: LimitPolicy<'_>,
    ) -> AccountRecord {
        match start {
            Some(start) => self.for_start_using(store, row, start, policy),
            None => of_everyone(self.accounts.limits.room_percent, row),
        }
    }

    /// `check_gates_on` for a start of which nothing is said of its model.
    pub(crate) fn check_start_gates(
        &self,
        id: &str,
        project: Option<&str>,
        gates: Gates,
    ) -> Result<()> {
        self.check_gates_on(id, project, None, gates)
    }

    /// Refuse a start on an account whose ceiling or project share is reached or unknown, after one
    /// fresh read for an unknown gate and for one that goes by a window taken over from an earlier
    /// reading (accounts.md 4.4).
    pub(crate) fn check_gates_on(
        &self,
        id: &str,
        project: Option<&str>,
        start: Option<&StartOn<'_>>,
        gates: Gates,
    ) -> Result<()> {
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let road = self.read_road_policy(&handle, [id]).map_err(store_error)?;
        self.check_gates_on_road(id, project, start, gates, road)
    }

    pub(super) fn check_gates_on_road(
        &self,
        id: &str,
        project: Option<&str>,
        start: Option<&StartOn<'_>>,
        gates: Gates,
        mut road: ClaudeModelPolicy,
    ) -> Result<()> {
        let start = start.map(|start| StartOn {
            unsure: gates.unsure(),
            ..*start
        });
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let mut first = true;
        loop {
            let policy = LimitPolicy::Road(&road);
            let refusal = {
                let store = handle.lock().expect("store poisoned");
                let row = self.as_start_sees(&store, &get(&store, id)?, start.as_ref(), policy);
                let (limits, at) = (&self.accounts.limits, now());
                let checks = if gates == Gates::Asked {
                    asked_checks(&self.platform, limits, &store, &row, project, at, policy)
                } else {
                    checks(&store, &row, project, at, limits.fresh_ms)
                }
                .map_err(store_error)?;
                let Some(check) = checks.into_iter().find(|check| check.reason().is_some()) else {
                    return Ok(());
                };
                if first
                    && (check.gate.state == LimitGateState::Unknown || taken_over(&row, &check))
                {
                    None
                } else {
                    let refusal = check.refusal_on(&row).map(|refusal| match gates {
                        Gates::Asked => {
                            says_unaskable(&self.platform, limits, &row, refusal, policy)
                        }
                        _ => refusal,
                    });
                    refusal
                        .map(|refusal| {
                            says_others(
                                (&self.platform, limits),
                                &store,
                                &row,
                                project,
                                at,
                                refusal,
                                policy,
                            )
                        })
                        .transpose()
                        .map_err(store_error)?
                }
            };
            if let Some(refusal) = refusal {
                return Err(refusal);
            }
            first = false;
            // The read stores what it finds; its own errors leave the gate unknown.
            let _ = self.read_limits_for_start(id);
            road = self.read_road_policy(&handle, [id]).map_err(store_error)?;
        }
    }

    /// The hold and the gates of a start as the store has them, for the read-only plan (projects.md 2.1): a
    /// reached ceiling or share refuses, an unknown one does not, since the launch reads it then.
    /// Nothing is read from a vendor and nothing is stored.
    pub(crate) fn plan_start_gates(
        &self,
        id: &str,
        project: Option<&str>,
        start: Option<&StartOn<'_>>,
    ) -> Result<()> {
        self.plan_start_gates_using(id, project, start, LimitPolicy::View)
    }

    pub(super) fn plan_start_gates_using(
        &self,
        id: &str,
        project: Option<&str>,
        start: Option<&StartOn<'_>>,
        policy: LimitPolicy<'_>,
    ) -> Result<()> {
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let store = handle.lock().expect("store poisoned");
        refuse_held(&store, id)?;
        let row = self.as_start_sees(&store, &get(&store, id)?, start, policy);
        let (limits, at) = (&self.accounts.limits, now());
        let refusal = checks(&store, &row, project, at, limits.fresh_ms)
            .map_err(store_error)?
            .into_iter()
            .filter(|check| check.gate.state != LimitGateState::Unknown)
            .find_map(|check| check.refusal_on(&row));
        let Some(refusal) = refusal else {
            return Ok(());
        };
        Err(says_others(
            (&self.platform, limits),
            &store,
            &row,
            project,
            at,
            refusal,
            policy,
        )
        .map_err(store_error)?)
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
                let row = of_everyone(self.accounts.limits.room_percent, &row);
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
