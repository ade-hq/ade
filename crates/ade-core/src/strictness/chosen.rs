//! The steps the person chose: `strictness.get` and `strictness.set`, and what the calls for the
//! policy show and save of them (strictness.md 2 to 4).

use serde_json::json;

use super::{
    InForce, Link, Steps,
    in_force::{held_values, lay, named, review_of, values},
    makers,
};
use crate::{
    ipc::{Caller, error, internal},
    store::{
        Millis, Store, StoreError,
        tasks::{TaskJournalEntry, TaskRecord},
    },
    supervisor::timestamp,
    tasks::{self, TaskFault, denied, record},
    wire::{
        common::ErrorCode,
        control::{
            ControlApprovalSubject, ControlSet, ControlStrictness, ControlTaskStep, ControlTerms,
        },
        strictness::{
            SET_OP, Strictness, StrictnessCi, StrictnessGetResult, StrictnessPlace,
            StrictnessReview, StrictnessSetArgs, StrictnessStep, StrictnessUnavailable,
            StrictnessValues,
        },
        tasks::{
            TaskActor, TaskCiChecks, TaskEventData, TaskEventKind, TaskPolicy, TaskPolicySetArgs,
            TaskState, TaskStrictnessChoice, TaskStrictnessPicker,
        },
    },
};

pub(crate) fn get(store: &Store, project: &str) -> Result<StrictnessGetResult, StoreError> {
    let makers = makers(store, project)?;
    let own = store.project_strictness(project)?;
    let branches = store.strict_branches(project)?;
    let held = (own.into_iter().map(|held| (None, held)))
        .chain((branches.into_iter()).map(|(branch, held)| (Some(branch), held)));
    let places = held
        .map(|(branch, strictness)| {
            let review = held_values(&strictness)?.review;
            Ok(StrictnessPlace {
                branch,
                one_maker: review >= StrictnessReview::Vendor && makers.len() < 2,
                strictness,
            })
        })
        .collect::<Result<_, StoreError>>()?;
    Ok(StrictnessGetResult {
        places,
        makers: makers.into_iter().collect(),
        unread: store.unread_step_changes(project)?,
    })
}

/// What the place holds after the call. None: the person took its step away.
pub(crate) fn set(
    store: &Store,
    caller: &Caller,
    args: &StrictnessSetArgs,
    at: Millis,
) -> Result<Option<Strictness>, TaskFault> {
    if !matches!(caller, Caller::Owner) {
        return Err(denied(caller, SET_OP, "owner_only"));
    }
    tasks::project(store, caller, SET_OP, &args.project_id)?;
    let Some(step) = args.step else {
        return Ok(None);
    };
    let values = values(step)
        .or(args.own)
        .ok_or_else(|| tasks::invalid("/args/own", "Name the five values of this step"))?;
    chosen(store, &args.project_id, values, record::actor(caller)?, at).map(Some)
}

/// A task whose own step a call is about.
pub(crate) struct TaskStep {
    pub(crate) task: TaskRecord,
    /// The journal row of the change. None: the task holds this choice already.
    pub(crate) entry: Option<TaskJournalEntry>,
}

/// The person's call for a task: a step by its name, or none, so that it inherits again.
pub(crate) fn set_task(
    store: &Store,
    caller: &Caller,
    args: &StrictnessSetArgs,
    task_id: &str,
    at: Millis,
) -> Result<TaskStep, TaskFault> {
    if !matches!(caller, Caller::Owner) {
        return Err(denied(caller, SET_OP, "owner_only"));
    }
    let task = task_of(store, caller, args, task_id)?;
    task_step(store, task, args.step, at)
}

/// The task that `strictness.set` names: an open one of the project it names.
fn task_of(
    store: &Store,
    caller: &Caller,
    args: &StrictnessSetArgs,
    task_id: &str,
) -> Result<TaskRecord, TaskFault> {
    if args.branch.is_some() {
        return Err(tasks::invalid(
            "/args/task_id",
            "Name a branch or a task, not both",
        ));
    }
    if args.step == Some(StrictnessStep::Own) || args.own.is_some() {
        return Err(tasks::invalid(
            "/args/step",
            "A task takes a step by its name",
        ));
    }
    let project = &args.project_id;
    tasks::project(store, caller, SET_OP, project)?;
    let task = record::linked_task(store, caller, SET_OP, project, task_id, "/args/task_id")?;
    record::require_open(&task)?;
    Ok(task)
}

