//! `usage.spend` and `usage.models` (usage.md 3, 4): sums over the ledger, price equivalents
//! and coverage.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};

use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};

use super::{Fail, client_rank, rates::RateTable};
use crate::wire::accounts::AccountClient;
use crate::{
    store::{
        AccountName, AccountScope, LaunchRow, LedgerFilter, LedgerRow, Store, TERMINAL_LIFETIME,
        USAGE_LIFETIME,
    },
    supervisor::timestamp,
    wire::{
        agents::AdapterTokens,
        usage::{
            CalendarMonth, UsageCalendar, UsageCharges, UsageChargesReason, UsageChargesState,
            UsageCoverage, UsageCoverageClient, UsageCurrency, UsageDimension, UsageEquivalent,
            UsageEquivalentState, UsageIntake, UsageKind, UsageKindSource, UsageLocalRow,
            UsageMatrixAmount, UsageMatrixCell, UsageMatrixColumn, UsageMatrixRow, UsageModelKind,
            UsageModelMeasures, UsageModelRow, UsageModelsArgs, UsageModelsResult,
            UsageMonthCoverage, UsageOutcomes, UsageOutcomesReason, UsageOutcomesState,
            UsagePeriod, UsageSpendArgs, UsageSpendKey, UsageSpendMatrix, UsageSpendResult,
            UsageSpendRow, UsageSpendTotals,
        },
    },
};

const HOUR_MS: i64 = 3_600_000;
pub(super) const MAX_SAFE: u64 = 9_007_199_254_740_991;
const DEFAULT_LIMIT: u32 = 1000;

/// Sums of the buckets of one row (usage.md 3.1, 3.4, 4.1).
#[derive(Debug, Default, Clone)]
pub(super) struct Acc {
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    reasoning: Option<u64>,
    sessions: BTreeSet<(AccountClient, String)>,
    hours: BTreeSet<i64>,
    roles: BTreeSet<String>,
    projects: BTreeSet<String>,
    /// The exact sum of tokens times prices, in micro-units times a million.
    numerator: u128,
    priced: u64,
    unpriced: u64,
    unpriced_tokens: u64,
    lower_bound: bool,
    rate_ids: BTreeSet<String>,
}

impl Acc {
    fn add_usage(&mut self, row: &LedgerRow) {
        let tokens = &row.tokens;
        self.input = self.input.saturating_add(tokens.input_tokens);
        self.cache_read = self.cache_read.saturating_add(tokens.cache_read_tokens);
        self.cache_write = self.cache_write.saturating_add(tokens.cache_write_tokens);
        self.output = self.output.saturating_add(tokens.output_tokens);
        if let Some(reasoning) = tokens.reasoning_tokens {
            self.reasoning = Some(self.reasoning.unwrap_or(0).saturating_add(reasoning));
        }
        if !row.session_id.is_empty() {
            self.sessions.insert((row.client, row.session_id.clone()));
        }
        self.hours.insert(row.hour);
        self.roles.insert(row.role_id.clone());
        self.projects.insert(row.project_id.clone());
    }

    fn add(&mut self, row: &LedgerRow, table: &RateTable) {
        self.add_usage(row);
        let tokens = &row.tokens;
        match table.lookup(row.client, &row.model, row.hour) {
            Some(rate) => {
                let prices = &rate.micros_per_mtok;
                self.numerator += u128::from(tokens.input_tokens) * u128::from(prices.input)
                    + u128::from(tokens.cache_write_tokens) * u128::from(prices.cache_write)
                    + u128::from(tokens.cache_read_tokens) * u128::from(prices.cache_read)
                    + u128::from(tokens.output_tokens) * u128::from(prices.output);
                self.priced += 1;
                self.lower_bound |= rate.lower_bound;
                self.rate_ids.insert(rate.id.clone());
            }
            None => {
                self.unpriced += 1;
                self.unpriced_tokens = self.unpriced_tokens.saturating_add(
                    tokens
                        .input_tokens
                        .saturating_add(tokens.cache_read_tokens)
                        .saturating_add(tokens.cache_write_tokens)
                        .saturating_add(tokens.output_tokens),
                );
            }
        }
    }

