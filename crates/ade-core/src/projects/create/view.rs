//! A creation as the wire shows it (projects.md 8) and the mode and creation of a project.

use crate::store::{CreationRecord, Store, StoreError, Substep};
use crate::supervisor::timestamp;
use crate::wire::agents::AdapterAgentMode;
use crate::wire::projects::{
    CreateStart, CreationItem, CreationItemState, CreationKind, CreationState, CreationStep,
    CreationStepName, CreationStepState, ProjectCreation, ProjectCreationRef,
};

const ORDER: [CreationStepName; 5] = [
    CreationStepName::Folder,
    CreationStepName::Repository,
    CreationStepName::Register,
    CreationStepName::Roles,
    CreationStepName::Start,
];

/// The mode `Project.agent_mode` shows and the project's unfinished creation (core-ipc 15.4). The
/// column is the source of the mode; a single-agent project shows no field, as before the column.
pub(crate) fn mode_and_creation(
    store: &Store,
    project_id: &str,
) -> Result<(Option<AdapterAgentMode>, Option<ProjectCreationRef>), StoreError> {
    let mode = store
        .agent_mode(project_id)?
        .filter(|mode| *mode == AdapterAgentMode::Team);
    let creation = store.creation_of_project(project_id)?.map(|record| {
        let step = current_step(&record);
        ProjectCreationRef {
            id: record.id,
            state: record.state,
            step,
        }
    });
    Ok((mode, creation))
}

pub(crate) fn creation_view(record: &CreationRecord) -> ProjectCreation {
    ProjectCreation {
        id: record.id.clone(),
        op_id: record.op_id.clone(),
        name: record.name.clone(),
        key: record.key.clone(),
        kind: record.kind,
        path: record.path.clone(),
        agent_mode: record.agent_mode,
        plan_hash: record.plan_hash.clone(),
        state: record.state,
        steps: steps(record),
        project_id: record.project_id.clone(),
        failure: record.failure.clone(),
        left: record.left_paths.clone(),
        created_at: timestamp(record.created_at),
        updated_at: timestamp(record.updated_at),
    }
}

/// The journal's substeps that belong to a step, in order. An empty list is a skipped step.
fn substeps(record: &CreationRecord, step: CreationStepName) -> Vec<(String, Option<String>)> {
    let own = |name: &str| (name.to_owned(), None);
    match step {
        CreationStepName::Folder if record.kind != CreationKind::Folder => {
            let mut names = Vec::new();
            if record.plan.root_missing {
                names.push(own("root"));
            }
            names.push(own("dir"));
            names
        }
        CreationStepName::Repository if record.kind == CreationKind::New => {
            vec![own("init"), own("commit")]
        }
        CreationStepName::Repository if record.kind == CreationKind::Clone => vec![own("clone")],
        CreationStepName::Folder | CreationStepName::Repository => Vec::new(),
        CreationStepName::Register => vec![own("register")],
        CreationStepName::Roles => {
            let mut substeps: Vec<_> = record
                .plan
                .roles
                .iter()
                .map(|role| (format!("role:{}", role.key), Some(role.key.clone())))
                .collect();
            if !record.plan.memory_files.is_empty() {
                substeps.push(own("memory:connected"));
            }
            substeps
        }
        CreationStepName::Start => record
            .plan
            .roles
            .iter()
            .filter(|role| role.start == CreateStart::Now)
            .map(|role| (format!("start:{}", role.key), Some(role.key.clone())))
            .filter(|(substep, _)| !record.steps.removed.contains(substep))
            .collect(),
    }
}

fn steps(record: &CreationRecord) -> Vec<CreationStep> {
    let active = matches!(
        record.state,
        CreationState::Running | CreationState::Cancelling
    );
    let mut blocked = false;
    ORDER
        .iter()
        .map(|&step| {
            let names = substeps(record, step);
            let done = names.iter().all(|(name, _)| record.steps.done(name));
            let failed_here = record.state == CreationState::Failed
                && record
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.step == step);
            let state = if names.is_empty() {
                CreationStepState::Skipped
            } else if done {
                CreationStepState::Done
            } else if failed_here {
                CreationStepState::Failed
            } else if active && !blocked {
                CreationStepState::Running
            } else {
                CreationStepState::Pending
            };
            if !matches!(state, CreationStepState::Done | CreationStepState::Skipped) {
                blocked = true;
            }
            let items = matches!(step, CreationStepName::Roles | CreationStepName::Start)
                .then(|| items(record, step, &names, failed_here));
            CreationStep { step, state, items }
        })
        .collect()
}

fn items(
    record: &CreationRecord,
    step: CreationStepName,
    names: &[(String, Option<String>)],
    failed_here: bool,
) -> Vec<CreationItem> {
    names
        .iter()
        .filter_map(|(name, key)| {
            let key = key.clone()?;
            let done = record.steps.done(name);
            let entered = record.steps.substeps.get(name) == Some(&Substep::Entered);
            let failed = failed_here && !done && entered;
            let state = match (done, failed) {
                (true, _)
                    if step == CreationStepName::Start && record.steps.lost.contains(name) =>
                {
                    CreationItemState::StartedLost
                }
                (true, _) if step == CreationStepName::Start => CreationItemState::Started,
                (true, _) => CreationItemState::Done,
                (false, true) => CreationItemState::Failed,
                (false, false) => CreationItemState::Pending,
            };
            Some(CreationItem {
                key,
                state,
                error: failed
                    .then(|| record.failure.as_ref().map(|failure| failure.error.clone()))
                    .flatten(),
            })
        })
        .collect()
}

/// The step the creation is at: the first one that is not done or skipped, else the last.
pub(crate) fn current_step(record: &CreationRecord) -> CreationStepName {
    steps(record)
        .into_iter()
        .find(|item| {
            !matches!(
                item.state,
                CreationStepState::Done | CreationStepState::Skipped
            )
        })
        .map_or(CreationStepName::Start, |item| item.step)
}
