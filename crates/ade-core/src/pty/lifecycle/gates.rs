//! Stop running role generations at a reached subscription ceiling or project
//! share, at the end of their turn once the tab is quiet, and check the gates
//! of every account a role runs on at the reading interval (accounts.md 4.4).

use std::{
    collections::HashMap,
    sync::{Condvar, Weak},
};

use crate::{accounts::gate, wire::agents::AccountClient};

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

/// One periodic gate check per account a running role uses (accounts.md 4.4).
#[derive(Default)]
pub(crate) struct GateClock {
    state: Mutex<Clock>,
    wake: Condvar,
}

#[derive(Default)]
struct Clock {
    /// When each watched account's next check is due, in ms.
    due: HashMap<String, i64>,
    running: bool,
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
    Turn(String),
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
            GateScope::Terminal(id) | GateScope::Turn(id) => terminal == id,
        }
    }
}

/// What one check of a running generation decided.
enum Decision {
    Clear,
    Unknown(&'static str),
    Pending(&'static str),
    Stop(gate::Check, String),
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

    /// One periodic check of an account's gates: the limits are read through
    /// the cached path, so the per-account minimum interval holds. Returns
    /// when the next check is due, or `None` when no role runs on the account.
    fn check_account(&self, service: &Arc<Service>, account: &str) -> Option<i64> {
        let store = service.store_handle()?;
        let gated = {
            let store = store.lock().expect("store poisoned");
            let mut running = false;
            let mut gated = false;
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
                gated |= match store.account(account) {
                    Ok(Some(row)) => gate::checks(
                        &store,
                        &row,
                        Some(&target.project),
                        now(),
                        service.accounts.limits.fresh_ms,
                    )
                    .is_ok_and(|checks| !checks.is_empty()),
                    _ => false,
                };
            }
            if !running {
                return None;
            }
            gated
        };
        if gated {
            let _ = service.read_account_limits(account);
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

    fn enforce_gates(&self, service: &Arc<Service>, scope: GateScope) {
        let Some(store) = service.store_handle() else {
            return;
        };
        let scope = match scope {
            GateScope::Turn(terminal) => match self.read_turn_limits(service, &store, &terminal) {
                Ok(Some(account)) => GateScope::Account(account),
                Ok(None) => GateScope::Terminal(terminal),
                Err(_) => {
                    service.trace("account.gate_check_failed");
                    GateScope::Terminal(terminal)
                }
            },
            scope => scope,
        };
        for session in self.all() {
            if self
                .enforce_gate(service, &store, &session, &scope)
                .is_err()
            {
                service.trace("account.gate_check_failed");
            }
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
        terminal: &str,
    ) -> Result<Option<String>> {
        let Some(process) = self.get(terminal).and_then(|session| session.running()) else {
            return Ok(None);
        };
        let account = {
            let store = store.lock().expect("store poisoned");
            let Some(target) =
                GateTarget::read(&store, terminal, process.generation).map_err(store_failure)?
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
        let last_write = process.writer.last_write();
        let decision = {
            // The store stays locked from the gates through the input fence,
            // so an edit of a limit or a project's settings lands either
            // before this check or after the stop (accounts.md 4.4).
            let mut store = store.lock().expect("store poisoned");
            let Some(row) = store.account(&target.account).map_err(store_failure)? else {
                return Ok(());
            };
            let checks = gate::checks(
                &store,
                &row,
                Some(&target.project),
                now(),
                service.accounts.limits.fresh_ms,
            )
            .map_err(store_failure)?;
            if checks.is_empty() {
                return Ok(());
            }
            // An unknown gate never stops a running generation (accounts.md 4.4).
            let unknown = checks.iter().find_map(gate::Check::reason);
            match gate::stopping(checks) {
                None => unknown.map_or(Decision::Clear, Decision::Unknown),
                Some(check) => {
                    let reason = check.reason().unwrap_or_default();
                    let adapter = store
                        .claude_generation(&session.id, target.generation)
                        .map_err(store_failure)?;
                    let turn_ended = match target.client {
                        AccountClient::ClaudeCode => adapter
                            .as_ref()
                            .is_some_and(|adapter| adapter.confirmed_idle(last_write)),
                        AccountClient::Codex => process.turn_ended(last_write),
                        _ => false,
                    };
                    // A turn that runs keeps the tab busy: the stop waits until
                    // it has had neither input nor output for the quiet period.
                    let quiet_at = last_write
                        .max(session.ring.last_output())
                        .map(|at| at.saturating_add(QUIET_MS))
                        .filter(|quiet_at| *quiet_at > now());
                    if !turn_ended {
                        Decision::Pending(reason)
                    } else if let Some(quiet_at) = quiet_at {
                        self.gates_due(&target.account, quiet_at);
                        Decision::Pending(reason)
                    } else if !process.writer.stop_if_unchanged(last_write) {
                        // Input that reached the tab since the check starts a new turn.
                        Decision::Pending(reason)
                    } else {
                        // The role header shows the reason the core recorded.
                        if let Some(mut adapter) = adapter {
                            adapter.binding.gate_stop = Some(check.stop_record());
                            store
                                .save_claude(&session.id, &adapter)
                                .map_err(store_failure)?;
                            process
                                .adapter_dirty
                                .store(true, std::sync::atomic::Ordering::Release);
                        }
                        Decision::Stop(check, row.account.label)
                    }
                }
            }
        };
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
            Decision::Clear => trace("clear", "account.gate_clear"),
            Decision::Unknown(reason) => trace(reason, "account.gate_unknown"),
            // The stop waits for the end of the turn and a quiet tab; the next
            // check tries again.
            Decision::Pending(reason) => trace(reason, "account.gate_pending"),
            Decision::Stop(check, label) => {
                trace(check.reason().unwrap_or_default(), "account.gate_stop");
                self.stop_role_process(service, store, session, None, None)?;
                if let Some(agent) = &process.agent {
                    agent.gate_stopped(service, check.describe(&label));
                }
            }
        }
        Ok(())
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
