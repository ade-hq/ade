//! `usage.limits` (usage.md 2): the reading state, windows, relations, shares and the next change.

use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
};

use ade_platform::Platform;
use serde_json::Number;

use super::{Fail, client_rank, forecast};
use crate::{
    accounts::{gate, limits as account_limits, qwen_console},
    store::{AccountRecord, Store, StoreError, WeightRow, weighted_sums},
    supervisor::timestamp,
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitGate, AccountLimitReading, AccountLimitWindow,
            LimitGateState, LimitSource, LimitVerdict, SignInState, parse_limit_timestamp,
        },
        usage::{
            UsageBasis, UsageCompleteness, UsageEndsBy, UsageLimitShare, UsageLimitWindow,
            UsageLimitsAccount, UsageLimitsProject, UsageLimitsReading, UsageLimitsResult,
            UsageNoneWhy, UsagePlace, UsageReadingWindows, UsageRelation, UsageWindowState,
        },
    },
};

const HOUR_MS: i64 = 3_600_000;
/// The 720 bucket hours of the `30d` period: the span of the `used` relation (usage.md 2.4).
const USED_HOURS: i64 = 720;

use crate::pick::Room;
#[cfg(test)]
use crate::wire::usage::UsageWindowClass;
use gate::window_class;

/// The weighted tokens behind the share gates, read from the ledger once per request.
///
/// `gate::project_share` asks the store for each window of each account and project, and each
/// ask scans the ledger. Here the one scan comes at the first ask, from the earliest bucket hour
/// any account's windows need, and every ask is answered from memory with the same weights and
/// sums, so the gates equal those of `account.list` and `account.project.get`.
struct ShareWeights {
    /// The earliest bucket hour any share needs; none when no share asks the ledger.
    from: Option<i64>,
    rows: OnceCell<HashMap<String, Vec<WeightRow>>>,
}

impl ShareWeights {
    fn new(accounts: &[AccountRecord], as_of: i64) -> Self {
        let mut from: Option<i64> = None;
        for row in accounts {
            // The windows decide which hours are asked, not the limit; a dry run finds them.
            let asked = gate::share(
                Some(1),
                row.account.limits.as_ref(),
                as_of,
                &mut |hour, _| {
                    from = Some(from.map_or(hour, |held| held.min(hour)));
                    Ok((0, 0))
                },
            );
            debug_assert!(asked.is_ok());
        }
        Self {
            from,
            rows: OnceCell::new(),
        }
    }

    fn share(
        &self,
        store: &Store,
        row: &AccountRecord,
        project: &str,
        limit: Option<u8>,
        at: i64,
    ) -> Result<AccountLimitGate, StoreError> {
        if let Some(uncounted) = gate::uncounted_share(&row.account, limit) {
            return Ok(uncounted);
        }
        let weight = gate::output_weight(row.account.client);
        gate::share(
            limit,
            row.account.limits.as_ref(),
            at,
            &mut |from, others_from| {
                self.sum(store, &row.account.id, project, (from, others_from), weight)
            },
        )
    }

    fn sum(
        &self,
        store: &Store,
        account: &str,
        project: &str,
        from: (i64, i64),
        weight: i64,
    ) -> Result<(i64, i64), StoreError> {
        let all = match self.rows.get() {
            Some(all) => all,
            None => {
                let mut by_account: HashMap<String, Vec<WeightRow>> = HashMap::new();
                if let Some(earliest) = self.from {
                    for entry in store.usage_weight_rows(earliest)? {
                        by_account
                            .entry(entry.account_id.clone())
                            .or_default()
                            .push(entry);
                    }
                }
                self.rows.get_or_init(|| by_account)
            }
        };
        weighted_sums(
            all.get(account).map_or(&[][..], Vec::as_slice),
            project,
            from,
            weight,
        )
    }
}

