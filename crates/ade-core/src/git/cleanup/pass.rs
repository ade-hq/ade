//! The automatic pass over the folders of one project (core-ipc.md 4.4.9).

use std::collections::BTreeMap;

use super::super::operation::own_request;
use super::super::registry::reconcile;
use super::super::remove::remove_by_pass;
use super::*;
use crate::wire::events::SubscriptionData;
use crate::wire::worktrees::{CleanupMode, CleanupPass, RemoveArgs};

/// What the pass asks the core again before each step: the person can change it at any moment.
pub(crate) struct Watch<'a> {
    pub settings: &'a dyn Fn() -> CleanupSettings,
    pub stopping: &'a dyn Fn() -> bool,
}

impl Watch<'_> {
    /// The waiting time, while the project's mode lets the pass remove anything at all.
    pub(super) fn days_while_automatic(&self) -> Result<u32, Error> {
        let settings = (self.settings)();
        if settings.mode == CleanupMode::Automatic || off("Mode") {
            Ok(settings.days)
        } else {
            Err(refusal(FolderReason::ModeChanged, JsonObject::new()))
        }
    }
}

/// Right before Git starts, beside the pin: whether the pass may still remove this folder.
pub(in crate::git) fn check_pass(
    context: &GitContext<'_>,
    row: &WorktreeRecord,
    shown: &ListedFolder,
    cut_off: Option<&CutOff>,
    watch: &Watch<'_>,
) -> Result<(), Error> {
    let refused = |reason, details: Value| {
        let kept = keeps_from_pass(reason, details);
        Err(refusal(kept.reason, kept.details))
    };
    if (watch.stopping)() && !off("LateStop") {
        // The agents of this moment come back after the start, perhaps into this folder.
        return refused(
            FolderReason::NotChecked,
            json!({"what": FolderReason::WillResume}),
        );
    }
    let days = if off("LateMode") {
        0
    } else {
        watch.days_while_automatic()?
    };
    // Its waiting time was over when its first removal began.
    if cut_off.is_some_and(|cut_off| cut_off.was_of(&shown.branch, &shown.head)) {
        return Ok(());
    }
    let tasks = context
        .store()?
        .folder_tasks(&row.id)
        .map_err(store_error)?;
    if tasks.record().is_none() && !off("LateRecord") {
        return refused(
            FolderReason::NotChecked,
            json!({"what": FolderReason::ChangedSinceClose}),
        );
    }
    match waiting(&tasks, days) {
        Some(details) if !off("LateDays") => refused(FolderReason::Waiting, details),
        _ => Ok(()),
    }
}

/// What the pass did with one folder.
enum Visit {
    Removed(Option<u64>),
    /// Nothing keeps it, and the mode leaves it to the person.
    Free,
    Kept(FolderReason),
    /// It went meanwhile, or the mode is `off`.
    Nothing,
}

/// Look at the project's folders, one queue turn each, and remove those that nothing keeps where
/// the mode is `automatic`. The answer is the stored result, or none when the core is stopping: a
/// pass that was cut short leaves no result.
pub(crate) fn cleanup_pass(
    context: &GitContext<'_>,
    project_id: &str,
    watch: &Watch<'_>,
) -> Result<Option<CleanupPass>, Error> {
    let mut project = project(context, project_id)?;
    let turn = context.queue.enter(&project.common_dir)?;
    // Without it the rows may be of a disk that is not there, and the pass removes nothing on them.
    let reconciled = reconcile(context, &turn, &mut project, false);
    if !off("Reconcile") {
        reconciled?;
    }
    drop(turn);
    let rows = context
        .store()?
        .worktrees(&project.id)
        .map_err(store_error)?;

    let (mut removed, mut removable, mut freed_bytes) = (0, 0, Some(0));
    let mut kept = BTreeMap::<String, u64>::new();
    for row in rows.iter().filter(|row| row.location != Location::Main) {
        if (watch.stopping)() && !off("StopBetween") {
            return Ok(None);
        }
        // One folder that fails does not stop the others.
        let visit = visit(context, &project, &row.id, watch)
            .unwrap_or(Visit::Kept(FolderReason::NotChecked));
        match visit {
            Visit::Removed(bytes) => {
                removed += 1;
                freed_bytes = freed_bytes.zip(bytes).map(|(sum, bytes)| sum + bytes);
            }
            Visit::Free => removable += 1,
            Visit::Kept(reason) => *kept.entry(name(reason)?).or_default() += 1,
            Visit::Nothing => {}
        }
    }
    if (watch.stopping)() {
        return Ok(None);
    }

    let mut mode = (watch.settings)().mode;
    let processes = &context.runner.platform.processes;
    if mode == CleanupMode::Automatic && processes.processes_in(&project.canonical_path).is_none() {
        // It removed nothing: nobody can tell who works in a folder here.
        mode = CleanupMode::Suggest;
    }
    let pass = CleanupPass {
        at: timestamp(now()),
        mode,
        removed,
        freed_bytes,
        removable,
        kept,
    };
    context
        .store()?
        .apply(&[Change::SetCleanupPass {
            project: &project.id,
            pass: &pass,
        }])
        .map_err(store_error)?;
    (context.publish)(SubscriptionData::WorktreeCleanupPassed {
        project_id: project.id,
        last_pass: pass.clone(),
    });
    Ok(Some(pass))
}

