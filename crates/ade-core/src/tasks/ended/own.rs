//! The stops that the core makes itself (tasks.md 2.4): the plan's check held the agent, a move of
//! the core's own lost it, it ended with the core, or a person stopped it. Nobody looks at a stopped
//! agent again, so each is told from here.
use super::*;
use std::collections::HashMap;

use crate::{
    accounts::gate::{self, managed},
    store::{EndReason, Episode, GenerationRecord, account_plan::AccountPlanMode},
    supervisor::{duty, now},
    wire::{
        accounts::{LimitGateState, MoveState},
        agents::{AccountClient, AdapterHandoverPhase, AdapterNote, AdapterState as AgentState},
    },
};

/// A stop of the core's own that nothing answers now, or a person's.
struct OwnStop {
    role: String,
    terminal: String,
    ended: GenerationRecord,
    since: Millis,
    reason: TaskWorkerEndedReason,
    evidence: TaskWorkerEndedEvidence,
    gate: Option<LimitGateKind>,
    until: Option<Timestamp>,
    /// The agent ended with the core, whose orderly stop left its intent (recovery.md).
    with_core: bool,
    /// It stood at its limit then.
    at_limit: bool,
    by_person: bool,
    no_client: bool,
}

impl OwnStop {
    /// `None` while the agent runs or a move answers the stop, and after the order of anybody but a
    /// person. Theirs also ends a move and a recovery.
    fn of(
        service: &Service,
        store: &Store,
        terminal: &str,
        moved: bool,
    ) -> Result<Option<Self>, StoreError> {
        use TaskWorkerEndedEvidence::{AdapterState, ProcessExit};
        use TaskWorkerEndedReason as Reason;
        let Some(row) = store
            .terminal(terminal)?
            .filter(|row| row.closed_at.is_none())
        else {
            return Ok(None);
        };
        let Some(role) = store.role_id(terminal)? else {
            return Ok(None);
        };
        let Some((ended, since)) = store
            .generation(terminal, row.generation)?
            .and_then(|generation| generation.ended_at.map(|at| (generation, at)))
        else {
            return Ok(None);
        };
        let started = store.claude_generation(terminal, row.generation)?;
        // A start that the core's move made after a stop of its own, and that ran nobody: that stop
        // is still why the agent is down, unless this generation was stopped for a reason itself.
        // Such a start can have failed before it had a client of its own.
        let before = match store.left_by_a_move(&role, terminal, ended.n, false)? {
            Some(left) => store.claude_generation(terminal, left)?,
            None => None,
        };
        let why = match (&started, &before) {
            (Some(started), Some(before))
                if started.binding.gate_stop.is_none() && !started.removed_from_plan =>
            {
                before
            }
            (Some(started), _) => started,
            (None, Some(before)) => before,
            (None, None) => return Ok(None),
        };
        let by_person = started.as_ref().is_some_and(|one| one.stopped_by_person);
        if !by_person
            && (store.running_move(&role)?.is_some()
                || store.unfinished_handover(&role)?.is_some()
                || store.return_stop(terminal, row.generation)?.is_some()
                || store
                    .recovery_mark(terminal, row.generation)?
                    .stop
                    .is_some()
                || service.pty.restarts(terminal))
        {
            return Ok(None);
        }
        let mut with_core = false;
        let at_limit = started
            .as_ref()
            .is_some_and(|one| one.ended_in == Some(AgentState::AtLimit));
        let (reason, evidence, gate, until) = match why.binding.gate_stop.clone() {
            _ if by_person => (Reason::StoppedByPerson, ProcessExit, None, None),
            Some(stop) if stop.gate == LimitGateKind::VendorLimit => {
                (Reason::AtLimit, AdapterState, None, stop.resets_at)
            }
            Some(stop) => (
                Reason::GateStop,
                AdapterState,
                Some(stop.gate),
                stop.resets_at,
            ),
            None if why.removed_from_plan => (Reason::AccountRemoved, AdapterState, None, None),
            // The account that the core moved the agent to did not take its session. An end that
            // is not the core's doing is told as it is written.
            None if moved
                && matches!(
                    ended.end_reason,
                    Some(EndReason::Closed | EndReason::SpawnFailed)
                ) =>
            {
                (Reason::Exited, ProcessExit, None, None)
            }
            // The person's close of the window leaves no intent.
            None if ended.end_reason == Some(EndReason::CoreStop)
                && store
                    .drains()?
                    .contains_key(&(terminal.to_owned(), ended.n)) =>
            {
                with_core = true;
                (Reason::Exited, ProcessExit, None, None)
            }
            None => return Ok(None),
        };
        // A reset that has passed is no time to show. The recovery can wait for the next one.
        let until = match until {
            _ if waits_for_sign_in(store, &role, ended.n)? => None,
            Some(until) if millis(&until).is_ok_and(|until| until > now()) => Some(until),
            Some(_) => next_reset(store, &role, ended.n)?,
            None => None,
        };
        Ok(Some(Self {
            role,
            terminal: terminal.into(),
            ended,
            since,
            reason,
            evidence,
            gate,
            until,
            with_core,
            at_limit,
            by_person,
            no_client: !why.binding.notes.contains(&AdapterNote::ManagedDialogue)
                && client_gone(service, why.binding.client),
        }))
    }

