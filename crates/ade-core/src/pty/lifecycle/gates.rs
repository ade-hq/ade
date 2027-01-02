//! Stop running role generations at a reached subscription ceiling or project
//! share, at the end of their turn once the tab is quiet, and check the gates
//! of every account a role runs on at the reading interval (accounts.md 4.4).

use std::{
    collections::HashMap,
    sync::{Condvar, Weak},
};

use serde_json::Value;

use crate::{
    accounts::{
        gate,
        moves::{metered_refusal, unchecked},
    },
    agents::turn_end::holds_until,
    claude::{Generation, VendorPromptAtStop},
    notifications::Stopped,
    pty::same_codex_binding,
    store::AccountRecord,
    supervisor::duty,
    tasks::ended::{AfterStop, after_stop},
    wire::{
        accounts::{
            AccountLimitReading, LimitGateKind, LimitGateState, LimitVerdict, MoveSkipReason,
            parse_limit_timestamp,
        },
        agents::{AccountClient, AdapterSession, AdapterState},
        terminals::{AccountReturnDelay, AccountReturnReason},
    },
};

use super::*;

/// How long a tab stays without input and output before a gate stops its
/// role: a turn that runs keeps drawing its progress.
const QUIET_MS: i64 = 2_000;
/// Past the reading interval, so the periodic check reads the limits anew.
const SLACK_MS: i64 = 100;
/// The due time of an account whose check runs now.
const CHECKING: i64 = i64::MAX;
/// The longest the clock sleeps before it looks whether the core still runs.
const CLOCK_NAP: Duration = Duration::from_secs(60);
const RETURN_NOTICE_DELAY_MS: i64 = 30 * 60_000;
#[cfg(test)]
mod reset_tests;

/// Precision shared by the stop's reset and the account's reported window.
pub(super) const RESET_WINDOW_TOLERANCE_MS: i64 = 60_000;

fn reading_proves_reset(
    reading: &AccountLimitReading,
    proof_at: Option<i64>,
    at: i64,
    fresh_ms: i64,
    reset: i64,
    window: &str,
) -> bool {
    if reading.verdict_at(at, Some(fresh_ms)) != LimitVerdict::Room
        || !proof_at.is_some_and(|read| read > reset && read <= at)
    {
        return false;
    }
    let Some(read_at) = parse_limit_timestamp(&reading.read_at) else {
        return false;
    };
    reading.windows.iter().any(|observed| {
        if observed.name != window || observed.reached || observed.used_percent.is_none() {
            return false;
        }
        let Some(length) = gate::length_ms(observed).filter(|length| *length > 0) else {
            return false;
        };
        observed.resets_at.as_deref().is_none_or(|end| {
            parse_limit_timestamp(end).is_some_and(|end| {
                end > reset.saturating_add(RESET_WINDOW_TOLERANCE_MS)
                    && end
                        <= read_at
                            .saturating_add(length)
                            .saturating_add(RESET_WINDOW_TOLERANCE_MS)
            })
        })
    })
}

/// One periodic gate check per account a running role uses (accounts.md 4.4).
#[derive(Default)]
pub(crate) struct GateClock {
    state: Mutex<Clock>,
    wake: Condvar,
    /// The terminals that the core moves now after a stop of a gate or looks for an account for
    /// once more, with how many such ways are under way.
    moving: Mutex<HashMap<String, usize>>,
    #[cfg(test)]
    queued_turns: Mutex<Option<Vec<GateScope>>>,
}

#[derive(Default)]
struct Clock {
    /// When each watched account's next check is due, in ms.
    due: HashMap<String, i64>,
    running: bool,
    #[cfg(test)]
    parked: bool,
}

/// The move that follows a stop of a gate, or a later try of it, for as long as this is held.
pub(super) struct GateMove(Arc<GateClock>, String);

impl Drop for GateMove {
    fn drop(&mut self) {
        let mut moving = self.0.moving.lock().expect("gate moves poisoned");
        // A person who changes the plan can begin a second try beside the first.
        if let Some(count) = moving.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                moving.remove(&self.1);
            }
        }
    }
}

/// The tries of one generation to go back to the account that it left, while that account does not
/// pass the check of a move.
#[derive(Default)]
pub(in crate::pty) struct Returns {
    refused: usize,
    /// When the account is asked again.
    next: i64,
    pub(in crate::pty) delay: Option<(
        crate::store::account_plan::AccountPlanRevision,
        AccountReturnDelay,
    )>,
}

/// The departure the return check acts on, including its plan and original reset time.
pub(super) struct Failback {
    pub account: String,
    pub left: u64,
    pub revision: crate::store::account_plan::AccountPlanRevision,
    pub reset: i64,
}

impl Failback {
    fn delay(&self, reason: AccountReturnReason) -> AccountReturnDelay {
        AccountReturnDelay {
            account_id: self.account.clone(),
            show_at: crate::supervisor::timestamp(
                self.reset.saturating_add(RETURN_NOTICE_DELAY_MS),
            ),
            reason,
        }
    }
}

pub(super) fn blocked(reason: MoveSkipReason, until: Option<String>) -> AccountReturnReason {
    AccountReturnReason::Blocked { reason, until }
}

/// Use only a current reading from after the reset. A full reading with no current blocking
/// window names no reason for today's refusal.
fn full_until(service: &Service, reading: &AccountLimitReading, at: i64) -> Option<Option<String>> {
    let mut ends = reading
        .windows
        .iter()
        .filter_map(|window| {
            let end = match window.resets_at.as_deref() {
                Some(end) => Some(parse_limit_timestamp(end)?),
                None => None,
            };
            let full = window.reached
                || window
                    .used_percent
                    .as_ref()
                    .and_then(serde_json::Number::as_f64)
                    .is_some_and(|used| {
                        service
                            .accounts
                            .limits
                            .room_percent
                            .full(crate::pick::Purpose::Move, used)
                    });
            (full && end.is_none_or(|end| end >= at)).then_some(end)
        })
        .peekable();
    ends.peek()?;
    Some(
        ends.collect::<Option<Vec<_>>>()
            .and_then(|ends| ends.into_iter().max())
            .map(crate::supervisor::timestamp),
    )
}

fn reset_wait(
    service: &Service,
    db: &Store,
    source: &str,
    reset: i64,
    window: &str,
) -> Result<Option<AccountReturnReason>> {
    let at = now();
    let Some(reading) = db
        .account(source)
        .map_err(store_failure)?
        .and_then(|row| row.account.limits)
    else {
        return Ok(Some(AccountReturnReason::NoReading));
    };
    let proof_at = db
        .limit_evidence_at(source, &reading)
        .map_err(store_failure)?;
    let fresh_ms = service.accounts.limits.fresh_ms;
    if reading_proves_reset(&reading, proof_at, at, fresh_ms, reset, window) {
        return Ok(None);
    }
    let full = reading.verdict_at(at, Some(fresh_ms)) == LimitVerdict::Full
        && proof_at.is_some_and(|read| read > reset && read <= at);
    Ok(Some(
        match full.then(|| full_until(service, &reading, at)).flatten() {
            Some(until) => blocked(MoveSkipReason::ReadingFull, until),
            None => AccountReturnReason::NoReading,
        },
    ))
}

