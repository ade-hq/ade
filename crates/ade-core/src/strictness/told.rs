//! The step that a task's brief and a role's launch speak of (strictness.md 5).

use std::sync::Mutex;

use super::{
    InForce, Steps,
    text::{self, Reader, Told},
};
use crate::{
    ipc::internal,
    store::{Store, StoreError, tasks::TaskRecord},
    supervisor::Service,
    tasks::{TaskFault, policy},
    wire::{
        agents::AdapterRole,
        control::ControlSet,
        tasks::{TaskAssignArgs, TaskDispatchPurpose, TaskHolder, TaskPurpose, TaskRef},
    },
};

/// For the brief of a task. `checks`: those that the step asks for can be read.
pub(crate) fn in_brief(
    store: &Store,
    task: &TaskRecord,
    judged: &InForce,
    purpose: TaskPurpose,
    checks: bool,
) -> Result<Option<String>, StoreError> {
    let reader = task_reader(purpose);
    let project = &task.summary.project_id;
    let critical_apart = reader == Reader::Lead
        && match Steps::load(store, project)? {
            Some(steps) => steps.critical_apart(store, project, judged)?,
            None => false,
        };
    let text = text::step(&Told {
        judged,
        reader,
        checks,
        critical_apart,
    });
    Ok(text.map(|mut text| {
        use crate::wire::strictness::StrictnessStep::{Careful, Maximum, Usual};
        if judged
            .step
            .as_ref()
            .is_some_and(|step| matches!(step.step, Usual | Careful | Maximum))
        {
            let max = task
                .max_review_rounds
                .unwrap_or(judged.policy.max_review_rounds);
            text.push_str(&format!("\nThis task has up to {max} review rounds."));
        }
        text
    }))
}

pub(super) fn task_reader(purpose: TaskPurpose) -> Reader {
    match purpose {
        TaskPurpose::Plan | TaskPurpose::Lead => Reader::Lead,
        TaskPurpose::Work => Reader::Worker,
        TaskPurpose::Review => Reader::Reviewer,
    }
}

/// Who reads the step of a role's folder. None: what a reviewer reads has a step, and the brief
/// names it.
pub(super) fn folder_reader(set: ControlSet) -> Option<Reader> {
    Some(match set {
        ControlSet::Pm => Reader::Pm,
        ControlSet::Lead => Reader::Lead,
        ControlSet::Agent => Reader::Alone,
        ControlSet::Duty | ControlSet::Worker => Reader::Worker,
        ControlSet::Reviewer => return None,
    })
}

/// The step of the branch checked out in a role's folder.
pub(super) fn folder(
    store: &Store,
    steps: &Steps,
    worktree: Option<&str>,
) -> Result<InForce, StoreError> {
    let tree = worktree.map(|id| store.worktree(id)).transpose()?.flatten();
    steps.folder(tree.and_then(|tree| tree.branch).as_deref())
}

/// How agents work, for each launch of a role. `starts`: the task it is started with, which it
/// holds only once it runs.
pub(crate) fn at_launch(
    service: &Service,
    store: &Mutex<Store>,
    role: &AdapterRole,
    set: ControlSet,
    worktree: Option<&str>,
    starts: Option<&TaskAssignArgs>,
) -> Result<String, TaskFault> {
    let everyone = text::launch(set);
    let Some(step) = of_role(service, store, role, set, worktree, starts)? else {
        return Ok(everyone);
    };
    Ok(match set {
        // It gets no tasks.
        ControlSet::Agent => format!("{everyone}\n{step}"),
        _ => format!("{everyone}\n{step}\n{}", text::BRIEF_FIRST),
    })
}