    fn stop(&self, store: &Store) -> Result<Stop, StoreError> {
        let at = now();
        Ok(Stop {
            until: self.until.clone(),
            gate: self.gate,
            goes_on: !self.by_person
                && !self.no_client
                && duty::brings_back(store, &self.role, &self.ended)?,
            ..Stop::new(self.reason, self.evidence, self.since, at)
        })
    }

    /// The recovery that goes on after an agent ended with the core. The start-up has opened or
    /// settled it before it tells anybody.
    fn recovery(&self, store: &Store) -> Result<Option<Episode>, StoreError> {
        if !self.with_core {
            return Ok(None);
        }
        let policy = store
            .recovery_policy(&self.role)?
            .filter(|policy| policy.writer().is_some());
        Ok(store.open_episode(&self.role)?.filter(|episode| {
            episode.current_generation == self.ended.n
                && policy.is_some_and(|policy| policy.revision == episode.revision)
        }))
    }
}

impl Store {
    /// The generation that a move or a handover of the core's own left, when that move started
    /// generation `n` and is still under way, or has failed (`under_way` false). The store links
    /// the two: the choice that started a generation names the move, and a handover names both.
    pub(crate) fn left_by_a_move(
        &self,
        role: &str,
        terminal: &str,
        n: u64,
        under_way: bool,
    ) -> Result<Option<u64>, StoreError> {
        use AdapterHandoverPhase as Phase;
        if let Some(choice) = self.pick_decision_of(terminal, n)?
            && let Some(moved) = self.account_move(&choice.op_id)?
            && moved.op_id.is_none()
            && match moved.state {
                MoveState::Done => false,
                MoveState::Failed => !under_way,
                _ => under_way,
            }
        {
            return Ok(Some(moved.generation));
        }
        Ok(self
            .latest_handover(role)?
            .filter(|one| {
                one.op_id == one.id
                    && one.terminal_id == terminal
                    && one.to_generation == Some(n)
                    && match one.phase {
                        Phase::Done | Phase::Cancelled => false,
                        Phase::Failed => !under_way,
                        _ => under_way,
                    }
            })
            .map(|one| one.from_generation))
    }
}

