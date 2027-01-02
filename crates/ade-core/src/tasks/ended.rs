use super::{
    TaskFault, chain,
    stop_text::{NO_ROOM, StopText, move_refusal, reason_name, subject_ref},
};
use crate::{
    agents::{
        claude::Generation,
        turn_end::{Left, OwnWork, TurnEnd, TurnOutcome},
        waits::{self, Asked, DECIDE_BOUND, OWN_MOVE_BOUND, Tab},
    },
    ipc::{Caller, internal},
    store::{
        Change, Millis, MoveCoverage, MoveLetter, Store, StoreError, TerminalRecord,
        tasks::{TaskMutation, TaskRecord, TaskWrite, millis},
    },
    supervisor::{Service, timestamp},
    wire::{
        accounts::{AccountMoveBlocked, AccountMoveSkip, LimitGateKind},
        agents::{AccountClient, AdapterLimitKind, AdapterRole, AdapterState, RecoveryCause},
        common::Timestamp,
        events::SubscriptionData,
        tasks::*,
        terminals::{WaitReason, Waits},
    },
};

mod again;
mod down;
mod own;
mod press;
mod warn;
mod way_on;
pub(crate) use again::started_again;
pub(crate) use down::resets_due;
pub(crate) use own::{
    AfterStop, after_stop, failed_try, failed_try_waits, one_try_failed, own_stop, reset_follows,
    tell_untold, untold,
};
pub(crate) use press::{failed_press, stood};
use way_on::WayOn;
pub(crate) use way_on::{account_follows, account_follows_at, limit_goes_on};

/// A person at the tab may answer, sign in or write; then nobody else has to hear of it.
const PERSON_BOUND: Millis = 60_000;
/// The client itself says that its turn is over and that nothing of its own goes on.
const REPORTED_END_BOUND: Millis = 60_000;
/// The longest code of a client that the record keeps.
const CODE_CHARS: usize = 64;

pub(crate) fn generation_changes(
    store: &Store,
    role: &AdapterRole,
    row: &TerminalRecord,
    cause: TaskEventDataCause,
) -> Result<chain::Changes, TaskFault> {
    let mut changes = Vec::new();
    for id in store
        .task_open_for_role(&role.id)
        .map_err(crate::store::dispatch_journal::at!())?
    {
        let mut task = chain::find(store, &Caller::Owner, "agent.relaunch", &id)?;
        let mut mutation = TaskMutation::default();
        let assignments = chain::assignments(store, &task)?;
        for assignment in assignments.iter().filter(|assignment| {
            assignment.state == TaskAssignmentState::Open
                && matches!(&assignment.holder, TaskHolder::Role { role_id } if role_id == &role.id)
        }) {
            mutation.writes.push(TaskWrite::Generation(
                assignment.id.clone(),
                chain::generation(role, row, row.updated_at),
            ));
            chain::event(
                &mut task,
                &mut mutation,
                TaskEventKind::SessionChanged,
                TaskActor::Core,
                row.updated_at,
                TaskEventData {
                    assignment_id: Some(assignment.id.clone()),
                    cause: Some(cause),
                    // What the new generation clears: a try of the recovery that fails puts it
                    // back (`own::failed_try`).
                    worker_ended: assignment.worker_ended.clone(),
                    ..Default::default()
                },
            );
        }
        changes.push((task, mutation));
    }
    Ok(changes)
}

#[derive(Clone, Copy)]
pub(crate) struct Activity {
    pub(crate) latest: Option<Millis>,
    pub(crate) confirmed_idle: bool,
    pub(crate) turn_report: bool,
    pub(crate) waiting: bool,
}

/// One stop that holds now, and when it is told (tasks.md 2.4).
struct Stop {
    reason: TaskWorkerEndedReason,
    evidence: TaskWorkerEndedEvidence,
    since: Millis,
    due: Millis,
    wait: Option<String>,
    until: Option<Timestamp>,
    gate: Option<LimitGateKind>,
    goes_on: bool,
    error: Option<String>,
    /// `no_account`: a model without capacity, and no hold. Only the notice says it.
    overloaded: bool,
    /// `no_account`: a hold or an overload is over, and nobody goes on. `at_limit`: the reset was
    /// due, nothing proves that it came, and the agent did not go on.
    wait_over: bool,
    /// `stopped_by_person`: it stood at its limit then.
    at_limit: bool,
    /// `no_account`: the client of another account that did not say who is signed in.
    unanswered: Option<AccountClient>,
}