/// Puts the step on the task in the person's name. A step that the project cannot hold now is
/// refused.
pub(crate) fn task_step(
    store: &Store,
    mut task: TaskRecord,
    step: Option<StrictnessStep>,
    at: Millis,
) -> Result<TaskStep, TaskFault> {
    if task.own_strictness.as_ref().map(|held| held.step) == step {
        return Ok(TaskStep { task, entry: None });
    }
    task.own_strictness = accepted(store, &task.summary.project_id, step, at)?;
    task.summary.updated_at = timestamp(at);
    super::show(store, &mut task).map_err(|_| internal())?;
    let entry = TaskJournalEntry {
        kind: TaskEventKind::Updated,
        by: TaskActor::Owner,
        at,
        data: TaskEventData {
            fields: Some(vec!["strictness".into()]),
            ..TaskEventData::default()
        },
    };
    Ok(TaskStep {
        task,
        entry: Some(entry),
    })
}

/// What counts for the task once it holds `step` as its own, or none.
fn with_step(
    steps: &Steps,
    store: &Store,
    task: &TaskRecord,
    step: Option<StrictnessStep>,
) -> Result<InForce, StoreError> {
    let own = Link {
        target: task.own_target.clone(),
        strictness: step.map(|step| Strictness {
            step,
            own: None,
            by: TaskActor::Owner,
            at: task.summary.updated_at.clone(),
        }),
    };
    steps.task(store, &task.summary, own)
}

/// What a yes to this step changes for the task, by what counts for it now and what the branch it
/// is merged into asks for.
pub(crate) fn proposed_for_task(
    store: &Store,
    task: &TaskRecord,
    step: Option<StrictnessStep>,
) -> Result<ControlStrictness, StoreError> {
    let steps = Steps::load(store, &task.summary.project_id)?
        .ok_or(StoreError::InvalidData("a task without a policy"))?;
    let from = task.own_strictness.as_ref().map(|held| held.step);
    let before = with_step(&steps, store, task, from)?;
    let after = with_step(&steps, store, task, step)?;
    let counts = |judged: &InForce| judged.step.as_ref().map(|step| (step.step, step.source));
    let (before, before_source) = counts(&before).unzip();
    let (now, after_source) = counts(&after).unzip();
    Ok(ControlStrictness {
        branch: after.policy.target.branch,
        from,
        before,
        step,
        after: now,
        task: Some(ControlTaskStep {
            task_id: task.summary.id.clone(),
            key: task.summary.key.clone(),
            before_source,
            after_source,
            checks: after.policy.ci,
            destination_checks: after.destination_checks,
        }),
    })
}

/// What each choice of its own step would give an open task, for the picker: inheritance first.
pub(crate) fn picker(
    store: &Store,
    task: &TaskRecord,
) -> Result<Option<TaskStrictnessPicker>, StoreError> {
    use StrictnessStep::{Careful, Draft, Fast, Maximum, Usual};
    let project = &task.summary.project_id;
    let Some(steps) = Steps::load(store, project)? else {
        return Ok(None);
    };
    if task.summary.state != TaskState::Open {
        return Ok(None);
    }
    let two_makers = makers(store, project)?.len() > 1;
    let mut destination = String::new();
    let mut choices = Vec::with_capacity(6);
    for step in [
        None,
        Some(Draft),
        Some(Fast),
        Some(Usual),
        Some(Careful),
        Some(Maximum),
    ] {
        let judged = with_step(&steps, store, task, step)?;
        let asks_vendor = step
            .and_then(values)
            .is_some_and(|values| values.review == StrictnessReview::Vendor);
        let counts = judged.step.as_ref();
        choices.push(TaskStrictnessChoice {
            step,
            counts: counts.map(|step| step.step),
            source: counts.map(|step| step.source),
            values: counts.map(|step| step.values),
            rounds: task
                .max_review_rounds
                .unwrap_or(judged.policy.max_review_rounds),
            checks: judged.policy.ci,
            destination_checks: judged.destination_checks,
            unavailable: (asks_vendor && !two_makers).then_some(StrictnessUnavailable::OneMaker),
        });
        destination = judged.policy.target.branch;
    }
    Ok(Some(TaskStrictnessPicker {
        destination,
        choices,
    }))
}

/// What comes of a PM's call.
pub(crate) enum Proposal {
    /// The branch or the task holds this step already, so nobody is asked.
    Held(Option<Strictness>),
    Ask(Box<ControlApprovalSubject>),
}