/// Tells whoever gave out the work that the core or a person has stopped this agent, once per stop.
/// It may be asked at any time after one. `moved`: a move of the core's own may have ended it.
pub(crate) fn own_stop(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    moved: bool,
) -> Result<(), TaskFault> {
    use TaskWorkerEndedReason as Reason;
    let Some(own) = OwnStop::of(service, store, terminal, moved).map_err(|_| internal())? else {
        return Ok(());
    };
    for id in store
        .task_open_for_role(&own.role)
        .map_err(|_| internal())?
    {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some(assignment) = assignments
            .iter()
            .find(|one| held_by(one, &own.role, &own.terminal, own.ended.n))
        else {
            continue;
        };
        let mut stop = own.stop(store).map_err(|_| internal())?;
        // The core, while it ran, was to go on with it, and nobody does now. At a limit with a
        // known reset nothing is told before that (`resets_due`); no time comes for one without.
        let left = own.with_core
            && !stop.goes_on
            && assignment.worker_ended.as_ref().is_some_and(|previous| {
                let undated = previous.until.is_none();
                match previous.reason {
                    Reason::AtLimit => undated && (previous.goes_on == Some(true) || own.at_limit),
                    _ => previous.goes_on == Some(true),
                }
            });
        match &assignment.worker_ended {
            Some(previous) if previous.reason == Reason::Exited => {}
            // It has not run since the person stopped it: a start again has failed.
            Some(previous) if previous.reason == Reason::StoppedByPerson && !own.by_person => {}
            // Its turn had ended before the core did.
            Some(previous)
                if own.with_core
                    && matches!(
                        previous.reason,
                        Reason::TurnEnded
                            | Reason::TurnFailed
                            | Reason::SignedOut
                            | Reason::Refused
                    ) => {}
            Some(previous) if previous.reason == Reason::NoAccount && !left && !own.by_person => {
                account_follows(service, store, terminal);
            }
            // The same stop, or a limit that it stood at already: only its client no longer goes on
            // by itself.
            Some(previous)
                if previous.reason == stop.reason
                    || (previous.reason == Reason::AtLimit
                        && (stop.reason == Reason::GateStop || (own.with_core && !left))) =>
            {
                stop.wait_over = previous.wait_over == Some(true);
                follow(service, store, &task, assignment, previous, &stop)?;
            }
            // A try of the recovery that ended with the core: what stands is the stop that it was
            // made for, which the recovery has put back.
            Some(previous)
                if !own.by_person
                    && own.with_core
                    && cleared(store, &id, &assignment.id)
                        .map_err(|_| internal())?
                        .is_some_and(|before| {
                            before.reason == previous.reason && before.at == previous.at
                        }) => {}
            previous => {
                // After its reset the limit is not what it stood at any more.
                stop.at_limit = own.by_person
                    && own.at_limit
                    && !previous.as_ref().is_some_and(|previous| {
                        previous.reason == Reason::LimitReset || previous.wait_over == Some(true)
                    });
                // Like an exit, it has the time of the end; the journal never goes back.
                let last = millis(&task.summary.updated_at).map_err(|_| internal())?;
                let at = own.since.max(last);
                let recovery = own.recovery(store).map_err(|_| internal())?;
                stop.goes_on |= recovery.is_some();
                // An attempt of a recovery that is still open: its stop has been told.
                if recovery.is_some_and(|episode| episode.generation != own.ended.n) {
                    write(service, store, &task, assignment, Some(stop.record(at)))?;
                } else {
                    tell(service, store, task, &assignments, assignment, &stop, at)?;
                }
            }
        }
    }
    service.pty.look_for_ended_limits();
    Ok(())
}

/// A try of the recovery has failed before it showed its session, so its process is not why the
/// agent is down. The record that its start cleared stands again with what holds now, without a row
/// or a notice (tasks.md 2.4). Call it once the episode waits again, or just before it gives up.
pub(crate) fn failed_try(service: &Service, store: &mut Store, episode: &Episode) {
    if stands_again(service, store, episode).is_err() {
        service.trace("tasks.failed_try_record_failed");
    }
}

