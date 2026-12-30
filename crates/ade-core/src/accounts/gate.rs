//! The owner's subscription ceilings and project shares (accounts.md 4.4).
//!
//! Gates are computed from the stored reading and the usage ledger whenever
//! they are needed. A threshold stop keeps evidence for later decisions.

use serde_json::{Number, Value, json};

pub(crate) mod managed;
pub(crate) mod threshold;

use super::{
    Result, get,
    restore_proof::{CodexStopProof, CodexStopRead},
    store_error,
};
use crate::{
    ipc::error,
    pick::Hold,
    store::{
        AccountRecord, NewestStop, ProjectRecord, Store, StoreError,
        account_plan::{AccountPlan, AccountPlanSource},
    },
    supervisor::{Service, duty, now, timestamp},
    wire::{
        accounts::{
            Account, AccountClient, AccountGateStop, AccountKind, AccountLimitGate,
            AccountLimitReading, AccountLimitWindow, AccountPlanGate, AccountProjectShare,
            CodexTopUp, LimitGateState, LimitVerdict, Payer, parse_limit_timestamp,
        },
        common::{Error, ErrorCode, Principal, PrincipalKind},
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
    /// The strict gates, and full windows and stops: a person's handover without a named account,
    /// their move of a running session, and what adehq starts by itself where it tries again later
    /// or leaves the start to the person.
    StrictHandover,
    /// The window brings an agent back. The strict gates, and a stop where work past the plan may
    /// cost money. The account has been asked before (`Service::ask_before_restore`).
    StrictRestore,
    /// An agent asked for this start (`asked_checks`).
    Asked,
    /// The same without a name of an account, on the one that this agent works on itself.
    AskedOnOwn,
    /// A person did.
    Pressed,
    /// The same where no question about an unknown limit can follow.
    PressedWithoutUnknown,
    /// A direct launch that can ask the person about an unknown subscription limit.
    PressedWithUnknown,
    /// The person chose the plan's route, where only an unknown limit can be confirmed.
    PressedByPlan,
    /// A person pressed, but this route cannot offer a full-limit confirmation.
    PressedWithoutFull,
    /// The person confirmed this account's vendor reading.
    PressedAtFull(FullLimitPress),
    PressedAtUnknown(super::unknown_limit::Press),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FullLimitPress {
    pub(crate) read_at: i64,
    pub(crate) confirm_extra_charge: bool,
}

/// The limit check already made for this press, or the time left to ask.
#[derive(Clone, Copy, Default)]
pub(crate) struct StartLimitCheck<'a> {
    pub(crate) account: Option<&'a str>,
    pub(crate) fresh: Option<&'a str>,
    pub(crate) wait: Option<&'a super::extra_usage::PressedWait>,
    // The named Antigravity preflight also checks the executable's version.
    pub(crate) antigravity_version: Option<Option<&'a super::agy_usage::LaunchVersion>>,
    /// The account that held a queued letter which is now due to retry.
    pub(crate) refresh_for: Option<&'a str>,
    pub(crate) codex_stop: Option<&'a CodexStopRead>,
    /// The account named in the person's Start or Continue request.
    pub(crate) person_named_account: Option<&'a str>,
    /// The exact stop this owner or phone is continuing from.
    pub(crate) threshold_stop: Option<&'a AccountGateStop>,
}

impl Gates {
    /// By whoever asks. What adehq starts by itself passes strictly.
    pub(crate) fn of(principal: &Principal) -> Self {
        match principal.kind {
            PrincipalKind::Duty => Self::Strict,
            PrincipalKind::Owner | PrincipalKind::Phone => Self::Pressed,
            _ => Self::Asked,
        }
    }

    pub(crate) fn asked(self) -> bool {
        matches!(
            self,
            Self::Asked
                | Self::AskedOnOwn
                | Self::Pressed
                | Self::PressedWithoutUnknown
                | Self::PressedWithUnknown
                | Self::PressedByPlan
                | Self::PressedWithoutFull
                | Self::PressedAtFull(_)
                | Self::PressedAtUnknown(_)
        )
    }

    pub(crate) fn without_full_confirmation(self) -> Self {
        match self {
            Self::Pressed
            | Self::PressedWithoutUnknown
            | Self::PressedWithUnknown
            | Self::PressedByPlan
            | Self::PressedAtFull(_)
            | Self::PressedAtUnknown(_) => Self::PressedWithoutFull,
            other => other,
        }
    }

    pub(crate) fn without_unknown_confirmation(self) -> Self {
        if self == Self::Pressed {
            Self::PressedWithoutUnknown
        } else {
            self
        }
    }

    pub(crate) fn offers_full_confirmation(self) -> bool {
        matches!(
            self,
            Self::Pressed
                | Self::PressedWithoutUnknown
                | Self::PressedWithUnknown
                | Self::PressedAtFull(_)
                | Self::PressedAtUnknown(_)
        )
    }

    fn checks_full_window(self) -> bool {
        self.offers_full_confirmation()
            || matches!(
                self,
                Self::PressedByPlan | Self::PressedWithoutFull | Self::StrictHandover
            )
    }

    pub(crate) fn offers_unknown_confirmation(self) -> bool {
        matches!(
            self,
            Self::PressedWithUnknown | Self::PressedByPlan | Self::PressedAtUnknown(_)
        )
    }

    /// A person pressed, whichever question the press can lead to.
    pub(crate) fn pressed(self) -> bool {
        self.asked() && !matches!(self, Self::Asked | Self::AskedOnOwn)
    }

    /// A person pressed where no question about an unknown limit can follow. A stop refuses such a
    /// press and says until when it holds.
    fn refuses_at_a_stop(self) -> bool {
        matches!(
            self,
            Self::StrictHandover | Self::PressedWithoutUnknown | Self::PressedWithoutFull
        )
    }

    /// An agent asked. Its word is no yes to work past the plan.
    fn by_an_agent(self) -> bool {
        matches!(self, Self::Asked | Self::AskedOnOwn)
    }

    /// Nobody is there who could say yes to extra charges.
    fn goes_by_charges(self) -> bool {
        self.by_an_agent() || self == Self::StrictRestore
    }

    /// Judged by `asked_checks`, once more right before the spawn too.
    pub(crate) fn sees_stops(self) -> bool {
        self.asked() || matches!(self, Self::StrictHandover | Self::StrictRestore)
    }

    pub(crate) fn direct_press(self) -> bool {
        matches!(
            self,
            Self::Pressed | Self::PressedWithoutUnknown | Self::PressedWithUnknown
        )
    }

    pub(crate) fn confirmation_pointer(self) -> Option<&'static str> {
        match self {
            Self::PressedAtFull(_) => Some("/args/confirm_full_limit"),
            Self::PressedAtUnknown(_) => Some(super::unknown_limit::POINTER),
            _ => None,
        }
    }

    fn confirms_full_reading(self, service: &Service, row: &AccountRecord) -> bool {
        let Self::PressedAtFull(confirmation) = self else {
            return false;
        };
        row.vendor_off(now()).is_none()
            && (confirmation.confirm_extra_charge || !full_limit_may_charge(service, row))
            && full_confirmation_reading(service, row)
                .and_then(|reading| parse_limit_timestamp(&reading.read_at))
                == Some(confirmation.read_at)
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
            (GateKind::ProjectThreshold, LimitGateState::At) => Some("project_threshold_reached"),
            (GateKind::VendorLimit, LimitGateState::At) => Some("vendor_limit_reached"),
            (GateKind::VendorLimit, LimitGateState::Unknown) => Some(VENDOR_UNKNOWN),
            _ => None,
        }
    }

    /// The refusal of a start (accounts.md 4.4, 6.4).
    pub(crate) fn refusal(&self, account: &str) -> Option<Error<ErrorCode>> {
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
                "project_threshold_reached" => {
                    "The project reached its subscription usage threshold"
                }
                "vendor_limit_reached" => "The account reached its vendor limit",
                VENDOR_UNKNOWN => "The account's current vendor limit is unknown",
                _ => "The account's limits are unknown, so the project's limit cannot be checked",
            },
            false,
            details,
        ))
    }

    fn start_refusal(
        &self,
        store: &Store,
        id: &str,
        project: Option<&str>,
    ) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
        let mut refusal = self.refusal(id);
        if self.kind == GateKind::ProjectThreshold
            && let (Some(project), Some(refusal)) = (project, &mut refusal)
        {
            threshold::add_refusal_settings(store, project, refusal)?;
        }
        Ok(refusal)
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
    let (hour, others_from) = share_hours(start);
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