/// A window as stored, with its class, its end and whether the end has passed (usage.md 2.3).
pub(super) fn window_view(
    window: &AccountLimitWindow,
    read_at: Option<i64>,
    as_of: i64,
) -> UsageLimitWindow {
    let reset = window.resets_at.as_deref().and_then(parse_limit_timestamp);
    let read_at = gate::read_time(window, read_at);
    let length_end = read_at
        .zip(gate::length_ms(window))
        .map(|(read_at, length)| read_at + length);
    let (ends_at, ends_by) = match (reset, length_end) {
        (Some(reset), _) => (Some(reset), UsageEndsBy::Reset),
        (None, Some(end)) => (Some(end), UsageEndsBy::Length),
        (None, None) => (None, UsageEndsBy::None),
    };
    let passed = ends_at.is_some_and(|end| end <= as_of);
    let state = match (ends_by, passed) {
        (UsageEndsBy::Reset, true) => UsageWindowState::Reset,
        (UsageEndsBy::Length, true) => UsageWindowState::Ended,
        _ => UsageWindowState::Current,
    };
    UsageLimitWindow {
        name: window.name.clone(),
        model: window.model.clone(),
        class: window_class(window),
        used_percent: window.used_percent.clone(),
        reached: window.reached,
        resets_at: window.resets_at.clone(),
        read_at: window.read_at.clone(),
        window_minutes: window.window_minutes,
        ends_at: ends_at.map(timestamp),
        ends_by,
        state,
        forecast: None,
        room_percent: None,
    }
}

fn percent_of(window: &UsageLimitWindow) -> Option<f64> {
    window.used_percent.as_ref().and_then(Number::as_f64)
}

/// The `name` of the current window that ranks highest (usage.md 2.3). One that counts for all
/// models comes before the week of one model, and the week of the connected apps does not rank.
pub(super) fn headline(windows: &[UsageLimitWindow]) -> Option<String> {
    let mut best: Option<(&UsageLimitWindow, (bool, bool, f64))> = None;
    for window in windows.iter().filter(|window| {
        window.state == UsageWindowState::Current && !gate::is_apps_week(&window.name)
    }) {
        let percent = percent_of(window);
        if !window.reached && percent.is_none() {
            continue;
        }
        let of_all = !gate::names_one_model(&window.name, window.model.as_deref());
        let rank = (of_all, window.reached, percent.unwrap_or(0.0));
        if best.is_none_or(|(_, held)| rank > held) {
            best = Some((window, rank));
        }
    }
    best.map(|(window, _)| window.name.clone())
}

pub(super) fn completeness(
    reading: &AccountLimitReading,
    read_at: Option<i64>,
) -> UsageCompleteness {
    match reading.verdict {
        LimitVerdict::Room => UsageCompleteness::Complete,
        LimitVerdict::Unknown
            if reading.source == LimitSource::ClaudeUsageControl
                && reading
                    .windows
                    .iter()
                    .any(|window| window.used_percent.is_none()) =>
        {
            UsageCompleteness::Incomplete
        }
        LimitVerdict::Unknown
            if reading
                .windows
                .iter()
                .all(|window| window.used_percent.is_some())
                && !reading.windows.iter().any(|window| {
                    window.resets_at.as_deref().is_some_and(|reset| {
                        parse_limit_timestamp(reset)
                            .zip(read_at)
                            .is_none_or(|(reset, read_at)| reset < read_at)
                    })
                }) =>
        {
            UsageCompleteness::Incomplete
        }
        _ => UsageCompleteness::Unknown,
    }
}

