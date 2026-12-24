//! Which task folders may go, what keeps the others, and the person's pin (§4.4.9).

mod pass;

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ade_platform::{CanonicalPath, HostOs, host_os};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::store::{
    Change, CloseRecord, Completion, DAY, FolderTasks, OperationRecord, OperationRequest,
    ProjectRecord, Store, WorktreeRecord,
};
use crate::supervisor::settings::CleanupSettings;
use crate::wire::JsonObject;
use crate::wire::common::{Principal, PrincipalKind};
use crate::wire::control::ControlIgnored;
use crate::wire::terminals::Survivors;
use crate::wire::worktrees::{
    CleanupFolder, CleanupLogArgs, CleanupLogEntry, CleanupLogResult, CleanupPlanArgs,
    CleanupPlanResult, Evidence, EvidenceKind, FolderHold, FolderReason, Holder, ListedFolder,
    Location, Origin, PinArgs, PinResult, RemovalOutcome, RemovedBy, State,
};

use super::create::resolve_ref;
use super::operation::{
    CheckoutIdentity, Effect, MEND_OPERATION, Pending, RemovalRecord, plan_of, publish_worktree,
};
use super::porcelain::{CheckoutRead, GitStatus};
use super::registry::{
    find_listed, folder_made, inspect_checkout, is_kept_at, kept_record, project, recognised,
    rev_path, view, worktree,
};
use super::remove::{
    digest, foreign_ignored, foreign_lock, grouped, in_main, is_checkout_of, publication_evidence,
    survivors,
};
use super::runner::git_failure;
use super::{
    Error, GitContext, RepositoryTurn, error, internal, now, platform_error, project_holders,
    read_git_worktrees, store_error, timestamp,
};

pub(super) use pass::check_pass;
pub(crate) use pass::{Watch, cleanup_pass};

const PAGE: usize = 20;
const PAGE_TIME: Duration = Duration::from_secs(10);
const PROGRAMS: usize = 5;
const MEASURE_TIME: Duration = Duration::from_secs(10);
const LOG_PAGE: u32 = 20;
/// Windows takes 32767 characters in a command line, with Git's path and its options.
const NAMES_BYTES: usize = 16 * 1024;

/// The `finding` of a row whose removal Git began and did not end.
const PARTLY_REMOVED: &str = "partly_removed";

/// Handle worktree.pin. It does not wait for the repository: a pin set while a removal runs its
/// checks has to be there for the last of them.
pub fn pin_worktree(context: &GitContext<'_>, args: &PinArgs) -> Result<PinResult, Error> {
    let row = worktree(context, &args.worktree_id)?;
    project(context, &row.project_id)?;
    if row.location == Location::Main {
        return Err(error(
            "worktree_is_main",
            "The main worktree takes no pin",
            json!({}),
        ));
    }
    let (pinned_at, changed) = {
        let mut store = context.store()?;
        let current = store.worktree_pin(&row.id).map_err(store_error)?;
        let changed = current.is_some() != args.pinned;
        let pinned_at = if changed {
            args.pinned.then(now)
        } else {
            current
        };
        if changed {
            store
                .apply(&[Change::SetWorktreePin {
                    worktree: &row.id,
                    pinned_at,
                }])
                .map_err(store_error)?;
        }
        (pinned_at, changed)
    };
    if changed {
        publish_worktree(context, Change::PutWorktree(&row), false);
    }
    let holders = project_holders(context, &row.project_id)?
        .remove(&row.id)
        .unwrap_or_default();
    Ok(PinResult {
        worktree: view(&row, holders, pinned_at),
    })
}

/// Write down the folder as it is at the close of a task in it (§4.4.9), after the task's roles
/// were put away. The automatic pass compares the folder with it and counts the days from it.
pub(crate) fn record_close(context: &GitContext<'_>, worktree_id: &str) -> Result<(), Error> {
    let project = project(context, &worktree(context, worktree_id)?.project_id)?;
    let _turn = context.queue.enter(&project.common_dir)?;
    let row = worktree(context, worktree_id)?;
    write_close_record(context, &project, &row).map(|_| ())
}

/// The caller holds the repository's turn. The answer is whether it wrote one now. A folder that Git
/// does not list gets its record from a later pass.
fn write_close_record(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
) -> Result<bool, Error> {
    let tasks = context
        .store()?
        .folder_tasks(&row.id)
        .map_err(store_error)?;
    let Some(last) = &tasks.last_closed else {
        return Ok(false);
    };
    if row.location == Location::Main || tasks.record().is_some() {
        return Ok(false);
    }
    let listed = read_git_worktrees(context.runner, project.canonical_path.as_path())?;
    let Some(item) = find_listed(context, row, &listed)? else {
        return Ok(false);
    };
    let record = CloseRecord {
        task_id: last.id.clone(),
        branch: item.branch.clone(),
        // A commit made between the merge and this moment still shows as a change.
        head: tasks
            .last_merge()
            .map(|merge| merge.head.clone())
            .or_else(|| item.head.clone()),
        // The clock can have been set back since the close.
        at: now().max(last.at.unwrap_or_default()),
    };
    context
        .store()?
        .apply(&[Change::SetCloseRecord {
            worktree: &row.id,
            record: &record,
        }])
        .map_err(store_error)?;
    Ok(true)
}

/// The plan by the settings' defaults.
pub fn cleanup_plan(
    context: &GitContext<'_>,
    args: &CleanupPlanArgs,
) -> Result<CleanupPlanResult, Error> {
    cleanup_plan_with(context, args, CleanupSettings::default())
}

/// Handle worktree.cleanup.plan: judge a page of folders, each in a repository turn of its own,
/// and write nothing.
pub(crate) fn cleanup_plan_with(
    context: &GitContext<'_>,
    args: &CleanupPlanArgs,
    settings: CleanupSettings,
) -> Result<CleanupPlanResult, Error> {
    let mut project = project(context, &args.project_id)?;
    let mut rows = context
        .store()?
        .worktrees(&project.id)
        .map_err(store_error)?;
    if let Some(wanted) = &args.worktree_ids {
        if let Some(id) = wanted
            .iter()
            .find(|id| !rows.iter().any(|row| row.id == **id))
        {
            return Err(error(
                "not_found",
                "Worktree was not found",
                json!({"kind": "worktree", "id": id}),
            ));
        }
        rows.retain(|row| wanted.contains(&row.id));
    }
    // The ids are the order: a cursor stays good when its folder goes between two pages.
    rows.sort_by(|left, right| left.id.cmp(&right.id));
    if let Some(after) = &args.after {
        rows.retain(|row| row.id > *after);
    }

    let started = Instant::now();
    let processes = &context.runner.platform.processes;
    let automatic_available = processes.processes_in(&project.canonical_path).is_some();
    let mut folders = Vec::new();
    let mut next = None;
    for (index, row) in rows.iter().enumerate() {
        if index != 0 && (index == PAGE || started.elapsed() >= PAGE_TIME) {
            next = Some(rows[index - 1].id.clone());
            break;
        }
        let turn = context.queue.enter(&project.common_dir)?;
        if index == 0 {
            project = recognised(context, &turn, &project.id)?;
        }
        let row = context.store()?.worktree(&row.id).map_err(store_error)?;
        // It went while this page waited for its turn.
        if let Some(row) = row {
            folders.push(judge(context, &project, &row, settings.days));
        }
    }
    let last_pass = context
        .store()?
        .cleanup_pass(&project.id)
        .map_err(store_error)?;
    Ok(CleanupPlanResult {
        mode: settings.mode,
        project_mode: settings.project_mode,
        days: settings.days,
        automatic_available,
        default_branch: project.default_branch,
        folders,
        next,
        last_pass,
    })
}