fn stands_again(service: &Service, store: &mut Store, episode: &Episode) -> Result<(), TaskFault> {
    use TaskWorkerEndedReason as Reason;
    let (terminal, n) = (&episode.terminal_id, episode.current_generation);
    // A stop on a person's order during the try is that person's stop.
    let mark = store.recovery_mark(terminal, n).map_err(|_| internal())?;
    let Some(tried) = store.generation(terminal, n).map_err(|_| internal())? else {
        return Ok(());
    };
    if mark.stop.is_some() {
        return Ok(());
    }
    let removed = left_the_plan(store, episode).map_err(|_| internal())?;
    let goes_on = duty::brings_back(store, &episode.role_id, &tried).map_err(|_| internal())?;
    // While the account that a move left is signed out no reset of it is waited for, so no time is
    // promised; a wait for its sign-in promises no return either.
    let waits = waits_for_sign_in(store, &episode.role_id, n).map_err(|_| internal())?;
    let signed_out = match duty::left_bound(store, episode).map_err(|_| internal())? {
        Some(left) => duty::signed_out(store, &left.account).map_err(|_| internal())?,
        None => false,
    };
    for id in store
        .task_open_for_role(&episode.role_id)
        .map_err(|_| internal())?
    {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some(assignment) = assignments
            .iter()
            .find(|one| held_by(one, &episode.role_id, terminal, n))
        else {
            continue;
        };
        // The try leaves nothing, or the end of its own process.
        if assignment
            .worker_ended
            .as_ref()
            .is_some_and(|left| left.reason != Reason::Exited)
        {
            continue;
        }
        let Some(before) = cleared(store, &id, &assignment.id).map_err(|_| internal())? else {
            continue;
        };
        let ahead = before
            .until
            .clone()
            .filter(|until| millis(until).is_ok_and(|until| until > now()));
        let until = match before.reason {
            // The reset of an account that has left the plan brings nothing back.
            Reason::GateStop => match ahead.filter(|_| !removed) {
                Some(until) => Some(until),
                None => next_reset(store, &episode.role_id, n).map_err(|_| internal())?,
            },
            Reason::NoAccount => ahead,
            // A limit keeps its reset: the notice after it is told from the record.
            _ => before.until.clone(),
        };
        let record = TaskWorkerEnded {
            until: until.filter(|_| !waits && !signed_out),
            goes_on: (goes_on && !waits).then_some(true),
            // A new try was made: what was said of the one before it does not stand.
            try_failed: None,
            gave_up: None,
            ..before
        };
        write(service, store, &task, assignment, Some(record))?;
    }
    Ok(())
}

/// The one try that an announced reset allowed did not start, and nothing says when another can be
/// made: the record of the stop says so and promises nothing (recovery.md, "Limits and resets").
/// `None` where the agent has no record that could say it; else whether it says so only now.
pub(crate) fn one_try_failed(
    service: &Service,
    store: &mut Store,
    episode: &Episode,
) -> Option<bool> {
    marks_failed(service, store, episode).unwrap_or_else(|_| {
        service.trace("tasks.failed_try_record_failed");
        Some(false)
    })
}

/// The recovery gave up after its three tries: the record of the stop says that only a person
/// starts the agent now (recovery.md, "Limits and resets").
pub(crate) fn gave_up(service: &Service, store: &mut Store, episode: &Episode) {
    if marks_given_up(service, store, episode).is_err() {
        service.trace("tasks.failed_try_record_failed");
    }
}

fn marks_given_up(
    service: &Service,
    store: &mut Store,
    episode: &Episode,
) -> Result<(), TaskFault> {
    use TaskWorkerEndedReason as Reason;
    let (terminal, n) = (&episode.terminal_id, episode.current_generation);
    for id in store
        .task_open_for_role(&episode.role_id)
        .map_err(|_| internal())?
    {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let told = assignments
            .iter()
            .filter(|one| held_by(one, &episode.role_id, terminal, n))
            .find_map(|one| Some((one, one.worker_ended.as_ref()?)));
        let Some((assignment, ended)) = told.filter(|(_, ended)| {
            matches!(
                ended.reason,
                Reason::GateStop | Reason::AtLimit | Reason::NoAccount | Reason::LimitReset
            )
        }) else {
            continue;
        };
        let record = TaskWorkerEnded {
            gave_up: Some(true),
            try_failed: None,
            goes_on: None,
            wait_over: None,
            ..ended.clone()
        };
        write(service, store, &task, assignment, Some(record))?;
    }
    Ok(())
}

