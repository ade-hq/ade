use serde_json::json;
use uuid::Uuid;

use super::{
    TaskFault, board, caller_holder, denied, invalid, missing, record, require_planner, reviews,
};
use crate::{
    ipc::{Caller, error, internal},
    store::{
        GenerationState, Millis, Store, StoreError, TerminalRecord,
        tasks::{
            Notice, Succession, TaskJournalEntry, TaskMutation, TaskRecord, TaskWrite, millis, step,
        },
    },
    strictness::{self, InForce, text},
    supervisor::timestamp,
    wire::{
        agents::{AdapterRole, AdapterRoleState},
        common::ErrorCode,
        control::ControlSet,
        tasks::*,
        terminals::{State, Survivors},
        worktrees::Location,
    },
};

pub(crate) fn find(
    store: &Store,
    caller: &Caller,
    op: &str,
    id: &str,
) -> Result<TaskRecord, TaskFault> {
    record::find(store, caller, op, &TaskRef::Id { task_id: id.into() })
}

pub(crate) fn assignments(
    store: &Store,
    task: &TaskRecord,
) -> Result<Vec<TaskAssignment>, TaskFault> {
    let mut list = store
        .task_assignments(&task.summary.id)
        .map_err(crate::store::dispatch_journal::at!())?;
    list.extend(
        task.succession
            .iter()
            .map(|succession| succession.assignment.clone()),
    );
    Ok(list)
}

pub(crate) fn planner_in_chain(
    store: &Store,
    caller: &Caller,
    op: &str,
    task: &TaskRecord,
) -> Result<(), TaskFault> {
    require_planner(caller, op)?;
    if let Some(holder) = caller_holder(caller)
        && !store
            .task_has_planning_assignment(&task.summary.id, &holder)
            .map_err(crate::store::dispatch_journal::at!())?
        && !may_succeed(store, caller, &task.summary.id)?
    {
        return Err(not_holder(task));
    }
    Ok(())
}

/// A PM may act as the holder of a task on which nobody is left to act (tasks.md 2.2).
pub(crate) fn may_succeed(store: &Store, caller: &Caller, task: &str) -> Result<bool, TaskFault> {
    Ok(caller.seat() == Some(ControlSet::Pm)
        && store
            .task_has_no_planner(task)
            .map_err(crate::store::dispatch_journal::at!())?)
}

/// Gives such a PM the task's `plan` assignment, ahead of what it does with the open task. On any
/// other task, and for any other caller, this does nothing.
pub(crate) fn succeed(
    store: &Store,
    caller: &Caller,
    task: &mut TaskRecord,
    at: Millis,
) -> Result<(), TaskFault> {
    if task.summary.state != TaskState::Open || !may_succeed(store, caller, &task.summary.id)? {
        return Ok(());
    }
    let holder = caller_holder(caller).ok_or_else(internal)?;
    let succession = succession(store, caller, task, holder, TaskPurpose::Plan, at)?;
    let held = Some(&succession.assignment);
    project_holder(task, held, working(store, held)?);
    task.summary.updated_at = timestamp(at);
    task.succession = Some(Box::new(succession));
    Ok(())
}

/// The planning assignment `to` gets on a task with no planner, and whose it follows.
fn succession(
    store: &Store,
    caller: &Caller,
    task: &TaskRecord,
    to: TaskHolder,
    purpose: TaskPurpose,
    at: Millis,
) -> Result<Succession, TaskFault> {
    let from = assignments(store, task)?
        .into_iter()
        .rev()
        .find(|assignment| planning(assignment.purpose))
        .ok_or_else(internal)?
        .holder;
    let assignment = TaskAssignment {
        id: Uuid::now_v7().to_string(),
        task_id: task.summary.id.clone(),
        parent_id: None,
        holder: to,
        purpose,
        attempt: 1,
        by: record::actor(caller)?,
        note: None,
        subject: None,
        continues: None,
        same_maker_id: None,
        budget_round: None,
        part: None,
        state: TaskAssignmentState::Open,
        end: None,
        worker_ended: None,
        worker_warning: None,
        generations: Vec::new(),
        started_at: timestamp(at),
    };
    Ok(Succession { assignment, from })
}

/// The new assignment and the journal line that says who took the task over.
pub(crate) fn succession_rows(
    mutation: &mut TaskMutation,
    succession: &Succession,
) -> Result<(), StoreError> {
    let assignment = &succession.assignment;
    mutation
        .writes
        .push(TaskWrite::Assign(Box::new(assignment.clone())));
    mutation.events.push(TaskJournalEntry {
        kind: TaskEventKind::Reassigned,
        by: assignment.by.clone(),
        at: millis(&assignment.started_at)?,
        data: TaskEventData {
            assignment_id: Some(assignment.id.clone()),
            from: Some(succession.from.clone()),
            to: Some(assignment.holder.clone()),
            cause: Some(TaskEventDataCause::NoPlanner),
            ..Default::default()
        },
    });
    Ok(())
}