/// Handle worktree.cleanup.log: the removals of the last 30 days, from their receipts.
pub fn cleanup_log(
    context: &GitContext<'_>,
    args: &CleanupLogArgs,
) -> Result<CleanupLogResult, Error> {
    let project = project(context, &args.project_id)?;
    let limit = args.limit.unwrap_or(LOG_PAGE);
    let store = context.store()?;
    let mut receipts = store
        .removals(&project.id, args.before.as_deref(), limit + 1, now())
        .map_err(store_error)?;
    let more = receipts.len() > limit as usize;
    receipts.truncate(limit as usize);
    let next = receipts
        .last()
        .filter(|_| more)
        .map(|receipt| receipt.request.op_id.to_string());
    let entries = receipts
        .iter()
        .map(|receipt| logged(&store, receipt))
        .collect::<Result<_, _>>()?;
    Ok(CleanupLogResult { entries, next })
}

fn logged(store: &Store, receipt: &OperationRecord) -> Result<CleanupLogEntry, Error> {
    let Effect::Remove(plan) = plan_of(receipt)?.effect else {
        return Err(internal());
    };
    let (at, completion) = receipt.finished.as_ref().ok_or_else(internal)?;
    let (outcome, leftover_path, code) = match completion {
        Completion::Succeeded(_) => (RemovalOutcome::Removed, None, None),
        Completion::Failed(failure) => match failure.details.get("leftover_path") {
            Some(path) => (
                RemovalOutcome::Leftover,
                path.as_str().map(str::to_owned),
                None,
            ),
            None => (RemovalOutcome::Failed, None, Some(failure.code.clone())),
        },
    };
    Ok(CleanupLogEntry {
        op_id: receipt.request.op_id.to_string(),
        at: timestamp(*at),
        path: plan.recorded.path.to_string(),
        branch: plan.recorded.branch,
        task_ids: plan.record.task_ids,
        by: match plan.record.by {
            Some(by) => by,
            // A receipt of an earlier version.
            None => remover(store, &receipt.request.principal)?,
        },
        outcome,
        leftover_path,
        code,
        // What was measured went only when the whole folder did.
        freed_bytes: plan
            .record
            .freed_bytes
            .filter(|_| outcome == RemovalOutcome::Removed),
    })
}

/// Who asks for a removal, in the words the history keeps after a role is gone.
pub(super) fn remover(store: &Store, principal: &Principal) -> Result<RemovedBy, Error> {
    Ok(match principal.kind {
        PrincipalKind::Owner => RemovedBy::Owner,
        PrincipalKind::Phone => RemovedBy::Phone,
        PrincipalKind::Role => RemovedBy::Role {
            key: match &principal.role_id {
                Some(id) => store.role_record(id, true).map_err(store_error)?,
                None => None,
            }
            .map(|role| role.key),
        },
        _ => RemovedBy::Cli {
            session: principal.session.clone(),
        },
    })
}

/// The one reason that ends the walk.
struct Kept {
    reason: FolderReason,
    holds: FolderHold,
    details: JsonObject,
}

fn kept(reason: FolderReason, holds: FolderHold, details: Value) -> Kept {
    Kept {
        reason,
        holds,
        details: details.as_object().cloned().unwrap_or_default(),
    }
}

fn keeps_all(reason: FolderReason, details: Value) -> Kept {
    kept(reason, FolderHold::All, details)
}

fn keeps_from_pass(reason: FolderReason, details: Value) -> Kept {
    kept(reason, FolderHold::Automatic, details)
}

/// The refusal of a removal by the list.
pub(super) fn refusal(reason: FolderReason, mut details: JsonObject) -> Error {
    details.insert("reason".into(), json!(reason));
    error("worktree_kept", "The folder stays", Value::Object(details))
}

/// The fact this row asks for cannot be read, so nothing after it is asked.
fn unread(row: FolderReason) -> Kept {
    keeps_all(FolderReason::NotChecked, json!({"what": row}))
}

/// The same from row 18 on, where a fact that is unknown stops only the pass.
fn unread_by_pass(row: FolderReason) -> Kept {
    keeps_from_pass(FolderReason::NotChecked, json!({"what": row}))
}

/// What the removal that was cut off had recorded before Git started.
pub(super) struct CutOff {
    branch: Option<String>,
    head: Option<String>,
    build_folders: BTreeSet<Vec<u8>>,
    made_at: Option<String>,
    /// The finish has put the tracked files back, `.gitignore` among them. What is missing or
    /// untracked now is somebody's doing, and the record stands only for the marks: Git does not
    /// track those, so nothing brings them back.
    mended: bool,
}

impl CutOff {
    /// Whether the folder still is what that removal had decided on.
    fn was_of(&self, branch: &Option<String>, head: &Option<String>) -> bool {
        (&self.branch, &self.head) == (branch, head)
    }

    /// Git may delete `.gitignore` first. What the last check had let go then shows as untracked,
    /// and is no more new than it was.
    fn let_go(&self, path: &[u8]) -> bool {
        path.iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'/')
            .map(|(end, _)| &path[..end])
            .chain([path])
            .any(|folder| self.build_folders.contains(folder))
    }
}

/// Marks the failure of a removal that Git began and did not end, for its finish to read.
pub(super) fn mark_cut_off(
    failure: &mut Error,
    recorded: &CheckoutIdentity,
    record: &RemovalRecord,
) {
    failure.details.extend([
        ("finding".into(), json!(PARTLY_REMOVED)),
        ("branch".into(), json!(recorded.branch)),
        ("head".into(), json!(recorded.head)),
        ("build_folders".into(), json!(record.build_folders)),
        ("made_at".into(), json!(record.made_at)),
    ]);
}