/// The check that the row's second line names, while it holds for a person's start of this agent
/// now, on the role's account: the bound that adehq stopped it at, or the client's own limit. Any
/// other cause of a stop cannot be judged again on that account, so it is not named.
fn named_bound(
    service: &Service,
    store: &Store,
    project: &str,
    assignment: &TaskAssignment,
) -> Result<Option<gate::Check>, StoreError> {
    let (TaskHolder::Role { role_id }, Some(last), Some(ended)) = (
        &assignment.holder,
        assignment.generations.last(),
        &assignment.worker_ended,
    ) else {
        return Ok(None);
    };
    let cause = match (ended.reason, ended.gate) {
        (TaskWorkerEndedReason::AtLimit, _) => LimitGateKind::VendorLimit,
        (TaskWorkerEndedReason::GateStop, Some(gate)) => gate,
        _ => return Ok(None),
    };
    let Some(account) = store.role_account(role_id, last.client)? else {
        return Ok(None);
    };
    let Some(row) = store.account(&account)? else {
        return Ok(None);
    };
    let (limits, at) = (&service.accounts.limits, now());
    let checks = gate::asked_checks(limits, store, &row, Some(project), at, limits.fresh_ms)?;
    // Both shares of a project are told in the same words.
    let share = |kind| {
        matches!(
            kind,
            LimitGateKind::ProjectShare | LimitGateKind::FiveHourShare
        )
    };
    Ok(checks.into_iter().find(|check| {
        check.gate.state == LimitGateState::At
            && (check.kind == cause || share(check.kind) && share(cause))
    }))
}

/// Fills in what is judged anew at every serving of a task whose recovery gave up, so that a limit
/// which a person has raised, or which has reset since, is not told any more.
pub(crate) fn judge_bounds(
    service: &Service,
    store: &Store,
    project: &str,
    assignments: &mut [TaskAssignment],
) {
    for one in assignments {
        let given_up = one.state == TaskAssignmentState::Open
            && (one.worker_ended.as_ref()).is_some_and(|ended| ended.gave_up == Some(true));
        if !given_up {
            continue;
        }
        let bound = named_bound(service, store, project, one).unwrap_or_else(|_| {
            service.trace("tasks.bound_judgement_failed");
            None
        });
        if let Some(ended) = &mut one.worker_ended {
            // A return that is promised again means that nothing was given up.
            if ended.goes_on == Some(true) {
                ended.gave_up = None;
            } else if let Some(bound) = bound {
                ended.bound_holds = Some(true);
                // The time that the row names is that of the limit as it holds now.
                ended.until = bound.gate.resets_at;
            }
        }
    }
}

/// What was said of each given up assignment of a task: whether its limit holds, and until when.
pub(crate) type Bounds = Vec<(String, Option<bool>, Option<Timestamp>)>;

/// Sends a task again once that answer has changed for one of its assignments. `seen` keeps what
/// was answered last. The first look sends too: a limit can have changed between the serving that a
/// window read and this look.
pub(crate) fn follow_bounds(
    service: &Service,
    store: &Store,
    seen: &mut HashMap<String, Bounds>,
) -> Result<(), TaskFault> {
    let mut found = HashMap::new();
    for id in store.tasks_given_up().map_err(|_| internal())? {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let mut assignments = chain::assignments(store, &task)?;
        judge_bounds(service, store, &task.summary.project_id, &mut assignments);
        let said: Bounds = assignments
            .iter()
            .filter_map(|one| {
                let ended = one.worker_ended.as_ref()?;
                (ended.gave_up == Some(true))
                    .then(|| (one.id.clone(), ended.bound_holds, ended.until.clone()))
            })
            .collect();
        if seen.get(&id) != Some(&said) {
            show(service, store, &id);
        }
        found.insert(id, said);
    }
    *seen = found;
    Ok(())
}

/// A person has to act before any start: the record of the stop asks for none meanwhile. The mark
/// of the failed try stays, and says it again once the recovery waits for a reading.
pub(crate) fn failed_try_waits(service: &Service, store: &mut Store, episode: &Episode) {
    if takes_back(service, store, episode).is_err() {
        service.trace("tasks.failed_try_record_failed");
    }
}

