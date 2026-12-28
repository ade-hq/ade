//! Display-only quota samples for accounts shown by a live screen.

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::{Mutex, Weak},
    time::Duration,
};

use serde_json::json;
use tokio::{sync::Notify, task::JoinSet};

use crate::{
    accounts::display_limits::{Sample, Scope},
    events::ConnectionId,
    ipc::error,
    store::AccountRecord,
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{AccountClient, AccountLimitReading, parse_limit_timestamp},
        common::{Error, ErrorCode},
        events::SubscriptionData,
        usage::{LimitRenewal, UsageLimitsResult, UsageLimitsWatchArgs},
    },
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const LEASE_MS: i64 = 45_000;
const FAIL_AFTER: i64 = 15 * MINUTE;
const OPENING_READS: usize = 4;

#[derive(Default)]
pub(crate) struct VisibleLimits {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Default)]
struct State {
    leases: HashMap<ConnectionId, Lease>,
    accounts: HashMap<String, Entry>,
    versions: HashMap<&'static str, String>,
}

struct Lease {
    ids: BTreeSet<String>,
    until: i64,
}

#[derive(Default)]
struct Entry {
    next: i64,
    last_visible: i64,
    opening: bool,
    running: bool,
    attempts: VecDeque<i64>,
    sample: Option<(Scope, AccountLimitReading)>,
    working: Option<Scope>,
    crossed_close: bool,
    failure: Option<Failure>,
}

struct Failure {
    scope: Scope,
    started_at: i64,
    count: usize,
    confirmed: bool,
    why: crate::wire::usage::UsageNoneWhy,
}

impl Entry {
    fn hide(&mut self) {
        self.working = None;
        self.crossed_close = self.running;
        if let Some(failure) = &mut self.failure {
            failure.confirmed = false;
        }
    }

    fn reconcile_failure(&mut self, scope: &Scope, good_at: Option<i64>, at: i64) {
        if self.failure.as_ref().is_some_and(|failure| {
            failure.scope != *scope || good_at.is_some_and(|good| good > failure.started_at)
        }) {
            self.failure = None;
            self.next = self.next.min(at);
        }
    }
}

fn good_read_at(row: &AccountRecord) -> Option<i64> {
    row.account
        .limits
        .as_ref()
        .filter(|reading| !reading.windows.is_empty())
        .and_then(|reading| parse_limit_timestamp(&reading.read_at))
}

impl Service {
    pub(crate) fn keep_late_visible_limits(
        &self,
        id: &str,
        asked: i64,
        scope: Scope,
        reading: AccountLimitReading,
    ) {
        let visible = &self.usage.visible;
        let mut state = visible.state.lock().expect("visible limits poisoned");
        let at = now();
        let Some(entry) = state.accounts.get_mut(id) else {
            return;
        };
        if entry.attempts.back().is_some_and(|last| *last > asked)
            || entry
                .sample
                .as_ref()
                .is_some_and(|(_, last)| last.read_at >= reading.read_at)
        {
            return;
        }
        entry.next = parse_limit_timestamp(&reading.read_at)
            .unwrap_or(at)
            .saturating_add(self.visible_limits_interval())
            .max(at + MINUTE);
        entry.sample = Some((scope, reading));
        entry.failure = None;
        entry.working = None;
        drop(state);
        visible.changed.notify_one();
        self.hub.publish(
            SubscriptionData::UsageLimitsUpdated {
                account_id: id.into(),
            },
            None,
        );
    }

    pub(crate) fn watch_visible_limits(
        &self,
        connection: ConnectionId,
        args: &UsageLimitsWatchArgs,
    ) -> Result<(), Error<ErrorCode>> {
        if args.account_ids.len() > 1024 {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Too many accounts in the visible limits watch",
                false,
                json!({"pointer":"/args/account_ids"}),
            ));
        }
        let visible = &self.usage.visible;
        let mut state = visible.state.lock().expect("visible limits poisoned");
        if self.hub.is_open(connection) {
            if args.account_ids.is_empty() {
                state.leases.remove(&connection);
            } else {
                let at = now();
                let ids: BTreeSet<_> = args.account_ids.iter().cloned().collect();
                for id in &ids {
                    if !state.wants(id, at) {
                        let entry = state.accounts.entry(id.clone()).or_default();
                        entry.hide();
                        if !entry.running {
                            entry.opening = true;
                        }
                    }
                }
                state.leases.insert(
                    connection,
                    Lease {
                        ids,
                        until: at + LEASE_MS,
                    },
                );
            }
        }
        drop(state);
        visible.changed.notify_one();
        Ok(())
    }
}