/// What the store shows of why an account has no stored reading (usage.md 2.2), first match.
fn none_why(
    platform: &Platform,
    limits: &account_limits::Policy,
    store: &Store,
    row: &AccountRecord,
    live_claude: bool,
) -> Result<UsageNoneWhy, Fail> {
    let account = &row.account;
    if matches!(
        account.sign_in.state,
        SignInState::SignedOut | SignInState::Expired
    ) {
        return Ok(UsageNoneWhy::SignedOut);
    }
    match account.client {
        AccountClient::QwenCode => return Ok(UsageNoneWhy::QuotaOnly),
        // The only reason kept without a reading: the server answered with no limits.
        AccountClient::OpenCode2 => {
            if let Some((why, _)) = row.limit_failure {
                return Ok(why);
            }
        }
        AccountClient::ClaudeCode if !live_claude => {
            let unavailable = account_limits::claude_probe_unavailable(platform, limits, row);
            if unavailable == Some(UsageNoneWhy::ClaudePlatformUnsupported) {
                return Ok(UsageNoneWhy::ClaudePlatformUnsupported);
            }
            if let Some((why, _)) = row.limit_failure {
                return Ok(why);
            }
            // Old blocks predate recorded failure reasons. The probe itself
            // checks the exact installed version before sending either command.
            if store.has_claude_usage_probe_block(&account.id)? {
                return Ok(UsageNoneWhy::ProbeBlocked);
            }
            if let Some(why) = unavailable {
                return Ok(why);
            }
        }
        AccountClient::Antigravity
            if account.sign_in.state == SignInState::Unknown
                && account.sign_in.checked_at.is_some() =>
        {
            return Ok(UsageNoneWhy::AgyNoWindows);
        }
        _ => {}
    }
    Ok(UsageNoneWhy::NoReading)
}

/// The reading of an account and the instants at which it changes by itself (usage.md 2.7).
fn reading_view(
    platform: &Platform,
    limits: &account_limits::Policy,
    store: &Store,
    row: &AccountRecord,
    as_of: i64,
    fresh_ms: i64,
) -> Result<(UsageLimitsReading, Vec<i64>), Fail> {
    let Some(reading) = &row.account.limits else {
        let live_claude = row.account.client == AccountClient::ClaudeCode
            && store.has_live_claude_account(&row.account.id)?;
        let why = none_why(platform, limits, store, row, live_claude)?;
        let checked_at = (why == UsageNoneWhy::AgyNoWindows)
            .then(|| row.account.sign_in.checked_at.clone())
            .flatten();
        return Ok((UsageLimitsReading::None { why, checked_at }, Vec::new()));
    };
    let (mut view, changes) = render_reading(reading, as_of, fresh_ms);
    if let UsageLimitsReading::Fresh(body) | UsageLimitsReading::Stale(body) = &mut view {
        // Numbers beside a plan that is never asked are a session's own, and as new as it told them.
        body.no_new_data = row
            .limit_failure
            .is_some_and(|(why, _)| why != UsageNoneWhy::ClaudePlanUnsupported);
    }
    if let UsageLimitsReading::Fresh(body) = &mut view
        && body
            .windows
            .iter()
            .any(|window| window.state == UsageWindowState::Current)
    {
        let history = store.account_limit_history(&row.account.id)?;
        add_forecasts(body, reading, &history, as_of);
    }
    Ok((view, changes))
}

fn add_forecasts(
    body: &mut UsageReadingWindows,
    reading: &AccountLimitReading,
    history: &[AccountLimitReading],
    as_of: i64,
) {
    for (view, window) in body.windows.iter_mut().zip(&reading.windows) {
        if view.state == UsageWindowState::Current {
            view.forecast = Some(forecast::project(history, reading, window, as_of));
        }
    }
}