pub(crate) fn not_holder(task: &TaskRecord) -> TaskFault {
    error(
        TaskErrorCode::NotHolder.into(),
        "The caller does not hold the task for this operation",
        false,
        json!({"holder": task.summary.holder.as_ref().map(|current| &current.holder)}),
    )
}

pub(crate) fn conflict(reason: &str) -> TaskFault {
    error(
        ErrorCode::Conflict,
        "The task cannot make this change",
        false,
        json!({"reason": reason}),
    )
}

pub(crate) fn role_receiver(
    store: &Store,
    caller: &Caller,
    op: &str,
    project: &str,
    id: &str,
) -> Result<AdapterRole, TaskFault> {
    store
        .role(id)
        .map_err(crate::store::dispatch_journal::at!())?
        .filter(|role| role.project_id == project)
        .ok_or_else(|| missing(caller, op, "role", id))
}

pub(crate) fn holder_seat(
    store: &Store,
    caller: &Caller,
    op: &str,
    project: &str,
    holder: &TaskHolder,
    at: Millis,
) -> Result<ControlSet, TaskFault> {
    match holder {
        TaskHolder::Role { role_id } => {
            let role = role_receiver(store, caller, op, project, role_id)?;
            Ok(role.control.map_or_else(
                || ControlSet::for_owner_key(&role.key),
                |control| control.set,
            ))
        }
        TaskHolder::Cli { session } => {
            if caller_holder(caller).as_ref() == Some(holder)
                && let Some(seat) = caller.seat()
            {
                return Ok(seat);
            }
            store
                .task_session_seat(project, session, at)
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(|| missing(caller, op, "session", session))
        }
    }
}

fn planning(purpose: TaskPurpose) -> bool {
    matches!(purpose, TaskPurpose::Plan | TaskPurpose::Lead)
}

pub(crate) fn fits(purpose: TaskPurpose, seat: ControlSet, holder: &TaskHolder) -> bool {
    match purpose {
        TaskPurpose::Plan => seat == ControlSet::Pm,
        TaskPurpose::Lead => seat == ControlSet::Lead,
        TaskPurpose::Work | TaskPurpose::Review => matches!(holder, TaskHolder::Role { .. }),
    }
}

/// Which round of its purpose an assignment given now would be: one more than those handed in.
pub(crate) fn attempt(list: &[TaskAssignment], purpose: TaskDispatchPurpose) -> u64 {
    let purpose = match purpose {
        TaskDispatchPurpose::Lead => TaskPurpose::Lead,
        TaskDispatchPurpose::Work => TaskPurpose::Work,
        TaskDispatchPurpose::Review => TaskPurpose::Review,
    };
    list.iter()
        .filter(|assignment| {
            assignment.purpose == purpose
                && assignment.end.as_ref().is_some_and(|end| {
                    matches!(
                        end.reason,
                        TaskAssignmentEndReason::Returned | TaskAssignmentEndReason::Reviewed
                    )
                })
        })
        .count() as u64
        + 1
}

pub(crate) struct Dispatch<'a> {
    pub(crate) caller: &'a Caller,
    pub(crate) op: &'a str,
    pub(crate) args: &'a TaskAssignArgs,
    pub(crate) to: TaskHolder,
    pub(crate) role: Option<&'a AdapterRole>,
    pub(crate) launch: Option<&'a TerminalRecord>,
    pub(crate) subject: Option<TaskSubject>,
    pub(crate) review_pool: Option<&'a super::independence::Pool>,
    pub(crate) review_manifest: Option<&'a crate::git::ReviewManifest>,
    /// The checks can be read that the task's step asks for.
    pub(crate) checks: bool,
    pub(crate) at: Millis,
}

pub(crate) struct DispatchPlan {
    pub(crate) mutation: TaskMutation,
    pub(crate) id: String,
    pub(crate) prompt: String,
    pub(crate) attempt: u64,
}