pub(super) fn cut_off(row: &WorktreeRecord) -> Option<CutOff> {
    let details = &row.failure.as_ref()?.details;
    if row.state != State::Failed || details.get("finding")? != PARTLY_REMOVED {
        return None;
    }
    let text = |key| details.get(key).and_then(Value::as_str);
    Some(CutOff {
        branch: text("branch").map(str::to_owned),
        head: text("head").map(str::to_owned),
        build_folders: details
            .get("build_folders")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|path| path.trim_end_matches('/').as_bytes().to_vec())
            .collect(),
        made_at: text("made_at").map(str::to_owned),
        mended: false,
    })
}

/// The same for the checks of a removal, which come after `mend`.
pub(super) fn mended(row: &WorktreeRecord) -> Option<CutOff> {
    cut_off(row).map(|cut_off| CutOff {
        mended: true,
        ..cut_off
    })
}

/// Whether the folder of a removal that Git began is still there. Its file id alone tells while the
/// disk has the same number. A restart can give the disk another one, and then a stranger's folder
/// on another disk can have the same object number at this path, so the folder has to prove itself
/// (§4.1): its `.git` file leads to this project's record or, once Git has deleted that file, it was
/// made when the removal noted, `made_at`.
pub(super) fn is_left(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
    made_at: Option<&str>,
) -> bool {
    let (Some(path), Some(recorded)) = (&row.canonical_path, &row.file_id) else {
        return false;
    };
    let path = path.as_path();
    let Ok(found) = context.runner.platform.paths.file_id(path) else {
        return false;
    };
    if found == *recorded {
        return true;
    }
    if !found.same_object(recorded) {
        return false;
    }
    if git_file_is_gone(path) {
        return made_at.is_some() && made_at == folder_made(path).as_deref();
    }
    rev_path(context.runner, path, "--git-dir")
        .is_ok_and(|admin_dir| is_kept_at(project, row, &admin_dir))
}

/// The same for a row whose removal is known to be cut off.
pub(super) fn is_left_over(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
) -> bool {
    cut_off(row).is_some_and(|cut_off| is_left(context, project, row, cut_off.made_at.as_deref()))
}

pub(super) fn git_file_is_gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path.join(".git"))
        .is_err_and(|failure| failure.kind() == std::io::ErrorKind::NotFound)
}

/// Whether Git had begun to delete the folder's own files. An index that cannot be read stopped
/// Git before that.
pub(super) fn is_partly_removed(context: &GitContext<'_>, path: &Path) -> bool {
    git_file_is_gone(path)
        || super::porcelain::status(context.runner, path, &["--untracked-files=no"])
            .is_ok_and(|status| status.absent != 0)
}

/// Put back what a cut-off removal had deleted, so that every check after it reads a whole folder
/// (§4.4.9). A file that is there is never overwritten. It is a Git step with a record of its own:
/// while one may still run, also one of an earlier core, no other starts beside it (§4.4.8).
pub(super) fn mend(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    request: &OperationRequest,
    project: &ProjectRecord,
    row: &WorktreeRecord,
    by_list: bool,
) -> Result<(), Error> {
    // While the removal itself may still run, a folder without its `.git` file has no record of a
    // cut-off yet. The identity check could only say that somebody replaced it.
    let Some(path) = row.canonical_path.as_ref().filter(|path| {
        let left = if cut_off(row).is_some() {
            is_left_over(context, project, row)
        } else {
            git_file_is_gone(path.as_path()) && is_left(context, project, row, None)
        };
        left && kept_record(project, row).is_some()
    }) else {
        // The identity check that follows says what is wrong with it.
        return Ok(());
    };
    let listed = read_git_worktrees(context.runner, project.canonical_path.as_path())?;
    super::recovery::clear_for_removal(context, turn, project, &listed)?;
    let holders = project_holders(context, &project.id)?
        .remove(&row.id)
        .unwrap_or_default();
    if let Some(failure) = survivors(&holders) {
        return Err(if by_list {
            refusal(FolderReason::MayBeInUse, JsonObject::new())
        } else {
            failure
        });
    }
    // Clearing a flag can have settled the removal.
    let row = &worktree(context, &row.id)?;
    if cut_off(row).is_none() {
        return Ok(());
    }
    let checkout = CheckoutRead {
        runner: context.runner,
        path: path.as_path(),
        record: None,
    };
    if !git_file_is_gone(path.as_path()) && checkout.missing()?.is_empty() {
        return Ok(());
    }

    let request = OperationRequest {
        op_id: Uuid::now_v7(),
        op: MEND_OPERATION.into(),
        ..request.clone()
    };
    let mut operation = Pending::new(&request, row.clone(), "prepared", Effect::Mend {})?;
    operation.admit::<JsonObject>(context, None)?;
    let result = put_back(context, project, path, &checkout, &mut operation);
    operation
        .finish(
            context,
            Change::PutWorktree(row),
            result.map(|()| JsonObject::new()),
        )
        .map(|_| ())
        .map_err(|failure| Error {
            // The removal itself was not.
            admitted: false,
            ..failure
        })
}

fn put_back(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    path: &CanonicalPath,
    checkout: &CheckoutRead<'_>,
    operation: &mut Pending,
) -> Result<(), Error> {
    let mut run = |cwd: &CanonicalPath, args: &[OsString]| -> Result<(), Error> {
        operation.launch(context, "mending", cwd)?;
        let result = operation.spawn(context, cwd.as_path(), args);
        let possible = operation.progress.survivors == Survivors::Possible;
        match result {
            // An exit is no answer: the checks that follow judge the folder.
            Err(failure) if !possible && failure.details.contains_key("exit_code") => Ok(()),
            Err(mut failure) if possible => {
                failure
                    .details
                    .insert("survivors".into(), json!("possible"));
                Err(failure)
            }
            result => result.map(|_| ()),
        }
    };
    if git_file_is_gone(path.as_path()) {
        run(
            &project.canonical_path,
            &[
                "worktree".into(),
                "repair".into(),
                "--".into(),
                path.as_path().into(),
            ],
        )?;
    }
    // Without its link the folder is no checkout, and Git would find another repository above it.
    if git_file_is_gone(path.as_path()) {
        return Ok(());
    }
    // Asked for a file that is there and differs from its index, Git exits as if it had failed.
    // That is also every file that an earlier finish put back.
    for files in batches(checkout.missing()?) {
        let mut args: Vec<OsString> = vec!["checkout-index".into(), "--quiet".into(), "--".into()];
        args.extend(files);
        run(path, &args)?;
    }
    Ok(())
}

