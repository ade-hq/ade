use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use ade_platform::{BootId, ProcessSupervisor, RecordedTree};
use serde::Serialize;
use serde_json::{Value, json};

use crate::store::{Change, Completion, OperationRecord, ProjectRecord, UnitKind, WorktreeRecord};
use crate::wire::JsonObject;
use crate::wire::terminals::Survivors;
use crate::wire::worktrees::{Holder, State};

use super::create::{owns_creation_lock, path_exists, settle_create};
use super::operation::{
    Effect, Pending, UNLOCK_OPERATION, UnlockPlan, is_git_operation, own_request, plan_of,
    publish_removed, publish_worktree,
};
use super::registry::{find_listed, reconcile, rev_path, worktree};
use super::remove::{finish_branch_with_survivors, settle_remove};
use super::runner::says_it_ended;
use super::{
    Error, GitContext, PorcelainWorktree, RepositoryTurn, error, internal, now, store_error,
};

/// Run the Git portion of start-up after process recovery (§1.7 step 5).
/// A project that fails is logged with its error code and does not stop the
/// others; a later reconciliation can settle its pending steps.
pub fn recover_worktrees_at_startup(context: &GitContext<'_>) -> Result<(), Error> {
    super::changes::clear_index_copies(context.runner.platform.paths.as_ref());
    recover_projects(context, &mut std::io::stderr())
}

/// Start-up recovery with the log it writes to: the core's stderr in the
/// service. Each failing project gets one line with its id and error code,
/// never Git's output, and the trace event.
pub(super) fn recover_projects(context: &GitContext<'_>, log: &mut dyn Write) -> Result<(), Error> {
    let projects = context.store()?.projects(false).map_err(store_error)?;
    std::thread::scope(|scope| {
        for batch in projects.chunks(8) {
            let workers: Vec<_> = batch
                .iter()
                .cloned()
                .map(|mut project| {
                    let id = project.id.clone();
                    let worker = scope.spawn(move || {
                        let common = project.common_dir.clone();
                        let turn = context.queue.enter(&common)?;
                        reconcile(context, &turn, &mut project, true).map(|_| ())
                    });
                    (id, worker)
                })
                .collect();
            for (id, worker) in workers {
                let result = worker.join().map_err(|_| internal());
                if let Err(failure) = result.and_then(|result| result) {
                    // Best effort: a closed stderr must not stop recovery.
                    let _ = writeln!(log, "Project {id} start-up recovery: {}", failure.code);
                    context.runner.platform.trace.emit(
                        &format!("git:recovery:{id}:{}", failure.code),
                        None,
                        ade_platform::Stage::Core("project_recovery_failed"),
                    );
                }
            }
        }
    });
    Ok(())
}

/// Settle one operation during start-up using the project's Git list and
/// process evidence (§1.7 step 5, §4.4.8).
pub fn settle_git_step(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &ProjectRecord,
    operation: &OperationRecord,
    listed: &[PorcelainWorktree],
) -> Result<(), Error> {
    settle(context, turn, project, operation, listed, true).map(|_| ())
}

pub(super) fn reconcile_operations(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &ProjectRecord,
    listed: &[PorcelainWorktree],
    startup: bool,
) -> Result<BTreeSet<String>, Error> {
    recheck_pty(context, &project.id)?;
    settle_project(context, turn, project, listed, startup, false)
}

pub(super) fn clear_for_removal(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &ProjectRecord,
    listed: &[PorcelainWorktree],
) -> Result<(), Error> {
    recheck_pty(context, &project.id)?;
    settle_project(context, turn, project, listed, false, true)?;
    Ok(())
}