pub(crate) fn dispatch(
    store: &Store,
    task: &mut TaskRecord,
    request: Dispatch<'_>,
) -> Result<DispatchPlan, TaskFault> {
    let Dispatch {
        caller,
        op,
        args,
        to,
        role,
        launch,
        subject,
        review_pool,
        review_manifest,
        checks,
        at,
    } = request;
    let purpose = match args.purpose {
        TaskDispatchPurpose::Lead => TaskPurpose::Lead,
        TaskDispatchPurpose::Work => TaskPurpose::Work,
        TaskDispatchPurpose::Review => TaskPurpose::Review,
    };
    planner_in_chain(store, caller, op, task)?;
    record::require_open(task)?;
    succeed(store, caller, task, at)?;
    let list = assignments(store, task)?;
    let current = task.summary.holder.as_ref();
    let continued = args
        .continues
        .as_ref()
        .map(|continues| {
            list.iter()
                .find(|assignment| {
                    assignment.id == continues.assignment_id
                        && assignment.purpose == TaskPurpose::Work
                })
                .ok_or_else(|| missing(caller, op, "assignment", &continues.assignment_id))
        })
        .transpose()?;
    let takeover = continued.filter(|assignment| assignment.state == TaskAssignmentState::Open);
    let parent = if let Some(takeover) = takeover {
        if !current.is_some_and(|holder| holder.assignment_id == takeover.id) {
            return Err(not_holder(task));
        }
        takeover
            .parent_id
            .as_ref()
            .and_then(|id| list.iter().find(|assignment| assignment.id == *id))
    } else {
        current.and_then(|holder| {
            list.iter()
                .find(|assignment| assignment.id == holder.assignment_id)
        })
    };
    if parent.is_some_and(|parent| !planning(parent.purpose))
        || caller_holder(caller)
            .is_some_and(|holder| !parent.is_some_and(|parent| parent.holder == holder))
    {
        return Err(not_holder(task));
    }
    if let Some(old) = continued {
        if purpose != TaskPurpose::Work || old.holder == to {
            return Err(invalid(
                "/args/continues",
                "Choose another work assignment to continue",
            ));
        }
        let TaskHolder::Role { role_id } = &old.holder else {
            return Err(internal());
        };
        let role = store
            .role(role_id)
            .map_err(crate::store::dispatch_journal::at!())?;
        let terminal_id = role
            .as_ref()
            .and_then(|role| role.terminal_id.as_deref())
            .or_else(|| {
                old.generations
                    .last()
                    .map(|generation| generation.terminal_id.as_str())
            });
        let generation = if let Some(terminal_id) = terminal_id {
            let terminal = store
                .terminal(terminal_id)
                .map_err(crate::store::dispatch_journal::at!())?;
            match terminal {
                Some(terminal) => store
                    .generation(terminal_id, terminal.generation)
                    .map_err(crate::store::dispatch_journal::at!())?,
                None => None,
            }
        } else {
            None
        };
        if !generation
            .is_some_and(|g| g.state == GenerationState::Ended && g.survivors == Survivors::None)
        {
            return Err(conflict("author_running"));
        }
    }
    if purpose == TaskPurpose::Lead
        && parent.is_some_and(|parent| parent.purpose != TaskPurpose::Plan)
    {
        return Err(not_holder(task));
    }
    if let TaskHolder::Role { role_id } = &to
        && matches!(purpose, TaskPurpose::Work | TaskPurpose::Review)
        && let Some(task_id) = store
            .task_busy_role(role_id)
            .map_err(crate::store::dispatch_journal::at!())?
    {
        return Err(error(
            TaskErrorCode::RoleBusy.into(),
            "The role already has a work or review assignment",
            false,
            json!({"task_id": task_id}),
        ));
    }
    let seat = match role {
        Some(role) => role.control.as_ref().map_or_else(
            || ControlSet::for_owner_key(&role.key),
            |control| control.set,
        ),
        None => holder_seat(store, caller, op, &task.summary.project_id, &to, at)?,
    };
    if !fits(purpose, seat, &to) || parent.is_some_and(|parent| parent.holder == to) {
        return Err(invalid(
            "/args/purpose",
            "The receiver cannot take this assignment",
        ));
    }
    let terminal = match (launch, role.and_then(|role| role.terminal_id.as_deref())) {
        (Some(terminal), _) => Some(terminal.clone()),
        (None, Some(id)) => store
            .terminal(id)
            .map_err(crate::store::dispatch_journal::at!())?,
        (None, None) => None,
    };
    if role.is_some()
        && launch.is_none()
        && !terminal
            .as_ref()
            .is_some_and(|terminal| matches!(terminal.state, State::Starting | State::Running))
    {
        return Err(missing(caller, op, "role", &role.ok_or_else(internal)?.id));
    }
    if purpose == TaskPurpose::Work {
        let worktree_id = terminal
            .as_ref()
            .and_then(|terminal| terminal.worktree_id.as_deref())
            .or_else(|| role.and_then(|role| role.worktree_id.as_deref()));
        if let Some(expected) = &task.summary.worktree_id {
            if worktree_id != Some(expected.as_str()) {
                return Err(conflict("other_worktree"));
            }
        } else if let Some(worktree_id) = worktree_id
            && let Some(tree) = store
                .worktree(worktree_id)
                .map_err(crate::store::dispatch_journal::at!())?
            && tree.location != Location::Main
        {
            task.summary.worktree_id = Some(tree.id);
            task.summary.branch = tree.branch;
        }
    }
    let by = record::actor(caller)?;
    let id = Uuid::now_v7().to_string();
    let attempt = attempt(&list, args.purpose);
    let mut assignment = TaskAssignment {
        id: id.clone(),
        task_id: task.summary.id.clone(),
        parent_id: parent.map(|parent| parent.id.clone()),
        holder: to.clone(),
        purpose,
        attempt,
        by: by.clone(),
        note: args.note.clone(),
        subject,
        continues: args.continues.clone(),
        same_maker_id: None,
        budget_round: None,
        part: None,
        state: TaskAssignmentState::Open,
        end: None,
        worker_ended: None,
        worker_warning: None,
        generations: Vec::new(),
        started_at: timestamp(at),
    };
    let judged = strictness::in_force(store, task)?;
    let told = strictness::in_brief(store, task, &judged, purpose, checks);
    let told = told.map_err(crate::store::dispatch_journal::at!())?;
    let InForce { step, policy, .. } = judged;
    let project = store
        .project(&task.summary.project_id)
        .map_err(crate::store::dispatch_journal::at!())?
        .ok_or_else(internal)?;
    let title = role.map_or_else(
        || match &to {
            TaskHolder::Cli { session } => session.as_str(),
            TaskHolder::Role { role_id } => role_id.as_str(),
        },
        |role| role.shown_title(),
    );
    let prior_title = if let Some(old) = continued
        && let TaskHolder::Role { role_id } = &old.holder
    {
        store
            .role(role_id)
            .map_err(crate::store::dispatch_journal::at!())?
            .map(|role| role.shown_title().to_owned())
    } else {
        None
    };
    let (slot, exception) = if purpose == TaskPurpose::Review {
        let slot = super::review_parts::admit(
            store,
            task,
            args,
            assignment.subject.as_ref().ok_or_else(internal)?,
            review_manifest,
            task.max_review_rounds.unwrap_or(policy.max_review_rounds),
            policy.independence,
        )?;
        let exception = reviews::ReviewDispatch {
            to: &to,
            role,
            same_maker: args.same_maker.as_ref(),
            pool: review_pool,
        }
        .admit(store, caller, task, &policy, &list, at)?;
        (Some(slot), exception)
    } else {
        if args.review_plan.is_some() || args.review_part.is_some() {
            return Err(invalid(
                "/args/review_part",
                "Review parts apply to a review",
            ));
        }
        if args.same_maker.is_some() {
            return Err(invalid(
                "/args/same_maker",
                "A same-maker exception applies to a review",
            ));
        }
        (None, None)
    };
    assignment.budget_round = slot.as_ref().map(|slot| slot.number);
    assignment.part = slot.as_ref().and_then(super::review_parts::Slot::part);
    let review_round = assignment.budget_round.unwrap_or(0);
    assignment.same_maker_id = exception.as_ref().map(|exception| exception.id.clone());
    let words = super::words::in_brief(store, task)?;
    let mut prompt = prompt(
        task,
        &assignment,
        &policy,
        &Brief {
            role: title,
            project: &project.name,
            prior: prior_title.as_deref(),
            review_round,
            words: words.as_deref(),
            step: told.as_deref(),
        },
    );
    let mut mutation = TaskMutation::default();
    if launch.is_none()
        && let Some(terminal) = &terminal
        && let Some(pending) = store
            .document_language_at_launch(&terminal.id, terminal.generation)
            .map_err(|_| internal())?
            .and_then(|language| language.snapshot)
    {
        let root = project.canonical_path.as_path();
        let text = pending.instructions((terminal.cwd_canonical.as_path() != root).then_some(root));
        prompt = format!("{text}\n\n{prompt}");
        mutation.writes.push(TaskWrite::DocumentLanguageFirstTask(
            terminal.id.clone(),
            terminal.generation,
        ));
    }
    let cause = args
        .continues
        .as_ref()
        .map(|continues| match continues.cause {
            TaskContinuesCause::Limit => TaskEventDataCause::Limit,
            TaskContinuesCause::Exited => TaskEventDataCause::Exited,
            TaskContinuesCause::Replaced => TaskEventDataCause::Replaced,
        });
    event(
        task,
        &mut mutation,
        TaskEventKind::Dispatched,
        by,
        at,
        TaskEventData {
            assignment_id: Some(id.clone()),
            from: continued.map(|prior| prior.holder.clone()),
            to: Some(to.clone()),
            cause,
            ..Default::default()
        },
    );
    if let Some(old) = takeover {
        mutation.writes.push(TaskWrite::End(
            old.id.clone(),
            end(TaskAssignmentEndReason::TakenOver, at),
        ));
        notice(
            &mut mutation,
            Some(old.holder.clone()),
            TaskNoticeEvent::Withdrawn,
            &old.id,
            Some("taken_over"),
            format!("{} was handed to a replacement.", task.summary.key),
        );
    }
    let working = launch.is_some()
        || role.is_some_and(|role| {
            matches!(
                role.state,
                AdapterRoleState::Starting | AdapterRoleState::Running
            )
        });
    project_holder(task, Some(&assignment), working);
    mutation.writes.insert(
        usize::from(takeover.is_some()),
        TaskWrite::Assign(Box::new(assignment)),
    );
    if let Some(slot) = slot {
        mutation
            .writes
            .push(TaskWrite::ReviewSlot(id.clone(), Box::new(slot)));
    }
    if let Some(step) = step {
        mutation
            .writes
            .push(TaskWrite::Strictness(id.clone(), Box::new(step)));
    }
    if launch.is_none() {
        notice(
            &mut mutation,
            Some(to),
            TaskNoticeEvent::Dispatched,
            &id,
            None,
            prompt.clone(),
        );
    }
    if let Some(exception) = exception {
        reviews::same_maker_event(task, &mut mutation, &exception, &id, at);
        mutation
            .writes
            .insert(0, TaskWrite::SameMaker(Box::new(exception), None));
    }
    if purpose == TaskPurpose::Work {
        board::follow_execution(
            store,
            [(task, &mut mutation)],
            board::ExecutionMove::WorkStarted,
            at,
        )?;
    }
    Ok(DispatchPlan {
        mutation,
        id,
        prompt,
        attempt,
    })
}