/// The names in as many parts as one command line each can hold, also on Windows.
pub(super) fn batches(names: Vec<OsString>) -> Vec<Vec<OsString>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut room = NAMES_BYTES;
    for name in names {
        // Two quotes and a space.
        let takes = name.len() + 3;
        if takes > room && !batch.is_empty() {
            batches.push(std::mem::take(&mut batch));
            room = NAMES_BYTES;
        }
        room = room.saturating_sub(takes);
        batch.push(name);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

struct Judged {
    branch: Option<String>,
    head: Option<String>,
    task_ids: Vec<String>,
    evidence: Option<Evidence>,
    ignored_digest: Option<String>,
    kept: Option<Kept>,
    partly_removed: bool,
}

fn walk(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
    listed: Option<&ListedFolder>,
    rules: Rules,
) -> Judged {
    let tasks = context
        .store()
        .and_then(|store| store.folder_tasks(&row.id).map_err(store_error));
    let cut_off = if listed.is_some() {
        mended(row)
    } else {
        cut_off(row)
    };
    let mut walk = Walk {
        context,
        project,
        row,
        tasks: tasks.as_ref().ok(),
        cut_off: cut_off.as_ref(),
        listed,
        rules,
        branch: row.branch.clone(),
        head: row.head.clone(),
        evidence: None,
        ignored_digest: None,
    };
    let kept = walk.go().err();
    Judged {
        branch: walk.branch,
        head: walk.head,
        evidence: walk.evidence,
        ignored_digest: walk.ignored_digest,
        kept,
        partly_removed: cut_off.is_some(),
        task_ids: tasks.map(|tasks| tasks.named).unwrap_or_default(),
    }
}

fn judge(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
    days: u32,
) -> CleanupFolder {
    let judged = walk(context, project, row, None, Rules::of_the_list(days));
    let kept = judged.kept;
    CleanupFolder {
        worktree_id: row.id.clone(),
        branch: judged.branch,
        head: judged.head,
        task_ids: judged.task_ids,
        reason: kept.as_ref().map(|kept| kept.reason),
        holds: kept.as_ref().map(|kept| kept.holds),
        details: kept.map(|kept| kept.details).unwrap_or_default(),
        partly_removed: judged.partly_removed,
        ignored_digest: judged.ignored_digest,
    }
}

/// The judgement of a removal by the list, in place of the checks of §4.4.5 after the identity.
/// A reason that stops only the pass lets everybody else go on.
pub(super) fn judge_removal(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
    listed: &ListedFolder,
    pass: Option<&Watch<'_>>,
) -> Result<Evidence, Error> {
    let rules = match pass {
        Some(watch) => Rules::of_the_pass(watch.days_while_automatic()?),
        None => Rules::of_the_list(0),
    };
    let judged = walk(context, project, row, Some(listed), rules);
    match judged.kept {
        Some(kept) if pass.is_some() || kept.holds == FolderHold::All => {
            Err(refusal(kept.reason, kept.details))
        }
        _ => judged.evidence.ok_or_else(internal),
    }
}

/// The last check of a removal by the list. Its answer is the build folders that it lets go.
pub(super) fn check_again(
    read: &CheckoutRead<'_>,
    listed: &ListedFolder,
    cut_off: Option<&CutOff>,
) -> Result<Vec<String>, Error> {
    saved(read, cut_off)
        .and_then(|(index, status)| {
            // One read gives the files, the branch and the commit, so nothing fits between them.
            if (&status.branch, &status.head) != (&listed.branch, &listed.head) {
                return Err(changed_since_plan());
            }
            going_unasked(read, &index, &status, cut_off)
        })
        .map_err(|kept| refusal(kept.reason, kept.details))
}

/// Row 8. No holder is left at this point, so nothing explains a process that is found: a dev server
/// from the person's own terminal, or an agent that changed into another task's folder. The answer is
/// whether this system cannot tell.
fn outside_program(context: &GitContext<'_>, row: &WorktreeRecord) -> Result<bool, Kept> {
    // A path the core cannot act on has no processes to ask about, and no Git to ask later.
    let path = row
        .canonical_path
        .as_ref()
        .filter(|_| row.path_issue.is_none())
        .ok_or_else(|| unread(FolderReason::OutsideProgram))?;
    let Some(found) = context.runner.platform.processes.processes_in(path) else {
        return Ok(true);
    };
    if found.is_empty() {
        return Ok(false);
    }
    let names: BTreeSet<_> = found.into_iter().map(|process| process.name).collect();
    let programs: Vec<_> = names.into_iter().take(PROGRAMS).collect();
    Err(keeps_all(
        FolderReason::OutsideProgram,
        json!({"programs": programs}),
    ))
}

/// Row 8 once more, right before Git starts: measuring the folder and Git's own look at it take
/// time, and somebody can have started a program there meanwhile.
pub(super) fn check_programs(
    context: &GitContext<'_>,
    row: &WorktreeRecord,
    by_pass: bool,
) -> Result<(), Error> {
    match outside_program(context, row) {
        Ok(true) if by_pass => Err(unread_by_pass(FolderReason::OutsideProgram)),
        Ok(_) => Ok(()),
        Err(kept) => Err(kept),
    }
    .map_err(|kept| refusal(kept.reason, kept.details))
}

fn changed_since_plan() -> Kept {
    keeps_all(FolderReason::ChangedSincePlan, json!({}))
}

type Index = Vec<(bool, Vec<u8>)>;

/// Rows 13 and 14: nothing in the folder is missing from Git.
fn saved(read: &CheckoutRead<'_>, cut_off: Option<&CutOff>) -> Result<(Index, GitStatus), Kept> {
    let index = read.index().map_err(|_| unread(FolderReason::Submodules))?;
    if index.iter().any(|(submodule, _)| *submodule) {
        return Err(keeps_all(FolderReason::Submodules, json!({})));
    }
    let mut status = read
        .status(&[
            "--branch",
            "--no-ahead-behind",
            "--untracked-files=all",
            "--ignored=traditional",
        ])
        .map_err(|_| unread(FolderReason::Uncommitted))?;
    if let Some(cut_off) = cut_off.filter(|cut_off| !cut_off.mended) {
        // Tracked files that are only gone are the work of Git's own removal.
        status.modified -= status.absent;
        // Only rules that the finish brings back can explain these. A folder that Git ignored by a
        // file of its own stays, and the list says so before the removal has to.
        if !status.untracked.is_empty() && lost_rules(read)? {
            let (known, new): (Vec<_>, Vec<_>) = std::mem::take(&mut status.untracked)
                .into_iter()
                .partition(|path| cut_off.let_go(path));
            status.untracked = new;
            status.ignored.extend(known);
        }
    }
    if status.modified != 0 || !status.untracked.is_empty() {
        return Err(keeps_all(
            FolderReason::Uncommitted,
            json!({"modified": status.modified, "untracked": status.untracked.len()}),
        ));
    }
    Ok((index, status))
}

/// Whether a `.gitignore` that Git tracks is missing.
fn lost_rules(read: &CheckoutRead<'_>) -> Result<bool, Kept> {
    let missing = read
        .missing()
        .map_err(|_| unread(FolderReason::Uncommitted))?;
    Ok(missing
        .iter()
        .any(|name| Path::new(name).file_name() == Some(OsStr::new(".gitignore"))))
}

/// Row 17: the build folders that go with the checkout, unless another ignored file keeps it.
fn going_unasked(
    read: &CheckoutRead<'_>,
    index: &[(bool, Vec<u8>)],
    status: &GitStatus,
    cut_off: Option<&CutOff>,
) -> Result<Vec<String>, Kept> {
    let (files, going) = weigh_ignored(read, index, status, cut_off)
        .map_err(|_| unread(FolderReason::IgnoredFiles))?;
    if files.count == 0 {
        return Ok(going);
    }
    Err(keeps_all(
        FolderReason::IgnoredFiles,
        json!({"groups": files.groups, "count": files.count}),
    ))
}

/// The ignored files that keep the folder, and the build folders that go with it.
fn weigh_ignored(
    read: &CheckoutRead<'_>,
    index: &[(bool, Vec<u8>)],
    status: &GitStatus,
    cut_off: Option<&CutOff>,
) -> Result<(ControlIgnored, Vec<String>), Error> {
    let mut tracked: Vec<_> = index.iter().map(|(_, path)| path.as_slice()).collect();
    tracked.sort_unstable();
    let ignored: Vec<_> = foreign_ignored(status).collect();
    // The same entries again, with a folder in place of its files where a pattern names it.
    let whole = if ignored.is_empty() {
        Vec::new()
    } else {
        read.status(&["--untracked-files=all", "--ignored=matching"])?
            .ignored
    };
    let (keeping, going) = Ignored {
        root: read.path,
        tracked: &tracked,
        ignored: &ignored,
        whole: &whole,
        cut_off,
    }
    .weigh();
    let going = going
        .into_iter()
        .filter_map(|path| std::str::from_utf8(path).ok())
        .map(str::to_owned)
        .collect();
    Ok((grouped(&keeping), going))
}

/// The build folders in a checkout whose ignored files the person agreed to: a finish of this
/// removal, if it is cut off, needs them.
pub(super) fn agreed_build_folders(
    read: &CheckoutRead<'_>,
    status: &GitStatus,
    cut_off: Option<&CutOff>,
) -> Result<Vec<String>, Error> {
    if status.ignored.is_empty() {
        return Ok(Vec::new());
    }
    Ok(weigh_ignored(read, &read.index()?, status, cut_off)?.1)
}

/// The disk space that goes with the folder, measured without following a link; none when it could
/// not all be read in time. It is an estimate: a file with another name elsewhere, as in a package
/// store, frees nothing, and a file system can share blocks.
pub(super) fn disk_space(folder: &Path) -> Option<u64> {
    let started = Instant::now();
    let mut bytes = 0;
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).ok()? {
            if started.elapsed() >= MEASURE_TIME {
                return None;
            }
            let entry = entry.ok()?;
            // Of the entry itself, never of what a link leads to.
            let metadata = entry.metadata().ok()?;
            if metadata.is_dir() {
                folders.push(entry.path());
            } else if metadata.is_file() {
                bytes += ade_platform::freed_by_removal(&metadata);
            }
        }
    }
    Some(bytes)
}