impl Stop {
    fn new(
        reason: TaskWorkerEndedReason,
        evidence: TaskWorkerEndedEvidence,
        since: Millis,
        due: Millis,
    ) -> Self {
        Self {
            reason,
            evidence,
            since,
            due,
            wait: None,
            until: None,
            gate: None,
            goes_on: false,
            error: None,
            overloaded: false,
            wait_over: false,
            at_limit: false,
            unanswered: None,
        }
    }

    fn record(&self, at: Millis) -> TaskWorkerEnded {
        TaskWorkerEnded {
            reason: self.reason,
            evidence: self.evidence,
            at: timestamp(at),
            since: None,
            wait: self.wait.clone(),
            until: self.until.clone(),
            gate: self.gate,
            goes_on: self.goes_on.then_some(true),
            wait_over: self.wait_over.then_some(true),
            try_failed: None,
            at_limit: self.at_limit.then_some(true),
            error: self.error.clone(),
            unanswered: self.unanswered,
        }
    }
}

/// What the core knows about the live generation of one assignment at one moment.
struct Look<'a> {
    terminal: &'a str,
    adapter: &'a Generation,
    activity: Activity,
    project: &'a str,
    task: &'a str,
    asked: &'a Asked,
    wait: Option<Waits>,
    deciding_limit_move: bool,
    /// When this generation got the assignment.
    started: Millis,
    /// The time of this look.
    at: Millis,
    state_since: Millis,
    /// The end of the last wait of this generation other than the one that it keeps open for its
    /// mail.
    last_wait_end: Option<Millis>,
    /// The last output, input, report, change of state or end of a wait.
    last: Millis,
    quiet_ms: Millis,
    /// The last sign that the client itself gave, and what the tab's processes said last.
    life: Option<Millis>,
    left: Option<Left>,
}