    fn merge(&mut self, other: &Acc) {
        self.input = self.input.saturating_add(other.input);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = match (self.reasoning, other.reasoning) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
        };
        self.sessions.extend(other.sessions.iter().cloned());
        self.hours.extend(other.hours.iter().copied());
        self.roles.extend(other.roles.iter().cloned());
        self.projects.extend(other.projects.iter().cloned());
        self.numerator += other.numerator;
        self.priced += other.priced;
        self.unpriced += other.unpriced;
        self.unpriced_tokens = self.unpriced_tokens.saturating_add(other.unpriced_tokens);
        self.lower_bound |= other.lower_bound;
        self.rate_ids.extend(other.rate_ids.iter().cloned());
    }

    fn tokens(&self) -> AdapterTokens {
        AdapterTokens {
            input_tokens: self.input,
            cache_read_tokens: self.cache_read,
            cache_write_tokens: self.cache_write,
            output_tokens: self.output,
            reasoning_tokens: self.reasoning,
        }
    }

    /// Input, cache write and output: the headline number and the sort key (usage.md 3.1).
    fn counted(&self) -> u64 {
        self.input
            .saturating_add(self.cache_write)
            .saturating_add(self.output)
            .min(MAX_SAFE)
    }

    fn equivalent(&self) -> UsageEquivalent {
        let has_tokens = self.input | self.cache_read | self.cache_write | self.output != 0;
        let state = if !has_tokens || self.priced == 0 {
            UsageEquivalentState::None
        } else if self.unpriced == 0 {
            UsageEquivalentState::Priced
        } else {
            UsageEquivalentState::Partial
        };
        // Divided once, rounding half up to a whole micro-unit.
        let amount = ((self.numerator + 500_000) / 1_000_000).min(u128::from(MAX_SAFE));
        UsageEquivalent {
            state,
            amount_micros: u64::try_from(amount).unwrap_or(MAX_SAFE),
            currency: UsageCurrency::Usd,
            unpriced_tokens: self.unpriced_tokens.min(MAX_SAFE),
            lower_bound: self.lower_bound,
        }
    }

    fn totals(&self) -> UsageSpendTotals {
        UsageSpendTotals {
            tokens: self.tokens(),
            counted_tokens: self.counted(),
            sessions: self.sessions.len() as u64,
            equivalent: self.equivalent(),
        }
    }

    fn rate_ids(&self) -> Vec<String> {
        self.rate_ids.iter().cloned().collect()
    }
}

#[derive(Default)]
struct LocalRows<'a> {
    rows: BTreeMap<(AccountClient, &'a str, &'a str), Acc>,
}

impl<'a> LocalRows<'a> {
    fn collect(&mut self, row: &'a LedgerRow) -> bool {
        let Some(engine) = row.local_engine.as_deref() else {
            return false;
        };
        self.rows
            .entry((row.client, engine, &row.model))
            .or_default()
            .add_usage(row);
        true
    }

    fn finish(self) -> Vec<UsageLocalRow> {
        let mut rows: Vec<_> = self
            .rows
            .into_iter()
            .map(|((client, engine, model), acc)| UsageLocalRow {
                client,
                engine: engine.into(),
                model: model.into(),
                tokens: acc.tokens(),
                counted_tokens: acc.counted(),
                sessions: acc.sessions.len() as u64,
            })
            .collect();
        rows.sort_by_key(|row| Reverse(row.counted_tokens));
        rows
    }
}

/// Rolling periods count the current UTC bucket hour (usage.md 3.1).
pub(super) fn period_bounds(period: UsagePeriod, as_of: i64) -> (i64, i64) {
    let to = next_hour(as_of);
    match period {
        UsagePeriod::Day => (to - 24 * HOUR_MS, to),
        UsagePeriod::Week => (to - 168 * HOUR_MS, to),
        UsagePeriod::Month => (to - 720 * HOUR_MS, to),
        UsagePeriod::Calendar(_) => unreachable!("calendar spend has its own bounds"),
    }
}

