//! The step of a branch goes with the branch (strictness.md 3).

use super::{GitContext, MergeRead, store_error};
use crate::{
    store::{Change, ProjectRecord},
    wire::{common::Error, events::SubscriptionData},
};

/// Takes the step from every branch that is neither here nor on a remote, as last fetched. A later
/// branch of that name can hold something else. While Git does not answer, or another repository is
/// in the folder, each keeps its step.
pub(crate) fn forget_gone(context: &GitContext<'_>, project: &ProjectRecord) -> Result<(), Error> {
    let held = context
        .store()?
        .strict_branches(&project.id)
        .map_err(store_error)?;
    let path = project.canonical_path.as_path();
    let paths = &context.runner.platform.paths;
    if held.is_empty() || paths.file_id(path).ok().as_ref() != Some(&project.file_id) {
        return Ok(());
    }
    let names: Vec<_> = held.iter().map(|(name, _)| name.as_str()).collect();
    let places = MergeRead {
        runner: context.runner,
        path,
    }
    .branches(&names)?;
    let mut store = context.store()?;
    // The person can choose anew while Git answers.
    let current = store.strict_branches(&project.id).map_err(store_error)?;
    let changes: Vec<_> = held
        .iter()
        .filter(|step| current.contains(step))
        .filter(|(branch, _)| places.iter().all(|(name, _)| name != branch))
        .map(|(branch, _)| Change::SetStrictness {
            project: &project.id,
            branch: Some(branch),
            strictness: None,
        })
        .collect();
    if changes.is_empty() {
        return Ok(());
    }
    store.apply(&changes).map_err(store_error)?;
    drop(store);
    (context.publish)(SubscriptionData::StrictnessUpdated {
        project_id: project.id.clone(),
    });
    Ok(())
}