/// The step a PM proposes for an open task of its project, with what the person said about it.
fn propose_for_task(
    store: &Store,
    caller: &Caller,
    args: &StrictnessSetArgs,
    task_id: &str,
    at: Millis,
) -> Result<Proposal, TaskFault> {
    if caller.seat() != Some(ControlSet::Pm) {
        return Err(denied(caller, SET_OP, "owner_only"));
    }
    let task = task_of(store, caller, args, task_id)?;
    let why = args.why.as_deref().unwrap_or_default().trim();
    if why.is_empty() {
        return Err(tasks::invalid(
            "/args/why",
            "Give the person's own words about this task",
        ));
    }
    accepted(store, &args.project_id, args.step, at)?;
    if task.own_strictness.as_ref().map(|held| held.step) == args.step {
        return Ok(Proposal::Held(task.own_strictness));
    }
    let terms = proposed_for_task(store, &task, args.step).map_err(|_| internal())?;
    let mut said = why.chars();
    Ok(Proposal::Ask(Box::new(ControlApprovalSubject {
        branch: Some(terms.branch.clone()),
        terms: ControlTerms {
            strictness: Some(terms),
            ..ControlTerms::default()
        },
        text: Some(said.by_ref().take(2_000).collect()),
        text_truncated: Some(said.next().is_some()),
        ..ControlApprovalSubject::default()
    })))
}

/// The step a PM proposes for a branch or a task, with what the person said about it.
pub(crate) fn propose(
    store: &Store,
    caller: &Caller,
    args: &StrictnessSetArgs,
    at: Millis,
) -> Result<Proposal, TaskFault> {
    if let Some(task_id) = &args.task_id {
        return propose_for_task(store, caller, args, task_id, at);
    }
    let project = &args.project_id;
    let Some(branch) = args
        .branch
        .as_ref()
        .filter(|_| caller.seat() == Some(ControlSet::Pm))
    else {
        return Err(denied(caller, SET_OP, "owner_only"));
    };
    tasks::project(store, caller, SET_OP, project)?;
    let why = args.why.as_deref().unwrap_or_default().trim();
    if why.is_empty() {
        return Err(tasks::invalid(
            "/args/why",
            "Give the person's own words about this branch",
        ));
    }
    accepted(store, project, args.step, at)?;
    let held = store
        .branch_strictness(project, branch)
        .map_err(|_| internal())?;
    if held.as_ref().map(|held| held.step) == args.step {
        return Ok(Proposal::Held(held));
    }
    let mut said = why.chars();
    Ok(Proposal::Ask(Box::new(ControlApprovalSubject {
        terms: ControlTerms {
            strictness: Some(proposed(store, project, branch, args.step).map_err(|_| internal())?),
            ..ControlTerms::default()
        },
        branch: Some(branch.clone()),
        text: Some(said.by_ref().take(2_000).collect()),
        text_truncated: Some(said.next().is_some()),
        ..ControlApprovalSubject::default()
    })))
}

/// What the branch holds after the person's yes. None: nothing of its own.
pub(crate) fn accepted(
    store: &Store,
    project: &str,
    step: Option<StrictnessStep>,
    at: Millis,
) -> Result<Option<Strictness>, TaskFault> {
    let Some(step) = step else {
        return Ok(None);
    };
    let values =
        values(step).ok_or_else(|| tasks::invalid("/args/step", "Propose a step by its name"))?;
    chosen(store, project, values, TaskActor::Owner, at).map(Some)
}

/// What a yes to this step changes on the branch, by what the branch and the project hold now.
pub(crate) fn proposed(
    store: &Store,
    project: &str,
    branch: &str,
    step: Option<StrictnessStep>,
) -> Result<ControlStrictness, StoreError> {
    let own = store.branch_strictness(project, branch)?;
    let from = own.map(|held| held.step);
    let everywhere = store.project_strictness(project)?.map(|held| held.step);
    Ok(ControlStrictness {
        branch: branch.into(),
        from,
        before: from.or(everywhere),
        step,
        after: step.or(everywhere),
        task: None,
    })
}

/// A step with these values, or why the project cannot hold it now.
fn chosen(
    store: &Store,
    project: &str,
    values: StrictnessValues,
    by: TaskActor,
    at: Millis,
) -> Result<Strictness, TaskFault> {
    if values.review == StrictnessReview::Several {
        return Err(error(
            ErrorCode::Unsupported,
            "A step with two separate reviews is not available yet",
            false,
            json!({"what": "two_reviews"}),
        ));
    }
    if values.review == StrictnessReview::Vendor {
        let makers = makers(store, project).map_err(|_| internal())?;
        if makers.len() < 2 {
            return Err(error(
                ErrorCode::Conflict,
                "This step needs models of two makers",
                false,
                json!({"reason": "one_maker", "makers": makers}),
            ));
        }
    }
    let step = named(&values);
    Ok(Strictness {
        step,
        own: (step == StrictnessStep::Own).then_some(values),
        by,
        at: timestamp(at),
    })
}