struct Brief<'a> {
    role: &'a str,
    project: &'a str,
    prior: Option<&'a str>,
    review_round: u64,
    words: Option<&'a str>,
    /// The lines of the step in force.
    step: Option<&'a str>,
}

fn prompt(
    task: &TaskRecord,
    assignment: &TaskAssignment,
    policy: &TaskPolicy,
    brief: &Brief<'_>,
) -> String {
    use std::fmt::Write as _;
    let Brief {
        role,
        project,
        prior,
        review_round,
        words,
        step,
    } = *brief;
    let key = &task.summary.key;
    let mut prompt = format!(
        "You are {role} in project {project}. Your task is {key}: {}.\nRead it first: ade task show {key}\n",
        task.summary.title
    );
    if let Some(continues) = &assignment.continues {
        let cause = match continues.cause {
            TaskContinuesCause::Limit => "limit",
            TaskContinuesCause::Exited => "exited",
            TaskContinuesCause::Replaced => "replaced",
        };
        let _ = writeln!(
            prompt,
            "You take over from {}, which stopped: {cause}. The folder is as it left it.",
            prior.unwrap_or("the previous role")
        );
    }
    if let Some(words) = words {
        let _ = writeln!(prompt, "{words}");
    }
    if let Some(note) = &assignment.note {
        let _ = writeln!(prompt, "{note}");
    }
    let _ = writeln!(
        prompt,
        "{}",
        text::brief(assignment.purpose, words.is_some())
    );
    if let Some(step) = step {
        let _ = writeln!(prompt, "{step}");
    }
    let part = assignment.part.as_ref().map_or_else(String::new, |part| {
        let paths = if part.paths.is_empty() {
            String::new()
        } else {
            format!(" Review paths: {}.", part.paths.join(", "))
        };
        format!(
            "Part {} of {}: {}.{paths}\n",
            part.position, part.total, part.scope
        )
    });
    match &assignment.subject {
        Some(TaskSubject::Commit { head, base }) => {
            let _ = writeln!(
                prompt,
                "Review commit {head} against {base}.\nThis is round {} of {}.\n{part}Submit the verdict: ade review submit {key} --head {head} --findings <file> --report <file>, with --approve or --changes",
                review_round,
                task.max_review_rounds.unwrap_or(policy.max_review_rounds)
            );
        }
        Some(TaskSubject::Report { report_id, .. }) => {
            let _ = writeln!(
                prompt,
                "Review the report: ade task report {report_id}\nThis is round {} of {}.\n{part}Submit the verdict: ade review submit {key} --of-report {report_id} --findings <file> --report <file>, with --approve or --changes",
                review_round,
                task.max_review_rounds.unwrap_or(policy.max_review_rounds)
            );
        }
        None => {
            if assignment.purpose == TaskPurpose::Work
                && task.summary.worktree_id.is_some()
                && (task.summary.kind != TaskKind::Research || task.summary.head.is_some())
            {
                prompt.push_str("Work in this folder. When you are done, commit.\n");
                if policy.handin.pushed {
                    prompt.push_str("Push your branch.\n");
                }
                if policy.handin.ci != TaskCiChecks::None {
                    prompt.push_str(
                        "Wait for the quick checks: ade event wait --ci <commit> --handin\n",
                    );
                }
                let _ = writeln!(
                    prompt,
                    "Then run: ade task return {key} --ready --head <commit> --summary \"<what changed>\" --report <file> {}",
                    text::RETURN
                );
            } else if let Some(head) = &task.summary.head {
                let _ = writeln!(
                    prompt,
                    "When you are done, run: ade task return {key} --ready --head {head} --summary \"<what changed>\" --report <file> {}",
                    text::RETURN
                );
            } else {
                let _ = writeln!(
                    prompt,
                    "When you are done, run: ade task return {key} --ready --summary \"<what changed>\" --report <file> {}",
                    text::RETURN
                );
            }
        }
    }
    let _ = writeln!(
        prompt,
        "If you cannot go on, run: ade task return {key} --blocked --summary \"<what you need decided>\""
    );
    // The owner has no mailbox for a question to whoever gave the task (tasks.md 2.3).
    if assignment.parent_id.is_some() || actor_holder(&assignment.by).is_some() {
        let _ = writeln!(
            prompt,
            "If you need an answer and can go on after it: ade mail send --question --task {key} --text-file <file>, then ade event wait. Do not use your own question dialog: nobody may be at your screen."
        );
    }
    let _ = write!(
        prompt,
        "Your messages: ade mail inbox. To write to whoever gave you the task: ade mail send --text-file <file>\n{}\nWhen a message has owner_source: phone, follow this guidance for its reply. {}",
        super::mail::COMMAND_GUIDANCE,
        super::mail::PHONE_GUIDANCE,
    );
    prompt
}