fn takes_back(service: &Service, store: &mut Store, episode: &Episode) -> Result<(), TaskFault> {
    let (terminal, n) = (&episode.terminal_id, episode.current_generation);
    for id in store
        .task_open_for_role(&episode.role_id)
        .map_err(|_| internal())?
    {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let told = assignments
            .iter()
            .filter(|one| held_by(one, &episode.role_id, terminal, n))
            .find_map(|one| Some((one, one.worker_ended.as_ref()?)));
        let Some((assignment, previous)) = told.filter(|(_, ended)| ended.try_failed == Some(true))
        else {
            continue;
        };
        let ended = TaskWorkerEnded {
            try_failed: None,
            ..previous.clone()
        };
        write(service, store, &task, assignment, Some(ended))?;
    }
    Ok(())
}

fn marks_failed(
    service: &Service,
    store: &mut Store,
    episode: &Episode,
) -> Result<Option<bool>, TaskFault> {
    use TaskWorkerEndedReason as Reason;
    let (terminal, n) = (&episode.terminal_id, episode.current_generation);
    let mut only_now = None;
    for id in store
        .task_open_for_role(&episode.role_id)
        .map_err(|_| internal())?
    {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let told = assignments
            .iter()
            .filter(|one| held_by(one, &episode.role_id, terminal, n))
            .find_map(|one| Some((one, one.worker_ended.as_ref()?)));
        let Some((assignment, ended)) = told.filter(|(_, ended)| {
            matches!(
                ended.reason,
                Reason::GateStop | Reason::AtLimit | Reason::NoAccount | Reason::LimitReset
            )
        }) else {
            continue;
        };
        let first = ended.try_failed != Some(true);
        if first {
            let failed = TaskWorkerEnded {
                try_failed: Some(true),
                until: None,
                goes_on: None,
                ..ended.clone()
            };
            write(service, store, &task, assignment, Some(failed))?;
        }
        only_now = Some(only_now == Some(true) || first);
    }
    Ok(only_now)
}

/// What stood on the assignment when its newest session was written into it.
fn cleared(
    store: &Store,
    task: &str,
    assignment: &str,
) -> Result<Option<TaskWorkerEnded>, StoreError> {
    Ok(store
        .last_session_change(task, assignment)?
        .and_then(|event| event.data.worker_ended))
}

/// Whether the account of the stop that the recovery was opened for has left the project's plan.
fn left_the_plan(store: &Store, episode: &Episode) -> Result<bool, StoreError> {
    let Some(account) = store.claude_account(&episode.terminal_id, episode.generation)? else {
        return Ok(false);
    };
    let saved = store.project_account_plan(&episode.project_id)?;
    Ok(saved.mode == AccountPlanMode::Managed
        && managed::entry(&saved.plan, &account.account_id).is_none())
}

/// Whether the recovery of the agent which ended as generation `n` waits for a sign-in: no time is
/// promised then.
fn waits_for_sign_in(store: &Store, role: &str, n: u64) -> Result<bool, StoreError> {
    Ok(store.open_episode(role)?.is_some_and(|episode| {
        episode.current_generation == n && episode.wait_reason.as_deref() == Some("sign_in")
    }))
}

/// The reset that the recovery of the agent which ended as generation `n` waits for.
fn next_reset(store: &Store, role: &str, n: u64) -> Result<Option<Timestamp>, StoreError> {
    let episode = store.open_episode(role)?.filter(|episode| {
        episode.current_generation == n
            && matches!(episode.wait_reason.as_deref(), Some("limit" | "gate"))
    });
    Ok(episode
        .and_then(|episode| episode.wait_due_at)
        .filter(|until| *until > now())
        .map(timestamp))
}

/// The recovery waits for a later reset than the one that was told and has passed: the record of
/// that stop follows it, without a row or a notice. A limit of the vendor's own has a notice of its
/// own after its reset and is left to it. A try that has run has cleared the record.
pub(crate) fn reset_follows(service: &Service, store: &mut Store, terminal: &str) {
    if follow_reset(service, store, terminal).is_err() {
        service.trace("tasks.reset_follow_failed");
    }
}