impl VisibleLimits {
    #[cfg(test)]
    pub(crate) fn forget_closed_account_for_test(&self, id: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.wants(id, now()) || state.accounts.get(id).is_none_or(|entry| entry.running) {
            return false;
        }
        state.accounts.remove(id);
        true
    }

    pub(crate) fn release(&self, connection: ConnectionId) {
        self.state
            .lock()
            .expect("visible limits poisoned")
            .leases
            .remove(&connection);
        self.changed.notify_one();
    }

    pub(crate) fn wants(&self, id: &str) -> bool {
        self.state
            .lock()
            .expect("visible limits poisoned")
            .wants(id, now())
    }

    pub(crate) fn forget_account(&self, id: &str) {
        self.state
            .lock()
            .expect("visible limits poisoned")
            .accounts
            .remove(id);
    }

    pub(crate) fn observe_account(&self, row: &AccountRecord, scope: &Scope, at: i64) {
        if let Some(entry) = self
            .state
            .lock()
            .expect("visible limits poisoned")
            .accounts
            .get_mut(&row.account.id)
        {
            entry.reconcile_failure(scope, good_read_at(row), at);
        }
    }

    pub(crate) fn observe_version(&self, client: AccountClient, version: &str, at: i64) {
        let mut state = self.state.lock().expect("visible limits poisoned");
        let installed = state.versions.entry(client.program()).or_default();
        if installed == version {
            return;
        }
        let changed = !installed.is_empty();
        version.clone_into(installed);
        if changed {
            for entry in state.accounts.values_mut() {
                if entry
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.scope.client() == client)
                {
                    entry.failure = None;
                    entry.next = entry.next.min(at);
                }
            }
            drop(state);
            self.changed.notify_one();
        }
    }

    pub(super) fn project(&self, result: &mut UsageLimitsResult, rows: &[AccountRecord], at: i64) {
        result.visible_refresh = Some(true);
        let mut state = self.state.lock().expect("visible limits poisoned");
        let mut changed = false;
        let mut next = result
            .next_change_at
            .as_deref()
            .and_then(parse_limit_timestamp);
        let rows: HashMap<_, _> = rows
            .iter()
            .map(|row| (row.account.id.as_str(), row))
            .collect();
        for shown in &mut result.accounts {
            let id = shown.account_id.as_str();
            let wanted = state.wants(id, at);
            let Some((entry, row)) = state.accounts.get_mut(id).zip(rows.get(id)) else {
                continue;
            };
            if shown.home.is_some() {
                continue;
            }
            let saved_at = row
                .account
                .limits
                .as_ref()
                .and_then(|saved| parse_limit_timestamp(&saved.read_at));
            let mut last_good = good_read_at(row);
            if entry.failure.is_some() {
                entry.reconcile_failure(&Scope::of(row), last_good, at);
                changed |= entry.failure.is_none();
            }
            if let Some((scope, sample)) = &entry.sample
                && scope.matches(row)
                && let Some(read_at) = parse_limit_timestamp(&sample.read_at)
                && saved_at.is_none_or(|saved| saved < read_at)
            {
                let (reading, changes) = super::limits::render_reading(sample, at, result.fresh_ms);
                shown.reading = reading;
                last_good = Some(read_at);
                next = next
                    .into_iter()
                    .chain(changes)
                    .filter(|change| *change > at)
                    .min();
            }
            let failure = entry
                .failure
                .as_ref()
                .filter(|failure| wanted && failure.confirmed);
            shown.renewal = if entry
                .working
                .as_ref()
                .is_some_and(|scope| scope.matches(row))
            {
                Some(LimitRenewal::Working)
            } else if let Some(failed) = failure {
                let show_at = failed.started_at + FAIL_AFTER + 1;
                if at >= show_at {
                    Some(LimitRenewal::Failed {
                        since: timestamp(last_good.unwrap_or(failed.started_at)),
                        why: failed.why,
                    })
                } else {
                    next = Some(next.map_or(show_at, |next| next.min(show_at)));
                    None
                }
            } else if entry.running && last_good.is_none() {
                Some(LimitRenewal::Reading)
            } else {
                None
            };
        }
        result.next_change_at = next.map(timestamp);
        drop(state);
        if changed {
            self.changed.notify_one();
        }
    }
}

impl State {
    fn wants(&self, id: &str, at: i64) -> bool {
        self.leases
            .values()
            .any(|lease| lease.until > at && lease.ids.contains(id))
    }