pub(super) fn refusal(cause: &Failure, source: &str) -> Option<AccountReturnReason> {
    let mut skips = Vec::new();
    super::managed_plan::move_skips(cause, &Default::default(), &Default::default(), &mut skips);
    if let Some(skip) = skips.into_iter().find(|skip| skip.account_id == source) {
        return (skip.reason != MoveSkipReason::Unavailable)
            .then(|| blocked(skip.reason, skip.until));
    }
    let skipped = cause.details.get("skipped");
    let reason = skipped
        .and_then(|skip| serde_json::from_value(skip["reason"].clone()).ok())
        .or_else(
            || match cause.details.get("reason").and_then(Value::as_str) {
                Some("billing_unverified") => Some(MoveSkipReason::BillingRouteUnknown),
                Some("signed_out" | "expired") => Some(MoveSkipReason::SignedOut),
                Some("account_held") => Some(MoveSkipReason::AccountHeld),
                _ if cause.code == ErrorCode::MeteredTarget => Some(MoveSkipReason::Metered),
                _ => None,
            },
        )?;
    let until = skipped
        .and_then(|skip| skip["until"].as_str())
        .map(str::to_owned)
        .or_else(|| {
            cause
                .details
                .get("until")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    (reason != MoveSkipReason::Unavailable).then(|| blocked(reason, until))
}

/// The running role generations one gate check covers.
#[derive(Clone, Debug)]
pub(crate) enum GateScope {
    /// A new reading, a changed ceiling or the periodic check of this account.
    Account(String),
    /// Changed account settings of this project.
    Project(String),
    /// The end of a turn in this tab.
    Terminal(String),
    /// The end of a Codex turn in this tab: the account's limits are read
    /// first, within the reading interval, then its generations are checked.
    Turn(String, u64, AdapterSession),
}

struct TurnOrigin {
    terminal: String,
    generation: u64,
    binding: AdapterSession,
}

impl TurnOrigin {
    fn current(&self, manager: &Manager, store: &Store) -> Result<bool> {
        if manager
            .get(&self.terminal)
            .and_then(|session| session.running())
            .is_none_or(|process| process.generation != self.generation)
        {
            return Ok(false);
        }
        Ok(store
            .terminal(&self.terminal)
            .map_err(store_failure)?
            .is_some_and(|row| row.state == State::Running && row.generation == self.generation)
            && store
                .claude_generation(&self.terminal, self.generation)
                .map_err(store_failure)?
                .is_some_and(|adapter| same_codex_binding(&self.binding, &adapter.binding.session)))
    }
}

struct GateTarget {
    project: String,
    account: String,
    client: AccountClient,
    generation: u64,
}

impl GateTarget {
    fn read(
        store: &Store,
        terminal: &str,
        generation: u64,
    ) -> std::result::Result<Option<Self>, crate::store::StoreError> {
        let Some(row) = store.terminal(terminal)? else {
            return Ok(None);
        };
        let Some(project) = row.project_id.filter(|_| row.state == State::Running) else {
            return Ok(None);
        };
        let Some(Some(client)) = store.role_generation_client(terminal, generation)? else {
            return Ok(None);
        };
        let Some(binding) = store.claude_account(terminal, generation)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            project,
            account: binding.account_id,
            client,
            generation,
        }))
    }

    fn covered(&self, terminal: &str, scope: &GateScope) -> bool {
        match scope {
            GateScope::Account(id) => self.account == *id,
            GateScope::Project(id) => self.project == *id,
            GateScope::Terminal(id) => terminal == id,
            GateScope::Turn(id, generation, _) => terminal == id && self.generation == *generation,
        }
    }
}