fn follow_reset(service: &Service, store: &mut Store, terminal: &str) -> Result<(), TaskFault> {
    let (Some(role), Some(row)) = (
        store.role_id(terminal).map_err(|_| internal())?,
        store.terminal(terminal).map_err(|_| internal())?,
    ) else {
        return Ok(());
    };
    // A wait for a sign-in has no time and promises no return, so the record of the stop has neither.
    let timeless = waits_for_sign_in(store, &role, row.generation).map_err(|_| internal())?;
    let until = next_reset(store, &role, row.generation).map_err(|_| internal())?;
    if until.is_none() && !timeless {
        return Ok(());
    }
    // After the sign-in the time comes back to the record that gave it up.
    let signed_in_again = !timeless
        && match store.open_episode(&role).map_err(|_| internal())? {
            Some(episode) => store
                .waited_for_sign_in(&role, &episode.id)
                .map_err(|_| internal())?,
            None => false,
        };
    for id in store.task_open_for_role(&role).map_err(|_| internal())? {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let told = assignments.iter().find_map(|one| {
            let mine = one.state == TaskAssignmentState::Open
                && matches!(one.purpose, TaskPurpose::Work | TaskPurpose::Review)
                && matches!(&one.holder, TaskHolder::Role { role_id } if *role_id == role);
            let ended = one.worker_ended.as_ref().filter(|_| mine)?;
            let passed = ended.until.as_deref().and_then(|until| millis(until).ok());
            let follows = match passed {
                _ if timeless => passed.is_some() || promises(ended),
                Some(passed) => ended.reason == TaskWorkerEndedReason::GateStop && passed <= now(),
                // One without a time lost it to a try that failed or to a wait for a sign-in. A
                // limit of the vendor's own takes it back after the latter: without a time its
                // notice would never come.
                None => {
                    ended.reason == TaskWorkerEndedReason::GateStop
                        || ended.try_failed == Some(true)
                        || signed_in_again
                            && ended.wait_over != Some(true)
                            && ended.reason == TaskWorkerEndedReason::AtLimit
                }
            };
            follows.then_some((one, ended))
        });
        let Some((assignment, previous)) = told else {
            continue;
        };
        // What the wait for a sign-in took comes back with the time.
        let goes_on = match previous.reason {
            TaskWorkerEndedReason::GateStop | TaskWorkerEndedReason::AtLimit if timeless => None,
            TaskWorkerEndedReason::GateStop | TaskWorkerEndedReason::AtLimit if signed_in_again => {
                let ended = store
                    .generation(terminal, row.generation)
                    .map_err(|_| internal())?;
                match ended {
                    Some(ended) => duty::brings_back(store, &role, &ended)
                        .map_err(|_| internal())?
                        .then_some(true),
                    None => previous.goes_on,
                }
            }
            _ if previous.try_failed == Some(true) => {
                let ended = store
                    .generation(terminal, row.generation)
                    .map_err(|_| internal())?;
                match ended {
                    Some(ended) => duty::brings_back(store, &role, &ended)
                        .map_err(|_| internal())?
                        .then_some(true),
                    None => previous.goes_on,
                }
            }
            _ => previous.goes_on,
        };
        let ended = TaskWorkerEnded {
            until: until.clone(),
            goes_on,
            ..previous.clone()
        };
        write(service, store, &task, assignment, Some(ended))?;
    }
    Ok(())
}

/// Whether the record says that adehq brings the agent back from a bound or a limit.
fn promises(ended: &TaskWorkerEnded) -> bool {
    ended.goes_on == Some(true)
        && matches!(
            ended.reason,
            TaskWorkerEndedReason::GateStop | TaskWorkerEndedReason::AtLimit
        )
}