fn share_hours(start: i64) -> (i64, i64) {
    // Count the whole boundary bucket for this project, but only count it for
    // other projects when it starts exactly on the window boundary.
    let hour = start.div_euclid(HOUR_MS) * HOUR_MS;
    let others_from = if hour == start { hour } else { hour + HOUR_MS };
    (hour, others_from)
}

/// Whether the share gate's selected window has weighted usage in the ledger.
/// The gate also has a percent when it falls back to the whole reading.
pub(crate) fn recorded_share_percent(
    gate: &AccountLimitGate,
    reading: Option<&AccountLimitReading>,
    at: i64,
    usage: &mut Usage<'_>,
) -> std::result::Result<Option<u8>, StoreError> {
    let (Some(name), Some(percent)) = (gate.window.as_deref(), gate.percent) else {
        return Ok(None);
    };
    let current = windows(reading, at);
    let Some(start) = current
        .current
        .iter()
        .find(|entry| entry.window.name == name)
        .and_then(|entry| entry.start)
    else {
        return Ok(None);
    };
    let (from, others_from) = share_hours(start);
    let (project, others) = usage(from, others_from)?;
    Ok((project.saturating_add(others) > 0).then_some(percent))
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
    checks_by(store, row, (project, None), (at, fresh_ms), false)
}