pub(crate) fn event(
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    kind: TaskEventKind,
    by: TaskActor,
    at: Millis,
    data: TaskEventData,
) {
    task.summary.updated_at = timestamp(at);
    mutation
        .events
        .push(TaskJournalEntry { kind, by, at, data });
}

pub(crate) fn notice(
    mutation: &mut TaskMutation,
    to: Option<TaskHolder>,
    event: TaskNoticeEvent,
    id: &str,
    result: Option<&str>,
    text: String,
) {
    notice_at(
        mutation,
        mutation.events.len() - 1,
        to,
        event,
        id,
        result,
        text,
    );
}

fn notice_at(
    mutation: &mut TaskMutation,
    event_index: usize,
    to: Option<TaskHolder>,
    event: TaskNoticeEvent,
    id: &str,
    result: Option<&str>,
    text: String,
) {
    let Some(recipient) = &to else { return };
    let acted = match (&mutation.events[event_index].by, recipient) {
        (TaskActor::Role { role_id: actor, .. }, TaskHolder::Role { role_id }) => actor == role_id,
        (TaskActor::Cli { session: actor }, TaskHolder::Cli { session }) => actor == session,
        _ => false,
    };
    if acted || mutation.notices.iter().any(|notice| notice.to == to) {
        return;
    }
    mutation.notices.push(Notice {
        to,
        text,
        event_index,
        data: TaskNotice {
            queued_dispatch_id: None,
            error: None,
            subject: None,
            message_id: None,
            event,
            n: None,
            assignment_id: Some(id.into()),
            receipt_id: None,
            result: result.map(str::to_owned),
            run: None,
        },
    });
}