fn render_reading(
    reading: &AccountLimitReading,
    as_of: i64,
    fresh_ms: i64,
) -> (UsageLimitsReading, Vec<i64>) {
    let mut changes = Vec::new();
    if reading.windows.is_empty() {
        return (
            UsageLimitsReading::Empty {
                source: reading.source,
                read_at: reading.read_at.clone(),
                why: (reading.source == LimitSource::CodexAppServer)
                    .then_some(UsageNoneWhy::CodexNoWindows),
            },
            changes,
        );
    }
    let read_at = parse_limit_timestamp(&reading.read_at);
    let quota_error = reading.source == LimitSource::QwenQuotaError;
    let fresh =
        quota_error || read_at.is_some_and(|read_at| as_of.saturating_sub(read_at) <= fresh_ms);
    if fresh
        && !quota_error
        && let Some(read_at) = read_at
    {
        changes.push(read_at + fresh_ms + 1);
    }
    let windows: Vec<UsageLimitWindow> = reading
        .windows
        .iter()
        .map(|window| window_view(window, read_at, as_of))
        .collect();
    for window in &windows {
        if window.state == UsageWindowState::Current
            && window.ends_by != UsageEndsBy::None
            && let Some(end) = window.ends_at.as_deref().and_then(parse_limit_timestamp)
        {
            changes.push(end);
        }
    }
    let body = UsageReadingWindows {
        source: reading.source,
        read_at: reading.read_at.clone(),
        no_new_data: false,
        completeness: completeness(reading, read_at),
        headline: headline(&windows),
        windows,
    };
    let view = if fresh {
        UsageLimitsReading::Fresh(body)
    } else {
        UsageLimitsReading::Stale(body)
    };
    (view, changes)
}

/// An owner's limit with its gate and what the gate's percent rests on (usage.md 2.5).
pub(super) fn share_view(
    limit: Option<u8>,
    gate: AccountLimitGate,
    reading: Option<&AccountLimitReading>,
) -> UsageLimitShare {
    let named = gate.window.as_deref().and_then(|name| {
        reading.and_then(|reading| reading.windows.iter().find(|window| window.name == name))
    });
    let basis = if limit == Some(0) && gate.state == LimitGateState::At && gate.percent.is_none() {
        UsageBasis::ZeroLimit
    } else if let Some(window) = named {
        if window.reached {
            UsageBasis::Reached
        } else {
            UsageBasis::Observed
        }
    } else if gate.percent.is_some() {
        UsageBasis::NoCurrentWindow
    } else {
        UsageBasis::Unknown
    };
    let inferred_end = gate.state == LimitGateState::At
        && gate.resets_at.is_some()
        && named
            .is_some_and(|window| window.resets_at.is_none() && gate::length_ms(window).is_some());
    UsageLimitShare {
        limit_percent: limit,
        gate,
        basis,
        inferred_end,
    }
}

/// Place, allowed position, client, non-default, then `account.list` order (usage.md 2.4).
type SortKey = (u8, usize, u8, bool, usize);

const PLACES: [UsageRelation; 4] = [
    UsageRelation::Allowed,
    UsageRelation::Bound,
    UsageRelation::Saved,
    UsageRelation::Used,
];

fn place_rank(place: UsagePlace) -> u8 {
    match place {
        UsagePlace::Allowed => 0,
        UsagePlace::Bound => 1,
        UsagePlace::Saved => 2,
        UsagePlace::Used => 3,
        UsagePlace::Other => 4,
    }
}

fn place_of(relation: UsageRelation) -> UsagePlace {
    match relation {
        UsageRelation::Allowed => UsagePlace::Allowed,
        UsageRelation::Bound => UsagePlace::Bound,
        UsageRelation::Saved => UsagePlace::Saved,
        UsageRelation::Used => UsagePlace::Used,
    }
}

