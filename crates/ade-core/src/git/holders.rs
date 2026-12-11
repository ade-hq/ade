use std::collections::BTreeMap;

use crate::store::WorktreeRecord;
use crate::wire::terminals::{State, Survivors};
use crate::wire::worktrees::{Holder, HolderState};

use super::operation::{is_git_operation, plan_of};
use super::{Error, GitContext, store_error};

/// Project every worktree's holders from registry records without taking a
/// repository turn or running Git (§4.4, §4.4.7).
pub fn project_holders(
    context: &GitContext<'_>,
    project_id: &str,
) -> Result<BTreeMap<String, Vec<Holder>>, Error> {
    let rows = context
        .store()?
        .worktrees(project_id)
        .map_err(store_error)?;
    collect_holders(context, &rows)
}

pub(super) fn collect_holders(
    context: &GitContext<'_>,
    rows: &[WorktreeRecord],
) -> Result<BTreeMap<String, Vec<Holder>>, Error> {
    let (terminals, generations, operations, handovers) = {
        let store = context.store()?;
        (
            store.terminals(None, false).map_err(store_error)?,
            store.generations(None).map_err(store_error)?,
            store.operations_for_recovery().map_err(store_error)?,
            store.handover_terminals().map_err(store_error)?,
        )
    };
    let paths = context.runner.platform.paths.as_ref();
    let mut projected = BTreeMap::new();
    for row in rows {
        let mut holders = Vec::new();
        if let Some(path) = &row.canonical_path {
            for terminal in &terminals {
                let state = match terminal.state {
                    State::Starting => HolderState::Starting,
                    State::Running => HolderState::Running,
                    _ if handovers.contains(&terminal.id) => HolderState::Starting,
                    _ => continue,
                };
                if paths.is_within(path, &terminal.cwd_canonical) {
                    holders.push(Holder::Terminal {
                        terminal_id: terminal.id.clone(),
                        state,
                    });
                }
            }
            for generation in &generations {
                if generation.survivors == Survivors::Possible
                    && paths.is_within(path, &generation.cwd_canonical)
                {
                    holders.push(Holder::PossibleSurvivors {
                        terminal_id: generation.terminal_id.clone(),
                        generation: generation.n,
                    });
                }
            }
        }
        for operation in &operations {
            if operation.progress.survivors != Survivors::Possible
                || !is_git_operation(&operation.request.op)
            {
                continue;
            }
            let target = operation
                .request
                .target
                .as_ref()
                .is_some_and(|target| target.kind == "worktree" && target.id == row.id);
            let in_worktree = row.canonical_path.as_ref().is_some_and(|path| {
                plan_of(operation)
                    .ok()
                    .and_then(|plan| plan.launch)
                    .is_some_and(|launch| paths.is_within(path, &launch.cwd))
            });
            if target || in_worktree {
                holders.push(Holder::PossibleGitSurvivors {
                    op_id: operation.request.op_id.to_string(),
                });
            }
        }
        projected.insert(row.id.clone(), holders);
    }
    Ok(projected)
}