/// The reason as it goes over the wire.
fn name(reason: FolderReason) -> Result<String, Error> {
    match json!(reason) {
        Value::String(name) => Ok(name),
        _ => Err(internal()),
    }
}

fn visit(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    worktree_id: &str,
    watch: &Watch<'_>,
) -> Result<Visit, Error> {
    let settings = (watch.settings)();
    let turn = context.queue.enter(&project.common_dir)?;
    let Some(row) = context
        .store()?
        .worktree(worktree_id)
        .map_err(store_error)?
    else {
        return Ok(Visit::Nothing);
    };
    let tasks = context
        .store()?
        .folder_tasks(worktree_id)
        .map_err(store_error)?;
    let recorded_now = tasks.open.is_empty() && write_close_record(context, project, &row)?;
    if settings.mode == CleanupMode::Off && !off("ModeOff") {
        return Ok(Visit::Nothing);
    }
    let rules = Rules::of_the_pass(settings.days);
    let judged = walk(context, project, &row, None, rules);
    drop(turn);
    if let Some(kept) = judged.kept {
        return Ok(Visit::Kept(kept.reason));
    }
    if recorded_now && !off("RecordedNow") {
        // The record is of this moment, so it cannot tell yet whether somebody went on here after
        // the close. The next pass can, also where no day has to pass.
        return Ok(Visit::Kept(FolderReason::Waiting));
    }
    if settings.mode != CleanupMode::Automatic {
        return Ok(Visit::Free);
    }

    let args = RemoveArgs {
        worktree_id: worktree_id.to_owned(),
        delete_branch: None,
        confirm_external: None,
        ignored_digest: None,
        cleanup: Some(ListedFolder {
            branch: judged.branch,
            head: judged.head,
        }),
    };
    let request = own_request(context, "worktree.remove", &args)?;
    let failure = match remove_by_pass(context, &request, args, watch) {
        Ok(_) => {
            let store = context.store()?;
            let receipt = store.operation_row(request.op_id).map_err(store_error)?;
            let entry = receipt
                .map(|receipt| logged(&store, &receipt))
                .transpose()?;
            return Ok(Visit::Removed(entry.and_then(|entry| entry.freed_bytes)));
        }
        Err(failure) => failure,
    };
    let reason = failure.details.get("reason").cloned();
    let reason = reason.and_then(|reason| serde_json::from_value(reason).ok());
    Ok(match reason {
        _ if failure.code != "worktree_kept" && failure.admitted => {
            Visit::Kept(FolderReason::RemovalFailed)
        }
        _ if failure.code != "worktree_kept" => Visit::Kept(FolderReason::NotChecked),
        Some(FolderReason::ModeChanged) => Visit::Free,
        // Somebody went on in it between the two looks.
        Some(FolderReason::ChangedSincePlan) | None => Visit::Kept(FolderReason::NotChecked),
        Some(reason) => Visit::Kept(reason),
    })
}
