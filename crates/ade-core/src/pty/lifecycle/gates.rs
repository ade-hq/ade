//! Stop running role generations at a reached subscription ceiling or project
//! share, at the end of their turn once the tab is quiet, and check the gates
//! of every account a role runs on at the reading interval (accounts.md 4.4).

use std::{
    collections::{HashMap, HashSet},
    sync::{Condvar, Weak},
};

use crate::{
    accounts::{gate, moves::metered_refusal},
    agents::turn_end::holds_until,
    notifications::Stopped,
    pick::Hold,
    pty::same_codex_binding,
    store::AccountRecord,
    supervisor::duty,
    tasks::ended::{AfterStop, after_stop},
    wire::{
        accounts::LimitGateState,
        agents::{AccountClient, AdapterSession, AdapterVerification, RecoveryCause},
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
/// How long a stop waits for a fresh reading of the account that the agent would move to.
const ASK_WAIT: Duration = Duration::from_secs(10);

/// One periodic gate check per account a running role uses (accounts.md 4.4).
#[derive(Default)]
pub(crate) struct GateClock {
    state: Mutex<Clock>,
    wake: Condvar,
    /// The terminals that a stop of a gate is moving now.
    moving: Mutex<HashSet<String>>,
    #[cfg(test)]
    queued_turns: Mutex<Option<Vec<GateScope>>>,
}

#[derive(Default)]
struct Clock {
    /// When each watched account's next check is due, in ms.
    due: HashMap<String, i64>,
    running: bool,
}

/// The move that follows a stop of a gate, for as long as this is held.
struct GateMove(Arc<GateClock>, String);

impl Drop for GateMove {
    fn drop(&mut self) {
        let mut moving = self.0.moving.lock().expect("gate moves poisoned");
        moving.remove(&self.1);
    }
}

/// The tries of one generation to go back to the account that it left, while that account does not
/// pass the check of a move.
#[derive(Default)]
pub(in crate::pty) struct Returns {
    refused: usize,
    /// When the account is asked again.
    next: i64,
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
}

/// Whether an agent over these bounds may have another turn, to read what its command brought.
/// Every bound here is a part of a subscription. One that is set in money belongs on the other side,
/// and so does the vendor's own limit, where no turn can run.
fn allows_a_turn(checks: &[gate::Check]) -> bool {
    use gate::GateKind::{Ceiling, FiveHourShare, OverflowMaximum, ProjectShare, VendorLimit};
    checks
        .iter()
        .filter(|check| check.gate.state == LimitGateState::At)
        .all(|check| match check.kind {
            Ceiling | ProjectShare | FiveHourShare | OverflowMaximum => true,
            VendorLimit => false,
        })
}

/// Whether a stop or a return of the core's may wait for a command of the agent's own: each wait ends
/// with another turn, so only on an account where that costs no money.
fn turn_is_free(account: Option<&AccountRecord>) -> bool {
    account.is_some_and(|account| metered_refusal(account).is_none())
}

/// Whether the account could spend past its plan. Nothing that a person sets today allows that: a
/// place on the plan's overflow list orders the accounts and permits no spending.
fn may_spend(account: &AccountRecord) -> bool {
    metered_refusal(account).is_some()
}

/// Whether the agent's switch "After limit reset" brings it back to its account: the account can be
/// asked for a reading, or it may be started by the time and the client named when this limit
/// resets. Anything else would stop an agent that nothing starts again.
fn reset_brings_back(
    store: &Store,
    role: &str,
    (terminal, generation): (&str, u64),
    account: &AccountRecord,
) -> Result<bool> {
    let switch = store.recovery_policy(role).map_err(store_failure)?;
    let on = switch.is_some_and(|own| own.writer().is_some() && own.switch(RecoveryCause::Reset));
    if !on
        || Hold::on(store, &account.account.id, now())
            .map_err(store_failure)?
            .is_some()
    {
        return Ok(false);
    }
    if !duty::cannot_be_asked(account) {
        return Ok(true);
    }
    if !duty::may_start_by_time(account) {
        return Ok(false);
    }
    let named = gate::used_up(account, now()).is_some_and(|full| full.resets_at.is_some());
    let told = store
        .recovery_mark(terminal, generation)
        .map_err(store_failure)?
        .resets_at;
    Ok(named || told.is_some_and(|at| at > now()))
}

/// Asks the account for a fresh reading the usual way and waits about ten seconds for the answer.
/// The question goes on without this wait.
fn ask_anew(service: &Arc<Service>, account: String) {
    service.trace("account.ready_asked");
    let (answered, answer) = std::sync::mpsc::channel();
    let asking = service.clone();
    let runtime = tokio::runtime::Handle::try_current().ok();
    let spawned = std::thread::Builder::new()
        .name("ade-limit-ask".into())
        .spawn(move || {
            let _context = runtime.as_ref().map(tokio::runtime::Handle::enter);
            let _ = asking.read_limits_for_start(&account);
            let _ = answered.send(());
        });
    if spawned.is_ok() {
        let _ = answer.recv_timeout(ASK_WAIT);
    }
}

/// The account that the project moves this agent to once it is stopped at its full window: the one
/// that the move's own choice would take now (accounts.md 5.1). Where only an old reading makes it
/// ready, the account is asked first and its answer decides; the old reading only says whom to ask,
/// and without an answer it is not ready. Nothing is looked for where the agent is stopped all the
/// same. No lock is held here, so the decision reads again what it rests on (`still_ready`).
fn a_move_stands_ready(
    service: &Arc<Service>,
    shared: &SharedStore,
    terminal: &str,
    target: &GateTarget,
) -> Result<Option<String>> {
    let (role, plan, cwd) = {
        let store = shared.lock().expect("store poisoned");
        let Some(row) = store.account(&target.account).map_err(store_failure)? else {
            return Ok(None);
        };
        let fresh_ms = service.accounts.limits.fresh_ms;
        let checks = gate::checks(&store, &row, Some(&target.project), now(), fresh_ms)
            .map_err(store_failure)?;
        let at = |check: &&gate::Check| check.gate.state == LimitGateState::At;
        let (vendor, bound): (Vec<_>, Vec<_>) = checks
            .iter()
            .filter(at)
            .partition(|check| check.kind == gate::GateKind::VendorLimit);
        let Some(plan) = super::managed_plan::read(&store, &target.project)?.filter(|plan| {
            plan.plan.auto_move && gate::managed::entry(&plan.plan, &target.account).is_some()
        }) else {
            return Ok(None);
        };
        if vendor.is_empty() || !bound.is_empty() {
            return Ok(None);
        }
        let Some(role) = store.role_id(terminal).map_err(store_failure)? else {
            return Ok(None);
        };
        // A move takes only a confirmed session, and nothing is asked for an agent that no move
        // can concern.
        let verified = store
            .claude_generation(terminal, target.generation)
            .map_err(store_failure)?
            .is_some_and(|own| own.binding.session.verification == AdapterVerification::Verified);
        let back = (terminal, target.generation);
        if !verified || may_spend(&row) || reset_brings_back(&store, &role, back, &row)? {
            return Ok(None);
        }
        let cwd = super::terminal(&store, terminal)?.cwd_canonical;
        (super::roles::live_role(&store, &role)?, plan, cwd)
    };
    if super::managed_plan::paused(
        service,
        &shared.lock().expect("store poisoned"),
        &target.project,
    )? {
        return Ok(None);
    }
    let look = |any_age: bool| {
        let from = (target.account.as_str(), any_age);
        super::managed_plan::ready_account(service, shared, &plan, &role, cwd.as_path(), from)
    };
    if let Some(found) = look(false)? {
        return Ok(Some(found));
    }
    let Some(account) = look(true)? else {
        return Ok(None);
    };
    ask_anew(service, account);
    // Fresh readings only: `look(true)` here would let the old one count without an answer.
    look(false)
}

/// Whether the account that was found ready is one still, read under the decision's lock: the plan
/// moves by itself, has the account, and nothing holds it. Nobody is asked again.
fn still_ready(store: &Store, project: &str, found: &str) -> Result<bool> {
    let stands = super::managed_plan::read(store, project)?.is_some_and(|plan| {
        plan.plan.auto_move && gate::managed::entry(&plan.plan, found).is_some()
    });
    Ok(stands
        && Hold::on(store, found, now())
            .map_err(store_failure)?
            .is_none())
}

/// Whether an agent goes on again once it is stopped at the vendor's full window: its switch
/// "After limit reset" brings it back, or a move stands `ready` for it. A paused project starts
/// neither.
fn goes_on_after_a_stop(
    service: &Service,
    store: &Store,
    target: &GateTarget,
    (role, terminal): (&str, &str),
    account: &AccountRecord,
    ready: Option<&str>,
) -> Result<bool> {
    if super::managed_plan::paused(service, store, &target.project)? {
        return Ok(false);
    }
    if let Some(found) = ready
        && still_ready(store, &target.project, found)?
    {
        return Ok(true);
    }
    reset_brings_back(store, role, (terminal, target.generation), account)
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
                gated |= super::managed_plan::read(&store, &target.project)
                    .is_ok_and(|plan| plan.is_some())
                    || match store.account(account) {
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
                let account = match self.read_turn_limits(service, &store, &origin) {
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
        // Looked at before any lock: it may ask an account and wait for the answer. A look that
        // fails finds nothing ready, and the bounds below hold as ever.
        let ready =
            a_move_stands_ready(service, store, &session.id, &target).unwrap_or_else(|_| {
                service.trace("account.gate_check_failed");
                None
            });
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
        process
            .gate_pending
            .store(false, std::sync::atomic::Ordering::Release);
        if session.moving().is_some() {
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
            let removed = plan.as_ref().is_some_and(|plan| {
                account.is_none() || gate::managed::entry(&plan.plan, &target.account).is_none()
            });
            let checks = if let Some(row) = &account {
                gate::checks(
                    &store,
                    row,
                    Some(&target.project),
                    now(),
                    service.accounts.limits.fresh_ms,
                )
                .map_err(store_failure)?
            } else {
                Vec::new()
            };
            if checks.is_empty() && plan.is_none() {
                process.end_command_wait();
                return Ok(());
            }
            // The vendor's own full window alone does not stop an agent that the stop would only
            // take away (accounts.md 5.1): one that nothing would bring back or move, and a
            // dialogue that stands at its own limit where nobody can ask its account. The limit
            // of that dialogue is kept as its account's reading (recovery.md, "Limits and
            // resets") for choices and starts. A share and a ceiling that a person set stop as
            // ever, and so does an account that could spend past its plan.
            let vendor = |check: &gate::Check| check.kind == gate::GateKind::VendorLimit;
            let at = |check: &gate::Check| check.gate.state == LimitGateState::At;
            let full = checks.iter().any(|check| at(check) && vendor(check));
            let mut own_limit = false;
            let mut left = false;
            if !removed
                && let Some(row) = &account
                && !may_spend(row)
            {
                own_limit = process.in_dialogue()
                    && duty::cannot_be_asked(row)
                    && store
                        .claude_generation(&session.id, target.generation)
                        .map_err(store_failure)?
                        .is_some_and(|own| own.limit_reset(now()).is_some());
                left = full && !own_limit && {
                    let who = (role.as_str(), session.id.as_str());
                    !goes_on_after_a_stop(service, &store, &target, who, row, ready.as_deref())?
                };
            }
            let spared = own_limit || left;
            let bound = checks.iter().any(|check| at(check) && !vendor(check));
            if spared && !bound {
                process.show_command_wait(None);
                return Ok(());
            }
            // An unknown gate never stops a running generation (accounts.md 4.4).
            let unknown = checks.iter().find_map(gate::Check::reason);
            let free = turn_is_free(account.as_ref());
            // Taking the account out of the plan is the person's own act and waits for nothing. There
            // and where a turn is not free the command is asked after for the notice alone.
            let holds = !removed && free;
            let asks = !holds || allows_a_turn(&checks);
            // Where the vendor's window spares the agent, the stop is named after the bound.
            let checks = checks
                .into_iter()
                .filter(|check| !(spared && vendor(check)));
            match (removed, gate::stopping(checks.collect())) {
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
                    let adapter = store
                        .claude_generation(&session.id, target.generation)
                        .map_err(store_failure)?;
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
                    // A turn that runs keeps the tab busy: the stop waits until
                    // it has had neither input nor output for the quiet period.
                    let quiet_at = last_write
                        .max(session.ring.last_output())
                        .map(|at| at.saturating_add(QUIET_MS))
                        .filter(|quiet_at| *quiet_at > now());
                    let command = adapter
                        .as_ref()
                        .filter(|_| asks && turn_ended && quiet_at.is_none())
                        .and_then(|adapter| process.work_since(service, adapter, &session.id));
                    held = command
                        .filter(|_| holds)
                        .and_then(|since| process.command_holds(since, now()));
                    if !turn_ended {
                        Decision::Pending(reason)
                    } else if let Some(quiet_at) = quiet_at {
                        self.gates_due(&target.account, quiet_at);
                        Decision::Pending(reason)
                    } else if let Some(until) = held {
                        self.gates_due(&target.account, until);
                        Decision::Pending(reason)
                    } else if !process.writer.stop_if_unchanged(last_write) {
                        // Input that reached the tab since the check starts a new turn.
                        Decision::Pending(reason)
                    } else {
                        // The role header shows the reason the core recorded.
                        if let Some(mut adapter) = adapter {
                            adapter.cut = crate::agents::continuation::Cut {
                                turn: false,
                                command: command.is_some(),
                            };
                            if let Some(check) = &check {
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
                        Decision::Stop(
                            check,
                            account.map(|row| row.account.label),
                            plan.is_some_and(|plan| plan.plan.auto_move),
                            command.map(|_| match removed || free {
                                true => Cut::Ended,
                                false => Cut::EndedAtCost,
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
                trace(
                    check
                        .as_ref()
                        .and_then(gate::Check::reason)
                        .unwrap_or("account_removed_from_plan"),
                    "account.gate_stop",
                );
                // The move comes after the stop: until it is over, the agent is down on purpose.
                let moving = switching.then(|| self.gate_move(&session.id));
                self.stop_role_process(service, store, session, None, None)?;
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
                        Ok(true) => return Ok(()),
                        Ok(false) => service.trace("account.managed_successor_unavailable"),
                        Err(cause) => {
                            none_free = cause.code == ErrorCode::NoAccount;
                            service.trace("account.managed_successor_failed");
                        }
                    }
                }
                drop(moving);
                let after = self.told_down(service, store, &session.id, none_free);
                if let Some(agent) = &process.agent {
                    let label = label.as_deref();
                    let why = check.map_or(Stopped::Removed(label), |check| {
                        Stopped::Gate(check.kind, check.limit, label.unwrap_or_default())
                    });
                    let with_command = cut.map(|cut| match cut {
                        Cut::Ended => Stopped::WithCommand(&why),
                        Cut::EndedAtCost => Stopped::WithCommandAtCost(&why),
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
        use crate::wire::accounts::{LimitVerdict, MoveState, parse_limit_timestamp};
        let account = checked.account.as_str();
        let Some(process) = session.running().filter(|process| {
            process.generation == checked.generation && session.moving().is_none()
        }) else {
            return Ok(());
        };
        let waits = || now() < process.returns.lock().expect("returns poisoned").next;
        if waits() {
            return Ok(());
        }
        let input = process.writer.last_write();
        let reset_proved = |db: &Store, source: &str, reset: i64, window: &str| -> Result<bool> {
            let at = now();
            Ok(db
                .account(source)
                .map_err(store_failure)?
                .and_then(|row| row.account.limits)
                .is_some_and(|reading| {
                    reading.verdict_at(at, Some(service.accounts.limits.fresh_ms))
                        == LimitVerdict::Room
                        && parse_limit_timestamp(&reading.read_at)
                            .is_some_and(|read| read > reset && read <= at)
                        && reading.windows.iter().any(|observed| {
                            !observed.reached
                                && observed.used_percent.is_some()
                                && observed.name == window
                                && observed
                                    .resets_at
                                    .as_deref()
                                    .and_then(parse_limit_timestamp)
                                    .zip(
                                        observed
                                            .window_minutes
                                            .and_then(|minutes| i64::try_from(minutes).ok()),
                                    )
                                    .is_some_and(|(ends, minutes)| {
                                        ends.saturating_sub(minutes.saturating_mul(60_000)) == reset
                                    })
                        })
                }))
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
        let (project, source, generation, revision, reset, window, proved) = {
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
                return Ok(());
            };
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
            if !super::moves::managed_idle(self, session, &process, &adapter, input)
                || !process.writer.resting_since(input)
            {
                return Ok(());
            }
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
            let revision = plan.revision();
            let stop = db
                .claude_generation(&session.id, generation)
                .map_err(store_failure)?
                .filter(|adapter| adapter.failback_plan == Some(revision))
                .and_then(|adapter| adapter.binding.gate_stop);
            let Some((reset, window)) = stop
                .and_then(|stop| {
                    let reset = parse_limit_timestamp(stop.resets_at.as_deref()?)?;
                    Some((reset, stop.window?))
                })
                .filter(|(reset, _)| *reset <= now())
            else {
                return Ok(());
            };
            if keeps_task(&db, &role, &source)? {
                return Ok(());
            }
            let proved = reset_proved(&db, &source, reset, &window)?;
            (
                target.project,
                source,
                generation,
                revision,
                reset,
                window,
                proved,
            )
        };
        if !proved {
            let _ = service.read_account_limits(&source);
        }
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
                .filter(|plan| plan.revision() == revision)
                .filter(|_| {
                    super::moves::managed_idle(self, session, &process, &adapter, input)
                        && process.writer.resting_since(input)
                })
            else {
                return Ok(());
            };
            // Nobody asked for this return, so it waits for a command as a ceiling does.
            let here = db.account(account).map_err(store_failure)?;
            if turn_is_free(here.as_ref())
                && process
                    .work_since(service, &adapter, &session.id)
                    .and_then(|since| holds_until(since, now()))
                    .is_some()
            {
                return Ok(());
            }
            let role = super::roles::live_role(&db, &adapter.binding.role_id)?;
            let left = (source.as_str(), generation);
            if keeps_task(&db, &role.id, &source)?
                || super::managed_plan::failback_waits(&db, &plan, &role, account, left)?
            {
                return Ok(());
            }
            // Consume before ranking or launching. The original reset and
            // stop evidence remain available in the ended generation. Another
            // check can have been refused since this one began.
            if waits()
                || !reset_proved(&db, &source, reset, &window)?
                || !db
                    .consume_failback(&session.id, generation)
                    .map_err(store_failure)?
            {
                return Ok(());
            }
        }
        let moved = self.move_at_boundary(
            service,
            store,
            &session.id,
            process.generation,
            super::moves::ManagedBoundary::Failback {
                account: source,
                left: generation,
                input,
                revision,
            },
        );
        self.stays_down(service, store, &session.id);
        moved.map(drop)
    }

    /// The account that `left` ran on cannot take the session just now, for one because its client
    /// does not answer. The return stays due and is tried again (pick.md, "Failback").
    pub(super) fn return_later(
        &self,
        service: &Service,
        store: &SharedStore,
        session: &Session,
        (generation, account): (u64, &str),
        (left, revision, cause): (
            u64,
            crate::store::account_plan::AccountPlanRevision,
            &Failure,
        ),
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
        store
            .lock()
            .expect("store poisoned")
            .restore_failback(&session.id, left, revision)
            .map_err(store_failure)?;
        self.gates_due(account, next);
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
        // A start that ran nobody has no end that asks recovery to look, and a move may be all
        // that kept it from looking before.
        service.recovery.ended();
        after_stop(service, &store, terminal, none_free).unwrap_or_default()
    }

    /// Whether a stop of a gate is moving this agent now.
    pub(crate) fn gate_moves(&self, terminal: &str) -> bool {
        self.gate_clock
            .moving
            .lock()
            .expect("gate moves poisoned")
            .contains(terminal)
    }

    fn gate_move(&self, terminal: &str) -> GateMove {
        let mut moving = self.gate_clock.moving.lock().expect("gate moves poisoned");
        moving.insert(terminal.to_owned());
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