impl Look<'_> {
    /// The first reason of the table that holds. One that is not due yet keeps the later ones
    /// back, so that a stop is not told under a weaker name first.
    fn stop(&self, store: &Store) -> Result<Option<Stop>, StoreError> {
        use TaskWorkerEndedEvidence::AdapterState as Shown;
        use TaskWorkerEndedReason as Reason;
        let binding = &self.adapter.binding;
        if binding.state == AdapterState::Ended {
            return Ok(None);
        }
        let end = self.adapter.turn.end.as_ref();
        let outcome = end.map(|end| end.outcome);
        let role = &binding.role_id;
        let moving =
            store.running_move(role)?.is_some() || store.unfinished_handover(role)?.is_some();
        if let Some(wait) = &self.wait {
            let reason = match wait.reason {
                WaitReason::Question => Some(Reason::NeedsAnswer),
                WaitReason::Permission | WaitReason::HooksQuestion => Some(Reason::NeedsApproval),
                _ => None,
            };
            if let Some(reason) = reason {
                let since = millis(&wait.since)?;
                return Ok(Some(Stop {
                    wait: Some(wait.id.clone()),
                    ..Stop::new(reason, Shown, since, self.after_person(since, PERSON_BOUND))
                }));
            }
        }
        // A move or a handover is somebody's answer to the stop.
        if moving {
            return Ok(None);
        }
        match (end, outcome) {
            (Some(end), Some(TurnOutcome::Refused)) => {
                return Ok(Some(self.broken(Reason::Refused, end)));
            }
            (Some(end), Some(TurnOutcome::SignedOut)) => {
                return Ok(Some(self.broken(Reason::SignedOut, end)));
            }
            _ => {}
        }
        if let Some(wait) = &self.wait
            && let Some(stop) = self.waits(store, wait)?
        {
            return Ok(Some(stop));
        }
        if self.usage_limit() {
            if self.deciding_limit_move {
                return Ok(None);
            }
            // The person has written to it after the reset: the turn that follows decides.
            let answered = self
                .asked
                .reset
                .is_some_and(|reset| reset.stands && reset.written);
            return Ok(if answered {
                None
            } else {
                Some(self.at_limit(store)?)
            });
        }
        if let (Some(end), Some(TurnOutcome::Failed)) = (end, outcome) {
            return Ok(Some(self.broken(Reason::TurnFailed, end)));
        }
        self.turn_over(store)
    }

    /// The wait of the tab that is a stop in its own right, told as it begins.
    fn waits(&self, store: &Store, wait: &Waits) -> Result<Option<Stop>, StoreError> {
        use TaskWorkerEndedReason as Reason;
        let reason = match wait.reason {
            WaitReason::LimitReset => Reason::LimitReset,
            WaitReason::MoveBlocked => Reason::NoAccount,
            WaitReason::ResumedIdle => Reason::ResumedIdle,
            WaitReason::StartUnconfirmed => Reason::StartUnconfirmed,
            _ => return Ok(None),
        };
        let began = millis(&wait.since)?;
        let since = match (reason, self.asked.reset) {
            // The wait has the id and the time of its limit.
            (Reason::LimitReset, Some(reset)) => reset.at,
            _ => began,
        };
        let way = if reason == Reason::NoAccount {
            let block = store.active_move_block(self.terminal)?;
            let role = &self.adapter.binding.role_id;
            WayOn::of(store, role, self.terminal, block.as_ref(), self.at)?
        } else {
            WayOn::default()
        };
        Ok(Some(Stop {
            wait: Some(wait.id.clone()),
            until: way.until,
            goes_on: way.goes_on,
            overloaded: way.overloaded,
            unanswered: way.unanswered,
            wait_over: way.wait_over,
            ..Stop::new(reason, TaskWorkerEndedEvidence::AdapterState, since, began)
        }))
    }

    fn usage_limit(&self) -> bool {
        let binding = &self.adapter.binding;
        binding.state == AdapterState::AtLimit
            && binding
                .limit
                .as_ref()
                .is_some_and(|limit| limit.kind == AdapterLimitKind::UsageLimit)
    }

    fn at_limit(&self, store: &Store) -> Result<Stop, StoreError> {
        let binding = &self.adapter.binding;
        let own_move =
            if waits::can_try_move(store, self.project, self.terminal, self.adapter.generation)? {
                OWN_MOVE_BOUND
            } else {
                0
            };
        // Claude Code can go on by itself in a terminal, but it does not say whether it will.
        let by_core = matches!(
            binding.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) && self.adapter.carried().is_none_or(|one| !one.by_person)
            && store
                .recovery_policy(&binding.role_id)?
                .is_some_and(|policy| policy.writes_after(RecoveryCause::Reset));
        let until = match self.asked.reset {
            // Where room ended the limit, the time in hand is that of the answer, which is no
            // reset: the record keeps the one that the stop names, and none where it names none.
            Some(reset) if !self.asked.by_room => Some(reset.at),
            _ => binding
                .limit
                .as_ref()
                .and_then(|limit| limit.resets_at.as_deref())
                .map(millis)
                .transpose()?
                .or_else(|| self.adapter.carried().and_then(|carried| carried.resets_at)),
        };
        // Once the reset has passed, the core first finds out whether the agent stands after it.
        let decides = until
            .filter(|until| *until <= self.at)
            .map(|until| until.max(self.started).saturating_add(DECIDE_BOUND));
        Ok(Stop {
            until: until.map(timestamp),
            goes_on: by_core,
            wait_over: decides.is_some_and(|bound| bound <= self.at),
            ..Stop::new(
                TaskWorkerEndedReason::AtLimit,
                TaskWorkerEndedEvidence::AdapterState,
                self.state_since,
                decides.unwrap_or_else(|| self.state_since.saturating_add(own_move)),
            )
        })
    }

    /// The last turn ended with an error of the client.
    fn broken(&self, reason: TaskWorkerEndedReason, end: &TurnEnd) -> Stop {
        Stop {
            error: end
                .code
                .as_ref()
                .map(|code| code.chars().take(CODE_CHARS).collect()),
            ..Stop::new(
                reason,
                TaskWorkerEndedEvidence::TurnError,
                end.at,
                self.after_person(end.at, PERSON_BOUND),
            )
        }
    }

    /// Input in the tab starts the time again.
    fn after_person(&self, since: Millis, bound: Millis) -> Millis {
        since
            .max(self.started)
            .max(self.adapter.last_input().unwrap_or(since))
            .saturating_add(bound)
    }

    /// The turn is over and nothing was handed in. An end that nothing proves is none: the warning
    /// `silent` comes at its time.
    fn turn_over(&self, store: &Store) -> Result<Option<Stop>, StoreError> {
        let turn = &self.adapter.turn;
        if self.activity.waiting
            || turn.own_work() == OwnWork::GoesOn
            || matches!(self.left, Some(Left::Work | Left::Unread))
        {
            return Ok(None);
        }
        let Some(evidence) = self.end_evidence() else {
            return Ok(None);
        };
        let question = store.own_question(self.task, &self.adapter.binding.role_id)?;
        if question.open {
            return Ok(None);
        }
        let answered = question.answered_at.unwrap_or(self.started);
        let quiet = self.last.max(answered).saturating_add(self.quiet_ms);
        let (since, due) = match &turn.end {
            Some(end) if turn.left_nothing() && end.at >= self.started => (
                end.at,
                self.after_person(end.at, REPORTED_END_BOUND).max(
                    answered
                        .max(self.last_wait_end.unwrap_or(answered))
                        .saturating_add(REPORTED_END_BOUND),
                ),
            ),
            Some(end) => (end.at, quiet),
            None => (self.last, quiet),
        };
        Ok(Some(Stop::new(
            TaskWorkerEndedReason::TurnEnded,
            evidence,
            since,
            due,
        )))
    }

    /// What says that the turn is over. `None`: the client did not say so.
    fn end_evidence(&self) -> Option<TaskWorkerEndedEvidence> {
        use TaskWorkerEndedEvidence as Evidence;
        let binding = &self.adapter.binding;
        Some(match binding.client {
            AccountClient::ClaudeCode if self.activity.confirmed_idle => Evidence::ConfirmedIdle,
            AccountClient::Codex if self.activity.turn_report => Evidence::TurnReport,
            AccountClient::QwenCode | AccountClient::Antigravity
                if binding.state == AdapterState::WaitingInput =>
            {
                Evidence::AdapterState
            }
            _ if self.adapter.turn.end.is_some() => Evidence::TurnReport,
            _ => return None,
        })
    }

    /// Whether the stop that is on record still stands (tasks.md 2.4, rule 1): one wait of the tab
    /// by its id, one limit, or one ended turn.
    fn stands(&self, previous: &TaskWorkerEnded) -> bool {
        use TaskWorkerEndedReason as Reason;
        if self.keeps_limit(previous) || self.takes_up_limit_soon(previous) {
            return true;
        }
        if let Some(id) = &previous.wait {
            return self.wait.as_ref().is_some_and(|wait| &wait.id == id);
        }
        let Ok(recorded) = millis(&previous.at) else {
            return false;
        };
        if previous.reason == Reason::AtLimit {
            return self.adapter.binding.state == AdapterState::AtLimit
                && self.state_since <= recorded;
        }
        match &self.adapter.turn.end {
            Some(end) => end.at <= recorded,
            None => self.last <= recorded,
        }
    }

    /// The session is just being resumed at the limit of this record.
    fn takes_up_limit_soon(&self, previous: &TaskWorkerEnded) -> bool {
        use TaskWorkerEndedReason::{AtLimit, LimitReset};
        matches!(previous.reason, AtLimit | LimitReset) && self.adapter.takes_up_limit_soon()
    }

    /// Whether the record and this stop are of one limit, also over a restart of the session.
    fn one_limit(&self, previous: &TaskWorkerEnded, stop: &Stop) -> bool {
        use TaskWorkerEndedReason::{AtLimit, LimitReset};
        let of_a_limit = |reason: TaskWorkerEndedReason| matches!(reason, AtLimit | LimitReset);
        of_a_limit(previous.reason)
            && of_a_limit(stop.reason)
            && self.adapter.binding.state == AdapterState::AtLimit
            && match &previous.wait {
                Some(id) => *id == self.adapter.limit_reset_id(self.state_since),
                None => millis(&previous.at).is_ok_and(|recorded| self.state_since <= recorded),
            }
    }

    /// What becomes of the record of a limit that somebody has been told of. After the reset one
    /// notice says that the agent did not go on; a proof that comes later changes only the words.
    fn limit_after(&self, previous: &TaskWorkerEnded, stop: &Stop) -> After {
        use TaskWorkerEndedReason::LimitReset;
        let proved = |reason: TaskWorkerEndedReason| reason == LimitReset;
        let told = proved(previous.reason) || previous.wait_over == Some(true);
        let late = proved(stop.reason) || stop.wait_over;
        // The core finds out again after each of its starts, and proves a reset once more.
        let passed = || {
            let until = stop.until.as_deref().and_then(|until| millis(until).ok());
            until.is_some_and(|until| until <= self.at)
        };
        match (told, late) {
            (false, true) => After::Tells,
            (true, true) if proved(stop.reason) || !proved(previous.reason) => After::Follows,
            (true, true) => After::Stays,
            (true, false) if passed() => After::Stays,
            // The vendor has moved the reset.
            (true, false) if proved(previous.reason) => After::Tells,
            (_, false) => After::Follows,
        }
    }

    /// A turn that the client began itself at its limit has told nothing new yet.
    fn keeps_limit(&self, previous: &TaskWorkerEnded) -> bool {
        use TaskWorkerEndedReason::{AtLimit, LimitReset, NoAccount};
        matches!(previous.reason, AtLimit | LimitReset | NoAccount) && self.adapter.keeps_limit()
    }
}