/// What follows a stop of the core's own, from the same sources as the record of that stop. An agent
/// without open work has no record, and the person hears of its stop all the same.
#[derive(Default)]
pub(crate) struct AfterStop {
    /// No account can take the agent (`no_account`): the core only tries again, and a time without
    /// that is the end of a hold.
    pub(crate) no_account: bool,
    pub(crate) goes_on: bool,
    pub(crate) until: Option<Timestamp>,
}

/// Whether no start of this client can be made now: its program is not found. There is nothing to
/// bring its agent back with, so nothing says that it comes back.
fn client_gone(service: &Service, client: AccountClient) -> bool {
    let preferred = (client == AccountClient::Codex)
        .then(|| service.preferred_codex_launcher())
        .flatten();
    preferred.is_none()
        && service
            .platform
            .shells
            .base_environment(false)
            .is_ok_and(|env| {
                crate::clients::start::find(&service.platform, client, &env.env).is_err()
            })
}

/// `none_free`: the core has looked for another account and found none.
pub(crate) fn after_stop(
    service: &Service,
    store: &Store,
    terminal: &str,
    none_free: bool,
) -> Result<AfterStop, StoreError> {
    let (Some(role), Some(row)) = (store.role_id(terminal)?, store.terminal(terminal)?) else {
        return Ok(AfterStop::default());
    };
    let own = OwnStop::of(service, store, terminal, true)?;
    let block = store.active_move_block(terminal)?;
    let full = own
        .as_ref()
        .is_some_and(|own| own.reason == TaskWorkerEndedReason::AtLimit);
    if block.is_some() || (none_free && full) {
        let way = WayOn::of(store, &role, terminal, block.as_ref())?;
        return Ok(AfterStop {
            no_account: true,
            goes_on: way.goes_on,
            until: way.until,
        });
    }
    // While the recovery waits for a sign-in no return is promised, as in the record.
    let waits = waits_for_sign_in(store, &role, row.generation)?;
    let goes_on = match store.generation(terminal, row.generation)? {
        Some(ended) if !waits && !own.as_ref().is_some_and(|own| own.no_client) => {
            duty::brings_back(store, &role, &ended)?
        }
        _ => false,
    };
    Ok(AfterStop {
        no_account: false,
        goes_on,
        until: own.and_then(|own| own.until),
    })
}

/// Start-up: the previous core can have ended between such a stop and its notice, while it still
/// looked for another account or moved the agent, and an orderly stop of it ended every agent that
/// ran. The recovery has read the intents of that stop by now, and they are gone only after this.
/// Whether everything is told.
pub(crate) fn untold(service: &Service, store: &mut Store) -> bool {
    let told = store
        .ended_with_work()
        .map_err(|_| internal())
        .and_then(|tabs| {
            tabs.iter().try_for_each(|terminal| {
                let moved = lost_in_a_move(store, terminal).map_err(|_| internal())?;
                own_stop(service, store, terminal, moved)
            })
        });
    if told.is_err() {
        service.trace("tasks.own_stop_failed");
    }
    told.is_ok()
}

/// Whether the agent ended within a move or a handover of the core's own that has failed, as
/// start-up settles one that the end of the core cut short. Somebody's order has an operation.
fn lost_in_a_move(store: &Store, terminal: &str) -> Result<bool, StoreError> {
    let (Some(role), Some(row)) = (store.role_id(terminal)?, store.terminal(terminal)?) else {
        return Ok(false);
    };
    let Some(ended) = store
        .generation(terminal, row.generation)?
        .and_then(|generation| generation.ended_at)
    else {
        return Ok(false);
    };
    let within = |began: Millis, over: Option<Millis>| {
        began <= ended && over.is_some_and(|over| ended <= over)
    };
    let moved = store.latest_account_move(terminal)?.is_some_and(|one| {
        one.op_id.is_none()
            && one.state == MoveState::Failed
            && within(one.created_at, one.finished_at)
    });
    let handed_over = store.latest_handover(&role)?.is_some_and(|one| {
        one.op_id == one.id
            && one.phase == AdapterHandoverPhase::Failed
            && one.terminal_id == terminal
            && within(one.created_at, one.ended_at)
    });
    Ok(moved || handed_over)
}