    fn due(&mut self, at: i64) -> (Vec<String>, Duration) {
        self.leases.retain(|_, lease| lease.until > at);
        let wanted: BTreeSet<_> = self
            .leases
            .values()
            .flat_map(|lease| lease.ids.iter().cloned())
            .collect();
        self.accounts.retain(|id, entry| {
            let visible = wanted.contains(id);
            if !visible {
                entry.hide();
            }
            visible || entry.running || entry.failure.is_some() || at - entry.last_visible < HOUR
        });
        for id in &wanted {
            let entry = self.accounts.entry(id.clone()).or_insert_with(|| Entry {
                opening: true,
                ..Entry::default()
            });
            entry.last_visible = at;
            while entry
                .attempts
                .front()
                .is_some_and(|first| at - *first >= HOUR)
            {
                entry.attempts.pop_front();
            }
        }
        let running = self.accounts.values().filter(|entry| entry.running).count();
        let recurring = self
            .accounts
            .values()
            .any(|entry| entry.running && !entry.opening);
        let mut due = Vec::new();
        let mut next = self.leases.values().map(|lease| lease.until).min();
        for id in wanted {
            let entry = &self.accounts[&id];
            if entry.running {
                continue;
            }
            let mut at_or_after = entry.next;
            if entry.attempts.len() >= 15 {
                at_or_after = at_or_after.max(entry.attempts[0] + HOUR);
            }
            if at_or_after > at {
                next = Some(next.map_or(at_or_after, |earliest| earliest.min(at_or_after)));
            } else {
                due.push((at_or_after, id));
            }
        }
        due.sort_unstable();
        let mut chosen = Vec::new();
        for (_, id) in due {
            let entry = self.accounts.get_mut(&id).expect("visible account");
            let busy = running + chosen.len();
            if busy == 0 || !recurring && entry.opening && busy < OPENING_READS {
                entry.running = true;
                entry.crossed_close = false;
                chosen.push(id);
                if !entry.opening {
                    break;
                }
            }
        }
        (
            chosen,
            Duration::from_millis(next.map_or(HOUR, |next| (next - at).max(1)) as u64),
        )
    }

    fn complete(
        &mut self,
        id: &str,
        started: i64,
        at: i64,
        result: Sample,
        interval: i64,
        floor: i64,
    ) -> bool {
        let wanted = self.wants(id, at);
        let Some(entry) = self.accounts.get_mut(id) else {
            return false;
        };
        entry.running = false;
        entry.opening = false;
        let result = match result {
            Sample::Answered(scope, reading)
                if entry.sample.as_ref().is_some_and(|(kept, sample)| {
                    *kept == scope && sample.read_at >= reading.read_at
                }) =>
            {
                if entry.sample.as_ref().is_some_and(|(_, sample)| {
                    parse_limit_timestamp(&sample.read_at).is_some_and(|read| read >= started)
                }) {
                    return wanted;
                }
                Sample::Failed(scope, crate::wire::usage::UsageNoneWhy::NoReading)
            }
            other => other,
        };
        match result {
            Sample::Deferred(next) => {
                entry.next = next.max(at + 250);
                entry.working = None;
            }
            Sample::Working(scope) => {
                entry.working = Some(scope);
                entry.next = at + 15_000;
            }
            Sample::Answered(scope, reading) => {
                entry.attempts.push_back(started);
                entry.failure = None;
                entry.working = None;
                entry.next = parse_limit_timestamp(&reading.read_at)
                    .unwrap_or(at)
                    .saturating_add(interval)
                    .max(at + MINUTE);
                entry.sample = Some((scope, reading));
            }
            Sample::Failed(scope, why) => {
                entry.attempts.push_back(started);
                if entry.sample.as_ref().is_some_and(|(kept, sample)| {
                    *kept == scope
                        && parse_limit_timestamp(&sample.read_at).is_some_and(|at| at >= started)
                }) {
                    return wanted;
                }
                entry.working = None;
                if entry
                    .failure
                    .as_ref()
                    .is_none_or(|failure| failure.scope != scope)
                {
                    entry.failure = Some(Failure {
                        scope,
                        started_at: at,
                        count: 0,
                        confirmed: false,
                        why,
                    });
                }
                let failure = entry.failure.as_mut().expect("failure recorded");
                failure.why = why;
                failure.confirmed |= wanted && !entry.crossed_close;
                failure.count += 1;
                entry.next = at + ([1, 5, 15][(failure.count - 1).min(2)] * MINUTE).max(floor);
            }
        }
        wanted
    }
}