/// After the last check and right before Git starts (§4.4.5): a package manager can add a junction
/// at any time before. Git for Windows before 2.54 deletes what a junction leads to; since then
/// ("dir: do not traverse mount points") it leaves the junction and the folders above it, and
/// reports success. This removes the link alone, and a real folder that took its place only when it
/// is empty.
pub(super) fn unlink_junctions(folder: &Path) -> Result<(), Error> {
    if host_os() != HostOs::Windows {
        return Ok(());
    }
    let stopped = |message, path: &Path| {
        let mut failure = git_failure(message);
        failure
            .details
            .insert("path".into(), json!(path.to_string_lossy()));
        failure
    };
    let unread = |path: &Path| stopped("The folder could not be searched for links", path);
    // One that is gone by now hides nothing.
    let gone = |failure: &std::io::Error| failure.kind() == std::io::ErrorKind::NotFound;
    let mut junctions = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(failure) if gone(&failure) => continue,
            Err(_) => return Err(unread(&folder)),
        };
        for entry in entries {
            let path = entry.map_err(|_| unread(&folder))?.path();
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(failure) if gone(&failure) => continue,
                Err(_) => return Err(unread(&path)),
            };
            if metadata.is_dir() {
                folders.push(path);
            } else if !metadata.is_file() {
                match ade_platform::is_junction(&path, &metadata) {
                    Ok(true) => junctions.push(path),
                    Ok(false) => {}
                    Err(failure) if gone(&failure) => {}
                    Err(_) => return Err(unread(&path)),
                }
            }
        }
    }
    for junction in &junctions {
        match std::fs::remove_dir(junction) {
            Err(failure) if !gone(&failure) => {
                return Err(stopped(
                    "A link in the folder could not be removed",
                    junction,
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Row 23: the details, while the days since the close are not over.
fn waiting(tasks: &FolderTasks, days: u32) -> Option<Value> {
    let until = tasks.record()?.at + i64::from(days) * DAY;
    let closed_at = tasks.last_closed.as_ref().and_then(|last| last.at);
    (now() < until)
        .then(|| json!({"until": timestamp(until), "closed_at": closed_at.map(timestamp)}))
}

/// For whom the rows from 18 on are read.
#[derive(Clone, Copy)]
struct Rules {
    /// The waiting time of row 23.
    days: u32,
    /// The pass has to know how the folder was at the close. The list only says what it knows.
    needs_record: bool,
}

impl Rules {
    fn of_the_list(days: u32) -> Self {
        Self {
            days,
            needs_record: false,
        }
    }

    fn of_the_pass(days: u32) -> Self {
        Self {
            days,
            needs_record: true,
        }
    }
}

struct Walk<'a> {
    context: &'a GitContext<'a>,
    project: &'a ProjectRecord,
    row: &'a WorktreeRecord,
    tasks: Option<&'a FolderTasks>,
    cut_off: Option<&'a CutOff>,
    /// What a removal says the list showed. A plan compares Git with the row instead.
    listed: Option<&'a ListedFolder>,
    rules: Rules,
    /// As the row has them, and as Git has them once it was asked.
    branch: Option<String>,
    head: Option<String>,
    /// What lets the folder go, once Git was asked.
    evidence: Option<Evidence>,
    /// With `ignored_files`: what a removal from the folder's own row asks the person to agree to.
    ignored_digest: Option<String>,
}

impl<'a> Walk<'a> {
    /// The rows of the table from the top. The first that applies is the error.
    fn go(&mut self) -> Result<(), Kept> {
        self.registry_rows()?;
        let programs_unknown = outside_program(self.context, self.row)?;
        let tasks = self.busy_later()?;
        let (checkout, record) = self.checkout()?;
        let read = CheckoutRead {
            runner: self.context.runner,
            path: checkout.path.as_path(),
            record: record.as_deref(),
        };

        let (index, status) = saved(&read, self.cut_off)?;

        let published = self
            .published(tasks, &checkout, &read)
            .map_err(|_| unread(FolderReason::ChangedSinceClose))?;
        self.evidence.clone_from(&published.evidence);
        if published.evidence.is_none() {
            return Err(match &published.recorded {
                Some(recorded) => keeps_all(
                    FolderReason::ChangedSinceClose,
                    json!({"recorded": recorded}),
                ),
                None => keeps_all(
                    FolderReason::NotInMain,
                    json!({"merge_recorded": published.merge_recorded}),
                ),
            });
        }

        if let Err(kept) = going_unasked(&read, &index, &status, self.cut_off) {
            // Before its finish a cut-off removal can show other files than after it.
            if kept.reason == FolderReason::IgnoredFiles && self.cut_off.is_none() {
                let ignored: Vec<_> = foreign_ignored(&status).collect();
                self.ignored_digest = digest(&ignored).ok();
            }
            return Err(kept);
        }

        if programs_unknown {
            return Err(unread_by_pass(FolderReason::OutsideProgram));
        }
        // The removal was already decided, for this very branch and commit.
        if self
            .cut_off
            .is_some_and(|cut_off| cut_off.was_of(&self.branch, &self.head))
        {
            return Ok(());
        }
        if self.row.origin == Origin::Discovered {
            return Err(keeps_from_pass(FolderReason::NotByAde, json!({})));
        }
        if tasks.named.is_empty() {
            return Err(keeps_from_pass(FolderReason::NoClosedTask, json!({})));
        }
        let recorded = published.recorded.clone();
        if let Some(recorded) = recorded.or_else(|| self.changed_since_record(tasks)) {
            return Err(keeps_from_pass(
                FolderReason::ChangedSinceClose,
                json!({"recorded": recorded}),
            ));
        }
        if self.rules.needs_record && tasks.record().is_none() {
            return Err(unread_by_pass(FolderReason::ChangedSinceClose));
        }
        if !published.merged() {
            return Err(keeps_from_pass(
                FolderReason::PushedOnly,
                json!({"merge_recorded": published.merge_recorded}),
            ));
        }
        let failed = self
            .context
            .store()
            .and_then(|store| {
                store
                    .removal_failure(&self.row.id, now())
                    .map_err(store_error)
            })
            .map_err(|_| unread_by_pass(FolderReason::RemovalFailed))?;
        if let Some(code) = failed {
            return Err(keeps_from_pass(
                FolderReason::RemovalFailed,
                json!({"code": code}),
            ));
        }
        match waiting(tasks, self.rules.days) {
            Some(details) => Err(keeps_from_pass(FolderReason::Waiting, details)),
            None => Ok(()),
        }
    }

    /// Row 20: somebody went on in the folder after the close. Without a record nothing is known of
    /// that.
    fn changed_since_record(&self, tasks: &FolderTasks) -> Option<Value> {
        tasks
            .record()
            .filter(|record| (&record.branch, &record.head) != (&self.branch, &self.head))
            .map(|record| {
                json!({"task_id": record.task_id, "branch": record.branch, "head": record.head})
            })
    }

    /// Rows 1 to 7: the registry alone answers them.
    fn registry_rows(&self) -> Result<(), Kept> {
        let row = self.row;
        if row.location == Location::Main {
            return Err(keeps_all(FolderReason::MainFolder, json!({})));
        }
        let pinned = self
            .context
            .store()
            .and_then(|store| store.worktree_pin(&row.id).map_err(store_error))
            .map_err(|_| unread(FolderReason::Pinned))?;
        if pinned.is_some() {
            return Err(keeps_all(FolderReason::Pinned, json!({})));
        }
        if row.location == Location::External {
            return Err(keeps_all(FolderReason::External, json!({})));
        }
        if matches!(row.state, State::Creating | State::Removing) {
            return Err(keeps_all(FolderReason::Busy, json!({})));
        }
        if row.state == State::Missing {
            return Err(keeps_all(
                FolderReason::Missing,
                json!({"prunable": row.prunable_reason}),
            ));
        }
        let holders = super::holders::collect_holders(self.context, std::slice::from_ref(row))
            .map_err(|_| unread(FolderReason::InUse))?
            .remove(&row.id)
            .unwrap_or_default();
        let terminals: Vec<_> = holders
            .iter()
            .filter_map(|holder| match holder {
                Holder::Terminal { terminal_id, .. } => Some(terminal_id),
                _ => None,
            })
            .collect();
        if !terminals.is_empty() {
            return Err(keeps_all(
                FolderReason::InUse,
                json!({"terminal_ids": terminals}),
            ));
        }
        if !holders.is_empty() {
            return Err(keeps_all(FolderReason::MayBeInUse, json!({})));
        }
        Ok(())
    }

    /// Rows 9 to 11: somebody comes back to the folder.
    fn busy_later(&self) -> Result<&'a FolderTasks, Kept> {
        let row = self.row;
        let resumes = self
            .context
            .store()
            .and_then(|store| {
                store
                    .folder_will_resume(&self.project.id, &row.id)
                    .map_err(store_error)
            })
            .map_err(|_| unread(FolderReason::WillResume))?;
        if resumes {
            return Err(keeps_all(FolderReason::WillResume, json!({})));
        }
        let tasks = self.tasks.ok_or_else(|| unread(FolderReason::TaskOpen))?;
        if !tasks.open.is_empty() {
            return Err(keeps_all(
                FolderReason::TaskOpen,
                json!({"task_ids": tasks.open}),
            ));
        }
        let binding = self
            .context
            .store()
            .and_then(|store| store.run_binding(&self.project.id).map_err(store_error))
            .map_err(|_| unread(FolderReason::RunFolder))?;
        if binding.is_some_and(|binding| binding.worktree() == Some(row.id.as_str())) {
            return Err(keeps_all(FolderReason::RunFolder, json!({})));
        }
        Ok(tasks)
    }

    /// Row 12 is the first that asks Git, so Git's list, the folder's identity and the row are
    /// compared here. The path returned beside the identity is Git's own record, for a folder that
    /// a cut-off removal left without its `.git` file.
    fn checkout(&mut self) -> Result<(CheckoutIdentity, Option<PathBuf>), Kept> {
        let (context, row) = (self.context, self.row);
        let unread = |_: Error| unread(FolderReason::Locked);
        let differs = || self::unread(FolderReason::Locked);
        let listed = read_git_worktrees(context.runner, self.project.canonical_path.as_path())
            .map_err(unread)?;
        let item = find_listed(context, row, &listed)
            .map_err(unread)?
            .ok_or_else(differs)?;
        let record = self
            .cut_off
            .and(row.canonical_path.as_ref())
            .filter(|path| git_file_is_gone(path.as_path()))
            .map(|path| (path, kept_record(self.project, row)));
        let paths = context.runner.platform.paths.as_ref();
        let (checkout, record) = match record {
            Some((path, record)) => {
                // Git's record says nothing about the folder that is at the path now.
                let record = record
                    .filter(|_| is_left_over(context, self.project, row))
                    .ok_or_else(differs)?;
                let checkout = CheckoutIdentity {
                    path: path.clone(),
                    file_id: paths
                        .file_id(path.as_path())
                        .map_err(platform_error)
                        .map_err(unread)?,
                    admin_dir: paths
                        .canonicalize(&record)
                        .map_err(platform_error)
                        .map_err(unread)?,
                    branch: item.branch.clone(),
                    head: item.head.clone(),
                };
                (checkout, Some(record))
            }
            None => (inspect_checkout(context, item).map_err(unread)?, None),
        };
        // A failed row keeps the branch and commit of its failure; reconciliation leaves it alone.
        let is_at = |branch: &Option<String>, head: &Option<String>| {
            (&item.branch, &item.head) == (branch, head)
        };
        if !is_checkout_of(self.project, row, &checkout)
            || (self.listed.is_none()
                && row.state == State::Ready
                && !is_at(&row.branch, &row.head))
        {
            return Err(differs());
        }
        if self
            .listed
            .is_some_and(|listed| !is_at(&listed.branch, &listed.head))
        {
            return Err(changed_since_plan());
        }
        self.branch.clone_from(&item.branch);
        self.head.clone_from(&item.head);
        if let Some(lock) = foreign_lock(row, item.locked.as_ref()) {
            return Err(keeps_all(
                FolderReason::Locked,
                json!({"lock_reason": lock.reason}),
            ));
        }
        Ok((checkout, record))
    }

    /// Where else the folder's commit is, and what the merge receipts say of it.
    fn published(
        &self,
        tasks: &FolderTasks,
        checkout: &CheckoutIdentity,
        read: &CheckoutRead<'_>,
    ) -> Result<Published, Error> {
        if self.head.is_some() && self.project.default_branch.is_none() {
            return Err(error(
                "conflict",
                "The project has no default branch",
                json!({}),
            ));
        }
        let evidence = match publication_evidence(self.context, self.project, checkout, read) {
            Ok(evidence) => Some(evidence),
            Err(failure) if failure.code == "branch_not_merged_or_pushed" => None,
            Err(failure) => return Err(failure),
        };
        let mut published = Published {
            evidence,
            merge_recorded: false,
            recorded: tasks
                .last_merge()
                .filter(|merge| Some(&merge.head) != self.head.as_ref())
                .map(|merge| json!({"task_id": merge.task_id, "head": merge.head})),
        };
        if published.merged() {
            return Ok(published);
        }
        for merge in &tasks.merges {
            if Some(&merge.head) != self.head.as_ref() {
                continue;
            }
            match self.merge_in_main(merge.commit.as_deref())? {
                None => published.merge_recorded = true,
                Some(main) if merge.squash => {
                    published.evidence = Some(Evidence {
                        kind: EvidenceKind::Squashed,
                        ..main
                    });
                }
                Some(_) => {}
            }
        }
        Ok(published)
    }

    /// The main branch that has the commit of a merge. One merged on a server and not fetched yet
    /// is not here at all.
    fn merge_in_main(&self, commit: Option<&str>) -> Result<Option<Evidence>, Error> {
        let runner = self.context.runner;
        let cwd = self.project.canonical_path.as_path();
        let (Some(commit), Some(default)) = (commit, &self.project.default_branch) else {
            return Ok(None);
        };
        let Some(commit) = resolve_ref(runner, cwd, &format!("{commit}^{{commit}}"))? else {
            return Ok(None);
        };
        Ok(in_main(runner, cwd, default, &commit)?.evidence)
    }
}

struct Published {
    evidence: Option<Evidence>,
    /// A receipt names this very commit, and the merge is not in the main branch yet, here or as
    /// last fetched.
    merge_recorded: bool,
    /// The receipt of the last closed task, where it names another commit.
    recorded: Option<Value>,
}

impl Published {
    fn merged(&self) -> bool {
        self.evidence
            .as_ref()
            .is_some_and(|evidence| evidence.kind != EvidenceKind::Pushed)
    }
}

/// What proves that an ignored folder is build output or dependencies.
enum Mark {
    /// One of these files beside it. Git must track it: an ignored one is somebody's own.
    Beside(&'static [&'static str]),
    /// This file in it.
    Inside(&'static str),
    CacheTag,
    /// Python source beside it, and only compiled files in it.
    Bytecode,
}

struct Build {
    names: &'static [&'static str],
    mark: Mark,
    /// Env and key names inside keep it. Packages and caches carry sample ones of their own.
    keys_keep: bool,
}

const BUILDS: &[Build] = &[
    Build {
        names: &["node_modules"],
        mark: Mark::Beside(&["package.json"]),
        keys_keep: false,
    },
    Build {
        names: &["target", ".pytest_cache", ".mypy_cache", ".ruff_cache"],
        mark: Mark::CacheTag,
        keys_keep: false,
    },
    Build {
        names: &[".venv", "venv"],
        mark: Mark::Inside("pyvenv.cfg"),
        keys_keep: false,
    },
    Build {
        names: &["__pycache__"],
        mark: Mark::Bytecode,
        keys_keep: false,
    },
    Build {
        names: &["dist", "build"],
        mark: Mark::Beside(&[
            "package.json",
            "pyproject.toml",
            "setup.py",
            "build.gradle",
            "build.gradle.kts",
        ]),
        keys_keep: true,
    },
    Build {
        names: &[".next", ".nuxt", ".svelte-kit", ".turbo"],
        mark: Mark::Beside(&["package.json"]),
        keys_keep: true,
    },
    Build {
        names: &[".gradle"],
        mark: Mark::Beside(&[
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            "settings.gradle.kts",
        ]),
        keys_keep: true,
    },
];

const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

fn build(name: &[u8]) -> Option<&'static Build> {
    BUILDS
        .iter()
        .find(|build| build.names.iter().any(|known| known.as_bytes() == name))
}

/// Paths are Git's: relative to the checkout, with `/`.
struct Ignored<'a> {
    root: &'a Path,
    /// Sorted.
    tracked: &'a [&'a [u8]],
    ignored: &'a [&'a [u8]],
    /// With a slash at the end: the folders that Git ignores themselves, not only files in them.
    whole: &'a [Vec<u8>],
    /// What the last check of a cut-off removal let go: Git may have deleted the mark first.
    cut_off: Option<&'a CutOff>,
}