/// What a look makes of a limit on record.
enum After {
    Tells,
    /// The record changes without a notice.
    Follows,
    Stays,
}

pub(crate) fn observe(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    adapter: &Generation,
    activity: &Activity,
    at: Millis,
) -> Result<(), TaskFault> {
    let ids = store
        .task_open_for_generation(terminal, adapter.generation)
        .map_err(|_| internal())?;
    for id in ids {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some(current) = task.summary.holder.as_ref() else {
            continue;
        };
        let Some(assignment) = assignments
            .iter()
            .find(|a| a.id == current.assignment_id)
            .filter(|a| {
                a.generations.last().is_some_and(|g| {
                    g.terminal_id == terminal
                        && g.generation == adapter.generation
                        && g.ended_at.is_none()
                })
            })
        else {
            continue;
        };
        let started = assignment
            .generations
            .last()
            .and_then(|g| millis(&g.started_at).ok())
            .unwrap_or(at);
        let state_since = millis(&adapter.binding.state_since).unwrap_or(started);
        // Only this generation's waits interrupt its quiet interval, and its wait for mail does
        // not: it stands open all the time.
        let (work_waits, _) = service.mail.waits.quiet_activity(
            &adapter.binding.role_id,
            terminal,
            adapter.generation,
        );
        let Some(row) = store.terminal(terminal).map_err(|_| internal())? else {
            continue;
        };
        let asked = service.pty.asked(terminal, adapter.generation);
        // The person's list reads the same rule, so the two never hear different things.
        let wait = waits::read(
            store,
            &Tab {
                id: terminal,
                project: Some(&task.summary.project_id),
                state: row.state,
                generation: adapter.generation,
                binding: &adapter.binding,
                prompted: adapter.prompt_passed(),
                asked: asked.clone(),
            },
            at,
        )
        .map_err(|_| internal())?;
        let (life, left) = service.warnings.seen((terminal, adapter.generation));
        let look = Look {
            terminal,
            adapter,
            activity: Activity {
                waiting: activity.waiting || work_waits.open != 0,
                ..*activity
            },
            project: &task.summary.project_id,
            task: &task.summary.id,
            asked: &asked,
            wait,
            deciding_limit_move: service.pty.gate_moves(terminal),
            started,
            at,
            state_since,
            last_wait_end: work_waits.last_end,
            last: activity
                .latest
                .unwrap_or(started)
                .max(started)
                .max(state_since)
                .max(work_waits.last_end.unwrap_or(started)),
            quiet_ms: service.worker_ended_quiet_ms,
            life,
            left,
        };
        let stop = look.stop(store).map_err(|_| internal())?;
        let previous = assignment.worker_ended.as_ref();
        let stands = previous.is_some_and(|previous| look.stands(previous));
        let of = (&task, assignments.as_slice(), assignment);
        if warn::observe(service, store, of, &look, stop.is_some() || stands, at)? {
            continue;
        }
        if let (Some(previous), Some(stop)) = (previous, &stop)
            && !look.keeps_limit(previous)
            && look.one_limit(previous, stop)
        {
            match look.limit_after(previous, stop) {
                After::Tells if stop.due <= at => {
                    tell(service, store, task, &assignments, assignment, stop, at)?;
                }
                After::Follows => replace(service, store, &task, assignment, previous, stop)?,
                After::Tells | After::Stays => {}
            }
            continue;
        }
        if let Some(previous) = previous.filter(|_| stands) {
            if look.keeps_limit(previous) || look.takes_up_limit_soon(previous) {
                continue;
            }
            if let Some(stop) = stop.as_ref().filter(|stop| stop.reason == previous.reason) {
                follow(service, store, &task, assignment, previous, stop)?;
                continue;
            }
        }
        match stop.filter(|stop| stop.due <= at) {
            Some(stop) => tell(service, store, task, &assignments, assignment, &stop, at)?,
            None if previous.is_some() && !stands => {
                write(service, store, &task, assignment, None)?;
            }
            None => {}
        }
    }
    Ok(())
}