fn next_hour(at: i64) -> i64 {
    (at.div_euclid(HOUR_MS) + 1) * HOUR_MS
}

fn ceil_hour(at: i64) -> i64 {
    next_hour(at - 1)
}

fn local_month(at: i64, local_date: &impl Fn(DateTime<Utc>) -> NaiveDate) -> NaiveDate {
    let instant = DateTime::from_timestamp_millis(at).expect("usage timestamp");
    local_date(instant).with_day(1).expect("first day of month")
}

fn following_month(month: NaiveDate) -> NaiveDate {
    month
        .checked_add_months(Months::new(1))
        .expect("calendar month")
}

fn local_month_start(month: NaiveDate, local_date: &impl Fn(DateTime<Utc>) -> NaiveDate) -> i64 {
    let nominal = month
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    // Every UTC offset is less than 24 hours. Find the first bucket start on the
    // new side of the boundary, then locate the transition within that hour.
    let mut end = (-24..=24)
        .map(|hour| nominal + hour * HOUR_MS)
        .find(|hour| local_month(*hour, local_date) >= month)
        .expect("local month in the UTC offset range");
    let mut start = end - HOUR_MS;
    while end - start > 1 {
        let middle = start + (end - start) / 2;
        if local_month(middle, local_date) < month {
            start = middle;
        } else {
            end = middle;
        }
    }
    end
}

pub(super) fn intake(_client: AccountClient) -> UsageIntake {
    UsageIntake::Supported
}

/// Launches in scope and how many have recorded usage, per client (usage.md 3.6).
fn coverage(
    launches: &[LaunchRow],
    buckets: &[LedgerRow],
    result_clients: &BTreeSet<AccountClient>,
    model_filter_ignored: bool,
) -> UsageCoverage {
    let with_usage: HashSet<(&str, u64)> = buckets
        .iter()
        .map(|row| (row.terminal_id.as_str(), row.generation))
        .collect();
    let mut per_client: BTreeMap<u8, (AccountClient, u64, u64)> = BTreeMap::new();
    for launch in launches {
        let entry = per_client
            .entry(client_rank(launch.client))
            .or_insert((launch.client, 0, 0));
        entry.1 += 1;
        if with_usage.contains(&(launch.terminal_id.as_str(), launch.generation)) {
            entry.2 += 1;
        }
    }
    for client in result_clients {
        per_client
            .entry(client_rank(*client))
            .or_insert((*client, 0, 0));
    }
    UsageCoverage {
        model_filter_ignored,
        clients: per_client
            .into_values()
            .map(|(client, launches, with_usage)| UsageCoverageClient {
                client,
                intake: intake(client),
                launches,
                with_usage,
            })
            .collect(),
    }
}

struct Names {
    projects: HashMap<String, (String, bool)>,
    accounts: HashMap<String, AccountName>,
    roles: HashMap<String, (String, String, String, bool)>,
}