impl<'a> Ignored<'a> {
    /// The entries that may not go with the folder unasked, and the folders and links that may.
    fn weigh(&self) -> (Vec<&'a [u8]>, BTreeSet<&'a [u8]>) {
        let mut folders = BTreeSet::new();
        let mut known = std::collections::HashMap::<&[u8], Option<&Build>>::new();
        let keeping = self
            .ignored
            .iter()
            .copied()
            .filter(|path| {
                let path: &'a [u8] = path;
                // Git ends only a repository of its own with a slash here.
                if path.ends_with(b"/") {
                    return true;
                }
                let going = path
                    .iter()
                    .enumerate()
                    .filter(|(_, byte)| **byte == b'/')
                    .find_map(|(end, _)| {
                        let dir = &path[..end];
                        known
                            .entry(dir)
                            .or_insert_with(|| self.goes(dir))
                            .map(|build| (build, dir))
                    });
                match going {
                    Some((build, dir)) => {
                        folders.insert(dir);
                        build.keys_keep
                            && path[dir.len()..]
                                .split(|byte| *byte == b'/')
                                .any(is_key_name)
                    }
                    None if self.is_named_link(path) => {
                        folders.insert(path);
                        false
                    }
                    None => true,
                }
            })
            .collect();
        (keeping, folders)
    }