pub(crate) fn end(reason: TaskAssignmentEndReason, at: Millis) -> TaskAssignmentEnd {
    TaskAssignmentEnd {
        reason,
        result: None,
        summary: None,
        report: None,
        head: None,
        handin_receipt_ids: None,
        at: timestamp(at),
    }
}

pub(crate) fn generation(
    role: &AdapterRole,
    terminal: &TerminalRecord,
    at: Millis,
) -> TaskGeneration {
    TaskGeneration {
        terminal_id: terminal.id.clone(),
        generation: terminal.generation,
        client: role.client,
        model: role.model.clone(),
        vendors: vec![super::vendors::vendor(role.client, role.model.as_deref())],
        started_at: timestamp(at),
        ended_at: None,
    }
}

pub(crate) fn project_holder(
    task: &mut TaskRecord,
    holder: Option<&TaskAssignment>,
    working: bool,
) {
    task.summary.holder = holder.map(|assignment| TaskCurrentHolder {
        holder: assignment.holder.clone(),
        assignment_id: assignment.id.clone(),
        purpose: assignment.purpose,
    });
    task.summary.step = holder.map_or(TaskStep::Pm, |assignment| step(assignment.purpose));
    task.summary.status = if holder
        .is_some_and(|assignment| assignment.purpose == TaskPurpose::Work && assignment.attempt > 1)
    {
        TaskStatus::Returned
    } else if working {
        TaskStatus::Working
    } else {
        TaskStatus::Waiting
    };
}

pub(crate) fn working(
    store: &Store,
    assignment: Option<&TaskAssignment>,
) -> Result<bool, TaskFault> {
    let Some(TaskHolder::Role { role_id }) = assignment.map(|assignment| &assignment.holder) else {
        return Ok(false);
    };
    Ok(store
        .role(role_id)
        .map_err(|_| internal())?
        .is_some_and(|role| {
            matches!(
                role.state,
                AdapterRoleState::Starting | AdapterRoleState::Running
            )
        }))
}

pub(crate) fn dispatcher(
    list: &[TaskAssignment],
    assignment: &TaskAssignment,
) -> Option<TaskHolder> {
    if let Some(parent) = assignment
        .parent_id
        .as_ref()
        .and_then(|id| list.iter().find(|parent| &parent.id == id))
    {
        return Some(parent.holder.clone());
    }
    actor_holder(&assignment.by)
}

pub(crate) fn actor_holder(actor: &TaskActor) -> Option<TaskHolder> {
    match actor {
        TaskActor::Role { role_id, .. } => Some(TaskHolder::Role {
            role_id: role_id.clone(),
        }),
        TaskActor::Cli { session } => Some(TaskHolder::Cli {
            session: session.clone(),
        }),
        TaskActor::Owner | TaskActor::Core => None,
    }
}

pub(crate) fn below(list: &[TaskAssignment], root: &str) -> Vec<String> {
    let mut ids = vec![root.to_owned()];
    while let Some(child) = list.iter().find(|assignment| {
        assignment.state == TaskAssignmentState::Open && assignment.parent_id.as_ref() == ids.last()
    }) {
        ids.push(child.id.clone());
    }
    ids
}