/// The open work that this very generation of the role held last.
fn held_by(assignment: &TaskAssignment, role: &str, terminal: &str, generation: u64) -> bool {
    assignment.state == TaskAssignmentState::Open
        && matches!(assignment.purpose, TaskPurpose::Work | TaskPurpose::Review)
        && matches!(&assignment.holder, TaskHolder::Role { role_id } if role_id == role)
        && assignment
            .generations
            .last()
            .is_some_and(|last| last.terminal_id == terminal && last.generation == generation)
}

/// The same limit in the words that hold now. Nobody is told twice.
fn replace(
    service: &Service,
    store: &mut Store,
    task: &TaskRecord,
    assignment: &TaskAssignment,
    previous: &TaskWorkerEnded,
    stop: &Stop,
) -> Result<(), TaskFault> {
    let now = TaskWorkerEnded {
        at: previous.at.clone(),
        // A limit keeps its reset until the reset is proved.
        until: stop.until.clone().or_else(|| {
            let known = previous.until.clone();
            known.filter(|_| stop.reason == previous.reason)
        }),
        try_failed: previous.try_failed,
        ..stop.record(0)
    };
    if now == *previous {
        return Ok(());
    }
    write(service, store, task, assignment, Some(now))
}

/// The reset and whether the agent goes on can be known only after the stop was told: the screen
/// follows them, and nobody is told twice.
fn follow(
    service: &Service,
    store: &mut Store,
    task: &TaskRecord,
    assignment: &TaskAssignment,
    previous: &TaskWorkerEnded,
    stop: &Stop,
) -> Result<(), TaskFault> {
    // A limit keeps its reset; a hold or an overload that is over has no time any more.
    let known = previous
        .until
        .clone()
        .filter(|_| previous.reason != TaskWorkerEndedReason::NoAccount);
    let now = TaskWorkerEnded {
        until: stop.until.clone().or(known),
        goes_on: stop.goes_on.then_some(true),
        wait_over: stop.wait_over.then_some(true),
        unanswered: stop.unanswered,
        ..previous.clone()
    };
    if now == *previous {
        return Ok(());
    }
    write(service, store, task, assignment, Some(now))
}