pub(super) fn compute(
    platform: &Platform,
    limits: &account_limits::Policy,
    store: &Store,
    project: Option<&str>,
    as_of: i64,
    fresh_ms: i64,
    qwen: Option<&qwen_console::Readings>,
) -> Result<UsageLimitsResult, Fail> {
    if let Some(id) = project
        && !store
            .project(id)?
            .is_some_and(|row| row.removed_at.is_none())
    {
        return Err(Fail::NotFound("project", id.to_owned()));
    }
    let accounts = store.accounts()?;
    let projects = store.projects(false)?;
    let hour = as_of.div_euclid(HOUR_MS) * HOUR_MS;

    let mut allowed = HashMap::<(&str, String), _>::new();
    let mut preferred_clients = HashSet::new();
    let mut share_limits: HashMap<&str, Option<u8>> = HashMap::new();
    let mut managed_plans = HashMap::new();
    for project in &projects {
        let settings = store.project_accounts(&project.id)?;
        share_limits.insert(&project.id, settings.limit_share_percent);
        for (position, entry) in settings.allowed.iter().enumerate() {
            allowed.insert(
                (&project.id, entry.account_id.clone()),
                (position, entry.spend_cap.clone()),
            );
            if let Some(client) = entry.client {
                preferred_clients.insert((project.id.as_str(), client));
            }
        }
        if store.has_managed_account_plan(&project.id)? {
            let saved = store.project_account_plan_in_snapshot(&project.id)?;
            for (position, entry) in saved.plan.overflow.iter().enumerate() {
                allowed.insert(
                    (&project.id, entry.account_id.clone()),
                    (settings.allowed.len() + position, None),
                );
            }
            managed_plans.insert(project.id.as_str(), saved.plan);
        }
    }
    let bound: HashSet<(String, String)> = store.usage_bound_pairs()?.into_iter().collect();
    let mut saved: HashSet<(String, String)> = store.usage_saved_pairs()?.into_iter().collect();
    let defaults: HashMap<_, _> = accounts
        .iter()
        .filter(|row| row.account.is_default)
        .map(|row| (row.account.client, &row.account.id))
        .collect();
    if !defaults.is_empty() {
        // The preferred account already belongs to the project as `allowed`.
        // Only a role that reaches the last rule of accounts.md 3.1 adds a pair.
        for role in store.roles(None, false)? {
            if let Some(default) = defaults.get(&role.client)
                && share_limits.contains_key(role.project_id.as_str())
                && !managed_plans.contains_key(role.project_id.as_str())
                && !preferred_clients.contains(&(role.project_id.as_str(), role.client))
                && store.role_account(&role.id, role.client)?.is_none()
            {
                saved.insert((role.project_id, (*default).clone()));
            }
        }
    }
    let used: HashMap<(String, String), i64> = store
        .usage_used_pairs(hour - (USED_HOURS - 1) * HOUR_MS)?
        .into_iter()
        .map(|(project, account, newest)| ((project, account), newest))
        .collect();

    let weights = ShareWeights::new(&accounts, as_of);
    let mut changes = Vec::new();
    let mut rows: Vec<(SortKey, UsageLimitsAccount)> = Vec::new();
    for (index, row) in accounts.iter().enumerate() {
        let account = &row.account;
        let reading = account.limits.as_ref();
        let mut qwen_console_why = None;
        let (view, deadlines) = match qwen {
            Some(qwen)
                if account.client == AccountClient::QwenCode
                    && account.kind == AccountKind::Subscription =>
            {
                let (display, deadline) = qwen.display(&account.id, as_of);
                changes.extend(deadline);
                match display {
                    qwen_console::Display::Month { reading, history } => {
                        let (mut view, changes) =
                            render_reading(&reading, as_of, qwen_console::FRESH_MS);
                        if let UsageLimitsReading::Fresh(body) = &mut view {
                            add_forecasts(body, &reading, &history, as_of);
                        }
                        (view, changes)
                    }
                    qwen_console::Display::Missing(why) if reading.is_none() => (
                        UsageLimitsReading::None {
                            why,
                            checked_at: None,
                        },
                        Vec::new(),
                    ),
                    qwen_console::Display::Missing(why) => {
                        qwen_console_why = Some(why);
                        reading_view(platform, limits, store, row, as_of, fresh_ms)?
                    }
                }
            }
            _ => reading_view(platform, limits, store, row, as_of, fresh_ms)?,
        };
        changes.extend(deadlines);
        let subscription = account.kind == AccountKind::Subscription;
        // The bounds shown here are of no single model, so its windows do not count for them.
        let everyone = gate::of_everyone(Room::default(), row);
        let ceiling = everyone.account.limits.as_ref();
        let ceiling = gate::ceiling(account.limit_ceiling_percent, ceiling, as_of)
            .map(|gate| share_view(account.limit_ceiling_percent, gate, reading));

        let mut related = Vec::new();
        let mut place = UsagePlace::Other;
        let mut allowed_position = 0;
        let mut observed_gap = None;
        for project_row in &projects {
            let key = (project_row.id.clone(), account.id.clone());
            let settings = allowed.get(&(project_row.id.as_str(), account.id.clone()));
            let held = [
                settings.is_some(),
                bound.contains(&key),
                saved.contains(&key),
                used.contains_key(&key),
            ];
            let relations: Vec<UsageRelation> = PLACES
                .iter()
                .zip(held)
                .filter_map(|(relation, held)| held.then_some(*relation))
                .collect();
            if relations.is_empty() {
                continue;
            }
            if let Some(newest) = used.get(&key) {
                changes.push(newest + USED_HOURS * HOUR_MS);
            }
            if project == Some(project_row.id.as_str()) {
                place = place_of(relations[0]);
                if let Some((position, _)) = settings {
                    allowed_position = *position;
                }
            }
            let managed = managed_plans.get(project_row.id.as_str());
            let plan_limits = if let Some(entry) =
                managed.and_then(|plan| gate::managed::entry(plan, &account.id))
            {
                let usage_gap = match entry {
                    gate::managed::Entry::Overflow(_) => None,
                    gate::managed::Entry::Primary(_) => match observed_gap {
                        Some(gap) => gap,
                        None => *observed_gap.insert(store.account_usage_gap(&account.id, as_of)?),
                    },
                };
                Some(gate::managed::evaluate(
                    &everyone,
                    entry,
                    as_of,
                    fresh_ms,
                    usage_gap,
                    &mut |from, others_from| {
                        weights.sum(
                            store,
                            &account.id,
                            &project_row.id,
                            (from, others_from),
                            gate::output_weight(account.client),
                        )
                    },
                )?)
            } else {
                None
            };
            let share = if let Some(limits) = &plan_limits {
                limits
                    .gates
                    .iter()
                    .find(|gate| gate.kind == gate::GateKind::ProjectShare)
                    .map(|gate| share_view(gate.limit_percent, gate.gate.clone(), reading))
            } else if subscription && managed.is_none() {
                let limit = share_limits.get(project_row.id.as_str()).copied().flatten();
                let gate = weights.share(store, &everyone, &project_row.id, limit, as_of)?;
                Some(share_view(limit, gate, reading))
            } else {
                None
            };
            related.push(UsageLimitsProject {
                project_id: project_row.id.clone(),
                name: project_row.name.clone(),
                relations,
                share,
                plan_limits,
                spend_cap: settings.and_then(|(_, cap)| cap.clone()),
            });
        }
        let entry = UsageLimitsAccount {
            account_id: account.id.clone(),
            client: account.client,
            label: account.label.clone(),
            kind: account.kind,
            metered: Some(account.is_metered()),
            is_default: account.is_default,
            sign_in: account.sign_in.state,
            home: None,
            place: project.map(|_| place),
            reading: view,
            codex_credits: reading.and_then(|reading| reading.codex_credits.clone()),
            codex_reset_grants: reading.and_then(|reading| reading.codex_reset_grants.clone()),
            api_grant: None,
            qwen_console_why,
            ceiling,
            pace: None,
            projects: related,
        };
        let rank = if project.is_some() {
            place_rank(place)
        } else {
            0
        };
        let position = if place == UsagePlace::Allowed {
            allowed_position
        } else {
            0
        };
        rows.push((
            (
                rank,
                position,
                client_rank(account.client),
                !account.is_default,
                index,
            ),
            entry,
        ));
    }
    rows.sort_by_key(|(key, _)| *key);
    Ok(UsageLimitsResult {
        as_of: timestamp(as_of),
        fresh_ms,
        next_change_at: changes
            .into_iter()
            .filter(|change| *change > as_of)
            .min()
            .map(timestamp),
        accounts: rows.into_iter().map(|(_, entry)| entry).collect(),
    })
}

#[cfg(test)]
mod tests;