/// The step a project starts with. Nobody chose it.
pub(crate) fn usual(at: Millis) -> Strictness {
    Strictness {
        step: StrictnessStep::Usual,
        own: None,
        by: TaskActor::Core,
        at: timestamp(at),
    }
}

/// Whether the project's step asks for checks that the policy does not.
pub(crate) fn asks_for_checks(store: &Store, project: &str) -> Result<bool, StoreError> {
    let Some(held) = store.project_strictness(project)? else {
        return Ok(false);
    };
    let policy = store.task_policy(project)?;
    Ok(held_values(&held)?.ci == StrictnessCi::All
        && policy.is_none_or(|policy| policy.ci == TaskCiChecks::None))
}

/// The answer to `task.policy.get`: the policy with the project's step laid over it. `checks`: those
/// that only the step asks for can be read.
pub(crate) fn shown(
    store: &Store,
    project: &str,
    policy: &TaskPolicy,
    checks: bool,
) -> Result<TaskPolicy, StoreError> {
    Ok(match store.project_strictness(project)? {
        Some(held) => laid(policy, held_values(&held)?, checks),
        None => policy.clone(),
    })
}

fn laid(policy: &TaskPolicy, mut values: StrictnessValues, checks: bool) -> TaskPolicy {
    if !checks {
        values.ci = values.ci.min(StrictnessCi::Project);
    }
    let mut policy = policy.clone();
    lay(&mut policy, &values);
    policy
}

/// What a `task.policy.set` changes in a project that has a step.
#[derive(Debug)]
pub(crate) struct Saved {
    pub(crate) policy: TaskPolicy,
    /// None: the step stays as it is.
    pub(crate) step: Option<Strictness>,
    pub(crate) shown: TaskPolicy,
}

/// The page saves all its choices at once. What differs from the answer it began with goes to the
/// step where a step holds it, else to the policy, so the next answer is what was saved, and the
/// policy without the step keeps the rest. None: the project has no step.
pub(crate) fn save(
    store: &Store,
    caller: &Caller,
    args: &TaskPolicySetArgs,
    checks: bool,
    at: Millis,
) -> Result<Option<Saved>, TaskFault> {
    let (project, saved) = (&args.project_id, &args.policy);
    tasks::project(store, caller, "task.policy.set", project)?;
    let read = |_: StoreError| internal();
    let Some(held) = store.project_strictness(project).map_err(read)? else {
        return Ok(None);
    };
    let before = held_values(&held).map_err(read)?;
    let policy = store.task_policy(project).map_err(read)?;
    let mut policy = policy.unwrap_or_else(|| saved.clone());
    let answer = laid(&policy, before, checks);

    let mut values = before;
    if saved.independence != answer.independence {
        values.review = review_of(saved.independence);
    }
    if saved.max_review_rounds != answer.max_review_rounds {
        values.rounds = saved.max_review_rounds;
    }
    if (&saved.ci, &saved.handin.ci) != (&answer.ci, &answer.handin.ci) {
        values.ci = match (&saved.ci, &saved.handin.ci) {
            (TaskCiChecks::None, TaskCiChecks::None) => StrictnessCi::Skip,
            (TaskCiChecks::None, _) => StrictnessCi::Project,
            _ => before.ci.max(StrictnessCi::Project),
        };
    }

    let given = laid(&policy, values, checks);
    policy.prefix.clone_from(&saved.prefix);
    policy.target.clone_from(&saved.target);
    policy.handin.pushed = saved.handin.pushed;
    policy.refuse_attribution = saved.refuse_attribution;
    if given.require_files_named != saved.require_files_named {
        policy.require_files_named = saved.require_files_named;
    }
    if given.ci != saved.ci {
        policy.ci.clone_from(&saved.ci);
    }
    if given.handin.ci != saved.handin.ci {
        policy.handin.ci.clone_from(&saved.handin.ci);
    }
    let step = (values != before)
        .then(|| chosen(store, project, values, record::actor(caller)?, at))
        .transpose()?;
    Ok(Some(Saved {
        shown: laid(&policy, values, checks),
        policy,
        step,
    }))
}

#[cfg(test)]
mod tests;