    /// The table's row by which this folder goes, if one does.
    fn goes(&self, dir: &[u8]) -> Option<&'static Build> {
        let (parent, name) = split(dir);
        let build = build(name)?;
        // Git ignored it and it had its mark then. Both can be gone before the finish.
        let recorded = self
            .cut_off
            .filter(|cut_off| cut_off.build_folders.contains(dir));
        let marked = recorded.is_some();
        let was_ignored = recorded.is_some_and(|cut_off| !cut_off.mended);
        if self.tracked_below(dir).next().is_some()
            || !(was_ignored || self.is_ignored(dir) || self.ignores_itself(dir))
        {
            return None;
        }
        let goes = match build.mark {
            Mark::Beside(files) => {
                marked
                    || files.iter().any(|file| {
                        self.tracked
                            .binary_search(&[parent, file.as_bytes()].concat().as_slice())
                            .is_ok()
                    })
            }
            Mark::Inside(file) => marked || self.file_in(dir, file).is_some(),
            Mark::CacheTag => marked || self.has_cache_tag(dir),
            Mark::Bytecode => {
                self.ignored
                    .iter()
                    .filter_map(|path| below(path, dir))
                    .all(|inside| inside.ends_with(b".pyc") && !inside.contains(&b'/'))
                    && (marked
                        || self
                            .tracked_in(parent.to_vec())
                            .any(|path| path.ends_with(b".py") && !path.contains(&b'/')))
            }
        };
        goes.then_some(build)
    }

    /// A `*.log` pattern ignores the files in `build`, and not `build`.
    fn is_ignored(&self, dir: &[u8]) -> bool {
        self.whole.iter().any(|folder| {
            folder
                .strip_suffix(b"/")
                .is_some_and(|name| name == dir || dir.starts_with(folder))
        })
    }

    /// `python -m venv` writes such a file into the folder it makes. A `.gitignore` that lists only
    /// itself and `*.log` hides a person's log, and Git's output looks the same.
    fn ignores_itself(&self, dir: &[u8]) -> bool {
        let mut text = String::new();
        self.file_in(dir, ".gitignore")
            .is_some_and(|mut file| file.read_to_string(&mut text).is_ok())
            && text.lines().any(|line| line == "*")
    }

    fn tracked_below(&self, dir: &[u8]) -> impl Iterator<Item = &'a [u8]> {
        self.tracked_in([dir, b"/"].concat())
    }

    /// Tracked paths under a prefix that is empty or ends with a slash, without the prefix.
    fn tracked_in(&self, prefix: Vec<u8>) -> impl Iterator<Item = &'a [u8]> {
        let from = self
            .tracked
            .partition_point(|path| *path < prefix.as_slice());
        self.tracked[from..]
            .iter()
            .map_while(move |path| path.strip_prefix(prefix.as_slice()))
    }

    fn on_disk(&self, path: &[u8]) -> Option<PathBuf> {
        Some(self.root.join(std::str::from_utf8(path).ok()?))
    }

    /// A link holds nothing itself, so its name is enough. It is never followed.
    fn is_named_link(&self, path: &[u8]) -> bool {
        build(split(path).1).is_some()
            && self
                .on_disk(path)
                .and_then(|path| std::fs::symlink_metadata(path).ok())
                .is_some_and(|found| found.is_symlink())
    }

    /// A file inside a folder, opened: one that cannot be read is no mark.
    fn file_in(&self, dir: &[u8], name: &str) -> Option<std::fs::File> {
        let path = self.on_disk(dir)?.join(name);
        std::fs::symlink_metadata(&path)
            .is_ok_and(|found| found.is_file())
            .then(|| std::fs::File::open(path).ok())
            .flatten()
    }

    fn has_cache_tag(&self, dir: &[u8]) -> bool {
        let mut signature = [0; CACHE_TAG.len()];
        self.file_in(dir, "CACHEDIR.TAG")
            .is_some_and(|mut file| file.read_exact(&mut signature).is_ok())
            && signature == *CACHE_TAG
    }
}