fn of_role(
    service: &Service,
    store: &Mutex<Store>,
    role: &AdapterRole,
    set: ControlSet,
    worktree: Option<&str>,
    starts: Option<&TaskAssignArgs>,
) -> Result<Option<String>, TaskFault> {
    let failed = |_: StoreError| internal();
    let project = &role.project_id;
    let (registered, unread) = {
        let store = store.lock().expect("store poisoned");
        let unread = store.task_policy(project).map_err(failed)?.is_none();
        // Nobody chose a step, so there is nothing to read.
        if unread
            && store.project_strictness(project).map_err(failed)?.is_none()
            && store.strict_branches(project).map_err(failed)?.is_empty()
        {
            return Ok(None);
        }
        let registered = store.project(project).map_err(failed)?;
        (registered.ok_or_else(internal)?, unread)
    };
    // A new project has a step before anybody read its policy, which this reading does not store.
    let source = unread
        .then(|| policy::source_of(service, &registered))
        .flatten();
    let (judged, reader, critical_apart, head) = {
        let store = store.lock().expect("store poisoned");
        let (policy, _) = policy::load(&store, &registered, source.as_ref())?;
        let steps = Steps::over(&store, project, policy).map_err(failed)?;
        let work = match set {
            ControlSet::Worker | ControlSet::Reviewer => work(&store, role, starts)?,
            _ => None,
        };
        let (judged, reader, head) = if let Some((task, purpose)) = work {
            let task = store
                .task(&TaskRef::Id { task_id: task })
                .map_err(failed)?
                .ok_or_else(internal)?;
            let judged = steps.of(&store, &task);
            let reader = match purpose {
                TaskPurpose::Review => Reader::Reviewer,
                _ => Reader::Worker,
            };
            (judged.map_err(failed)?, reader, task.summary.head)
        } else if let Some(reader) = folder_reader(set) {
            (
                folder(&store, &steps, worktree).map_err(failed)?,
                reader,
                None,
            )
        } else {
            return Ok(None);
        };
        let critical_apart = matches!(reader, Reader::Pm | Reader::Lead)
            && steps
                .critical_apart(&store, project, &judged)
                .map_err(failed)?;
        (judged, reader, critical_apart, head)
    };
    let checks = checks(service, &registered, &judged, head.as_deref());
    Ok(text::step(&Told {
        judged: &judged,
        reader,
        checks,
        critical_apart,
    }))
}

/// The task that a worker or a reviewer works on.
fn work(
    store: &Store,
    role: &AdapterRole,
    starts: Option<&TaskAssignArgs>,
) -> Result<Option<(String, TaskPurpose)>, TaskFault> {
    if let Some(args) = starts {
        let purpose = match args.purpose {
            TaskDispatchPurpose::Lead => TaskPurpose::Lead,
            TaskDispatchPurpose::Work => TaskPurpose::Work,
            TaskDispatchPurpose::Review => TaskPurpose::Review,
        };
        return Ok(Some((args.task_id.clone(), purpose)));
    }
    let holder = TaskHolder::Role {
        role_id: role.id.clone(),
    };
    let held = store
        .task_grant_targets(&role.project_id, &holder)
        .map_err(|_| internal())?;
    Ok(held
        .into_iter()
        .find(|(_, purpose)| matches!(purpose, TaskPurpose::Work | TaskPurpose::Review)))
}

/// Whether the checks can be read that the step of a task asks for, for its brief. True where it
/// asks for none.
pub(crate) fn checks_of_task(service: &Service, store: &Mutex<Store>, task: &str) -> bool {
    let (registered, judged, head) = {
        let store = store.lock().expect("store poisoned");
        let reference = TaskRef::Id {
            task_id: task.into(),
        };
        let Ok(Some(task)) = store.task(&reference) else {
            return true;
        };
        let Ok(Some(judged)) = super::judge(&store, &task) else {
            return true;
        };
        (
            store.project(&task.summary.project_id),
            judged,
            task.summary.head,
        )
    };
    match registered {
        Ok(Some(project)) => checks(service, &project, &judged, head.as_deref()),
        _ => true,
    }
}

fn checks(
    service: &Service,
    project: &crate::store::ProjectRecord,
    judged: &InForce,
    head: Option<&str>,
) -> bool {
    use crate::wire::strictness::StrictnessStep::{Careful, Maximum};
    if !judged.asks_for_all_checks() {
        return true;
    }
    if judged
        .step
        .as_ref()
        .is_some_and(|step| matches!(step.step, Careful | Maximum))
    {
        return !policy::origin_has_no_ci(service, project)
            && !head
                .is_some_and(|head| service.ci_receipts.known_no_merge_checks(&project.id, head));
    }
    policy::checks_readable(service, project)
}