/// What one check of a running generation decided.
enum Decision {
    Clear,
    Unknown(&'static str),
    Pending(&'static str),
    /// With a command of the agent's own that the stop ends.
    Stop(Option<gate::Check>, Option<String>, bool, Option<Cut>),
}

/// Why a stop ends a command that still runs.
#[derive(Clone, Copy)]
enum Cut {
    /// It had its hour, or the account left the plan and nothing waited for it.
    Ended,
    /// The turn after it could cost money, so nothing waited for it.
    EndedAtCost,
    /// It was not possible to check whether another turn was free.
    EndedWithUnknownCost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TurnCost {
    Free,
    Paid,
    Unknown,
}

/// Whether an agent over these bounds may have another turn, to read what its command brought.
/// Every bound here is a part of a subscription. One that is set in money belongs on the other side,
/// and so does the vendor's own limit, where no turn can run.
fn allows_a_turn(checks: &[gate::Check]) -> bool {
    use gate::GateKind::{
        Ceiling, FiveHourShare, OverflowMaximum, ProjectShare, ProjectThreshold, StartBound,
        VendorLimit,
    };
    checks
        .iter()
        .filter(|check| check.gate.state == LimitGateState::At)
        .all(|check| match check.kind {
            Ceiling | ProjectShare | FiveHourShare | OverflowMaximum => true,
            // Past the start bound the vendor may charge for a turn, as past the threshold.
            ProjectThreshold | StartBound | VendorLimit => false,
        })
}

/// A stop or a return may wait for a command only if another turn is free.
/// An unchecked subscription can still have a payer named in its settings.
fn turn_cost(
    service: &Service,
    account: Option<&AccountRecord>,
    adapter: &Generation,
    cwd: &Path,
) -> TurnCost {
    let Some(account) = account else {
        return TurnCost::Unknown;
    };
    let metered = metered_refusal(account).is_some();
    if metered && !unchecked(account) {
        return TurnCost::Paid;
    }
    let session = adapter.binding.session.id.as_deref();
    match super::moves::paid_elsewhere(service, account, session, cwd) {
        Some(payer) if !payer.is_unnamed() => TurnCost::Paid,
        None if !metered => TurnCost::Free,
        _ => TurnCost::Unknown,
    }
}

fn vendor_prompt_at_stop(
    adapter: &Generation,
    process: &Running,
    last_write: Option<i64>,
) -> Option<VendorPromptAtStop> {
    if adapter.binding.client != AccountClient::ClaudeCode || !adapter.profile.current() {
        return None;
    }
    let prompt = super::moves::prompt_key(adapter, process, now())?;
    if prompt.input != last_write || !process.writer.check_handover_idle(last_write, false) {
        return None;
    }
    Some(VendorPromptAtStop {
        session_id: adapter.binding.session.id.clone()?,
        resets_at: adapter.binding.limit.as_ref()?.resets_at.clone()?,
    })
}

impl Manager {
    /// Watch the gates of the account a new role generation runs on: its
    /// first periodic check comes one reading interval after the start.
    pub(crate) fn watch_gates(&self, service: &Arc<Service>, terminal: &str, generation: u64) {
        let Some(store) = service.store_handle() else {
            return;
        };
        let account = match store
            .lock()
            .expect("store poisoned")
            .claude_account(terminal, generation)
        {
            Ok(Some(binding)) => binding.account_id,
            Ok(None) => return,
            Err(_) => {
                service.trace("account.gate_check_failed");
                return;
            }
        };
        let at = now().saturating_add(service.accounts.limits.min_interval_ms);
        let clock = &self.gate_clock;
        let mut state = clock.state.lock().expect("gate clock poisoned");
        #[cfg(test)]
        if state.parked {
            return;
        }
        let due = state.due.entry(account).or_insert(at);
        *due = (*due).min(at);
        if !state.running {
            let worker = (clock.clone(), Arc::downgrade(service));
            let runtime = tokio::runtime::Handle::try_current().ok();
            let spawned = std::thread::Builder::new()
                .name("ade-gate-clock".into())
                .spawn(move || {
                    let _context = runtime.as_ref().map(tokio::runtime::Handle::enter);
                    run_clock(&worker.0, &worker.1);
                });
            state.running = spawned.is_ok();
            if spawned.is_err() {
                service.trace("account.gate_check_failed");
            }
        }
        drop(state);
        clock.wake.notify_all();
    }

    /// Bring a watched account's next gate check forward to `at`.
    pub(crate) fn gates_due(&self, account: &str, at: i64) {
        let clock = &self.gate_clock;
        let mut state = clock.state.lock().expect("gate clock poisoned");
        if let Some(due) = state.due.get_mut(account)
            && at < *due
        {
            *due = at;
            drop(state);
            clock.wake.notify_all();
        }
    }

    /// Usage of the account was committed: a usage batch, the drain at a
    /// session change or at the end of a generation. Its gates are checked
    /// now, since the batch moves the project's share.
    pub(crate) fn usage_committed(&self, account: &str) {
        self.gates_due(account, now());
    }

    /// One periodic check of an account's gates. Any read keeps the
    /// per-account minimum interval. Returns when the next check is due,
    /// or `None` when no role runs on the account.
    fn check_account(&self, service: &Arc<Service>, account: &str) -> Option<i64> {
        let store = service.store_handle()?;
        let (gated, read) = {
            let store = store.lock().expect("store poisoned");
            let mut running = false;
            let mut gated = false;
            let mut read = false;
            for session in self.all() {
                let Some(process) = session.running() else {
                    continue;
                };
                let target = match GateTarget::read(&store, &session.id, process.generation) {
                    Ok(Some(target)) if target.account == account => target,
                    Ok(_) => continue,
                    Err(_) => {
                        service.trace("account.gate_check_failed");
                        continue;
                    }
                };
                running = true;
                let managed = super::managed_plan::read(&store, &target.project)
                    .is_ok_and(|plan| plan.is_some());
                let Ok(Some(row)) = store.account(account) else {
                    gated |= managed;
                    read |= managed;
                    continue;
                };
                let threshold =
                    gate::threshold::applies(&store, &row, &target.project).unwrap_or(false);
                let other_gates = managed
                    || gate::checks(
                        &store,
                        &row,
                        Some(&target.project),
                        now(),
                        service.accounts.limits.fresh_ms,
                    )
                    .is_ok_and(|checks| {
                        checks
                            .iter()
                            .any(|check| check.kind != LimitGateKind::ProjectThreshold)
                    });
                gated |= other_gates || threshold;
                // Idle clients already get questions at dispatch and resume. Only a
                // running turn needs a fresh reading for the project threshold alone.
                read |= other_gates
                    || threshold
                        && store
                            .claude_generation(&session.id, target.generation)
                            .is_ok_and(|adapter| {
                                adapter.is_some_and(|adapter| {
                                    adapter.binding.state == AdapterState::Running
                                })
                            });
            }
            if !running {
                return None;
            }
            (gated, read)
        };
        if read {
            let _ = service.read_account_limits(account);
            self.check_stopping().ok()?;
        }
        if gated {
            self.enforce_gates(service, GateScope::Account(account.to_owned()));
        }
        let interval = service.accounts.limits.min_interval_ms;
        let at = now();
        let age = match store.lock().expect("store poisoned").account(account) {
            Ok(Some(row)) => row.account.limits.and_then(|reading| reading.age_ms(at)),
            _ => None,
        };
        // Just past the stored reading's interval, so the check reads anew.
        let wait = age
            .filter(|age| (0..interval).contains(age))
            .map_or(interval, |age| interval - age);
        Some(at.saturating_add(wait).saturating_add(SLACK_MS))
    }

    /// Check the gates on a thread of its own: a stop takes the tab's
    /// lifecycle lock, which the caller may hold, and a Codex turn reads the
    /// account's limits first. The thread enters the caller's runtime, where
    /// the stop's notification is sent from.
    pub(crate) fn check_gates(&self, service: &Arc<Service>, scope: GateScope) {
        #[cfg(test)]
        if matches!(scope, GateScope::Turn(..) | GateScope::Terminal(..))
            && let Some(queued) = self.gate_clock.queued_turns.lock().unwrap().as_mut()
        {
            queued.push(scope);
            return;
        }
        let worker = service.clone();
        let runtime = tokio::runtime::Handle::try_current().ok();
        let spawned = std::thread::Builder::new()
            .name("ade-limit-gates".into())
            .spawn(move || {
                let _context = runtime.as_ref().map(tokio::runtime::Handle::enter);
                worker.pty.enforce_gates(&worker, scope);
            });
        if spawned.is_err() {
            service.trace("account.gate_check_failed");
        }
    }

    /// Select before launching any role in a fixture that counts another caller's reads.
    #[cfg(test)]
    pub(crate) fn test_park_periodic_gate_checks(&self) {
        let mut state = self.gate_clock.state.lock().expect("gate clock poisoned");
        assert!(
            !state.running && state.due.is_empty(),
            "the account gate clock has already started"
        );
        state.parked = true;
    }

    #[cfg(test)]
    pub(crate) fn test_account_gate_pending(&self, account: &str) -> bool {
        // The clock keeps its entry while a check is running, including during the limit read.
        self.gate_clock
            .state
            .lock()
            .expect("gate clock poisoned")
            .due
            .contains_key(account)
    }

    #[cfg(test)]
    pub(crate) fn test_gate_rescheduled_after(&self, account: &str, at: i64) -> bool {
        self.gate_clock
            .state
            .lock()
            .expect("gate clock poisoned")
            .due
            .get(account)
            .is_some_and(|due| *due != CHECKING && *due > at)
    }

    #[cfg(test)]
    pub(crate) fn test_queue_turn_gates(&self) {
        *self.gate_clock.queued_turns.lock().unwrap() = Some(Vec::new());
    }

    #[cfg(test)]
    pub(crate) fn test_take_turn_gates(&self) -> Vec<GateScope> {
        std::mem::take(
            self.gate_clock
                .queued_turns
                .lock()
                .unwrap()
                .as_mut()
                .unwrap(),
        )
    }

    #[cfg(test)]
    pub(crate) fn test_enforce_gate_scope(&self, service: &Arc<Service>, scope: GateScope) {
        self.enforce_gates(service, scope);
    }

    fn enforce_gates(&self, service: &Arc<Service>, scope: GateScope) {
        #[cfg(test)]
        if let GateScope::Account(id) = &scope {
            crate::pty::tests_hook::passes("before account gate reads", id);
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        if let GateScope::Project(project) = &scope {
            super::managed_plan::follow_plan(service, &store, project);
        }
        let (scope, origin) = match scope {
            GateScope::Turn(terminal, generation, binding) => {
                let origin = TurnOrigin {
                    terminal,
                    generation,
                    binding,
                };
                let account = self.read_turn_limits(service, &store, &origin);
                if self.check_stopping().is_err() {
                    return;
                }
                let account = match account {
                    Ok(account) => account,
                    Err(_) => {
                        service.trace("account.gate_check_failed");
                        None
                    }
                };
                // The probe may have waited on its account or the external read.
                // Keep the generation fence even when falling back to a tab.
                let current = origin.current(self, &store.lock().expect("store poisoned"));
                match current {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(_) => {
                        service.trace("account.gate_check_failed");
                        return;
                    }
                }
                let scope = account.map_or_else(
                    || {
                        GateScope::Turn(
                            origin.terminal.clone(),
                            origin.generation,
                            origin.binding.clone(),
                        )
                    },
                    GateScope::Account,
                );
                (scope, Some(origin))
            }
            scope => (scope, None),
        };
        let mut sessions = self.all();
        if let Some(origin) = &origin
            && let Some(index) = sessions
                .iter()
                .position(|session| session.id == origin.terminal)
        {
            // A stop of the originating role must not cut short its account sweep.
            let last = sessions.len() - 1;
            sessions.swap(index, last);
        }
        for session in sessions {
            if self
                .enforce_gate(service, &store, &session, &scope, origin.as_ref())
                .is_err()
            {
                service.trace("account.gate_check_failed");
            }
        }
        #[cfg(test)]
        if let GateScope::Account(id) = &scope {
            crate::pty::tests_hook::passes("account check returned", id);
        }
    }

    /// After a Codex turn, read the limits of the tab's account when a gate
    /// applies to it (accounts.md 4.3, 4.4). The read keeps its minimum
    /// interval and stores what it finds; its own errors leave the gate to the
    /// stored reading. Returns the account whose generations to check.
    fn read_turn_limits(
        &self,
        service: &Service,
        store: &SharedStore,
        origin: &TurnOrigin,
    ) -> Result<Option<String>> {
        let account = {
            let store = store.lock().expect("store poisoned");
            if !origin.current(self, &store)? {
                return Ok(None);
            }
            let Some(target) = GateTarget::read(&store, &origin.terminal, origin.generation)
                .map_err(store_failure)?
            else {
                return Ok(None);
            };
            let Some(row) = store.account(&target.account).map_err(store_failure)? else {
                return Ok(None);
            };
            if target.client != AccountClient::Codex
                || gate::checks(
                    &store,
                    &row,
                    Some(&target.project),
                    now(),
                    service.accounts.limits.fresh_ms,
                )
                .map_err(store_failure)?
                .is_empty()
            {
                return Ok(None);
            }
            target.account
        };
        let _ = service.read_account_limits(&account);
        Ok(Some(account))
    }

    fn enforce_gate(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        session: &Arc<Session>,
        scope: &GateScope,
        origin: Option<&TurnOrigin>,
    ) -> Result<()> {
        let Some(process) = session.running() else {
            return Ok(());
        };
        let target = {
            let store = store.lock().expect("store poisoned");
            GateTarget::read(&store, &session.id, process.generation).map_err(store_failure)?
        };
        let Some(target) = target.filter(|target| target.covered(&session.id, scope)) else {
            return Ok(());
        };
        // The same order as a role stop: the project's role operations, then
        // the tab's lifecycle, then the store.
        let operations = self.project_role_operations(&target.project);
        let _order = operations.lock().expect("role operations poisoned");
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let Some(process) = session
            .running()
            .filter(|process| process.generation == target.generation)
        else {
            return Ok(());
        };
        // A refused end belongs to the monitor. It must keep its original reason,
        // and duty checks the current policy before continuing a gate stop.
        if process
            .end_started
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(());
        }
        if session.moving().is_some() {
            process
                .gate_pending
                .store(false, std::sync::atomic::Ordering::Release);
            process.show_command_wait(None);
            return Ok(());
        }
        let last_write = process.writer.last_write();
        let mut held = None;
        let decision = {
            // The store stays locked from the gates through the input fence,
            // so an edit of a limit or a project's settings lands either
            // before this check or after the stop (accounts.md 4.4).
            let mut store = store.lock().expect("store poisoned");
            #[cfg(test)]
            crate::pty::tests_hook::passes("before gate checks window close", &session.id);
            if service.window_close_pending() {
                return Ok(());
            }
            process
                .gate_pending
                .store(false, std::sync::atomic::Ordering::Release);
            if let Some(origin) = origin
                && !origin.current(self, &store)?
            {
                return Ok(());
            }
            let Some(role) = store.role_id(&session.id).map_err(store_failure)? else {
                return Ok(());
            };
            if store
                .unfinished_handover(&role)
                .map_err(store_failure)?
                .is_some()
                || store
                    .return_stop(&session.id, target.generation)
                    .map_err(store_failure)?
                    .is_some()
            {
                process.show_command_wait(None);
                return Ok(());
            }
            let plan = super::managed_plan::read(&store, &target.project)?;
            let account = store.account(&target.account).map_err(store_failure)?;
            let removed = match &plan {
                Some(_) if account.is_none() => true,
                Some(plan) => store
                    .outside_plan(&plan.plan, &role, &target.account)
                    .map_err(store_failure)?,
                None => false,
            };
            // A dialogue's limit is kept as its account's reading (recovery.md, "Limits and
            // resets") for choices and starts. It does not stop the agent that stands at that
            // limit: the stop would not ask whether anything raises it again.
            if !removed
                && process.in_dialogue()
                && account.as_ref().is_some_and(duty::cannot_be_asked)
                && store
                    .claude_generation(&session.id, target.generation)
                    .map_err(store_failure)?
                    .is_some_and(|own| own.limit_reset(now()).is_some())
            {
                process.show_command_wait(None);
                return Ok(());
            }
            let at = now();
            let fresh_ms = service.accounts.limits.fresh_ms;
            let mut threshold_permission = session
                .threshold_permission
                .lock()
                .expect("PTY threshold permission poisoned");
            let mut permission = threshold_permission
                .as_mut()
                .filter(|(generation, _)| *generation == target.generation)
                .map(|(_, permission)| permission);
            if let (Some(row), Some(permission)) = (&account, permission.as_deref_mut()) {
                permission.update(row, at, fresh_ms);
            }
            let permission = permission.as_deref();
            let mut checks = if let Some(row) = &account {
                let mut checks = gate::checks(&store, row, Some(&target.project), at, fresh_ms)
                    .map_err(store_failure)?;
                if !checks
                    .iter()
                    .any(|check| check.kind == LimitGateKind::VendorLimit)
                    && gate::threshold::applies(&store, row, &target.project)
                        .map_err(store_failure)?
                    && let Some(gate) = gate::threshold::exhausted(row, at, fresh_ms)
                {
                    checks.push(gate::Check {
                        kind: LimitGateKind::VendorLimit,
                        limit: 100,
                        gate,
                    });
                }
                checks
            } else {
                Vec::new()
            };
            if let Some(reading) = account.as_ref().and_then(|row| row.account.limits.as_ref())
                && checks
                    .iter()
                    .any(|check| check.kind == LimitGateKind::VendorLimit)
                && store
                    .claude_generation(&session.id, target.generation)
                    .map_err(store_failure)?
                    .is_some_and(|own| {
                        own.vendor_quota_confirmed_at.is_some_and(|confirmed| {
                            reading.source == crate::wire::accounts::LimitSource::ClaudeStatusline
                                || crate::wire::accounts::parse_limit_timestamp(&reading.read_at)
                                    == Some(confirmed)
                        })
                    })
            {
                checks.retain(|check| check.kind != LimitGateKind::VendorLimit);
            }
            checks.retain_mut(|check| {
                if check.kind != LimitGateKind::ProjectThreshold {
                    return true;
                }
                let Some(live) = account.as_ref().and_then(|row| {
                    gate::threshold::running(row, check.limit, (at, fresh_ms), permission)
                }) else {
                    return false;
                };
                *check = live;
                true
            });
            let adapter = store
                .claude_generation(&session.id, target.generation)
                .map_err(store_failure)?;
            let vendor_prompt = adapter
                .as_ref()
                .is_some_and(|adapter| super::moves::prompt_key(adapter, &process, at).is_some());
            if target.client == AccountClient::Codex
                && adapter.as_ref().is_some_and(|adapter| {
                    crate::pty::unread::pristine(&process, adapter).is_some()
                })
            {
                // The resumed Codex has never begun a turn. A person's next press still checks
                // the vendor limit and its payer before it can start anything.
                checks.retain(|check| check.kind != LimitGateKind::VendorLimit);
            }
            if checks
                .iter()
                .any(|check| check.kind == LimitGateKind::VendorLimit)
            {
                let has_saved_pool = match &plan {
                    Some(plan) => {
                        plan.plan.accounts.is_some()
                            || !plan.plan.allowed.is_empty()
                            || !plan.plan.overflow.is_empty()
                    }
                    None => super::managed_plan::read_for_move(&store, &target.project)?.is_some(),
                };
                if plan.is_none()
                    && target.client == AccountClient::ClaudeCode
                    && vendor_prompt
                    && store
                        .moves_from_limit_prompt(&target.project)
                        .map_err(store_failure)?
                {
                    // The legacy list already owns a verified native prompt. Its live move
                    // checks the target before stopping and records the prompt as the trigger.
                    checks.retain(|check| check.kind != LimitGateKind::VendorLimit);
                } else if !has_saved_pool {
                    let in_turn = adapter.as_ref().is_some_and(|adapter| {
                        matches!(
                            adapter.binding.state,
                            AdapterState::Running | AdapterState::WaitingApproval
                        )
                    });
                    let ended_at = adapter.as_ref().and_then(|adapter| {
                        match (target.client, adapter.binding.state) {
                            (_, AdapterState::AtLimit) => None,
                            (AccountClient::Codex, _) => process
                                .turn_ended(last_write, &adapter.binding.session)
                                .then(|| process.turn_ended_at(last_write))
                                .flatten(),
                            _ => adapter.turn.reported_end(),
                        }
                    });
                    // A reading learned after the turn ended cannot stop a tab already idle.
                    // The rest of the gate still checks the turn and fences the latest input.
                    let exhausted_at_turn_end = if let Some(end) = ended_at {
                        store
                            .limits_stored_at(&target.account)
                            .map_err(store_failure)?
                            .is_some_and(|stored| stored <= end)
                    } else {
                        false
                    };
                    if !in_turn && !exhausted_at_turn_end {
                        checks.retain(|check| check.kind != LimitGateKind::VendorLimit);
                    }
                }
            }
            if vendor_prompt {
                // The verified prompt is already a vendor stop. Its existing handler owns the
                // move and the response to the person even if the last numeric reading was lower.
                checks.retain(|check| check.kind != LimitGateKind::ProjectThreshold);
            }
            // The queue has found another account for automatic work that waits at the start bound
            // for this agent. A command of the agent's own holds the stop, so the move says nothing.
            if process
                .start_bound_move
                .swap(false, std::sync::atomic::Ordering::AcqRel)
                && !removed
                && let Some(row) = &account
                && let Some(held) = gate::start_bound::held(service, row, at)
                && super::queued_dispatch::waits_at_start_bound(&store, &role, target.generation)?
                && super::managed_plan::read_for_move(&store, &target.project)?
                    .is_some_and(|plan| plan.plan.auto_move)
                && adapter.as_ref().is_some_and(|adapter| {
                    process.work_since(service, adapter, &session.id).is_none()
                })
            {
                checks.push(gate::Check {
                    kind: LimitGateKind::StartBound,
                    limit: held.limit,
                    gate: held.gate,
                });
            }
            let threshold = checks
                .iter()
                .find(|check| check.kind == LimitGateKind::ProjectThreshold)
                .cloned();
            if checks.is_empty() && plan.is_none() {
                process.end_command_wait();
                return Ok(());
            }
            // An unknown gate never stops a running generation (accounts.md 4.4).
            let unknown = checks.iter().find_map(gate::Check::reason);
            let allows = allows_a_turn(&checks);
            match (removed, gate::stopping(checks)) {
                (false, None) => unknown.map_or(Decision::Clear, Decision::Unknown),
                (removed, check) => {
                    let reason = if removed {
                        "account_removed_from_plan"
                    } else {
                        check
                            .as_ref()
                            .and_then(gate::Check::reason)
                            .unwrap_or_default()
                    };
                    let turn_ended = match target.client {
                        AccountClient::ClaudeCode => adapter.as_ref().is_some_and(|adapter| {
                            crate::pty::rest::stands(adapter, &process.writer, last_write)
                        }),
                        AccountClient::Codex => adapter.as_ref().is_some_and(|adapter| {
                            process.turn_ended(last_write, &adapter.binding.session)
                        }),
                        AccountClient::Antigravity => adapter.as_ref().is_some_and(|adapter| {
                            crate::pty::rest::antigravity_stands(adapter, &process.writer)
                        }),
                        _ => false,
                    };
                    let removal_idle = if !turn_ended
                        && removed
                        && target.client == AccountClient::ClaudeCode
                        && let Some(adapter) = adapter.as_ref()
                    {
                        self.removal_idle(service, &store, session, &process, adapter)?
                    } else {
                        None
                    };
                    let turn_ended = turn_ended || removal_idle.is_some();
                    // A turn that runs keeps the tab busy: the stop waits until
                    // it has had neither input nor output for the quiet period.
                    let quiet_at = last_write
                        .max(session.ring.last_output())
                        .map(|at| at.saturating_add(QUIET_MS))
                        .filter(|quiet_at| *quiet_at > now());
                    let at_rest = adapter
                        .as_ref()
                        .filter(|_| turn_ended && quiet_at.is_none());
                    let cost = match at_rest {
                        Some(adapter) => {
                            let tab = terminal(&store, &session.id)?;
                            let cwd = tab.cwd_canonical.as_path();
                            turn_cost(service, account.as_ref(), adapter, cwd)
                        }
                        None => TurnCost::Unknown,
                    };
                    // Taking the account out of the plan is the person's own act and waits for
                    // nothing. There and where a turn is not free the command is asked after for the
                    // notice alone.
                    let holds = !removed && cost == TurnCost::Free;
                    let command = at_rest
                        .filter(|_| !holds || allows)
                        .and_then(|adapter| process.work_since(service, adapter, &session.id));
                    held = command
                        .filter(|_| holds)
                        .and_then(|since| process.command_holds(since, now()));
                    let vendor_prompt = at_rest
                        .filter(|_| {
                            !removed
                                && held.is_none()
                                && check
                                    .as_ref()
                                    .is_some_and(|check| check.kind == LimitGateKind::VendorLimit)
                        })
                        .and_then(|adapter| vendor_prompt_at_stop(adapter, &process, last_write));
                    let reserve = || match removal_idle {
                        Some(idle) => process
                            .writer
                            .stop_for_dispatch(idle.position, idle.last_write),
                        None => process.writer.stop_if_unchanged(last_write),
                    };
                    #[cfg(test)]
                    crate::pty::tests_hook::passes("before gate input fence", &session.id);
                    if !turn_ended {
                        Decision::Pending(reason)
                    } else if let Some(quiet_at) = quiet_at {
                        self.gates_due(&target.account, quiet_at);
                        Decision::Pending(reason)
                    } else if let Some(until) = held {
                        self.gates_due(&target.account, until);
                        Decision::Pending(reason)
                    } else if !reserve() {
                        // Input that reached the tab since the check starts a new turn.
                        Decision::Pending(reason)
                    } else {
                        let vendor_stop = target.client == AccountClient::ClaudeCode
                            && check
                                .as_ref()
                                .is_some_and(|check| check.kind == LimitGateKind::VendorLimit);
                        let check = if removed { None } else { check };
                        // The role header shows the reason the core recorded.
                        if let Some(mut adapter) = adapter {
                            adapter.vendor_prompt_at_stop = vendor_prompt;
                            adapter.cut = crate::agents::continuation::Cut {
                                turn: false,
                                command: command.is_some(),
                            };
                            if vendor_stop {
                                adapter.vendor_gate_stopped_at = Some(now());
                            }
                            if let Some(check) = &check {
                                if let (Some(row), Some(threshold)) = (&account, &threshold) {
                                    gate::threshold::remember(
                                        &store,
                                        row,
                                        &target.project,
                                        threshold,
                                        at,
                                        permission,
                                    )
                                    .map_err(store_failure)?;
                                }
                                adapter.binding.gate_stop = Some(check.stop_record());
                                adapter.failback_plan = plan
                                    .as_ref()
                                    .filter(|plan| plan.plan.auto_move)
                                    .map(|plan| plan.revision());
                            } else {
                                adapter.removed_from_plan = true;
                            }
                            store
                                .save_claude(&session.id, &adapter)
                                .map_err(store_failure)?;
                            process
                                .adapter_dirty
                                .store(true, std::sync::atomic::Ordering::Release);
                        }
                        let move_plan = match check.as_ref().map(|check| check.kind) {
                            Some(LimitGateKind::ProjectThreshold | LimitGateKind::StartBound) => {
                                super::managed_plan::read_for_move(&store, &target.project)?
                            }
                            Some(LimitGateKind::VendorLimit) if plan.is_none() => {
                                super::managed_plan::read_for_move(&store, &target.project)?
                            }
                            _ => plan,
                        };
                        // Window capture holds this same store lock. Reserve the stop before
                        // releasing it, including the interval while the processes shut down.
                        process
                            .end_started
                            .store(true, std::sync::atomic::Ordering::Release);
                        Decision::Stop(
                            check,
                            account.map(|row| row.account.label),
                            move_plan.is_some_and(|plan| plan.plan.auto_move),
                            command.map(|_| match (removed, cost) {
                                (true, _) | (_, TurnCost::Free) => Cut::Ended,
                                (_, TurnCost::Paid) => Cut::EndedAtCost,
                                (_, TurnCost::Unknown) => Cut::EndedWithUnknownCost,
                            }),
                        )
                    }
                }
            }
        };
        process.show_command_wait(held);
        let trace = |reason: &str, stage: &'static str| {
            let tag = json!({
                "account_id": target.account,
                "terminal_id": session.id,
                "reason": reason,
            });
            service
                .platform
                .trace
                .emit(&tag.to_string(), None, Stage::Core(stage));
        };
        match decision {
            Decision::Clear => {
                trace("clear", "account.gate_clear");
                process.end_command_wait();
                drop(_fence);
                drop(_order);
                self.failback(service, store, &target, session, origin)?;
            }
            Decision::Unknown(reason) => trace(reason, "account.gate_unknown"),
            // The stop waits for the end of the turn, a quiet tab and a command of the
            // agent's own; the next check tries again.
            Decision::Pending(reason) => {
                process
                    .gate_pending
                    .store(true, std::sync::atomic::Ordering::Release);
                trace(reason, "account.gate_pending");
            }
            Decision::Stop(check, label, switching, cut) => {
                #[cfg(test)]
                crate::pty::tests_hook::passes("after gate reserves end", &session.id);
                trace(
                    check
                        .as_ref()
                        .and_then(gate::Check::reason)
                        .unwrap_or("account_removed_from_plan"),
                    "account.gate_stop",
                );
                // The move comes after the stop: until it is over, the agent is down on purpose.
                let mut moving = switching.then(|| self.gate_move(&session.id));
                // A stop without a limit check records that the account left the plan.
                let continue_gate = switching
                    && check.as_ref().is_none_or(|check| {
                        crate::store::gate_continuations::recoverable(check.kind)
                    });
                self.finish_generation(
                    service,
                    store,
                    session,
                    &process,
                    || StoppedGeneration {
                        end: stop_generation(&process, self.grace),
                        reason: EndReason::Closed,
                        record_drain: false,
                        continue_gate,
                    },
                    EndWriter::Gate(&mut moving),
                )?;
                // write_end handed this move to duty under the store lock.
                if continue_gate && moving.is_none() {
                    return Ok(());
                }
                drop(_fence);
                drop(_order);
                let mut none_free = false;
                if switching {
                    match self.move_at_boundary(
                        service,
                        store,
                        &session.id,
                        target.generation,
                        super::moves::ManagedBoundary::Gate(Default::default()),
                    ) {
                        Ok(true) => {
                            if continue_gate {
                                store
                                    .lock()
                                    .expect("store poisoned")
                                    .finish_gate_continuation(&session.id, target.generation, false)
                                    .map_err(store_failure)?;
                            }
                            return Ok(());
                        }
                        Ok(false) => service.trace("account.managed_successor_unavailable"),
                        Err(cause) => {
                            none_free = cause.code == ErrorCode::NoAccount;
                            service.trace("account.managed_successor_failed");
                        }
                    }
                }
                // The core that settles the continuation also sends the stop notice.
                #[cfg(test)]
                crate::pty::tests_hook::passes("before gate settles the stop", &session.id);
                let settles_here = !continue_gate || self.check_stopping().is_ok();
                if continue_gate && settles_here {
                    store
                        .lock()
                        .expect("store poisoned")
                        .finish_gate_continuation(&session.id, target.generation, false)
                        .map_err(store_failure)?;
                }
                if let Some(moving) = moving {
                    // The exit was published while the move still owned the stop.
                    let db = store.lock().expect("store poisoned");
                    drop(moving);
                    self.publish_limit_answer_change(service, &db, &session.id);
                }
                if !settles_here {
                    return Ok(());
                }
                let after = self.told_down(service, store, &session.id, none_free);
                if let Some(agent) = &process.agent {
                    let label = label.as_deref();
                    let why = check.map_or(Stopped::Removed(label), |check| {
                        // The account's own percent, where the bound is not a share of it.
                        let percent = if matches!(
                            check.kind,
                            LimitGateKind::ProjectThreshold | LimitGateKind::StartBound
                        ) {
                            check.gate.percent.unwrap_or(check.limit)
                        } else {
                            check.limit
                        };
                        Stopped::Gate(check.kind, percent, label.unwrap_or_default())
                    });
                    let with_command = cut.map(|cut| match cut {
                        Cut::Ended => Stopped::WithCommand(&why),
                        Cut::EndedAtCost => Stopped::WithCommandAtCost(&why),
                        Cut::EndedWithUnknownCost => Stopped::WithCommandWithUnknownCost(&why),
                    });
                    agent.gate_stopped(service, with_command.as_ref().unwrap_or(&why), &after);
                }
            }
        }
        Ok(())
    }

    fn failback(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        checked: &GateTarget,
        session: &Session,
        origin: Option<&TurnOrigin>,
    ) -> Result<()> {
        use crate::wire::accounts::MoveState;
        let account = checked.account.as_str();
        let Some(process) = session.running().filter(|process| {
            process.generation == checked.generation && session.moving().is_none()
        }) else {
            return Ok(());
        };
        let waits = || now() < process.returns.lock().expect("returns poisoned").next;
        let input = process.writer.last_write();
        let show = |db: &Store, check: &Failback, reason| {
            self.show_return_wait(service, db, session, &process, Some((check, reason)));
        };
        // The announced reset, or before it the proof of an early one (accounts.md 5.3, check 2),
        // which this return takes from what was read anyway.
        let wait_for_reset = |db: &Store,
                              role: &str,
                              project: &str,
                              source: &str,
                              reset: i64,
                              window: &str|
         -> Result<Option<AccountReturnReason>> {
            if reset <= now() {
                return reset_wait(service, db, source, reset, window);
            }
            let by = crate::accounts::departure::By::Itself {
                project: Some(project),
            };
            let early = service
                .reset_early(db, role, source, by)
                .map_err(store_failure)?;
            Ok((!early).then_some(AccountReturnReason::NoReading))
        };
        // Another client gets a new session, so the agent would lose the conversation that it still
        // needs for its task.
        let keeps_task = |db: &Store, role: &str, source: &str| -> Result<bool> {
            let there = db.account(source).map_err(store_failure)?;
            Ok(
                there.is_some_and(|there| there.account.client != checked.client)
                    && db.task_in_hand(role).map_err(store_failure)?,
            )
        };
        let (project, checked_return, window, reset_pending) = {
            let db = store.lock().expect("store poisoned");
            if let Some(origin) = origin
                && !origin.current(self, &db)?
            {
                return Ok(());
            }
            let Some(target) = GateTarget::read(&db, &session.id, process.generation)
                .map_err(store_failure)?
                .filter(|target| target.account == account)
            else {
                return Ok(());
            };
            let Some(plan) =
                super::managed_plan::read(&db, &target.project)?.filter(|plan| plan.plan.auto_move)
            else {
                self.show_return_wait(service, &db, session, &process, None);
                return Ok(());
            };
            let revision = plan.revision();
            let outdated = process
                .returns
                .lock()
                .expect("returns poisoned")
                .delay
                .as_ref()
                .is_some_and(|(shown, _)| *shown != revision);
            if outdated {
                self.show_return_wait(service, &db, session, &process, None);
            }
            if waits() {
                return Ok(());
            }
            let Some(role) = db.role_id(&session.id).map_err(store_failure)? else {
                return Ok(());
            };
            if db
                .unfinished_handover(&role)
                .map_err(store_failure)?
                .is_some()
            {
                return Ok(());
            }
            let Some(adapter) = db
                .claude_generation(&session.id, target.generation)
                .map_err(store_failure)?
            else {
                return Ok(());
            };
            let moved = db
                .moves_of(&session.id)
                .map_err(store_failure)?
                .into_iter()
                .rev()
                .find(|row| row.state == MoveState::Done);
            let fresh = db
                .handovers_of(&role)
                .map_err(store_failure)?
                .into_iter()
                .rev()
                .find(|row| row.phase == crate::wire::agents::AdapterHandoverPhase::Done);
            let departed = match (moved, fresh) {
                (Some(row), fresh)
                    if fresh
                        .as_ref()
                        .is_none_or(|fresh| row.generation >= fresh.from_generation) =>
                {
                    (row.to_account_id == account).then_some((row.from_account_id, row.generation))
                }
                (_, Some(row)) if row.request.to.account_id.as_deref() == Some(account) => row
                    .request
                    .from
                    .account_id
                    .map(|account| (account, row.from_generation)),
                _ => None,
            };
            let Some((source, generation)) = departed else {
                return Ok(());
            };
            let stop = db
                .claude_generation(&session.id, generation)
                .map_err(store_failure)?
                .filter(|adapter| adapter.failback_plan == Some(revision))
                .and_then(|adapter| adapter.binding.gate_stop);
            let Some((reset, window)) = stop.and_then(|stop| {
                let reset = parse_limit_timestamp(stop.resets_at.as_deref()?)?;
                Some((reset, stop.window?))
            }) else {
                return Ok(());
            };
            let checked_return = Failback {
                account: source,
                left: generation,
                revision,
                reset,
            };
            if let Some(reason) = self.return_input_wait(session, &process, &adapter, input) {
                show(&db, &checked_return, reason);
                return Ok(());
            }
            if keeps_task(&db, &role, &checked_return.account)? {
                show(&db, &checked_return, AccountReturnReason::UnfinishedTask);
                return Ok(());
            }
            let why = wait_for_reset(
                &db,
                &role,
                &target.project,
                &checked_return.account,
                reset,
                &window,
            )?;
            if let Some(reason) = why.as_ref() {
                show(&db, &checked_return, reason.clone());
            }
            (target.project, checked_return, window, why.is_some())
        };
        let read_refusal = if reset_pending {
            // Ahead of the announced reset the account is not asked for this.
            if checked_return.reset > now() {
                return Ok(());
            }
            service
                .read_account_limits(&checked_return.account)
                .err()
                .and_then(|cause| refusal(&cause, &checked_return.account))
        } else {
            None
        };
        {
            let operations = self.project_role_operations(&project);
            let _order = operations.lock().expect("role operations poisoned");
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            let db = store.lock().expect("store poisoned");
            if let Some(origin) = origin
                && !origin.current(self, &db)?
            {
                return Ok(());
            }
            let Some(adapter) = db
                .claude_generation(&session.id, process.generation)
                .map_err(store_failure)?
                .filter(|_| {
                    session.moving().is_none()
                        && session
                            .running()
                            .is_some_and(|current| current.generation == process.generation)
                })
            else {
                return Ok(());
            };
            let Some(plan) = super::managed_plan::read(&db, &project)?
                .filter(|plan| plan.revision() == checked_return.revision)
            else {
                return Ok(());
            };
            if let Some(reason) = self.return_input_wait(session, &process, &adapter, input) {
                show(&db, &checked_return, reason);
                return Ok(());
            }
            // Nobody asked for this return, so it waits for a command as a ceiling does.
            let here = db.account(account).map_err(store_failure)?;
            let tab = terminal(&db, &session.id)?;
            if process
                .work_since(service, &adapter, &session.id)
                .and_then(|since| holds_until(since, now()))
                .is_some()
                && turn_cost(
                    service,
                    here.as_ref(),
                    &adapter,
                    tab.cwd_canonical.as_path(),
                ) == TurnCost::Free
            {
                show(&db, &checked_return, AccountReturnReason::Working);
                return Ok(());
            }
            let role = super::roles::live_role(&db, &adapter.binding.role_id)?;
            let left = (checked_return.account.as_str(), checked_return.left);
            if keeps_task(&db, &role.id, left.0)? {
                show(&db, &checked_return, AccountReturnReason::UnfinishedTask);
                return Ok(());
            }
            if let Some(until) =
                super::managed_plan::failback_overloaded_until(&db, &plan, &role, account, left)?
            {
                let reason = blocked(
                    MoveSkipReason::ModelOverloaded,
                    Some(crate::supervisor::timestamp(until)),
                );
                show(&db, &checked_return, reason);
                return Ok(());
            }
            if waits() {
                return Ok(());
            }
            if let Some(reason) = wait_for_reset(
                &db,
                &role.id,
                &project,
                left.0,
                checked_return.reset,
                &window,
            )? {
                let reason = if reason == AccountReturnReason::NoReading {
                    read_refusal.unwrap_or(reason)
                } else {
                    reason
                };
                show(&db, &checked_return, reason);
                return Ok(());
            }
            // Consume before ranking or launching. The original reset and
            // stop evidence remain available in the ended generation. Another
            // check can have been refused since this one began.
            if !db
                .consume_failback(&session.id, checked_return.left)
                .map_err(store_failure)?
            {
                return Ok(());
            }
            self.show_return_wait(service, &db, session, &process, None);
        }
        let moved = self.move_at_boundary(
            service,
            store,
            &session.id,
            process.generation,
            super::moves::ManagedBoundary::Failback {
                checked_return,
                input,
            },
        );
        self.stays_down(service, store, &session.id);
        moved.map(drop)
    }

    fn return_input_wait(
        &self,
        session: &Session,
        process: &Running,
        adapter: &Generation,
        input: Option<i64>,
    ) -> Option<AccountReturnReason> {
        if !super::moves::managed_idle(self, session, process, adapter, input)
            || !process.writer.resting_since(input)
        {
            return Some(if process.writer.line_stands() {
                AccountReturnReason::Unsent
            } else if process.managed_busy() || adapter.binding.state == AdapterState::Running {
                AccountReturnReason::Working
            } else {
                AccountReturnReason::Retry
            });
        }
        None
    }

    fn show_return_wait(
        &self,
        service: &Service,
        db: &Store,
        session: &Session,
        process: &Running,
        wait: Option<(&Failback, AccountReturnReason)>,
    ) {
        let next = wait.map(|(check, reason)| (check.revision, check.delay(reason)));
        {
            let mut returns = process.returns.lock().expect("returns poisoned");
            if returns.delay == next {
                return;
            }
            returns.delay = next;
        }
        let published = db
            .terminal(&session.id)
            .map_err(store_failure)
            .and_then(|tab| {
                if let Some(tab) = tab
                    .filter(|tab| tab.generation == process.generation && tab.closed_at.is_none())
                {
                    self.publish_updated(service, db, tab)?;
                }
                Ok(())
            });
        if published.is_err() {
            service.trace("terminal.account_return_delay_update_failed");
        }
    }

    pub(super) fn show_return_refusal(
        &self,
        service: &Service,
        db: &Store,
        session: &Session,
        generation: u64,
        check: &Failback,
        reason: Option<AccountReturnReason>,
    ) {
        let Some(process) = session
            .running()
            .filter(|process| process.generation == generation)
        else {
            return;
        };
        self.show_return_wait(
            service,
            db,
            session,
            &process,
            reason.map(|why| (check, why)),
        );
    }

    /// The account that `left` ran on cannot take the session just now, for one because its client
    /// does not answer. The return stays due and is tried again (pick.md, "Failback").
    pub(super) fn return_later(
        &self,
        service: &Service,
        store: &SharedStore,
        session: &Session,
        (generation, account): (u64, &str),
        check: &Failback,
        cause: &Failure,
    ) -> Result<()> {
        let Some(process) = session
            .running()
            .filter(|process| process.generation == generation)
        else {
            return Ok(());
        };
        let next = {
            let mut returns = process.returns.lock().expect("returns poisoned");
            let steps = super::moves::AGAIN_MS;
            returns.next = now().saturating_add(steps[returns.refused.min(steps.len() - 1)]);
            returns.refused += 1;
            returns.next
        };
        let skip = cause.details.get("skipped").map(|skip| &skip["reason"]);
        let tag = json!({
            "terminal_id": session.id,
            "code": cause.code,
            "reason": skip.or_else(|| cause.details.get("reason")),
        });
        let stage = Stage::Core("account.return_refused");
        service.platform.trace.emit(&tag.to_string(), None, stage);
        let db = store.lock().expect("store poisoned");
        db.restore_failback(&session.id, check.left, check.revision)
            .map_err(store_failure)?;
        self.gates_due(account, next);
        let why = refusal(cause, &check.account).unwrap_or(AccountReturnReason::Retry);
        self.show_return_wait(service, &db, session, &process, Some((check, why)));
        Ok(())
    }

    /// The core has done what it does about its own stop of this tab. Unless the agent runs again,
    /// whoever gave out its work hears of the stop now (tasks.md 2.4).
    pub(super) fn stays_down(&self, service: &Service, store: &SharedStore, terminal: &str) {
        self.told_down(service, store, terminal, false);
    }

    /// `stays_down` for a stop that the person hears of too: returns what follows it. `none_free`:
    /// the core has looked for another account and found none.
    pub(super) fn told_down(
        &self,
        service: &Service,
        store: &SharedStore,
        terminal: &str,
        none_free: bool,
    ) -> AfterStop {
        // The next start-up tells a stop that the core's own end cuts short.
        if self.check_stopping().is_err() {
            return AfterStop::default();
        }
        let mut store = store.lock().expect("store poisoned");
        if crate::tasks::ended::own_stop(service, &mut store, terminal, true).is_err() {
            service.trace("tasks.own_stop_failed");
        }
        self.publish_limit_answer_change(service, &store, terminal);
        // A start that ran nobody has no end that asks recovery to look, and a move may be all
        // that kept it from looking before.
        service.recovery.ended();
        after_stop(service, &store, terminal, none_free).unwrap_or_default()
    }

    /// Whether the core is deciding a prompt move, moving after a gate stop,
    /// or looking for an account once more.
    pub(crate) fn gate_moves(&self, terminal: &str) -> bool {
        self.gate_clock
            .moving
            .lock()
            .expect("gate moves poisoned")
            .contains_key(terminal)
    }

    pub(super) fn gate_move(&self, terminal: &str) -> GateMove {
        let mut moving = self.gate_clock.moving.lock().expect("gate moves poisoned");
        *moving.entry(terminal.to_owned()).or_default() += 1;
        GateMove(self.gate_clock.clone(), terminal.to_owned())
    }
}

/// Run the due account checks until no account is watched or the core stops.
fn run_clock(clock: &GateClock, service: &Weak<Service>) {
    let stop = || clock.state.lock().expect("gate clock poisoned").running = false;
    loop {
        let accounts: Vec<String> = {
            let mut state = clock.state.lock().expect("gate clock poisoned");
            loop {
                let Some(next) = state.due.values().copied().min() else {
                    state.running = false;
                    return;
                };
                if service.strong_count() == 0 {
                    state.running = false;
                    return;
                }
                let at = now();
                if next <= at {
                    break;
                }
                let wait = Duration::from_millis(u64::try_from(next - at).unwrap_or(u64::MAX));
                state = clock
                    .wake
                    .wait_timeout(state, wait.min(CLOCK_NAP))
                    .expect("gate clock poisoned")
                    .0;
            }
            let at = now();
            let accounts: Vec<String> = state
                .due
                .iter()
                .filter(|(_, due)| **due <= at)
                .map(|(account, _)| account.clone())
                .collect();
            for account in &accounts {
                state.due.insert(account.clone(), CHECKING);
            }
            accounts
        };
        let Some(service) = service.upgrade() else {
            stop();
            return;
        };
        if service
            .pty
            .stopping
            .load(std::sync::atomic::Ordering::Acquire)
        {
            stop();
            return;
        }
        for account in accounts {
            let next = service.pty.check_account(&service, &account);
            if service.pty.check_stopping().is_err() {
                stop();
                return;
            }
            let mut state = clock.state.lock().expect("gate clock poisoned");
            match next {
                // An earlier due time set during the check stays.
                Some(next) => {
                    if let Some(due) = state.due.get_mut(&account) {
                        *due = (*due).min(next);
                    }
                }
                None => {
                    if state.due.get(&account) == Some(&CHECKING) {
                        state.due.remove(&account);
                    }
                }
            }
        }
    }
}
