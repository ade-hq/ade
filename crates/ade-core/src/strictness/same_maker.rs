//! A review by the maker of the work, where the step asks for another maker (strictness.md 2, 4).

use super::in_force;
use crate::{
    store::{Store, tasks::TaskRecord},
    tasks::TaskFault,
    wire::{control::ControlSameMaker, strictness::StrictnessReview, tasks::TaskVendor},
};

/// Whether the step that counts for the task asks for a reviewer of another maker. A policy that
/// asks for one without a step does not count.
pub(crate) fn another_maker(store: &Store, task: &TaskRecord) -> Result<bool, TaskFault> {
    let step = in_force(store, task)?.step;
    Ok(step.is_some_and(|step| step.values.review >= StrictnessReview::Vendor))
}

/// What the person is asked before a role gets its exception. None: the step asks nobody.
pub(crate) fn same_maker(
    store: &Store,
    task: &TaskRecord,
    vendors: &[TaskVendor],
    why: &str,
) -> Result<Option<ControlSameMaker>, TaskFault> {
    Ok(another_maker(store, task)?.then(|| ControlSameMaker {
        task_id: task.summary.id.clone(),
        key: task.summary.key.clone(),
        title: task.summary.title.clone(),
        vendors: vendors.to_vec(),
        why: why.chars().take(2_000).collect(),
    }))
}
