//! The steps the person chose: `strictness.get` and `strictness.set`, and what the calls for the
//! policy show and save of them (strictness.md 2 to 4).

use serde_json::json;

use super::{
    in_force::{held_values, lay, named, review_of, values},
    makers,
};
use crate::{
    ipc::{Caller, error, internal},
    store::{Millis, Store, StoreError},
    supervisor::timestamp,
    tasks::{self, TaskFault, denied, record},
    wire::{
        common::ErrorCode,
        control::{ControlApprovalSubject, ControlSet, ControlStrictness, ControlTerms},
        strictness::{
            SET_OP, Strictness, StrictnessCi, StrictnessGetResult, StrictnessPlace,
            StrictnessReview, StrictnessSetArgs, StrictnessStep, StrictnessValues,
        },
        tasks::{TaskActor, TaskCiChecks, TaskPolicy, TaskPolicySetArgs},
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

/// What comes of a PM's call.
pub(crate) enum Proposal {
    /// The branch holds this step already, so nobody is asked.
    Held(Option<Strictness>),
    Ask(Box<ControlApprovalSubject>),
}

/// The step a PM proposes for a branch, with what the person said about it.
pub(crate) fn propose(
    store: &Store,
    caller: &Caller,
    args: &StrictnessSetArgs,
    at: Millis,
) -> Result<Proposal, TaskFault> {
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
            strictness: Some(ControlStrictness {
                branch: branch.clone(),
                from: step_at(store, project, branch).map_err(|_| internal())?,
                step: args.step,
                after: step_after(store, project, args.step).map_err(|_| internal())?,
            }),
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

/// The step that counts for a task of its own that is merged into the branch.
pub(crate) fn step_at(
    store: &Store,
    project: &str,
    branch: &str,
) -> Result<Option<StrictnessStep>, StoreError> {
    let held = match store.branch_strictness(project, branch)? {
        Some(held) => Some(held),
        None => store.project_strictness(project)?,
    };
    Ok(held.map(|held| held.step))
}

/// The step that counts on a branch once it holds `step`. None there: the project's.
pub(crate) fn step_after(
    store: &Store,
    project: &str,
    step: Option<StrictnessStep>,
) -> Result<Option<StrictnessStep>, StoreError> {
    if step.is_some() {
        return Ok(step);
    }
    let held = store.project_strictness(project)?;
    Ok(held.map(|held| held.step))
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

/// The step a project starts with.
pub(crate) fn usual(at: Millis) -> Strictness {
    Strictness {
        step: StrictnessStep::Usual,
        own: None,
        by: TaskActor::Owner,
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