fn recheck_pty(context: &GitContext<'_>, project_id: &str) -> Result<(), Error> {
    let holders = super::project_holders(context, project_id)?;
    let pairs: BTreeSet<_> = holders
        .into_values()
        .flatten()
        .filter_map(|holder| match holder {
            Holder::PossibleSurvivors {
                terminal_id,
                generation,
            } => Some((terminal_id, generation)),
            _ => None,
        })
        .collect();
    if !pairs.is_empty() {
        let pairs: Vec<_> = pairs.into_iter().collect();
        (context.recheck_generations)(&pairs)?;
    }
    Ok(())
}

fn settle_project(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &ProjectRecord,
    listed: &[PorcelainWorktree],
    startup: bool,
    flags_only: bool,
) -> Result<BTreeSet<String>, Error> {
    let mut settled = BTreeSet::new();
    let operations = context
        .store()?
        .operations_for_recovery()
        .map_err(store_error)?;
    for record in operations.iter().filter(|record| {
        record.request.scope.project_id.as_deref() == Some(project.id.as_str())
            && is_git_operation(&record.request.op)
            && (!flags_only || record.finished.is_some())
    }) {
        if let Some(id) = settle(context, turn, project, record, listed, startup)?
            && record.request.op == "worktree.create"
        {
            settled.insert(id);
        }
    }
    Ok(settled)
}

fn settle(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &ProjectRecord,
    record: &OperationRecord,
    listed: &[PorcelainWorktree],
    startup: bool,
) -> Result<Option<String>, Error> {
    if !turn.matches(context.queue, &project.common_dir)
        || record.request.scope.project_id.as_deref() != Some(project.id.as_str())
        || !is_git_operation(&record.request.op)
    {
        return Err(internal());
    }
    let row_only = record.finished.is_some();
    if row_only && record.progress.survivors == Survivors::None {
        return Ok(None);
    }
    let id = &record.request.target.as_ref().ok_or_else(internal)?.id;
    let row = worktree(context, id)?;
    let mut operation = Pending::from_record(row, record)?;
    let cause = error("interrupted", "Git operation was interrupted", json!({}));
    if !tree_ended(context, record, startup)?
        && !(stored_exit_ended(record) && nothing_left(context, &operation.row, listed)?)
    {
        if row_only {
            return Ok(None);
        }
        operation.progress.survivors = Survivors::Possible;
        if matches!(operation.plan.effect, Effect::Remove(_))
            && operation.progress.phase.as_deref() == Some("deleting_branch")
        {
            finish_branch_with_survivors(context, &mut operation, cause)?;
        } else if matches!(operation.plan.effect, Effect::Mend {}) {
            let row = operation.row.clone();
            settled_result(operation.finish(
                context,
                Change::PutWorktree(&row),
                Err::<JsonObject, _>(cause),
            ))?;
        } else {
            settled_result(operation.fail_with_survivors::<JsonObject>(context, cause))?;
        }
        return Ok(Some(id.clone()));
    }

    let launch_tag = operation
        .plan
        .launch
        .as_ref()
        .map(|launch| launch.tag.clone());
    operation.clear_launch();
    match &operation.plan.effect {
        Effect::Create(_) => settled_result(settle_create(
            context,
            project,
            &mut operation,
            listed,
            cause,
            row_only,
        ))?,
        Effect::Remove(_) => settled_result(settle_remove(
            context,
            project,
            &mut operation,
            listed,
            cause,
            row_only,
        ))?,
        Effect::Mend {} | Effect::Forget {} => {
            let row = operation.row.clone();
            settled_result(finish(
                context,
                &mut operation,
                Change::PutWorktree(&row),
                Err::<JsonObject, _>(cause),
                row_only,
            ))?;
        }
        Effect::Unlock(plan) => {
            let mut row = operation.row.clone();
            let found = find_listed(context, &row, listed)?;
            let unchanged = found.is_some_and(|item| !item.bare && item.prunable.is_none());
            if unchanged {
                row.state = row.prior_state.take().unwrap_or(State::Ready);
                row.failure = None;
                row.locked = found.and_then(|item| item.locked.clone());
                row.updated_at = now();
            }
            let unlocked = unchanged && row.locked.is_none();
            let expected_reason =
                row.locked.as_ref().and_then(|lock| lock.reason.as_ref()) == Some(&plan.reason);
            let result = if unlocked {
                Ok(JsonObject::new())
            } else {
                Err(operation.settlement_error(cause))
            };
            if unchanged && (expected_reason || unlocked) {
                settled_result(finish(
                    context,
                    &mut operation,
                    Change::PutWorktree(&row),
                    result,
                    row_only,
                ))?;
            } else {
                // The unlock changes only Git's lock record. Reconciliation can refresh the
                // registry record once the old unit has been proven ended.
                let mut row = operation.row.clone();
                if row.state == State::Failed {
                    row.state = row.prior_state.take().unwrap_or(State::Ready);
                    row.failure = None;
                    row.updated_at = now();
                }
                settled_result(finish(
                    context,
                    &mut operation,
                    Change::PutWorktree(&row),
                    result,
                    row_only,
                ))?;
            }
        }
    }
    if let Some(tag) = launch_tag {
        context.runner.release_tree(&tag)?;
    }
    Ok(Some(id.clone()))
}