pub(crate) fn withdraw(
    task: &mut TaskRecord,
    mutation: &mut TaskMutation,
    list: &[TaskAssignment],
    ids: &[String],
    reason: TaskAssignmentEndReason,
    entry: &TaskJournalEntry,
    notify_dispatchers: bool,
) {
    let mut dispatcher_notices = Vec::new();
    for (index, id) in ids.iter().enumerate().rev() {
        let Some(assignment) = list.iter().find(|assignment| assignment.id == *id) else {
            continue;
        };
        let reason = if index == 0 {
            reason
        } else {
            TaskAssignmentEndReason::Withdrawn
        };
        let result = match reason {
            TaskAssignmentEndReason::RoleRemoved => "role_removed",
            TaskAssignmentEndReason::StartFailed => "start_failed",
            _ => "withdrawn",
        };
        mutation
            .writes
            .push(TaskWrite::End(id.clone(), end(reason, entry.at)));
        event(
            task,
            mutation,
            TaskEventKind::Withdrawn,
            entry.by.clone(),
            entry.at,
            TaskEventData {
                assignment_id: Some(id.clone()),
                note: entry.data.note.clone(),
                ..Default::default()
            },
        );
        let text = format!("{}: {result}", task.summary.key);
        notice(
            mutation,
            Some(assignment.holder.clone()),
            TaskNoticeEvent::Withdrawn,
            id,
            Some(result),
            text.clone(),
        );
        if notify_dispatchers {
            dispatcher_notices.push((mutation.events.len() - 1, assignment, result, text));
        }
    }
    for (event_index, assignment, result, text) in dispatcher_notices {
        notice_at(
            mutation,
            event_index,
            dispatcher(list, assignment),
            TaskNoticeEvent::Withdrawn,
            &assignment.id,
            Some(result),
            text,
        );
    }
}

pub(crate) fn recall(
    task: &mut TaskRecord,
    list: &[TaskAssignment],
    store: &Store,
    caller: &Caller,
    args: &TaskRecallArgs,
    at: Millis,
) -> Result<TaskMutation, TaskFault> {
    planner_in_chain(store, caller, "task.recall", task)?;
    record::require_open(task)?;
    if args.split_round == Some(true) {
        reviews::planning_holder(store, caller, "task.recall", task)?;
        let journal = store
            .task_reviews(&task.summary.id)
            .map_err(|_| internal())?;
        let hold = journal
            .review_hold(task)
            .filter(|hold| hold.reviewer.is_none())
            .ok_or_else(|| conflict("no_open_split"))?;
        let anchor = hold
            .split_assignment_id
            .as_ref()
            .ok_or_else(|| conflict("no_open_split"))?;
        let (_, round) = journal
            .slots
            .iter()
            .find(|(id, _)| id == anchor)
            .ok_or_else(internal)?;
        if !journal
            .slots
            .iter()
            .any(|(id, slot)| Some(id) == args.assignment_id.as_ref() && slot.same_round(round))
        {
            return Err(conflict("stale_review_round"));
        }
        let mut mutation = TaskMutation::default();
        for (id, slot) in journal
            .slots
            .iter()
            .filter(|(_, slot)| slot.same_round(round))
        {
            let mut slot = slot.clone();
            slot.called_off = true;
            mutation
                .writes
                .push(TaskWrite::ReviewSlot(id.clone(), Box::new(slot)));
        }
        task.summary.step = task
            .summary
            .holder
            .as_ref()
            .map_or(TaskStep::Pm, |holder| step(holder.purpose));
        event(
            task,
            &mut mutation,
            TaskEventKind::ReviewSplitCalledOff,
            record::actor(caller)?,
            at,
            TaskEventData {
                assignment_id: Some(anchor.clone()),
                note: Some(args.why.clone()),
                ..Default::default()
            },
        );
        return Ok(mutation);
    }
    let root = list
        .iter()
        .find(|a| {
            Some(&a.id) == args.assignment_id.as_ref() && a.state == TaskAssignmentState::Open
        })
        .ok_or_else(|| not_holder(task))?;
    if let Some(holder) = caller_holder(caller) {
        let ancestor = list.iter().any(|a| {
            a.state == TaskAssignmentState::Open
                && a.holder == holder
                && a.id != root.id
                && below(list, &a.id).contains(&root.id)
        });
        if !ancestor && dispatcher(list, root).as_ref() != Some(&holder) {
            return Err(not_holder(task));
        }
    }
    let mut mutation = TaskMutation::default();
    withdraw(
        task,
        &mut mutation,
        list,
        &below(list, &root.id),
        TaskAssignmentEndReason::Withdrawn,
        &TaskJournalEntry {
            kind: TaskEventKind::Withdrawn,
            by: record::actor(caller)?,
            at,
            data: TaskEventData {
                note: Some(args.why.clone()),
                ..Default::default()
            },
        },
        true,
    );
    let parent = root
        .parent_id
        .as_ref()
        .and_then(|id| list.iter().find(|a| &a.id == id));
    project_holder(task, parent, working(store, parent)?);
    if root.purpose == TaskPurpose::Review {
        let mut journal = store
            .task_reviews(&task.summary.id)
            .map_err(|_| internal())?;
        journal.slots.retain(|(id, _)| id != &root.id);
        journal.project_review_hold(task);
    }
    Ok(mutation)
}