pub(crate) async fn run(service: Weak<Service>) {
    let mut pending = JoinSet::new();
    loop {
        let Some(core) = service.upgrade() else {
            return;
        };
        let visible = &core.usage.visible;
        let (due, sleep) = visible
            .state
            .lock()
            .expect("visible limits poisoned")
            .due(now());
        for id in due {
            let core = core.clone();
            pending.spawn_blocking(move || {
                let at = now();
                let result = if let Ok(_active) = core.active_requests.try_read() {
                    core.sample_visible_limits(&id)
                } else {
                    Sample::Deferred(at + MINUTE)
                };
                (id, at, result)
            });
        }
        tokio::select! {
            () = visible.changed.notified() => {}
            () = tokio::time::sleep(sleep) => {}
            Some(Ok((id, started, sample))) = pending.join_next(), if !pending.is_empty() => {
                let interval = core.visible_limits_interval();
                let changed = visible.state.lock().expect("visible limits poisoned")
                    .complete(&id, started, now(), sample, interval, core.accounts.limits.min_interval_ms);
                if changed {
                    core.hub.publish(SubscriptionData::UsageLimitsUpdated { account_id: id }, None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::fixture::{AccountSpec, Fixture};

    #[test]
    fn a_visible_failure_names_the_reason_only_after_fifteen_minutes() {
        use crate::wire::usage::UsageNoneWhy;

        let fixture = Fixture::new();
        let id = "account";
        fixture.account(AccountSpec::new(id, AccountClient::Codex, 0));
        let row = fixture.with(|store| store.account(id).unwrap().unwrap());
        let visible = &fixture.service.usage.visible;
        let mut state = visible.state.lock().unwrap();
        state.leases.insert(
            1,
            Lease {
                ids: BTreeSet::from([id.into()]),
                until: HOUR,
            },
        );
        assert_eq!(state.due(0).0, [id]);
        let failed = Sample::Failed(Scope::of(&row), UsageNoneWhy::CodexNoWindows);
        assert!(state.complete(id, 0, 1, failed, 4 * MINUTE, MINUTE));
        drop(state);
        let boundary = 1 + 15 * MINUTE;
        let mut shown = fixture
            .with(|store| super::super::limits::compute(store, None, boundary, 5 * MINUTE, None))
            .unwrap();
        visible.project(&mut shown, std::slice::from_ref(&row), boundary);
        assert!(shown.accounts[0].renewal.is_none());
        assert_eq!(shown.next_change_at, Some(timestamp(boundary + 1)));
        visible.project(&mut shown, &[row], boundary + 1);
        assert!(matches!(
            &shown.accounts[0].renewal,
            Some(LimitRenewal::Failed { since, why: UsageNoneWhy::CodexNoWindows })
                if since == &timestamp(1)
        ));
    }

    #[test]
    fn reopening_keeps_failure_time_and_backoff_until_a_new_failure() {
        let fixture = Fixture::new();
        let id = "account";
        fixture.account(AccountSpec::new(id, AccountClient::Codex, 0));
        let row = fixture.with(|store| store.account(id).unwrap().unwrap());
        let visible = &fixture.service.usage.visible;
        let failed = || {
            Sample::Failed(
                Scope::of(&row),
                crate::wire::usage::UsageNoneWhy::CodexNoWindows,
            )
        };
        let mut state = visible.state.lock().unwrap();
        state.leases.insert(
            1,
            Lease {
                ids: BTreeSet::from([id.into()]),
                until: LEASE_MS,
            },
        );
        assert_eq!(state.due(0).0, [id]);
        state.complete(id, 0, 1, failed(), 4 * MINUTE, MINUTE);
        state.leases.clear();
        let reopen = HOUR + 2 * MINUTE;
        assert!(state.due(reopen).0.is_empty());
        state.leases.insert(
            1,
            Lease {
                ids: BTreeSet::from([id.into()]),
                until: reopen + LEASE_MS,
            },
        );
        assert_eq!(
            state.due(reopen).0,
            [id],
            "the overdue read starts immediately"
        );
        let mut shown = fixture
            .with(|store| super::super::limits::compute(store, None, reopen, 5 * MINUTE, None))
            .unwrap();
        drop(state);
        visible.project(&mut shown, std::slice::from_ref(&row), reopen);
        assert!(
            !matches!(shown.accounts[0].renewal, Some(LimitRenewal::Failed { .. })),
            "reopening waits for a fresh failure"
        );

        let mut state = visible.state.lock().unwrap();
        state.complete(id, reopen, reopen + 1, failed(), 4 * MINUTE, MINUTE);
        assert_eq!(
            state.accounts[id].next,
            reopen + 1 + 5 * MINUTE,
            "the next failure keeps the previous backoff"
        );
        drop(state);
        visible.project(&mut shown, &[row], reopen + 1);
        assert!(
            matches!(shown.accounts[0].renewal, Some(LimitRenewal::Failed { ref since, .. }) if since == &timestamp(1)),
            "hidden time counts toward the delay"
        );
    }

    #[test]
    fn newer_evidence_a_new_sign_in_and_a_new_version_reset_the_failure_streak() {
        use crate::{
            usage::fixture::{reading, window},
            wire::{
                accounts::{LimitSource, LimitVerdict},
                usage::UsageNoneWhy,
            },
        };

        let fixture = Fixture::new();
        let id = "account";
        let client = AccountClient::Codex;
        fixture.account(AccountSpec::new(id, client, 0));
        let row = fixture.with(|store| store.account(id).unwrap().unwrap());
        let visible = &fixture.service.usage.visible;
        let at = 16 * MINUTE;
        visible.observe_version(client, "1.0.0", 0);
        for change in ["reading", "sign-in", "version"] {
            let mut state = visible.state.lock().unwrap();
            state.accounts.insert(id.into(), Entry::default());
            state.complete(
                id,
                0,
                1,
                Sample::Failed(Scope::of(&row), UsageNoneWhy::CodexNoWindows),
                4 * MINUTE,
                MINUTE,
            );
            drop(state);

            let mut current = row.clone();
            match change {
                "reading" => {
                    current.account.limits = Some(reading(
                        LimitSource::CodexAppServer,
                        at,
                        LimitVerdict::Room,
                        vec![window("five_hour", Some(20.0), None)],
                    ));
                }
                "sign-in" => current.account.sign_in.identity = Some("another sign-in".into()),
                "version" => visible.observe_version(client, "2.0.0", at),
                _ => unreachable!(),
            }
            let scope = Scope::of(&current);
            visible.observe_account(&current, &scope, at);
            let mut state = visible.state.lock().unwrap();
            assert!(
                state.accounts[id].failure.is_none(),
                "{change} clears the old failure"
            );
            state.complete(
                id,
                at,
                at + 1,
                Sample::Failed(scope, UsageNoneWhy::CodexNoWindows),
                4 * MINUTE,
                MINUTE,
            );
            assert_eq!(
                state.accounts[id].next,
                at + 1 + MINUTE,
                "{change} restarts the backoff"
            );
        }
    }

    #[test]
    fn a_closed_and_an_expired_screen_leave_no_scheduled_read() {
        let mut state = State::default();
        state.leases.insert(
            1,
            Lease {
                ids: BTreeSet::from(["account".into()]),
                until: LEASE_MS,
            },
        );
        state.leases.insert(
            2,
            Lease {
                ids: BTreeSet::from(["account".into()]),
                until: LEASE_MS + 1,
            },
        );
        assert_eq!(state.due(0).0, ["account"]);
        state.complete(
            "account",
            0,
            0,
            Sample::Deferred(LEASE_MS),
            4 * MINUTE,
            MINUTE,
        );
        state.leases.remove(&2);
        assert!(
            !state.wants("account", LEASE_MS),
            "the only remaining lease expired"
        );
        assert!(
            state.due(LEASE_MS).0.is_empty(),
            "no read after close or expiry"
        );
    }

    #[test]
    fn sleep_and_reopening_do_not_replay_the_hour_or_bypass_its_budget() {
        let mut state = State::default();
        let at = 20 * MINUTE;
        state.accounts.insert(
            "account".into(),
            Entry {
                attempts: (0..15).map(|minute| minute * MINUTE).collect(),
                last_visible: at,
                ..Entry::default()
            },
        );
        state.leases.insert(
            1,
            Lease {
                ids: BTreeSet::from(["account".into()]),
                until: at + LEASE_MS,
            },
        );
        assert!(
            state.due(at).0.is_empty(),
            "reopening does not reset the budget"
        );
        let wakes = 3 * HOUR;
        state.leases.get_mut(&1).unwrap().until = wakes + LEASE_MS;
        assert_eq!(state.due(wakes).0, ["account"]);
        assert!(state.due(wakes + 1).0.is_empty(), "one read after sleep");
    }
}