/// `checks` by a plan of the project that is not saved yet, or by the saved one. `unread`: the
/// account has given no number yet and the start may go there (`Service::never_numbered`).
fn checks_by(
    store: &Store,
    row: &AccountRecord,
    (project, draft): (Option<&str>, Option<&AccountPlan>),
    (at, fresh_ms): (i64, i64),
    unread: bool,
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
    let managed = project_plan(store, saved_project.as_ref(), draft)?;
    if let (Some(project), Some(plan)) = (project, &managed)
        && let Some(entry) = managed::entry(plan, &row.account.id)
    {
        // On all accounts, one that nobody has checked for extra charges starts as in a project
        // without a plan, where a limit that nobody has read refuses nothing (accounts.md 3.4).
        // So does one that has given no number yet.
        let open =
            plan.accounts.is_some() && (unread || super::moves::metered_refusal(row).is_some());
        return Ok(listed_checks(store, row, (project, entry), at, fresh_ms)?
            .into_iter()
            .filter(|check| !(open && check.reason() == Some(VENDOR_UNKNOWN)))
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
    if let Some(project) = project
        && let Some(check) = threshold::check(store, row, project, at, fresh_ms)?
    {
        checks.push(check);
        threshold::order(&mut checks);
    }
    Ok(checks)
}

/// The live project's plan, including any unsaved choices used for a preview.
fn project_plan(
    store: &Store,
    project: Option<&ProjectRecord>,
    draft: Option<&AccountPlan>,
) -> std::result::Result<Option<AccountPlan>, StoreError> {
    let Some(project) =
        project.filter(|row| row.removed_at.is_none() && row.origin != ProjectOrigin::Sandbox)
    else {
        return Ok(None);
    };
    if let Some(draft) = draft {
        return Ok(Some(draft.clone()));
    }
    let saved = store.effective_account_plan(&project.id)?;
    Ok((saved.source == AccountPlanSource::Project).then_some(saved.plan))
}

/// The gates of an account by its entry of a plan.
fn listed_checks(
    store: &Store,
    row: &AccountRecord,
    (project, entry): (&str, managed::Entry<'_>),
    at: i64,
    fresh_ms: i64,
) -> std::result::Result<Vec<Check>, StoreError> {
    let gates = managed::project(store, row, project, entry, at, fresh_ms)?.gates;
    let checks = gates.into_iter().filter_map(|gate| {
        Some(Check {
            kind: gate.kind,
            limit: gate.limit_percent?,
            gate: gate.gate,
        })
    });
    Ok(checks.collect())
}

/// The refusal of a start by a plan that no project has yet, for a gate known as reached.
pub(crate) fn reached(
    store: &Store,
    row: &AccountRecord,
    plan: (&str, managed::Entry<'_>),
    at: i64,
    fresh_ms: i64,
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    let checks = listed_checks(store, row, plan, at, fresh_ms)?;
    Ok(stopping(checks).and_then(|check| check.refusal(&row.account.id)))
}

/// The first gate that stops a running generation: only `at` stops one.
pub(crate) fn stopping(checks: Vec<Check>) -> Option<Check> {
    let mut blocking = checks
        .into_iter()
        .filter(|check| check.gate.state == LimitGateState::At);
    let mut first = blocking.next()?;
    let Some(rest) = first.gate.resets_at.clone() else {
        return Some(first);
    };
    let mut includes_threshold = first.kind == GateKind::ProjectThreshold;
    let mut lift = Some(rest);
    for item in blocking {
        includes_threshold |= item.kind == GateKind::ProjectThreshold;
        lift = lift
            .zip(item.gate.resets_at)
            .map(|(left, right)| left.max(right));
    }
    if includes_threshold {
        first.gate.resets_at = lift;
    }
    Some(first)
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
    start_refusal_for(store, row, project, at, fresh_ms, false)
}

pub(crate) fn start_refusal_for(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    fresh_ms: i64,
    owner_named: bool,
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    let checks = checks(store, row, project, at, fresh_ms)?;
    let Some(check) = checks.iter().find(|check| {
        (!owner_named || check.kind != GateKind::ProjectThreshold) && check.reason().is_some()
    }) else {
        return Ok(None);
    };
    check.start_refusal(store, &row.account.id, project)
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

/// Stands in a pick's view for the vendor gate of an account with an unanswered stop.
pub(crate) fn unanswered() -> AccountPlanGate {
    AccountPlanGate {
        kind: GateKind::VendorLimit,
        limit_percent: Some(100),
        gate: gate(LimitGateState::Unknown),
        vendor_percent: None,
    }
}

pub(crate) fn is_waived(item: &AccountPlanGate) -> bool {
    item.kind == GateKind::VendorLimit && item.limit_percent.is_none()
}

/// The gates of a start that somebody asked for. Nobody can ask some accounts for their limits
/// (`duty::cannot_be_asked`): there the vendor's unknown limit holds no such start, a window known
/// as used up holds until its reset, and the record is judged as `judged` gives it. A share, a
/// ceiling and a maximum hold as ever. So they do where a key pays by the client's last word, which
/// can be an old one: only the vendor's own limit is not asked for there. Any other account is judged
/// by `checks`, and `unread` says of it what `checks_by` says.
fn asked_checks(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    plan: (Option<&str>, Option<&AccountPlan>),
    at: i64,
    unread: bool,
    (gates, codex): (Gates, Option<&CodexStopProof>),
) -> std::result::Result<Vec<Check>, StoreError> {
    asked_checks_for(service, store, row, plan, at, unread, (gates, codex, false))
}

fn asked_checks_for(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    plan: (Option<&str>, Option<&AccountPlan>),
    at: i64,
    unread: bool,
    (gates, codex, owner_named): (Gates, Option<&CodexStopProof>, bool),
) -> std::result::Result<Vec<Check>, StoreError> {
    let check = |row: &AccountRecord, unread| {
        let mut found = checks_by(
            store,
            row,
            plan,
            (at, service.accounts.limits.fresh_ms),
            unread,
        )?;
        if owner_named {
            found.retain(|check| check.kind != GateKind::ProjectThreshold);
        }
        Ok::<_, StoreError>(found)
    };
    let limits = &service.accounts.limits;
    if row.account.payer() == Payer::Key {
        let mut found = check(row, false)?;
        found.retain(|check| check.kind != GateKind::VendorLimit);
        return Ok(found);
    }
    if gates.checks_full_window() && full_confirmation_reading(service, row).is_some() {
        let held = full_window_for_press(service, row, at);
        if held.is_some() || stale_undated_full(service, row, at) {
            let mut found = if gates == Gates::StrictHandover {
                check(row, false)?
            } else if duty::cannot_be_asked(row) {
                check(&judged(limits, row, at), false)?
            } else {
                check(row, unread)?
            };
            found.retain(|check| check.kind != GateKind::VendorLimit);
            // The person's share and ceiling take precedence over a vendor offer.
            if let Some(held) = held
                && !gates.confirms_full_reading(service, row)
            {
                found.push(Check {
                    kind: GateKind::VendorLimit,
                    limit: 100,
                    gate: held,
                });
            }
            return Ok(found);
        }
    }
    if matches!(gates, Gates::StrictHandover | Gates::StrictRestore) {
        let codex = (gates == Gates::StrictRestore && row.account.client == AccountClient::Codex)
            .then(|| service.codex_restore_proof(&row.account.id))
            .flatten();
        let mut found = check(row, false)?;
        judge_by_stop(
            service,
            store,
            row,
            plan.0,
            at,
            (gates, codex.as_deref()),
            &mut found,
        )?;
        return Ok(found);
    }
    if !duty::cannot_be_asked(row) {
        let mut found = check(row, unread)?;
        judge_by_stop(service, store, row, plan.0, at, (gates, codex), &mut found)?;
        return Ok(found);
    }
    let judged = judged(limits, row, at);
    let held = used_up(&judged, at);
    let mut found = check(&judged, false)?;
    found.retain_mut(|check| {
        if check.kind != GateKind::VendorLimit {
            return true;
        }
        if check.gate.state != LimitGateState::Unknown {
            return true;
        }
        let Some(held) = &held else {
            return false;
        };
        check.gate = held.clone();
        true
    });
    judge_by_stop(service, store, row, plan.0, at, (gates, codex), &mut found)?;
    Ok(found)
}

/// A stop that no answer has followed leaves the vendor's limit unknown for a person's press, and
/// the yes of the person takes that away again. Where no question can follow, it refuses the press.
/// A start that an agent asked for is held by that stop and by a window known as used up, with a
/// plan of accounts as without one, unless the person has allowed paid work there.
fn judge_by_stop(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    (gates, codex): (Gates, Option<&CodexStopProof>),
    found: &mut Vec<Check>,
) -> std::result::Result<(), StoreError> {
    if allows_paid_work(service, store, row, project, gates)? {
        return Ok(());
    }
    let full = (gates.goes_by_charges() && row.account.kind == AccountKind::Subscription)
        .then(|| full_window_for_press(service, row, at))
        .flatten();
    let held = match full {
        Some(full) => Some(full),
        None => unanswered_stop_with_proof(service, store, row, at, gates, codex)?.map(|stop| {
            // A person is asked whatever the stop says. A refusal says until when it holds.
            let refuses = gates.goes_by_charges() || gates.refuses_at_a_stop();
            let reset = stop.stop.resets_at.filter(|_| refuses);
            AccountLimitGate {
                resets_at: reset.map(timestamp),
                ..gate(if reset.is_some() {
                    LimitGateState::At
                } else {
                    LimitGateState::Unknown
                })
            }
        }),
    };
    if let Some(gate) = held
        && !in_sandbox(store, project)?
    {
        found.retain(|check| check.kind != GateKind::VendorLimit);
        found.push(Check {
            kind: GateKind::VendorLimit,
            limit: 100,
            gate,
        });
    }
    if let Gates::PressedAtUnknown(press) = gates
        && !press.threshold_continue
        && press.agrees(service, row)
        && !full_limit_key(service, row)
        && only_unknown_limit(found)
    {
        found.retain(|check| check.reason() != Some(VENDOR_UNKNOWN));
    }
    Ok(())
}

/// The person has allowed paid work after the limit on this account in this project (control.md 5.4),
/// and such work is possible, so no limit of the vendor holds a start that an agent asked for. A plan
/// of accounts keeps its limits.
pub(crate) fn allows_paid_work(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    gates: Gates,
) -> std::result::Result<bool, StoreError> {
    let Some(project) = project.filter(|_| gates.by_an_agent()) else {
        return Ok(false);
    };
    Ok(may_cost_without_a_yes(service, row)
        && crate::control::consent::in_force(store, project, &row.account.id)?
        && project_plan(store, store.project(project)?.as_ref(), None)?.is_none())
}

/// What a person is asked about after a stop: the stop and the last answer that has numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnansweredStop {
    stop: NewestStop,
    numbers_at: Option<i64>,
}

impl UnansweredStop {
    /// The question that ends it has to begin after this.
    pub(crate) fn since(self) -> i64 {
        self.stop.since
    }

    /// Whether an agent of this tab stopped there.
    pub(crate) fn is_of(self, terminal: &str) -> bool {
        self.stop.is_of(terminal)
    }

    /// Whether a yes to `shown` still answers this. A later question that brought no numbers
    /// changes nothing.
    fn holds(self, shown: Self) -> bool {
        self.stop.same_as(shown.stop)
            && (self.numbers_at.is_none() || self.numbers_at == shown.numbers_at)
    }
}

/// The stop at a limit on the account that no answer to a later question has followed yet. Numbers
/// asked for before it say nothing of the room now, so a person's press asks once more and then,
/// without an answer, the person decides. A window known as used up has its own question.
/// Where nobody can ask, the person decides at once if work past the plan may cost money.
/// A start that an agent asked for is held by it where such work may cost money. Without extra
/// charges the agent would only stop again, so there it is held until a named reset alone, and only
/// where no question can bring an answer.
pub(crate) fn unanswered_stop(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    at: i64,
    gates: Gates,
) -> std::result::Result<Option<UnansweredStop>, StoreError> {
    unanswered_stop_with_proof(service, store, row, at, gates, None)
}

fn unanswered_stop_with_proof(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    at: i64,
    gates: Gates,
    codex: Option<&CodexStopProof>,
) -> std::result::Result<Option<UnansweredStop>, StoreError> {
    if !(gates.goes_by_charges()
        || gates.offers_unknown_confirmation()
        || gates.refuses_at_a_stop())
    {
        return Ok(None);
    }
    let agent = gates.by_an_agent();
    let charges = if gates.goes_by_charges() && row.account.client == AccountClient::Codex {
        // The question can outlast the start's wait and leave pre-stop credits in the store.
        true
    } else if gates == Gates::StrictRestore {
        may_cost_at_restore(service, row, at)
    } else if gates.goes_by_charges() {
        may_cost_without_a_yes(service, row)
    } else {
        full_limit_may_charge(service, row)
    };
    let counts = if gates == Gates::StrictRestore {
        row.keeps_undated_limit() && charges
    } else if agent {
        row.keeps_undated_limit() && (charges || !row.reads_undated_limits())
    } else {
        row.reads_undated_limits() || row.keeps_undated_limit() && charges
    };
    if !counts {
        return Ok(None);
    }
    let stop = standing_stop(service, store, row, at)?
        .filter(|stop| !agent || charges || stop.stop.resets_at.is_some());
    if let Some(stop) = stop
        && gates.goes_by_charges()
        && let Some(proof) = codex
        && proof.still_holds(store, row, stop.stop, at, service.accounts.limits.fresh_ms)?
    {
        return Ok(None);
    }
    Ok(stop)
}

/// The stop after which the account is asked once. A start without a person waits for the answer also
/// where work past the plan costs nothing: a full limit holds it, and Codex needs proof on silence.
fn stop_to_ask_about(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    at: i64,
    gates: Gates,
) -> std::result::Result<Option<UnansweredStop>, StoreError> {
    if gates.goes_by_charges() && row.reads_undated_limits() {
        return standing_stop(service, store, row, at);
    }
    unanswered_stop(service, store, row, at, gates)
}

/// Codex without credits still charges where it tops them up by itself, and only the person can say
/// that it does not.
fn may_cost_without_a_yes(service: &Service, row: &AccountRecord) -> bool {
    full_limit_may_charge(service, row)
        || row.account.client == AccountClient::Codex
            && row.charges.codex_top_up != Some(CodexTopUp::Off)
}

/// The same once the account has been asked for the agents of a window. What the vendor said right
/// before that question counts as it was then, and nothing stands in for it.
fn may_cost_at_restore(service: &Service, row: &AccountRecord, at: i64) -> bool {
    match service.word_still_holds(row, at) {
        Some(holds) => !holds,
        None => may_cost_without_a_yes(service, row),
    }
}

/// The newest stop on the account that still stands, with no window known as used up.
fn standing_stop(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    at: i64,
) -> std::result::Result<Option<UnansweredStop>, StoreError> {
    if row.account.kind != AccountKind::Subscription
        || full_limit_key(service, row)
        || full_window_for_press(service, row, at).is_some()
    {
        return Ok(None);
    }
    let id = &row.account.id;
    let reading = row.account.limits.as_ref();
    let answered_at = reading
        .map(|reading| store.limit_evidence_at(id, reading))
        .transpose()?
        .flatten();
    let shows_room = |since| {
        reading.is_some_and(|reading| {
            crate::agents::standing::room_after_stop(reading, answered_at, since)
        })
    };
    // Only an answer with room ends the stops before it.
    let room_at = answered_at.filter(|_| shows_room(i64::MIN));
    let stop = store.newest_limit_stop(id, room_at, at)?;
    let numbers_at = answered_at.filter(|_| {
        reading.is_some_and(|reading| {
            !reading.windows.is_empty() && !crate::agents::standing::told_by_session(reading)
        })
    });
    Ok(stop
        .filter(|stop| !shows_room(stop.since))
        .map(|stop| UnansweredStop { stop, numbers_at }))
}

fn in_sandbox(store: &Store, project: Option<&str>) -> std::result::Result<bool, StoreError> {
    let project = project.map(|id| store.project(id)).transpose()?.flatten();
    Ok(project.is_some_and(|row| row.origin == ProjectOrigin::Sandbox))
}

fn only_unknown_limit(checks: &[Check]) -> bool {
    let mut refused = checks.iter().filter_map(Check::reason);
    refused.next() == Some(VENDOR_UNKNOWN) && refused.next().is_none()
}

fn can_offer_unknown_limit(
    service: &Service,
    row: &AccountRecord,
    checks: &[Check],
    gates: Gates,
) -> bool {
    gates.offers_unknown_confirmation()
        && only_unknown_limit(checks)
        && row.account.kind == AccountKind::Subscription
        && super::unusable_reason(&row.account).is_none()
        && !full_limit_key(service, row)
}

fn note_unknown_limit(refusal: &mut Error<ErrorCode>) {
    refusal
        .details
        .insert(super::unknown_limit::FIELD.into(), json!(true));
}

fn check_stale_unknown_press(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    gates: Gates,
    threshold_continue: bool,
) -> Result<()> {
    let Gates::PressedAtUnknown(press) = gates else {
        return Ok(());
    };
    if press.threshold_continue != threshold_continue {
        return Err(super::unknown_limit::retry());
    }
    let saved = project
        .map(|id| store.project(id))
        .transpose()
        .map_err(store_error)?
        .flatten();
    let plan = project_plan(store, saved.as_ref(), None).map_err(store_error)?;
    let listed = plan
        .as_ref()
        .is_some_and(|plan| managed::entry(plan, &row.account.id).is_some());
    let stop = unanswered_stop(service, store, row, now(), gates).map_err(store_error)?;
    // Outside a plan only such a stop puts the question. A newer stop or a newer answer ends it.
    let holds = match (stop, press.stop) {
        (Some(stop), Some(shown)) => stop.holds(shown),
        (None, None) => listed || threshold_continue,
        _ => false,
    };
    if !press.agrees(service, row) || !holds {
        return Err(super::unknown_limit::retry());
    }
    Ok(())
}

/// The same before a relaunch ends its agent: a yes that no longer holds costs nobody the agent.
pub(crate) fn check_unknown_press(
    service: &Service,
    store: &Store,
    id: &str,
    project: Option<&str>,
    gates: Gates,
    threshold_continue: bool,
) -> Result<()> {
    if !matches!(gates, Gates::PressedAtUnknown(_)) {
        return Ok(());
    }
    check_stale_unknown_press(
        service,
        store,
        &get(store, id)?,
        project,
        gates,
        threshold_continue,
    )
}

pub(crate) fn confirmed_unknown(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    gates: Gates,
) -> std::result::Result<bool, StoreError> {
    confirmed_unknown_for(service, store, row, project, at, gates, false)
}

fn confirmed_unknown_for(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    gates: Gates,
    owner_named: bool,
) -> std::result::Result<bool, StoreError> {
    if !matches!(gates, Gates::PressedAtUnknown(press)
        if !press.threshold_continue && press.agrees(service, row))
        || full_limit_key(service, row)
    {
        return Ok(false);
    }
    let checks = asked_checks_for(
        service,
        store,
        row,
        (project, None),
        at,
        false,
        (Gates::PressedWithUnknown, None, owner_named),
    )?;
    Ok(only_unknown_limit(&checks))
}

pub(crate) fn has_limit_offer(refusal: &Error<ErrorCode>) -> bool {
    refusal.details.contains_key("confirm_full_limit")
        || refusal.details.contains_key(super::unknown_limit::FIELD)
}

pub(crate) fn can_offer_unknown(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    gates: Gates,
) -> std::result::Result<bool, StoreError> {
    if !gates.offers_unknown_confirmation() {
        return Ok(false);
    }
    let checks = asked_checks(
        service,
        store,
        row,
        (project, None),
        at,
        false,
        (gates, None),
    )?;
    Ok(can_offer_unknown_limit(service, row, &checks, gates)
        && refuse_held(store, &row.account.id).is_ok())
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
    full_window(row, at, true)
}

fn fresh_for_press(service: &Service, row: &AccountRecord, at: i64) -> bool {
    row.account
        .limits
        .as_ref()
        .and_then(|reading| reading.age_ms(at))
        .is_some_and(|age| age <= service.accounts.limits.fresh_ms)
}

/// Whether adehq has a way to ask the client of the account for its limits.
pub(crate) fn can_ask_limits(row: &AccountRecord) -> bool {
    !duty::cannot_be_asked(row)
        && row
            .account
            .client
            .definition()
            .capabilities
            .limit_probe
            .is_some()
}

/// The question about such a window gives the time of its reading.
fn stale_undated_full(service: &Service, row: &AccountRecord, at: i64) -> bool {
    !fresh_for_press(service, row, at)
        && full_window(row, at, false).is_none()
        && used_up(row, at).is_some()
}

/// A used-up window without a reset holds a press at any age while a question can bring a newer
/// answer. Where nobody can ask, an old one holds only a press that may cost money.
fn full_window_for_press(
    service: &Service,
    row: &AccountRecord,
    at: i64,
) -> Option<AccountLimitGate> {
    let allow_undated = fresh_for_press(service, row, at)
        || can_ask_limits(row)
        || full_limit_may_charge(service, row);
    full_window(row, at, allow_undated)
}

pub(crate) fn refresh_full_before_press(service: &Service, row: &AccountRecord, at: i64) -> bool {
    can_ask_limits(row)
        && full_confirmation_reading(service, row).is_some_and(|reading| {
            reading
                .age_ms(at)
                .is_none_or(|age| age > service.accounts.limits.fresh_ms)
        })
        && full_window_for_press(service, row, at).is_some()
}

fn full_window(row: &AccountRecord, at: i64, allow_undated: bool) -> Option<AccountLimitGate> {
    let windows = row.account.limits.as_ref()?.windows.iter();
    let end =
        |window: &AccountLimitWindow| window.resets_at.as_deref().and_then(parse_limit_timestamp);
    let full = |window: &&AccountLimitWindow| {
        let used = window.used_percent.as_ref().and_then(Number::as_f64);
        (window.reached || used.is_some_and(|used| used >= 100.0))
            && end(window).map_or(allow_undated, |end| end > at)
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

/// A session's full window cannot settle whether the vendor released it early. An askable
/// account gets one ordinary quota read before a start is picked or refused on that evidence.
pub(crate) fn needs_full_answer(row: &AccountRecord, at: i64) -> bool {
    row.account.client == AccountClient::ClaudeCode
        && !duty::cannot_be_asked(row)
        && row.account.limits.as_ref().is_some_and(|reading| {
            reading.source == crate::wire::accounts::LimitSource::ClaudeStatusline
        })
        && used_up(row, at).is_some()
}

/// The exact full sample a person confirmed at the spawn, if it still holds the account.
pub(crate) fn confirmed_full_at(
    service: &Service,
    row: &AccountRecord,
    at: i64,
    gates: Gates,
) -> Option<i64> {
    if !gates.confirms_full_reading(service, row)
        || full_window_for_press(service, row, at).is_none()
    {
        return None;
    }
    full_confirmation_reading(service, row)
        .and_then(|reading| parse_limit_timestamp(&reading.read_at))
}

/// A restored wait can defer to a direct press only where the vendor gate will
/// still give the person a meaningful account decision.
pub(crate) fn can_offer_full_confirmation(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
) -> std::result::Result<bool, StoreError> {
    if row.vendor_off(at).is_some()
        || full_confirmation_reading(service, row).is_none()
        || full_window_for_press(service, row, at).is_none()
    {
        return Ok(false);
    }
    Ok(asked_checks(
        service,
        store,
        row,
        (project, None),
        at,
        false,
        (Gates::Pressed, None),
    )?
    .iter()
    .find_map(Check::reason)
        == Some("vendor_limit_reached"))
}

/// `start_refusal` for a start that somebody asked for on an account that they or the plan named.
pub(crate) fn asked_refusal(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    gates: Gates,
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    asked_refusal_with_proof(service, store, row, project, at, gates, (None, false))
}

pub(crate) fn asked_refusal_with_proof(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    gates: Gates,
    (codex, owner_named): (Option<&CodexStopProof>, bool),
) -> std::result::Result<Option<Error<ErrorCode>>, StoreError> {
    if let Some(refusal) = full_press_refusal(service, row, at, gates) {
        return Ok(Some(refusal));
    }
    let unread = service.never_numbered(store, row, at, gates)?;
    let checks = asked_checks_for(
        service,
        store,
        row,
        (project, None),
        at,
        unread,
        (gates, codex, owner_named),
    )?;
    let offer = can_offer_unknown_limit(service, row, &checks, gates)
        && refuse_held(store, &row.account.id).is_ok();
    let Some(check) = checks.iter().find(|check| check.reason().is_some()) else {
        return Ok(None);
    };
    Ok(check
        .start_refusal(store, &row.account.id, project)?
        .map(|mut refusal| {
            if offer {
                note_unknown_limit(&mut refusal);
            }
            says_unaskable(service, row, refusal, gates, None)
        }))
}

/// The last account checks for a person's start, with the same reading and terms that the
/// terminal will use. The terminal menu can use this before it commits its own spawn.
pub(crate) fn check_person_start(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    gates: Gates,
    non_metered: bool,
) -> Result<Option<i64>> {
    check_person_start_with_account(service, store, row, project, gates, (non_metered, false))
}

pub(crate) fn check_person_start_with_account(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    gates: Gates,
    (non_metered, owner_named): (bool, bool),
) -> Result<Option<i64>> {
    check_person_account(service, store, row)?;
    let at = now();
    let confirmation = confirmed_full_at(service, row, at, gates);
    let confirmed_unknown =
        confirmed_unknown_for(service, store, row, project, at, gates, owner_named)
            .map_err(store_error)?;
    let metered = if non_metered && confirmation.is_none() && !confirmed_unknown {
        super::moves::metered_refusal(row)
    } else {
        None
    };
    if gates.confirmation_pointer().is_none()
        && !gates.offers_unknown_confirmation()
        && let Some(refusal) = &metered
    {
        return Err(refusal.clone());
    }
    let refused =
        asked_refusal_with_proof(service, store, row, project, at, gates, (None, owner_named))
            .map_err(store_error)?;
    if gates.confirmation_pointer().is_none()
        && let Some(refusal) = &metered
        && !refused
            .as_ref()
            .is_some_and(|refusal| refusal.details.contains_key(super::unknown_limit::FIELD))
    {
        return Err(refusal.clone());
    }
    if let Some(refusal) = refused {
        return Err(refusal);
    }
    check_stale_unknown_press(service, store, row, project, gates, false)?;
    if let Some(refusal) = metered {
        return Err(refusal);
    }
    refuse_changed_codex_full_reading(row, gates)?;
    Ok(confirmation)
}

fn check_person_account(service: &Service, store: &Store, row: &AccountRecord) -> Result<()> {
    service.require_account_home(row)?;
    refuse_held(store, &row.account.id)?;
    if let Some(reason) = super::unusable_reason(&row.account) {
        return Err(super::unusable(&row.account.id, reason));
    }
    Ok(())
}

/// The same plan checks for the account of a threshold-stopped generation, before and after yes.
pub(crate) fn check_threshold_continue(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    gates: Gates,
    stop: &AccountGateStop,
    unread: bool,
) -> Result<Option<i64>> {
    check_person_account(service, store, row)?;
    let id = &row.account.id;
    if row.account.payer() == Payer::Key || full_limit_key(service, row) {
        return Err(super::unusable(id, "billing_unverified"));
    }
    let saved = project
        .map(|id| store.project(id))
        .transpose()
        .map_err(store_error)?
        .flatten();
    let plan = project_plan(store, saved.as_ref(), None).map_err(store_error)?;
    if plan
        .as_ref()
        .is_some_and(|plan| managed::entry(plan, id).is_none())
    {
        return Err(super::unusable(id, "outside_plan"));
    }
    let at = now();
    if let Some(refusal) = full_press_refusal(service, row, at, gates) {
        return Err(refusal);
    }
    let confirmation = confirmed_full_at(service, row, at, gates);
    let mut checks = asked_checks_for(
        service,
        store,
        row,
        (project, plan.as_ref()),
        at,
        false,
        (gates, None, false),
    )
    .map_err(store_error)?;
    checks.retain(|check| check.kind != GateKind::ProjectThreshold);
    if let Some(project) = project
        && let Some(check) = threshold::check_except_stop(
            store,
            row,
            project,
            at,
            service.accounts.limits.fresh_ms,
            Some(stop),
        )
        .map_err(store_error)?
    {
        checks.push(check);
        threshold::order(&mut checks);
    }
    if confirmation.is_none()
        && checks.iter().all(|check| check.reason().is_none())
        && (unread
            || service.start_verdict_at(row, at) == LimitVerdict::Unknown
            || super::moves::metered_refusal(row).is_some())
    {
        checks.push(Check {
            kind: GateKind::VendorLimit,
            limit: 100,
            gate: gate(LimitGateState::Unknown),
        });
    }
    if matches!(gates, Gates::PressedAtUnknown(_)) {
        check_stale_unknown_press(service, store, row, project, gates, true)?;
        if only_unknown_limit(&checks) {
            return Ok(None);
        }
    }
    let offer = can_offer_unknown_limit(service, row, &checks, gates);
    if let Some(check) = checks.iter().find(|check| check.reason().is_some())
        && let Some(mut refusal) = check
            .start_refusal(store, id, project)
            .map_err(store_error)?
    {
        if offer {
            let used = threshold::counting_percent(row, at, service.accounts.limits.fresh_ms);
            refusal.details.insert(
                super::unknown_limit::FIELD.into(),
                json!({"threshold_continue": true, "used_percent": used}),
            );
        }
        return Err(says_unaskable(service, row, refusal, gates, None));
    }
    refuse_changed_codex_full_reading(row, gates)?;
    Ok(confirmation)
}

pub(crate) fn mark_full_offer_fresh(refusal: &mut Error<ErrorCode>, fresh: Option<&str>) {
    if let Some(fresh) = fresh
        && let Some(confirmation) = refusal.details.get_mut("confirm_full_limit")
        && confirmation.get("read_at").and_then(Value::as_str) == Some(fresh)
    {
        confirmation["fresh"] = json!(true);
    }
}

/// Keep the original no-account refusal and its candidates, and offer the named full account.
pub(crate) fn copy_full_offer(
    failure: &mut Error<ErrorCode>,
    client: AccountClient,
    offer: &Error<ErrorCode>,
) {
    failure.details.insert("client".into(), json!(client));
    for key in [
        "account_id",
        "confirm_full_limit",
        super::unknown_limit::FIELD,
        "resets_at",
    ] {
        if let Some(value) = offer.details.get(key) {
            failure.details.insert(key.into(), value.clone());
        }
    }
}

/// The refusal names the next known reset while leaving the account choice to the person.
pub(crate) fn note_ambiguous_full(
    refusal: &mut Error<ErrorCode>,
    first: &Error<ErrorCode>,
    second: &Error<ErrorCode>,
) {
    refusal
        .details
        .insert("choose_full_account".into(), json!(true));
    if let Some(reset) = [first, second]
        .into_iter()
        .filter_map(|offer| offer.details.get("resets_at").and_then(Value::as_str))
        .min()
    {
        refusal.details.insert("retry_at".into(), json!(reset));
    }
}

pub(crate) fn full_limit_key(service: &Service, row: &AccountRecord) -> bool {
    row.account.has_no_plan() || service.accounts.proofs.names_a_key(row)
}

pub(crate) fn full_limit_may_charge(service: &Service, row: &AccountRecord) -> bool {
    full_limit_may_charge_with(row, || antigravity_charge_settings(service, row))
}

pub(super) fn antigravity_charge_settings(
    service: &Service,
    row: &AccountRecord,
) -> (Option<bool>, Option<bool>) {
    (
        super::agy_usage::credits_at(row.canonical.as_path()).ok(),
        crate::agents::antigravity::adc_enabled(service.platform.paths.home()).ok(),
    )
}

pub(super) fn full_limit_may_charge_with(
    row: &AccountRecord,
    antigravity: impl FnOnce() -> (Option<bool>, Option<bool>),
) -> bool {
    row.may_charge(now())
        || row.account.client == AccountClient::Antigravity && {
            let (credits, cloud) = antigravity();
            credits.unwrap_or(true) || cloud.unwrap_or(true)
        }
        || row.account.client == AccountClient::Codex
            && !row.account.limits.as_ref().is_some_and(|reading| {
                reading.codex_credits.as_ref().is_some_and(|credits| {
                    credits.unlimited == Some(false)
                        && credits.balance.as_ref().and_then(Number::as_f64) == Some(0.0)
                })
            })
}

fn full_press_refusal(
    service: &Service,
    row: &AccountRecord,
    at: i64,
    gates: Gates,
) -> Option<Error<ErrorCode>> {
    gates.confirmation_pointer()?;
    let reason = if full_limit_key(service, row) {
        "billing_unverified"
    } else if matches!(gates, Gates::PressedAtFull(_)) && row.charges.codex_scope_broken() {
        "reading_unknown"
    } else if let Gates::PressedAtFull(press) = gates
        && !press.confirm_extra_charge
        && full_window_for_press(service, row, at).is_none()
    {
        return super::moves::metered_refusal(row).or_else(|| {
            (row.account.client == AccountClient::Antigravity
                && full_limit_may_charge(service, row))
            .then(|| super::billing_route::AntigravityRefusal::ExtraCharges.error(&row.account.id))
        });
    } else {
        return None;
    };
    Some(error(
        ErrorCode::AccountUnusable,
        "The confirmed account cannot start under the current terms",
        false,
        json!({"account_id": row.account.id, "reason": reason}),
    ))
}

fn full_confirmation_reading<'a>(
    service: &Service,
    row: &'a AccountRecord,
) -> Option<&'a AccountLimitReading> {
    row.account.limits.as_ref().filter(|reading| {
        !row.charges.codex_scope_broken()
            && !full_limit_key(service, row)
            && parse_limit_timestamp(&reading.read_at).is_some()
    })
}

/// A Codex full-limit yes cannot turn into an ordinary start after its reading was replaced
/// or cleared. A current full reading can still supply a new offer through the normal gates.
fn refuse_changed_codex_full_reading(row: &AccountRecord, gates: Gates) -> Result<()> {
    if let Gates::PressedAtFull(press) = gates
        && row.account.client == AccountClient::Codex
        && row
            .account
            .limits
            .as_ref()
            .and_then(|reading| parse_limit_timestamp(&reading.read_at))
            != Some(press.read_at)
    {
        return Err(super::unusable(&row.account.id, "reading_unknown"));
    }
    Ok(())
}

/// A refusal for a share or a ceiling that cannot be checked says so where the account can never
/// be asked, and where a key pays, which has no such numbers: the window then says what the person
/// can do (accounts.md 6.4).
fn says_unaskable(
    service: &Service,
    row: &AccountRecord,
    mut refusal: Error<ErrorCode>,
    gates: Gates,
    fresh_read_at: Option<&str>,
) -> Error<ErrorCode> {
    let reason = refusal
        .details
        .get("reason")
        .and_then(|reason| reason.as_str());
    match reason {
        Some("share_unknown" | "ceiling_unknown")
            if duty::cannot_be_asked(row) || row.account.payer() == Payer::Key =>
        {
            refusal.details.insert("unaskable".into(), json!(true));
        }
        Some("vendor_limit_reached") if gates.offers_full_confirmation() => {
            let at = now();
            if row.vendor_off(at).is_none()
                && let Some(reading) = full_confirmation_reading(service, row)
                && full_window_for_press(service, row, at).is_some()
            {
                let mut confirmation = json!({"read_at": reading.read_at});
                if full_limit_may_charge(service, row) {
                    confirmation["may_charge_extra"] = json!(true);
                }
                if stale_undated_full(service, row, at) {
                    confirmation["stale_undated"] = json!(true);
                }
                refusal
                    .details
                    .insert("confirm_full_limit".into(), confirmation);
                mark_full_offer_fresh(&mut refusal, fresh_read_at);
            }
        }
        _ => {}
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
        .find_map(|check| check.refusal(&row.account.id)))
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

/// The lowest share of the account that the project may use, where one is set.
pub(crate) fn share_percent(
    store: &Store,
    row: &AccountRecord,
    project: Option<&str>,
    at: i64,
    fresh_ms: i64,
) -> std::result::Result<Option<u8>, StoreError> {
    Ok(checks(store, row, project, at, fresh_ms)?
        .into_iter()
        .filter(|check| matches!(check.kind, GateKind::ProjectShare | GateKind::FiveHourShare))
        .map(|check| check.limit)
        .min())
}

impl Service {
    /// Whether the vendor has said nothing yet of the account's limits, so that not knowing them
    /// does not hold a start that somebody asked for in a project on all accounts (accounts.md 3.4).
    /// A subscription pays, without extra charges by a person's word. No number was ever read for
    /// this sign-in, and nothing says that a limit is used up: no agent stands at one, and the
    /// client did not name a full window without its time. The token of a subscription passes for a
    /// person, and for an agent on the account that it works on itself.
    pub(crate) fn never_numbered(
        &self,
        store: &Store,
        row: &AccountRecord,
        at: i64,
        gates: Gates,
    ) -> std::result::Result<bool, StoreError> {
        let pays = match row.account.payer() {
            Payer::Plan => gates.asked(),
            Payer::Token => matches!(
                gates,
                Gates::Pressed
                    | Gates::PressedWithoutUnknown
                    | Gates::PressedWithUnknown
                    | Gates::PressedByPlan
                    | Gates::PressedWithoutFull
                    | Gates::PressedAtFull(_)
                    | Gates::PressedAtUnknown(_)
                    | Gates::AskedOnOwn
            ),
            Payer::Key | Payer::Untold => false,
        };
        let full =
            (self.undated_verdict(row)).is_some_and(|(verdict, _)| verdict == LimitVerdict::Full);
        Ok(pays
            && !row.account.is_metered()
            && !full
            && !store.has_given_numbers(&row.account.id)?
            && !store.limit_told_by_an_agent(&row.account.id, at)?)
    }

    /// The stop about which an account is asked before the window brings its agents back: one has
    /// stopped at the limit there since the last answer.
    pub(crate) fn question_before_restore(&self, store: &Store, id: &str) -> Result<Option<i64>> {
        let row = get(store, id)?;
        Ok(
            stop_to_ask_about(self, store, &row, now(), Gates::StrictRestore)
                .map_err(store_error)?
                .filter(|_| can_ask_limits(&row))
                .map(UnansweredStop::since),
        )
    }

    /// Asks that question once, for at most the five seconds of a press. What comes of it is in the
    /// store.
    pub(crate) fn ask_before_restore(&self, id: &str, since: i64) {
        let before = self.store_handle().and_then(|handle| {
            let store = handle.lock().expect("store poisoned");
            let row = get(&store, id).ok()?;
            let stop = if row.account.client == AccountClient::Codex {
                standing_stop(self, &store, &row, now())
                    .ok()
                    .flatten()
                    .filter(|stop| stop.since() == since)
                    .map(|stop| stop.stop)
            } else {
                None
            };
            Some((row, stop))
        });
        let mut codex = None;
        if let Some((row, stop)) = before {
            let at = now();
            if row.account.client == AccountClient::Codex {
                codex = stop.and_then(|stop| {
                    CodexStopProof::capture(&row, stop, at, self.accounts.limits.fresh_ms)
                });
            } else {
                self.keep_word_on_charges(row, at);
            }
        }
        let (_, unanswered) = self.read_limits_for_press_after(id, Some(since), None);
        if let Some(proof) = codex.and_then(|proof| proof.after_question(unanswered)) {
            self.keep_codex_restore_proof(id, proof);
        }
    }

    /// Refuse a start on an account whose ceiling or project share is reached
    /// or unknown, after one fresh read for an unknown gate (accounts.md 4.4).
    pub(crate) fn check_start_gates(
        &self,
        id: &str,
        project: Option<&str>,
        gates: Gates,
    ) -> Result<()> {
        self.check_start_gates_with_read(id, project, gates, StartLimitCheck::default())
            .map(|_| ())
    }

    pub(crate) fn check_start_gates_with_read(
        &self,
        id: &str,
        project: Option<&str>,
        gates: Gates,
        prior: StartLimitCheck<'_>,
    ) -> Result<bool> {
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let asked = prior.account == Some(id);
        if gates == Gates::Skipped {
            return Ok(asked);
        }
        if let Some(stop) = prior
            .threshold_stop
            .filter(|_| prior.person_named_account == Some(id))
        {
            let store = handle.lock().expect("store poisoned");
            let row = get(&store, id)?;
            return check_threshold_continue(
                self,
                &store,
                &row,
                project,
                gates,
                stop,
                prior.fresh.is_none(),
            )
            .map(|_| asked)
            .map_err(|mut refusal| {
                mark_full_offer_fresh(&mut refusal, prior.fresh);
                refusal
            });
        }
        let local_proof = CodexStopRead::default();
        let codex_stop = prior.codex_stop.unwrap_or(&local_proof);
        let mut refresh = prior.refresh_for == Some(id) && !asked;
        let mut first = !asked && !matches!(gates, Gates::PressedAtUnknown(_));
        let mut fresh_read_at = prior.fresh.filter(|_| asked).map(str::to_owned);
        // The yes of a person answers for what the client did not say.
        let mut asked_after_stop =
            matches!(gates, Gates::PressedAtUnknown(_) | Gates::StrictRestore);
        let ask = || match gates {
            Gates::StrictHandover
            | Gates::Pressed
            | Gates::PressedWithoutUnknown
            | Gates::PressedWithUnknown
            | Gates::PressedByPlan
            | Gates::PressedWithoutFull
            | Gates::PressedAtFull(_)
            | Gates::PressedAtUnknown(_) => self.read_limits_for_press(id, prior.wait),
            _ => self.read_limits_for_start(id).ok().flatten(),
        };
        loop {
            let refusal = {
                let store = handle.lock().expect("store poisoned");
                let row = get(&store, id)?;
                let (limits, at) = (&self.accounts.limits, now());
                if (first && gates.offers_full_confirmation())
                    || gates.offers_unknown_confirmation()
                {
                    refuse_held(&store, id)?;
                }
                let owner_named = prior.person_named_account == Some(id);
                if let Some(refusal) = full_press_refusal(self, &row, at, gates) {
                    return Err(refusal);
                }
                let allowed =
                    allows_paid_work(self, &store, &row, project, gates).map_err(store_error)?;
                if std::mem::take(&mut refresh) && can_ask_limits(&row) {
                    drop(store);
                    first = false;
                    asked_after_stop = true;
                    fresh_read_at = self.read_limits_for_press_after(id, Some(at), prior.wait).0;
                    continue;
                }
                if first
                    && (gates.checks_full_window() || gates.by_an_agent() && !allowed)
                    && refresh_full_before_press(self, &row, at)
                {
                    drop(store);
                    first = false;
                    fresh_read_at = ask();
                    continue;
                }
                // At a stop the account was asked before, once for all its agents.
                if gates == Gates::StrictRestore
                    && first
                    && stop_to_ask_about(self, &store, &row, at, gates)
                        .map_err(store_error)?
                        .is_some()
                {
                    first = false;
                }
                let proof = gates.by_an_agent().then(|| codex_stop.proof(id)).flatten();
                if !asked_after_stop
                    && !allowed
                    && let Some(stop) =
                        stop_to_ask_about(self, &store, &row, at, gates).map_err(store_error)?
                {
                    first = false;
                    asked_after_stop = true;
                    if can_ask_limits(&row)
                        && !proof.as_ref().is_some_and(|proof| proof.is_for(stop.stop))
                    {
                        drop(store);
                        let before =
                            if gates.by_an_agent() && row.account.client == AccountClient::Codex {
                                CodexStopProof::capture(&row, stop.stop, at, limits.fresh_ms)
                            } else {
                                None
                            };
                        let (fresh, unanswered) =
                            self.read_limits_for_press_after(id, Some(stop.since()), prior.wait);
                        fresh_read_at = fresh;
                        if gates.by_an_agent() && row.account.client == AccountClient::Codex {
                            codex_stop
                                .keep(before.and_then(|proof| proof.after_question(unanswered)));
                        }
                        continue;
                    }
                }
                let checks = if gates.sees_stops() {
                    // The client is asked once before its silence counts for nothing.
                    let unread = !first
                        && self
                            .never_numbered(&store, &row, at, gates)
                            .map_err(store_error)?;
                    asked_checks_for(
                        self,
                        &store,
                        &row,
                        (project, None),
                        at,
                        unread,
                        (gates, proof.as_deref(), owner_named),
                    )
                } else {
                    checks(&store, &row, project, at, limits.fresh_ms).map(|mut found| {
                        if owner_named {
                            found.retain(|check| check.kind != GateKind::ProjectThreshold);
                        }
                        found
                    })
                }
                .map_err(store_error)?;
                let offer = can_offer_unknown_limit(self, &row, &checks, gates);
                let Some(check) = checks.iter().find(|check| check.reason().is_some()) else {
                    check_stale_unknown_press(self, &store, &row, project, gates, false)?;
                    return Ok(asked || (!first && !matches!(gates, Gates::PressedAtUnknown(_))));
                };
                if first
                    && (check.gate.state == LimitGateState::Unknown
                        || check.kind == GateKind::VendorLimit && needs_full_answer(&row, at)
                        || check.kind == GateKind::ProjectThreshold
                            && can_ask_limits(&row)
                            && !threshold::live(&row, check.limit, at, limits.fresh_ms))
                {
                    None
                } else {
                    check
                        .start_refusal(&store, id, project)
                        .map_err(store_error)?
                        .map(|mut refusal| {
                            if gates.asked() {
                                if offer {
                                    note_unknown_limit(&mut refusal);
                                }
                                refusal = says_unaskable(
                                    self,
                                    &row,
                                    refusal,
                                    gates,
                                    fresh_read_at.as_deref(),
                                );
                            }
                            refusal
                        })
                }
            };
            if let Some(refusal) = refusal {
                return Err(refusal);
            }
            first = false;
            // The read stores what it finds; its own errors leave the gate unknown.
            fresh_read_at = ask();
        }
    }

    /// The hold and the gates of a start as the store has them, for the read-only plan (projects.md 2.1): a
    /// reached ceiling or share refuses, an unknown one does not, since the launch reads it then.
    /// Nothing is read from a vendor and nothing is stored.
    pub(crate) fn plan_start_gates(&self, id: &str, project: Option<&str>) -> Result<()> {
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let store = handle.lock().expect("store poisoned");
        refuse_held(&store, id)?;
        let row = get(&store, id)?;
        let refusal = checks(&store, &row, project, now(), self.accounts.limits.fresh_ms)
            .map_err(store_error)?
            .into_iter()
            .filter(|check| check.gate.state != LimitGateState::Unknown)
            .find_map(|check| check.refusal(id));
        refusal.map_or(Ok(()), Err)
    }

    /// The gates of a start that somebody would ask for once this draft is saved. As in
    /// `plan_start_gates`, what the press can still learn by asking refuses nothing here.
    pub(crate) fn draft_start_gates(
        &self,
        id: &str,
        (project, draft): (&str, &AccountPlan),
    ) -> Result<()> {
        let handle = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let store = handle.lock().expect("store poisoned");
        let row = get(&store, id)?;
        let unaskable = duty::cannot_be_asked(&row);
        let plan = (Some(project), Some(draft));
        let refusal = asked_checks(
            self,
            &store,
            &row,
            plan,
            now(),
            false,
            (Gates::Pressed, None),
        )
        .map_err(store_error)?
        .into_iter()
        .filter(|check| unaskable || check.gate.state != LimitGateState::Unknown)
        .find_map(|check| check.refusal(id));
        refusal.map_or(Ok(()), |refusal| {
            Err(says_unaskable(self, &row, refusal, Gates::Pressed, None))
        })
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
