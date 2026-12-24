//! The step that a task's brief speaks of (strictness.md 5).

use std::sync::Mutex;

use super::{
    InForce, Steps,
    text::{self, Reader, Told},
};
use crate::{
    store::{Store, StoreError, tasks::TaskRecord},
    supervisor::Service,
    tasks::policy,
    wire::tasks::{TaskPurpose, TaskRef},
};

/// For the brief of a task. `checks`: those that the step asks for can be read.
pub(crate) fn in_brief(
    store: &Store,
    task: &TaskRecord,
    judged: &InForce,
    purpose: TaskPurpose,
    checks: bool,
) -> Result<Option<String>, StoreError> {
    let reader = match purpose {
        TaskPurpose::Plan | TaskPurpose::Lead => Reader::Lead,
        TaskPurpose::Work => Reader::Worker,
        TaskPurpose::Review => Reader::Reviewer,
    };
    let project = &task.summary.project_id;
    let critical_apart = reader == Reader::Lead
        && match Steps::load(store, project)? {
            Some(steps) => steps.critical_apart(store, project, judged)?,
            None => false,
        };
    Ok(text::step(&Told {
        judged,
        reader,
        checks,
        critical_apart,
    }))
}

/// Whether the checks can be read that the step of a task asks for, for its brief. True where it
/// asks for none.
pub(crate) fn checks_of_task(service: &Service, store: &Mutex<Store>, task: &str) -> bool {
    let registered = {
        let store = store.lock().expect("store poisoned");
        let reference = TaskRef::Id {
            task_id: task.into(),
        };
        let Ok(Some(task)) = store.task(&reference) else {
            return true;
        };
        match super::judge(&store, &task) {
            Ok(Some(judged)) if judged.asks_for_all_checks() => {
                store.project(&task.summary.project_id)
            }
            _ => return true,
        }
    };
    match registered {
        Ok(Some(project)) => policy::checks_readable(service, &project),
        _ => true,
    }
}