fn settled_result<T>(result: Result<T, Error>) -> Result<(), Error> {
    match result {
        Ok(_) => Ok(()),
        Err(failure) if failure.code == "interrupted" && failure.admitted => Ok(()),
        Err(failure) => Err(failure),
    }
}

fn tree_ended(
    context: &GitContext<'_>,
    record: &OperationRecord,
    startup: bool,
) -> Result<bool, Error> {
    let plan = plan_of(record)?;
    let processes = context.runner.platform.processes.as_ref();
    let boot = processes.boot_id();
    let current_instance = record.request.core_instance == context.core_instance;
    if let Some(launch) = &plan.launch {
        if boot.proves_reboot_since(&BootId::parse(&launch.boot)) {
            return Ok(true);
        }
        if current_instance {
            return Ok(context
                .runner
                .live_tree_ended(&launch.tag)?
                .unwrap_or(false));
        }
    }
    if record.progress.trees.is_empty() {
        return Ok(match record.progress.unit_kind {
            None | Some(UnitKind::Job) => true,
            Some(UnitKind::Cgroup) => context.runner.unit_kind()? == UnitKind::Cgroup,
            Some(UnitKind::Session | UnitKind::Unknown) => false,
        });
    }
    if current_instance {
        return Ok(false);
    }
    let trees: Vec<_> = record
        .progress
        .trees
        .iter()
        .filter(|tree| !boot.proves_reboot_since(&BootId::parse(&tree.root.boot)))
        .cloned()
        .collect();
    Ok(trees.is_empty() || recover_recorded(processes, &trees, startup))
}

/// Whether the failure that a creation stored names an exit that says that Git ended. Earlier
/// versions did not know the exit of a refused `git worktree add` and kept its flag (§4.4.8). They
/// also kept the row, which goes only with `nothing_left`.
fn stored_exit_ended(record: &OperationRecord) -> bool {
    let Some((_, Completion::Failed(failure))) = &record.finished else {
        return false;
    };
    record.request.op == "worktree.create"
        && failure.code == "git_failed"
        && failure.details.get("phase").and_then(Value::as_str) == Some("adding")
        && says_it_ended(
            &["worktree".into(), "add".into()],
            failure.details.get("exit_code").and_then(Value::as_i64),
        )
}

/// Whether the core sees neither a record of the worktree in Git's list, just read, nor anything at
/// its path. A path that cannot be read may hold something, and a folder on a disk that is away is
/// still in Git's list.
pub(super) fn nothing_left(
    context: &GitContext<'_>,
    row: &WorktreeRecord,
    listed: &[PorcelainWorktree],
) -> Result<bool, Error> {
    Ok(find_listed(context, row, listed)?.is_none()
        && path_exists(Path::new(&row.path)).is_ok_and(|exists| !exists))
}