/// Changes what stands on the assignment, without a journal row or a notice.
fn write(
    service: &Service,
    store: &mut Store,
    task: &TaskRecord,
    assignment: &TaskAssignment,
    ended: Option<TaskWorkerEnded>,
) -> Result<(), TaskFault> {
    // A record with a time to come has not failed, and a failed one promises nothing.
    let ended = ended.map(|mut ended| {
        if ended.try_failed == Some(true) {
            match ended.until {
                Some(_) => ended.try_failed = None,
                None => ended.goes_on = None,
            }
        }
        ended
    });
    let mutation = TaskMutation {
        writes: vec![TaskWrite::WorkerEnded(assignment.id.clone(), ended)],
        ..Default::default()
    };
    store
        .apply(&[Change::MutateTask(task, &mutation)])
        .map_err(|_| internal())?;
    show(service, store, &task.summary.id);
    Ok(())
}

/// Shows the windows a task whose assignment changed without a journal row.
pub(crate) fn show(service: &Service, store: &Store, task: &str) {
    if let Ok(Some(task)) = store.task(&TaskRef::Id {
        task_id: task.into(),
    }) {
        super::mail::publish(
            service,
            store,
            SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
                task: task.summary,
                event: None,
            })),
        );
    }
}

/// One record, one journal row with its copy, and one notice, in one transaction.
fn tell(
    service: &Service,
    store: &mut Store,
    task: TaskRecord,
    assignments: &[TaskAssignment],
    assignment: &TaskAssignment,
    stop: &Stop,
    at: Millis,
) -> Result<(), TaskFault> {
    let ended = stop.record(at);
    let told = Told {
        ended,
        since: stop.since,
        overloaded: stop.overloaded,
        cause: None,
        failed_start: None,
        move_refusal: None,
        with_core: false,
    };
    tell_record(service, store, task, assignments, assignment, told, at)
}

/// A record that is told and has its own time. `overloaded` as in `Stop`.
struct Told<'a> {
    ended: TaskWorkerEnded,
    since: Millis,
    overloaded: bool,
    /// `move` after a press that failed (`failed_press`).
    cause: Option<TaskEventDataCause>,
    failed_start: Option<&'a str>,
    /// None when the letter is reading a previously recorded stop.
    move_refusal: Option<(&'a [AccountMoveSkip], &'a MoveLetter)>,
    /// The agent ended with an orderly stop of the core. Only the notice says it.
    with_core: bool,
}