fn names(store: &Store) -> Result<Names, Fail> {
    Ok(Names {
        projects: store
            .projects(true)?
            .into_iter()
            .map(|project| (project.id, (project.name, project.removed_at.is_some())))
            .collect(),
        accounts: store
            .usage_account_names()?
            .into_iter()
            .map(|account| (account.id.clone(), account))
            .collect(),
        roles: store
            .usage_role_names()?
            .into_iter()
            .map(|role| {
                (
                    role.id,
                    (role.key, role.title, role.project_id, role.removed),
                )
            })
            .collect(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Project(String),
    Account(String),
    Model(AccountClient, String),
    Role(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Loose {
    NoAccount(AccountClient),
    NoModel(AccountClient),
}

fn check_filter_ids(
    store: &Store,
    project: Option<&str>,
    role: Option<&str>,
    account: Option<&str>,
) -> Result<(), Fail> {
    if let Some(id) = project
        && store.project(id)?.is_none()
    {
        return Err(Fail::NotFound("project", id.to_owned()));
    }
    if let Some(id) = role
        && !store.usage_entity_exists("roles", id)?
    {
        return Err(Fail::NotFound("role", id.to_owned()));
    }
    if let Some(id) = account
        && !store.usage_entity_exists("accounts", id)?
    {
        return Err(Fail::NotFound("account", id.to_owned()));
    }
    Ok(())
}

fn project_label(names: &Names, id: &str) -> (String, bool) {
    names
        .projects
        .get(id)
        .cloned()
        .unwrap_or_else(|| (id.to_owned(), true))
}

fn account_key(names: &Names, id: &str, fallback_client: AccountClient) -> UsageSpendKey {
    let account = names.accounts.get(id);
    UsageSpendKey::Account {
        id: id.to_owned(),
        label: account.map_or(id, |account| &account.label).to_owned(),
        client: account.map_or(fallback_client, |account| account.client),
        removed: account.is_none_or(|account| account.removed),
    }
}

fn key_of(group: &Group, names: &Names) -> (UsageSpendKey, String, String) {
    match group {
        Group::Project(id) => {
            let (label, removed) = project_label(names, id);
            (
                UsageSpendKey::Project {
                    id: id.clone(),
                    label: label.clone(),
                    removed,
                },
                label,
                id.clone(),
            )
        }
        Group::Account(id) => {
            let label = names.accounts.get(id).map_or(id, |account| &account.label);
            (
                account_key(names, id, AccountClient::ClaudeCode),
                label.clone(),
                id.clone(),
            )
        }
        Group::Model(client, model) => (
            UsageSpendKey::Model {
                client: *client,
                model: model.clone(),
            },
            model.clone(),
            format!("{}", client_rank(*client)),
        ),
        Group::Role(id) => {
            let (key, title, project_id, removed) = names
                .roles
                .get(id)
                .cloned()
                .unwrap_or_else(|| (id.clone(), id.clone(), String::new(), true));
            let (project_label, _) = project_label(names, &project_id);
            (
                UsageSpendKey::Role {
                    id: id.clone(),
                    key,
                    label: title.clone(),
                    project_id,
                    project_label,
                    removed,
                },
                title,
                id.clone(),
            )
        }
    }
}

fn spend_row(key: UsageSpendKey, acc: &Acc) -> UsageSpendRow {
    let charges = matches!(key, UsageSpendKey::Account { .. }).then_some(UsageCharges {
        state: UsageChargesState::Unavailable,
        reason: UsageChargesReason::NoSupportedRead,
    });
    UsageSpendRow {
        key,
        totals: acc.totals(),
        rate_ids: acc.rate_ids(),
        charges,
    }
}

fn spend_matrix<'a>(
    rows: &[UsageSpendRow],
    ledger: impl Iterator<Item = &'a LedgerRow>,
    names: &Names,
    table: &RateTable,
) -> UsageSpendMatrix {
    let projects: HashMap<&str, usize> = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| match &row.key {
            UsageSpendKey::Project { id, .. } => Some((id.as_str(), index)),
            _ => None,
        })
        .collect();
    let remainder = rows.len().saturating_sub(1);
    let mut cells = vec![BTreeMap::<usize, Acc>::new(); rows.len()];
    let mut indices = HashMap::new();
    let mut columns = Vec::new();
    for bucket in ledger {
        let account = bucket.account_id.as_deref();
        let column = *indices
            .entry((account, account.is_none().then_some(bucket.client)))
            .or_insert_with(|| {
                let key = account.map_or(
                    UsageSpendKey::NoAccount {
                        client: bucket.client,
                    },
                    |id| account_key(names, id, bucket.client),
                );
                let kind = account
                    .and_then(|id| names.accounts.get(id))
                    .map(|account| account.kind);
                let index = columns.len();
                columns.push((key, kind, Acc::default()));
                index
            });
        columns[column].2.add(bucket, table);
        let row = projects
            .get(bucket.project_id.as_str())
            .copied()
            .unwrap_or(remainder);
        cells[row].entry(column).or_default().add(bucket, table);
    }
    let amount = |acc: Acc| UsageMatrixAmount {
        counted_tokens: acc.counted(),
        equivalent: acc.equivalent(),
    };
    UsageSpendMatrix {
        columns: columns
            .into_iter()
            .map(|(key, account_kind, acc)| UsageMatrixColumn {
                key,
                account_kind,
                amount: amount(acc),
            })
            .collect(),
        rows: cells
            .into_iter()
            .map(|row| UsageMatrixRow {
                cells: row
                    .into_iter()
                    .map(|(column, acc)| UsageMatrixCell {
                        column,
                        amount: amount(acc),
                    })
                    .collect(),
            })
            .collect(),
    }
}

pub(super) fn spend(
    store: &Store,
    table: &RateTable,
    args: &UsageSpendArgs,
    as_of: i64,
) -> Result<UsageSpendResult, Fail> {
    spend_in_zone(store, table, args, as_of, &ade_platform::local_date_at)
}

fn spend_in_zone(
    store: &Store,
    table: &RateTable,
    args: &UsageSpendArgs,
    as_of: i64,
    local_date: &impl Fn(DateTime<Utc>) -> NaiveDate,
) -> Result<UsageSpendResult, Fail> {
    let filter_args = args.filter.clone().unwrap_or_default();
    let account_id = filter_args.account_id.as_ref().and_then(|id| id.as_deref());
    check_filter_ids(
        store,
        filter_args.project_id.as_deref(),
        filter_args.role_id.as_deref(),
        account_id,
    )?;
    let current_month = local_month(as_of, local_date);
    let oldest_hour = ceil_hour(as_of - USAGE_LIFETIME);
    let oldest_month = local_month(oldest_hour, local_date);
    let months = std::iter::successors(Some(current_month), |month| {
        month.checked_sub_months(Months::new(1))
    })
    .take_while(|month| *month >= oldest_month)
    .map(CalendarMonth)
    .collect();
    let next_month = following_month(current_month);
    let refresh_at = local_month_start(next_month, local_date);
    let calendar_end = if let UsagePeriod::Calendar(month) = args.period {
        if month.0 > current_month {
            return Err(Fail::InvalidPeriod(
                "A future calendar month has no usage period",
            ));
        }
        let from = ceil_hour(local_month_start(month.0, local_date));
        let following = following_month(month.0);
        let end = ceil_hour(if following == next_month {
            refresh_at
        } else {
            local_month_start(following, local_date)
        });
        Some((from, end))
    } else {
        None
    };
    let (from, to) = calendar_end.map_or_else(
        || period_bounds(args.period, as_of),
        |(from, end)| (from, end.min(next_hour(as_of))),
    );
    let retained_from = from.max(oldest_hour);
    let filter = LedgerFilter {
        project_id: filter_args.project_id.as_deref(),
        role_id: filter_args.role_id.as_deref(),
        client: filter_args.client,
        account: match &filter_args.account_id {
            None => AccountScope::Any,
            Some(None) => AccountScope::Without,
            Some(Some(id)) => AccountScope::One(id),
        },
    };
    let ledger_from = if calendar_end.is_some() {
        retained_from
    } else {
        from
    };
    let ledger = if ledger_from >= to {
        Vec::new()
    } else {
        store.ledger(ledger_from, to, &filter)?
    };
    let launches = if from < to {
        store.launches(from, to, &filter)?
    } else {
        Vec::new()
    };
    let in_scope = |row: &&LedgerRow| {
        filter_args
            .model
            .as_deref()
            .is_none_or(|model| row.model == model)
    };
    let names = names(store)?;

    let mut total = Acc::default();
    let mut groups: BTreeMap<Group, Acc> = BTreeMap::new();
    let mut loose: BTreeMap<Loose, Acc> = BTreeMap::new();
    let mut clients = BTreeSet::new();
    let mut local = LocalRows::default();
    let mut observed_hours = None::<(i64, i64)>;
    for row in ledger.iter().filter(in_scope) {
        clients.insert(row.client);
        let (first, last) = observed_hours.get_or_insert((row.hour, row.hour));
        *first = (*first).min(row.hour);
        *last = (*last).max(row.hour);
        if local.collect(row) {
            continue;
        }
        total.add(row, table);
        match args.by {
            UsageDimension::Project => groups
                .entry(Group::Project(row.project_id.clone()))
                .or_default()
                .add(row, table),
            UsageDimension::Role => groups
                .entry(Group::Role(row.role_id.clone()))
                .or_default()
                .add(row, table),
            UsageDimension::Account => match &row.account_id {
                Some(id) => groups
                    .entry(Group::Account(id.clone()))
                    .or_default()
                    .add(row, table),
                None => loose
                    .entry(Loose::NoAccount(row.client))
                    .or_default()
                    .add(row, table),
            },
            UsageDimension::Model => {
                if row.model.is_empty() {
                    loose
                        .entry(Loose::NoModel(row.client))
                        .or_default()
                        .add(row, table);
                } else {
                    groups
                        .entry(Group::Model(row.client, row.model.clone()))
                        .or_default()
                        .add(row, table);
                }
            }
        }
    }

    let mut ordered: Vec<(u64, String, String, UsageSpendKey, Acc)> = groups
        .into_iter()
        .map(|(group, acc)| {
            let (key, label, id) = key_of(&group, &names);
            (acc.counted(), label, id, key, acc)
        })
        .collect();
    ordered.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let limit = args.limit.unwrap_or(DEFAULT_LIMIT) as usize;
    let mut rows = Vec::new();
    let mut rest = Acc::default();
    let mut rest_rows = 0_u64;
    for (position, (_, _, _, key, acc)) in ordered.into_iter().enumerate() {
        if position < limit {
            rows.push(spend_row(key, &acc));
        } else {
            rest.merge(&acc);
            rest_rows += 1;
        }
    }
    if rest_rows > 0 {
        rows.push(spend_row(UsageSpendKey::Rest { rows: rest_rows }, &rest));
    }
    let unallocated: Vec<UsageSpendRow> = {
        let mut keyed: Vec<_> = loose
            .into_iter()
            .map(|(kind, acc)| {
                let (rank, key) = match kind {
                    Loose::NoAccount(client) => {
                        (client_rank(client), UsageSpendKey::NoAccount { client })
                    }
                    Loose::NoModel(client) => {
                        (client_rank(client), UsageSpendKey::NoModel { client })
                    }
                };
                (rank, key, acc)
            })
            .collect();
        keyed.sort_by_key(|(rank, _, _)| *rank);
        keyed
            .into_iter()
            .map(|(_, key, acc)| spend_row(key, &acc))
            .collect()
    };
    let mut named = BTreeSet::new();
    for row in rows.iter().chain(&unallocated) {
        named.extend(row.rate_ids.iter().cloned());
    }
    let matrix = (args.matrix == Some(true) && args.by == UsageDimension::Project).then(|| {
        spend_matrix(
            &rows,
            ledger
                .iter()
                .filter(in_scope)
                .filter(|row| row.local_engine.is_none()),
            &names,
            table,
        )
    });
    Ok(UsageSpendResult {
        as_of: timestamp(as_of),
        period: args.period,
        from: timestamp(from),
        to: timestamp(to),
        by: args.by,
        total: total.totals(),
        rows,
        unallocated,
        local: local.finish(),
        coverage: coverage(&launches, &ledger, &clients, filter_args.model.is_some()),
        calendar: Some(UsageCalendar {
            months,
            refresh_at: timestamp(refresh_at),
        }),
        month_coverage: calendar_end.map(|(_, end)| UsageMonthCoverage {
            retained_from: (retained_from < end).then(|| timestamp(retained_from)),
            first_recorded_hour: observed_hours.map(|(first, _)| timestamp(first)),
            last_recorded_hour: observed_hours.map(|(_, last)| timestamp(last)),
            launch_history_partial: (from < as_of - TERMINAL_LIFETIME).then_some(true),
        }),
        matrix,
        task_kinds: (args.task_kinds == Some(true))
            .then(|| store.task_kind_usage(filter_args.project_id.as_deref()))
            .transpose()?,
        rates: table.entries_for(&named),
    })
}

pub(super) fn measures(acc: &Acc) -> UsageModelMeasures {
    UsageModelMeasures {
        sessions: acc.sessions.len() as u64,
        usage_hours: acc.hours.len() as u64,
        roles: acc.roles.len() as u64,
        projects: acc.projects.len() as u64,
        tokens: acc.tokens(),
        counted_tokens: acc.counted(),
        equivalent: acc.equivalent(),
        rate_ids: acc.rate_ids(),
    }
}

pub(super) fn models(
    store: &Store,
    table: &RateTable,
    args: &UsageModelsArgs,
    as_of: i64,
) -> Result<UsageModelsResult, Fail> {
    let project = args
        .filter
        .as_ref()
        .map(|filter| filter.project_id.as_str());
    check_filter_ids(store, project, None, None)?;
    let (from, to) = period_bounds(args.period, as_of);
    let filter = LedgerFilter {
        project_id: project,
        ..LedgerFilter::default()
    };
    let ledger = store.ledger(from, to, &filter)?;
    let launches = store.launches(from, to, &filter)?;
    let role_keys: HashMap<String, String> = store
        .usage_role_names()?
        .into_iter()
        .map(|role| (role.id, role.key))
        .collect();

    let mut by_model: BTreeMap<(AccountClient, String), (Acc, BTreeMap<String, Acc>)> =
        BTreeMap::new();
    let mut clients = BTreeSet::new();
    let mut local = LocalRows::default();
    for row in &ledger {
        clients.insert(row.client);
        if local.collect(row) {
            continue;
        }
        let (acc, kinds) = by_model.entry((row.client, row.model.clone())).or_default();
        acc.add(row, table);
        let key = role_keys
            .get(&row.role_id)
            .cloned()
            .unwrap_or_else(|| row.role_id.clone());
        kinds.entry(key).or_default().add(row, table);
    }
    let mut named = BTreeSet::new();
    let mut models: Vec<UsageModelRow> = by_model
        .into_iter()
        .map(|((client, model), (acc, kinds))| {
            let mut kinds: Vec<(String, Acc)> = kinds.into_iter().collect();
            kinds.sort_by(|a, b| {
                b.1.sessions
                    .len()
                    .cmp(&a.1.sessions.len())
                    .then_with(|| b.1.counted().cmp(&a.1.counted()))
                    .then_with(|| a.0.cmp(&b.0))
            });
            named.extend(acc.rate_ids.iter().cloned());
            UsageModelRow {
                client,
                model: (!model.is_empty()).then_some(model),
                measures: measures(&acc),
                tasks: None,
                task_kinds: None,
                kinds: kinds
                    .into_iter()
                    .map(|(key, acc)| UsageModelKind {
                        kind: UsageKind {
                            source: UsageKindSource::RoleKey,
                            key,
                        },
                        measures: measures(&acc),
                    })
                    .collect(),
            }
        })
        .collect();
    sort_models(&mut models);
    Ok(UsageModelsResult {
        as_of: timestamp(as_of),
        period: args.period,
        from: timestamp(from),
        to: timestamp(to),
        models,
        local: local.finish(),
        coverage: coverage(&launches, &ledger, &clients, false),
        outcomes: UsageOutcomes {
            state: UsageOutcomesState::Unavailable,
            reason: UsageOutcomesReason::NoTaskJournal,
        },
        rates: table.entries_for(&named),
    })
}

pub(super) fn sort_models(models: &mut [UsageModelRow]) {
    // By sample size, then counted tokens, then model id; a row without a model comes last.
    models.sort_by(|a, b| {
        a.model
            .is_none()
            .cmp(&b.model.is_none())
            .then_with(|| b.measures.sessions.cmp(&a.measures.sessions))
            .then_with(|| b.measures.counted_tokens.cmp(&a.measures.counted_tokens))
            .then_with(|| a.model.cmp(&b.model))
            .then_with(|| client_rank(a.client).cmp(&client_rank(b.client)))
    });
}

#[cfg(test)]
mod tests;