pub(super) fn recover_recorded(
    processes: &dyn ProcessSupervisor,
    trees: &[RecordedTree],
    startup: bool,
) -> bool {
    let Ok(mut found) = processes.find_survivors(trees) else {
        return false;
    };
    if startup
        && ade_platform::can_kill_recovery_survivors()
        && found.iter().any(|answer| !answer.exact.is_empty())
    {
        for exact in found.iter().flat_map(|answer| &answer.exact) {
            let _ = processes.kill_survivor(exact);
        }
        let Ok(rechecked) = processes.find_survivors(trees) else {
            return false;
        };
        found = rechecked;
    }
    trees.iter().all(|tree| {
        let mut matches = found.iter().filter(|answer| answer.tag == tree.tag);
        matches.next().is_some_and(|answer| {
            answer.complete && answer.exact.is_empty() && answer.related.is_empty()
        }) && matches.next().is_none()
    })
}

pub(super) fn finish<T: Serialize>(
    context: &GitContext<'_>,
    operation: &mut Pending,
    change: Change<'_>,
    result: Result<T, Error>,
    row_only: bool,
) -> Result<T, Error> {
    if row_only {
        context
            .store()?
            .clear_operation_survivors(operation.request.op_id, &[change])
            .map_err(store_error)?;
        match change {
            Change::RemoveWorktree(_) => publish_removed(context, &operation.row),
            _ => publish_worktree(context, change, false),
        }
        result.map_err(super::create::admitted)
    } else {
        operation.finish(context, change, result)
    }
}

pub(super) fn retry_unlock(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
) -> Result<(), Error> {
    if !owns_creation_lock(row, row.locked.as_ref()) {
        return Ok(());
    }
    let Some(reason) = row.locked.as_ref().and_then(|lock| lock.reason.clone()) else {
        return Ok(());
    };
    let (Some(path), Some(file_id), Some(admin_dir)) =
        (&row.canonical_path, &row.file_id, &row.admin_dir)
    else {
        return Ok(());
    };
    let paths = context.runner.platform.paths.as_ref();
    if paths.file_id(path.as_path()).ok().as_ref() != Some(file_id)
        || rev_path(context.runner, path.as_path(), "--git-dir")
            .ok()
            .as_ref()
            != Some(admin_dir)
        || rev_path(context.runner, path.as_path(), "--git-common-dir")
            .ok()
            .as_ref()
            != Some(&project.common_dir)
    {
        return Ok(());
    }
    // Reconciliation finishes the creation for the owner. The row's `created_op` still names the
    // creation.
    let request = own_request(context, UNLOCK_OPERATION, &JsonObject::new())?;
    let mut operation = Pending::new(
        &request,
        row.clone(),
        "prepared",
        Effect::Unlock(UnlockPlan { reason }),
    )?;
    if operation.admit::<JsonObject>(context, None)?.is_some() {
        return Ok(());
    }
    operation.launch(context, "unlocking", &project.canonical_path)?;
    let args = [
        "worktree".into(),
        "unlock".into(),
        "--".into(),
        OsString::from(path.as_path()),
    ];
    let result = operation.spawn(context, project.canonical_path.as_path(), &args);
    let mut row = row.clone();
    match result {
        Ok(_) => {
            row.locked = None;
            row.updated_at = now();
            operation.finish(context, Change::PutWorktree(&row), Ok(JsonObject::new()))?;
        }
        Err(failure) => {
            let result = if operation.progress.survivors == Survivors::Possible {
                operation.fail_with_survivors::<JsonObject>(context, failure)
            } else {
                operation.finish(
                    context,
                    Change::PutWorktree(&row),
                    Err::<JsonObject, _>(failure),
                )
            };
            if let Err(failure) = result
                && matches!(failure.code.as_str(), "store_unavailable" | "internal")
            {
                return Err(failure);
            }
        }
    }
    Ok(())
}