fn tell_record(
    service: &Service,
    store: &mut Store,
    mut task: TaskRecord,
    assignments: &[TaskAssignment],
    assignment: &TaskAssignment,
    told: Told<'_>,
    at: Millis,
) -> Result<(), TaskFault> {
    let Told {
        mut ended,
        since,
        overloaded,
        cause,
        failed_start,
        move_refusal,
        with_core,
    } = told;
    let role = match &assignment.holder {
        TaskHolder::Role { role_id } => store.role(role_id).map_err(|_| internal())?,
        TaskHolder::Cli { .. } => None,
    };
    let review = if assignment.purpose == TaskPurpose::Review {
        let round = match assignment.budget_round {
            Some(round) => round,
            None => store
                .task_review_round(&task.summary.id)
                .map_err(|_| internal())?,
        };
        Some((round, assignment.subject.as_ref(), assignment.part.clone()))
    } else {
        None
    };
    let after_press = cause == Some(TaskEventDataCause::Move) && failed_start.is_none();
    let refusal = if ended.reason == TaskWorkerEndedReason::NoAccount
        && ended.goes_on != Some(true)
        && ended.until.is_none()
        && (cause.is_none() || after_press)
    {
        let kept = if after_press {
            store
                .stop_move_refusal(&task.summary.id, &assignment.id, &ended)
                .map_err(|_| internal())?
        } else {
            None
        };
        match kept {
            Some(refusal) => Some(refusal),
            // An ended hold is not the reason a later press could not bring the agent back.
            None if after_press && ended.wait_over == Some(true) => None,
            None => refusal_for_stop(store, &ended, move_refusal)?,
        }
    } else {
        None
    };
    // Nobody brings back an agent that ended with the core: the notice says who can start it. Where
    // that cannot be read, the notice keeps the words of any exit and is still sent.
    let advice = match chain::dispatcher(assignments, assignment) {
        Some(to)
            if with_core
                && ended.reason == TaskWorkerEndedReason::Exited
                && ended.goes_on != Some(true) =>
        {
            let project = &task.summary.project_id;
            let advice = crate::supervisor::duty::start_advice(store, project, &to, role.as_ref());
            let advice = advice.ok().flatten();
            if advice.is_none() {
                service.trace("tasks.start_advice_failed");
            }
            advice
        }
        _ => None,
    };
    let subject = review.as_ref().and_then(|(_, subject, _)| *subject);
    let text = StopText {
        key: &task.summary.key,
        role: role.as_ref().map_or("the worker", |role| &role.key),
        ended: &ended,
        since,
        overloaded,
        move_refusal: refusal.as_deref(),
        review,
        failed_start,
        with_core: advice.as_deref(),
    }
    .text();
    if after_press
        && ended.reason == TaskWorkerEndedReason::NoAccount
        && store
            .told_same_stop(&task.summary.id, &assignment.id, &ended, &text)
            .map_err(|_| internal())?
    {
        return write(service, store, &task, assignment, Some(ended));
    }
    // The agent has stood since the limit was told, and the windows show that time. The notice above
    // has the time of its own to name a day by.
    if ended.wait_over == Some(true)
        && ended.reason == TaskWorkerEndedReason::AtLimit
        && let Some(limit) = &assignment.worker_ended
        && limit.reason == ended.reason
    {
        ended.at.clone_from(&limit.at);
    }
    let reason = ended.reason;
    let mut mutation = TaskMutation {
        move_refusal: refusal,
        ..Default::default()
    };
    mutation.writes.push(TaskWrite::WorkerEnded(
        assignment.id.clone(),
        Some(ended.clone()),
    ));
    chain::event(
        &mut task,
        &mut mutation,
        TaskEventKind::WorkerEnded,
        TaskActor::Core,
        at,
        TaskEventData {
            assignment_id: Some(assignment.id.clone()),
            cause,
            worker_ended: Some(ended),
            ..Default::default()
        },
    );
    chain::notice(
        &mut mutation,
        chain::dispatcher(assignments, assignment),
        TaskNoticeEvent::WorkerStopped,
        &assignment.id,
        Some(&reason_name(reason)),
        text,
    );
    if let (Some(notice), Some(subject)) = (mutation.notices.last_mut(), subject) {
        notice.data.subject = Some(subject_ref(subject));
    }
    let since = store.task_max_event().map_err(|_| internal())?;
    store
        .apply(&[Change::MutateTask(&task, &mutation)])
        .map_err(|_| internal())?;
    super::publish(service, store, since);
    Ok(())
}