/// The parent with its slash, empty at the top, and the last name.
fn split(path: &[u8]) -> (&[u8], &[u8]) {
    let name = path
        .iter()
        .rposition(|byte| *byte == b'/')
        .map_or(0, |slash| slash + 1);
    path.split_at(name)
}

fn below<'a>(path: &'a [u8], dir: &[u8]) -> Option<&'a [u8]> {
    path.strip_prefix(dir)?.strip_prefix(b"/")
}

/// Names that usually hold a secret: a build copies `.env` into `dist`.
pub(super) fn is_key_name(name: &[u8]) -> bool {
    const SAMPLES: [&[u8]; 3] = [b".env.example", b".env.sample", b".env.template"];
    const ENDINGS: [&[u8]; 6] = [b".pem", b".key", b".p12", b".pfx", b".jks", b".keystore"];
    const BEGINNINGS: [&[u8]; 6] = [
        b".env.",
        b"id_rsa",
        b"id_ed25519",
        b"id_ecdsa",
        b"credentials",
        b"secrets",
    ];
    let name = name.to_ascii_lowercase();
    !SAMPLES.contains(&name.as_slice())
        && (name == b".env"
            || ENDINGS.iter().any(|ending| name.ends_with(ending))
            || BEGINNINGS
                .iter()
                .any(|beginning| name.starts_with(beginning)))
}