pub(crate) type Changes = Vec<(TaskRecord, TaskMutation)>;

pub(crate) fn reassign(
    store: &Store,
    caller: &Caller,
    args: &TaskReassignArgs,
    at: Millis,
) -> Result<(Changes, u64), TaskFault> {
    const OP: &str = "task.reassign";
    require_planner(caller, OP)?;
    super::project(store, caller, OP, &args.project_id)?;
    if caller.seat() == Some(ControlSet::Lead) && caller_holder(caller).as_ref() != Some(&args.from)
    {
        return Err(denied(caller, OP, "outside_scope"));
    }
    if args.from == args.to {
        return Err(invalid("/args/to", "Choose a different holder"));
    }
    let seat = holder_seat(store, caller, OP, &args.project_id, &args.to, at)?;
    let ids = store
        .task_planning_ids(&args.project_id, &args.from)
        .map_err(|_| internal())?;
    let selected = args.task_ids.as_ref().unwrap_or(&ids);
    if selected.len() > 500 {
        return Err(invalid("/args/task_ids", "Select at most 500 tasks"));
    }
    let mut changes = Vec::new();
    let mut notified = false;
    let own = args.task_ids.is_some() && caller_holder(caller).as_ref() == Some(&args.from);
    for id in selected {
        if !ids.contains(id) {
            if !(own && may_succeed(store, caller, id)?) {
                return Err(missing(caller, OP, "task", id));
            }
            changes.push(hand_over(store, caller, args, seat, id, &mut notified, at)?);
            continue;
        }
        let mut task = find(store, caller, OP, id)?;
        let mut list = assignments(store, &task)?;
        let mut mutation = TaskMutation::default();
        let active = task
            .summary
            .holder
            .as_ref()
            .map(|holder| holder.assignment_id.clone());
        for assignment in list.iter_mut().filter(|a| {
            planning(a.purpose) && a.state == TaskAssignmentState::Open && a.holder == args.from
        }) {
            if !fits(assignment.purpose, seat, &args.to) {
                return Err(invalid(
                    "/args/to",
                    "The receiver's set does not fit the assignment",
                ));
            }
            assignment.holder.clone_from(&args.to);
            mutation.writes.push(TaskWrite::Reassign(
                assignment.id.clone(),
                args.to.clone(),
                at,
            ));
            event(
                &mut task,
                &mut mutation,
                TaskEventKind::Reassigned,
                record::actor(caller)?,
                at,
                TaskEventData {
                    assignment_id: Some(assignment.id.clone()),
                    from: Some(args.from.clone()),
                    to: Some(args.to.clone()),
                    ..Default::default()
                },
            );
            if !notified {
                reassigned(&mut mutation, &args.to, &assignment.id, &task);
                notified = true;
            }
        }
        super::dispatch_queue::reassign(store, &mut task, &mut mutation, args, at)?;
        let current = list.iter().find(|a| active.as_ref() == Some(&a.id));
        project_holder(&mut task, current, working(store, current)?);
        changes.push((task, mutation));
    }
    let messages = store
        .task_unread_for(&args.project_id, &args.from, args.task_ids.as_ref())
        .map_err(|_| internal())?;
    Ok((changes, messages))
}

fn reassigned(mutation: &mut TaskMutation, to: &TaskHolder, assignment: &str, task: &TaskRecord) {
    notice(
        mutation,
        Some(to.clone()),
        TaskNoticeEvent::Reassigned,
        assignment,
        None,
        format!("{} was reassigned to you.", task.summary.key),
    );
}

/// The take-over of a task with no planner for somebody else: `to` gets the planning assignment.
fn hand_over(
    store: &Store,
    caller: &Caller,
    args: &TaskReassignArgs,
    seat: ControlSet,
    id: &str,
    notified: &mut bool,
    at: Millis,
) -> Result<(TaskRecord, TaskMutation), TaskFault> {
    let mut task = find(store, caller, "task.reassign", id)?;
    if task.summary.project_id != args.project_id {
        return Err(missing(caller, "task.reassign", "task", id));
    }
    record::require_open(&task)?;
    let purpose = if seat == ControlSet::Pm {
        TaskPurpose::Plan
    } else {
        TaskPurpose::Lead
    };
    if !fits(purpose, seat, &args.to) {
        return Err(invalid(
            "/args/to",
            "The receiver's set does not fit the assignment",
        ));
    }
    let succession = succession(store, caller, &task, args.to.clone(), purpose, at)?;
    let mut mutation = TaskMutation::default();
    succession_rows(&mut mutation, &succession).map_err(|_| internal())?;
    task.summary.updated_at = timestamp(at);
    let held = Some(&succession.assignment);
    project_holder(&mut task, held, working(store, held)?);
    if !*notified {
        reassigned(&mut mutation, &args.to, &succession.assignment.id, &task);
        *notified = true;
    }
    Ok((task, mutation))
}