fn refusal_for_stop(
    store: &Store,
    ended: &TaskWorkerEnded,
    refusal: Option<(&[AccountMoveSkip], &MoveLetter)>,
) -> Result<Option<String>, TaskFault> {
    let text = |skips: &[AccountMoveSkip], letter: &MoveLetter| match letter.coverage {
        Some(MoveCoverage::NoSpare) => Some(NO_ROOM.into()),
        Some(MoveCoverage::Unknown) => None,
        _ if skips.is_empty() => None,
        _ => Some(move_refusal(skips, &letter.billing, |id| {
            store
                .account(id)
                .ok()
                .flatten()
                .map(|row| row.account.label)
        })),
    };
    if let Some((skips, letter)) = refusal {
        return Ok(text(skips, letter));
    }
    let saved = match &ended.wait {
        Some(id) => store.move_block_for_letter(id).map_err(|_| internal())?,
        None => None,
    };
    if let Some((block, letter)) = &saved
        && (letter.coverage.is_some() || !block.skipped.is_empty())
    {
        return Ok(text(&block.skipped, letter));
    }
    // An old block can have no rows. Only say there was no spare if the account
    // history shows that no other account existed when it was recorded.
    Ok(saved.and_then(|(block, _)| {
        let at = millis(&block.created_at).ok()?;
        let accounts = store.history_accounts().ok()?;
        accounts
            .iter()
            .all(|row| {
                row.account.id == block.from_account_id
                    || row.created_at > at
                    || row.removed_at.is_some_and(|removed| removed <= at)
            })
            .then(|| NO_ROOM.to_owned())
    }))
}

pub(crate) enum MoveDecision<'a> {
    Waiting(&'a AccountMoveBlocked, &'a MoveLetter),
    GateNoWait(&'a [AccountMoveSkip], &'a MoveLetter),
}

/// The closing core can record a refusal and tell the lead before it can tell the person.
pub(crate) fn gate_no_account_recorded(
    store: &Store,
    role: &str,
    terminal: &str,
    generation: u64,
) -> Result<bool, StoreError> {
    for id in store.task_open_for_role(role)? {
        if store.task_assignments(&id)?.iter().any(|assignment| {
            held_by(assignment, role, terminal, generation)
                && assignment.worker_ended.as_ref().is_some_and(|end| {
                    end.reason == TaskWorkerEndedReason::NoAccount && end.wait.is_none()
                })
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// No account can take the agent (waiting.md 1). It is told as the block is written: the core stops
/// an agent at its limit right after that, and a stopped one is not looked at. The block that a hold
/// then leaves on the stopped agent is still the same stop. An agent that the plan stopped first has
/// no block where it waits for no account. `questions_over`: a silent client is asked no more, which
/// ends what the first notice promised.
pub(crate) fn no_account(
    service: &Service,
    store: &mut Store,
    role: &str,
    (terminal, generation): (&str, u64),
    decision: MoveDecision<'_>,
    questions_over: bool,
    at: Millis,
) -> Result<(), TaskFault> {
    let (block, skipped, letter) = match decision {
        MoveDecision::Waiting(block, letter) => (Some(block), block.skipped.as_slice(), letter),
        MoveDecision::GateNoWait(skipped, letter) => (None, skipped, letter),
    };
    for id in store.task_open_for_role(role).map_err(|_| internal())? {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some(assignment) = assignments
            .iter()
            .find(|assignment| held_by(assignment, role, terminal, generation))
        else {
            continue;
        };
        let way = WayOn::of(store, role, terminal, block, at).map_err(|_| internal())?;
        let stop = Stop {
            wait: block.map(|block| block.block_id.clone()),
            until: way.until,
            goes_on: way.goes_on,
            overloaded: way.overloaded,
            unanswered: way.unanswered,
            ..Stop::new(
                TaskWorkerEndedReason::NoAccount,
                TaskWorkerEndedEvidence::AdapterState,
                at,
                at,
            )
        };
        // Only the end of the questions to a silent client is told once more, also where it has named
        // a key at last, or where the first notice spoke of another account's reserve.
        let once_more = |previous: &TaskWorkerEnded| {
            let silent = stop.unanswered.is_some() || previous.unanswered.is_some();
            !stop.goes_on && (questions_over || (silent && previous.wait != stop.wait))
        };
        match &assignment.worker_ended {
            Some(previous)
                if previous.reason == TaskWorkerEndedReason::NoAccount && !once_more(previous) =>
            {
                let now = TaskWorkerEnded {
                    at: previous.at.clone(),
                    try_failed: previous.try_failed,
                    ..stop.record(at)
                };
                write(service, store, &task, assignment, Some(now))?;
            }
            _ => {
                let told = Told {
                    ended: stop.record(at),
                    since: stop.since,
                    overloaded: stop.overloaded,
                    cause: None,
                    failed_start: None,
                    move_refusal: Some((skipped, letter)),
                    with_core: false,
                };
                tell_record(service, store, task, &assignments, assignment, told, at)?;
            }
        }
    }
    Ok(())
}
