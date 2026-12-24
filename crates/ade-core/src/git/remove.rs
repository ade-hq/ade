use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt::Write;
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::store::{Change, OperationRequest, ProjectRecord, WorktreeRecord};
use crate::wire::JsonObject;
use crate::wire::common::PrincipalKind;
use crate::wire::terminals::Survivors;
use crate::wire::worktrees::{
    BranchDisposition, BranchOutcome, Evidence, EvidenceKind, FolderReason, Holder, KeepReason,
    Location, Lock, PathIssue, RemoveArgs, RemoveResult, RemovedBy, State,
};

use super::cleanup;
use super::create::{admitted, owns_creation_lock, path_exists, resolve_ref};
use super::operation::{CheckoutIdentity, Effect, Pending, RemovalRecord, RemovePlan, lookup};
use super::porcelain::{CheckoutRead, GitStatus, status};
use super::registry::{
    find_listed, folder_made, inspect_checkout, is_kept_at, is_recorded, project, read_for_project,
    worktree,
};
use super::runner::git_failure;
use super::{
    Error, GitContext, GitRunner, PorcelainWorktree, error, git, internal, now, read_git_worktrees,
    store_error,
};

/// Process trees that may still use the folder (§4.4.8, §4.5.10).
pub(super) fn survivors(holders: &[Holder]) -> Option<Error> {
    let terminal_ids: BTreeSet<_> = holders
        .iter()
        .filter_map(|holder| match holder {
            Holder::PossibleSurvivors { terminal_id, .. } => Some(terminal_id),
            _ => None,
        })
        .collect();
    let op_ids: BTreeSet<_> = holders
        .iter()
        .filter_map(|holder| match holder {
            Holder::PossibleGitSurvivors { op_id } => Some(op_id),
            _ => None,
        })
        .collect();
    (!terminal_ids.is_empty() || !op_ids.is_empty()).then(|| {
        error(
            "worktree_has_survivors",
            "A process tree may still use this worktree",
            json!({"terminal_ids": terminal_ids, "op_ids": op_ids}),
        )
    })
}

fn live_terminals(holders: &[Holder]) -> Option<Error> {
    let live = holders
        .iter()
        .filter(|holder| matches!(holder, Holder::Terminal { .. }))
        .collect::<Vec<_>>();
    (!live.is_empty()).then(|| {
        error(
            "worktree_has_holders",
            "A live terminal uses this worktree",
            json!({"holders": live}),
        )
    })
}

/// Handle worktree.remove with the dispatcher's authorized operation identity (§4.4.5, §2.8).
pub fn remove_worktree(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: RemoveArgs,
) -> Result<RemoveResult, Error> {
    remove_worktree_with_approval(context, request, args, None)
}

pub(crate) fn remove_worktree_with_approval(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: RemoveArgs,
    approval: Option<super::operation::Approval<'_>>,
) -> Result<RemoveResult, Error> {
    remove(context, request, args, approval, None)
}

/// The core's own removal of a folder of its list. Nothing in a request can ask for it: any reason
/// refuses it, and it stops when the person changes the settings before Git starts (§4.4.9).
pub(super) fn remove_by_pass(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: RemoveArgs,
    watch: &cleanup::Watch<'_>,
) -> Result<RemoveResult, Error> {
    remove(context, request, args, None, Some(watch))
}

fn remove(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: RemoveArgs,
    approval: Option<super::operation::Approval<'_>>,
    pass: Option<&cleanup::Watch<'_>>,
) -> Result<RemoveResult, Error> {
    use crate::wire::control::{ControlApprovalReason, ControlApprovalSubject, ControlTerms};

    if let Some(replay) = lookup(context, request)? {
        return Ok(replay);
    }
    let initial = worktree(context, &args.worktree_id)?;
    let initial_project = project(context, &initial.project_id)?;
    let by_list = args.cleanup.as_ref();
    let turn = context.queue.enter(&initial_project.common_dir)?;
    if let Some(replay) = lookup(context, request)? {
        return Ok(replay);
    }
    let mut row = worktree(context, &args.worktree_id)?;
    let mut project = project(context, &row.project_id)?;
    check_row(&row, &args)?;
    check_pin(context, request, &row, by_list.is_some())?;
    cleanup::mend(context, &turn, request, &project, &row, by_list.is_some())?;
    let listed = read_for_project(context, &turn, &mut project, false)?;
    let Some(found) = find_listed(context, &row, &listed)? else {
        if by_list.is_none()
            && was_refused(&row)
            && super::recovery::nothing_left(context, &row, &listed)?
        {
            return forget(context, request, &project, row, &args, approval);
        }
        return Err(worktree_mismatch(&row, None));
    };
    let checkout = inspect_checkout(context, found).map_err(|_| worktree_mismatch(&row, None))?;
    if !is_checkout_of(&project, &row, &checkout) {
        return Err(worktree_mismatch(&row, Some(&checkout)));
    }

    let mut holders = super::project_holders(context, &project.id)?
        .remove(&row.id)
        .unwrap_or_default();
    if by_list.is_none()
        && let Some(failure) = live_terminals(&holders)
    {
        return Err(failure);
    }

    super::recovery::clear_for_removal(context, &turn, &project, &listed)?;
    row = worktree(context, &args.worktree_id)?;
    check_row(&row, &args)?;
    if !is_checkout_of(&project, &row, &checkout) {
        return Err(worktree_mismatch(&row, Some(&checkout)));
    }
    holders = super::project_holders(context, &project.id)?
        .remove(&row.id)
        .unwrap_or_default();
    if by_list.is_none()
        && let Some(failure) = survivors(&holders)
    {
        return Err(failure);
    }
    let foreign_lock = foreign_lock(&row, found.locked.as_ref());
    let own_lock = found.locked.is_some() && foreign_lock.is_none();
    if by_list.is_none()
        && let Some(lock) = foreign_lock
    {
        return Err(error(
            "worktree_locked",
            "Worktree is locked",
            json!({"reason": lock.reason}),
        ));
    }

    let path = checkout.path.as_path();
    let inside = CheckoutRead {
        runner: context.runner,
        path,
        record: None,
    };
    let evidence = if let Some(by_list) = by_list {
        cleanup::judge_removal(context, &project, &row, by_list, pass)?
    } else {
        check_clean(&inside.status(&["--untracked-files=all"])?)?;
        publication_evidence(context, &project, &checkout, &inside)?
    };
    let delete_branch = args.delete_branch.unwrap_or(false);
    if delete_branch
        && checkout.branch.is_some()
        && checkout.head.is_some()
        && evidence.kind != EvidenceKind::Merged
    {
        return Err(error(
            "branch_not_merged",
            "Branch is not merged into the project's main branch",
            json!({
                "branch": checkout.branch, "head": checkout.head, "default_branch": project.default_branch,
            }),
        ));
    }
    let cwd = project.canonical_path.as_path();
    let branch_tip = branch_tip(context.runner, cwd, checkout.branch.as_deref())?;
    if delete_branch && checkout.branch.is_some() && branch_tip != checkout.head {
        return Err(error(
            "branch_not_merged",
            "Branch moved during the removal checks",
            json!({
                "branch": checkout.branch, "head": branch_tip.or(checkout.head.clone()), "default_branch": project.default_branch,
            }),
        ));
    }
    let approval = approval
        .map(|approval| {
            let mut reasons = approval.1.cli_write();
            if args.confirm_external == Some(true) {
                reasons.push(ControlApprovalReason::ExternalWorktree);
            }
            if args.ignored_digest.is_some() {
                reasons.push(ControlApprovalReason::IgnoredFiles);
            }
            let ignored =
                if by_list.is_none() && !reasons.is_empty() && request.scope.requester.is_some() {
                    let audited = status(
                        context.runner,
                        path,
                        &["--untracked-files=all", "--ignored=traditional"],
                    )?;
                    check_clean(&audited)?;
                    check_ignored(&audited, args.ignored_digest.as_deref())?
                } else {
                    None
                };
            let terms = crate::control::approvals::Terms {
                project: project.id.clone(),
                subject: ControlApprovalSubject {
                    terms: ControlTerms {
                        worktree_id: Some(row.id.clone()),
                        ignored_digest: args.ignored_digest.clone(),
                        ..Default::default()
                    },
                    worktree_path: Some(row.path.clone()),
                    branch: checkout.branch.clone(),
                    ignored,
                    ..Default::default()
                },
                reasons,
            };
            Ok::<_, Error>((approval, terms))
        })
        .transpose()?;
    let record = {
        let store = context.store()?;
        let tasks = store.folder_tasks(&row.id).map_err(store_error)?;
        RemovalRecord {
            by: Some(match pass {
                Some(_) => RemovedBy::Automatic,
                None => cleanup::remover(&store, &request.principal)?,
            }),
            task_ids: tasks.named,
            made_at: folder_made(path),
            ..Default::default()
        }
    };
    let cut_off = cleanup::mended(&row);
    let effect = Effect::Remove(Box::new(RemovePlan {
        evidence,
        repository: (&project).into(),
        recorded: checkout.clone(),
        branch_tip,
        delete_branch,
        default_branch: project.default_branch.clone(),
        prior_failure: row.failure.clone(),
        branch_deleted: false,
        record,
    }));
    row.prior_state = Some(row.state);
    row.state = State::Removing;
    row.failure = None;
    row.updated_at = now();
    let mut operation = Pending::new(request, row, "checked", effect)?;
    if let Some(replay) = operation.admit_with_approval(
        context,
        Some(Change::PutWorktree(&operation.row)),
        approval,
    )? {
        return Ok(replay);
    }

    // Before the last check, so that nothing slow stands between it and Git.
    removal_record(&mut operation)?.freed_bytes = cleanup::disk_space(path);
    operation.launch(context, "removing_tree", &project.canonical_path)?;
    let last = if let Some(by_list) = by_list {
        cleanup::check_again(&inside, by_list, cut_off.as_ref())
    } else {
        inside
            .status(&["--untracked-files=all", "--ignored=traditional"])
            .and_then(|status| {
                check_clean(&status)?;
                check_ignored(&status, args.ignored_digest.as_deref())?;
                // They only help to finish this removal, so they are no reason to refuse it.
                Ok(
                    cleanup::agreed_build_folders(&inside, &status, cut_off.as_ref())
                        .unwrap_or_default(),
                )
            })
    }
    .and_then(|build_folders| {
        if !build_folders.is_empty() {
            removal_record(&mut operation)?.build_folders = build_folders;
            operation.set_phase(context, "removing_tree")?;
        }
        if by_list.is_some() {
            cleanup::check_programs(context, &operation.row, pass.is_some())?;
        }
        // The person can pin the folder while the checks above run, and change the settings.
        check_pin(context, request, &operation.row, by_list.is_some())?;
        if let (Some(watch), Some(by_list)) = (pass, by_list) {
            cleanup::check_pass(context, &operation.row, by_list, cut_off.as_ref(), watch)?;
        }
        cleanup::unlink_junctions(path)
    });
    if let Err(failure) = last {
        operation.clear_launch();
        let row = restored_row(&operation)?;
        return operation.finish(context, Change::PutWorktree(&row), Err(failure));
    }
    let mut command: Vec<OsString> = ["worktree", "remove"].into_iter().map(Into::into).collect();
    if own_lock {
        command.extend(["--force".into(), OsString::from("--force")]);
    }
    command.push("--".into());
    command.push(OsString::from(path));
    let cause = match operation.spawn(context, cwd, &command) {
        Ok(_) => None,
        Err(failure) if operation.progress.survivors == Survivors::Possible => {
            return operation.fail_with_survivors(context, failure);
        }
        Err(failure) => Some(failure),
    };
    operation.set_phase(context, "removing_tree")?;
    let listed = read_git_worktrees(context.runner, cwd).map_err(admitted)?;
    if cause.is_some()
        || find_listed(context, &operation.row, &listed)?.is_some()
        || path_exists(path)?
    {
        return settle_remove(
            context,
            &project,
            &mut operation,
            &listed,
            cause.unwrap_or_else(|| git_failure("Git did not remove the checkout")),
            false,
        );
    }

    operation.set_phase(context, "tree_removed")?;
    let branch = match delete_branch_step(context, &project, &mut operation, &listed) {
        Ok(branch) => branch,
        Err(failure) if operation.progress.survivors == Survivors::Possible => {
            return finish_branch_with_survivors(context, &mut operation, failure);
        }
        Err(failure) => return Err(failure),
    };
    complete_remove(context, &mut operation, branch, false)
}

/// Whether the core saw Git end this creation with an exit of its own. Then Git makes no folder any
/// more, and nothing was ever committed in one. After a stop of the core, the time limit or a
/// signal, stored as 128 and its number, Git may still be at work.
fn was_refused(row: &WorktreeRecord) -> bool {
    let Some(failure) = &row.failure else {
        return false;
    };
    let exit = failure.details.get("exit_code").and_then(Value::as_i64);
    row.state == State::Failed
        && row.head.is_none()
        && failure.code == "git_failed"
        && failure.details.get("phase").and_then(Value::as_str) == Some("adding")
        && matches!(exit, Some(1..=128))
}

/// Let go of the row of a refused creation of which nothing is left, although Git may have left a
/// process (§4.4.5). Nothing on the disk changes and nothing is stopped.
fn forget(
    context: &GitContext<'_>,
    request: &OperationRequest,
    project: &ProjectRecord,
    row: WorktreeRecord,
    args: &RemoveArgs,
    approval: Option<super::operation::Approval<'_>>,
) -> Result<RemoveResult, Error> {
    use crate::wire::control::{ControlApprovalSubject, ControlTerms};

    let id = row.id.clone();
    let holders = super::project_holders(context, &project.id)?
        .remove(&row.id)
        .unwrap_or_default();
    let mut changes = Vec::new();
    let mut others = Vec::new();
    for holder in holders {
        match holder {
            Holder::PossibleGitSurvivors { op_id } => changes.push(Change::ClearGitSurvivors(
                op_id.parse().map_err(|_| internal())?,
            )),
            other => others.push(other),
        }
    }
    if let Some(failure) = live_terminals(&others).or_else(|| survivors(&others)) {
        return Err(failure);
    }
    let tip = branch_tip(
        context.runner,
        project.canonical_path.as_path(),
        row.branch.as_deref(),
    )?;
    let result = RemoveResult {
        removed_path: row.path.clone(),
        evidence: Evidence {
            kind: EvidenceKind::Unborn,
            r#ref: None,
            commit: None,
        },
        branch: match (args.delete_branch, tip) {
            (Some(true), Some(_)) => kept(KeepReason::NotTried),
            (Some(true), None) => outcome(BranchDisposition::NotFound),
            _ => outcome(BranchDisposition::NotRequested),
        },
    };
    let approval = approval.map(|approval| {
        let terms = crate::control::approvals::Terms {
            project: project.id.clone(),
            subject: ControlApprovalSubject {
                terms: ControlTerms {
                    worktree_id: Some(row.id.clone()),
                    ..Default::default()
                },
                worktree_path: Some(row.path.clone()),
                branch: row.branch.clone(),
                ..Default::default()
            },
            reasons: approval.1.cli_write(),
        };
        (approval, terms)
    });
    changes.push(Change::RemoveWorktree(&id));
    Pending::new(request, row, "tree_removed", Effect::Forget {})?
        .complete_at_once(context, &changes, result, approval)
}

fn check_row(row: &WorktreeRecord, args: &RemoveArgs) -> Result<(), Error> {
    // The judgement of a removal by the list has a reason for each of these.
    if args.cleanup.is_some() {
        return Ok(());
    }
    if row.location == Location::Main {
        return Err(error(
            "worktree_is_main",
            "The main worktree cannot be removed",
            json!({}),
        ));
    }
    if !matches!(row.state, State::Ready | State::Failed) {
        return Err(error(
            "conflict",
            "Worktree is unavailable for removal",
            json!({"state": row.state}),
        ));
    }
    check_path_issue(row)?;
    if row.location == Location::External && args.confirm_external != Some(true) {
        return Err(error(
            "external_needs_confirm",
            "External worktree removal needs confirmation",
            json!({}),
        ));
    }
    Ok(())
}

pub(super) fn check_path_issue(row: &WorktreeRecord) -> Result<(), Error> {
    let reason = match row.path_issue {
        None => return Ok(()),
        Some(PathIssue::NonUtf8) => "non_utf8",
        Some(PathIssue::Unc) => "unc",
        Some(PathIssue::TooLong) => {
            return Err(error(
                "path_too_long",
                "Worktree path is too long",
                json!({
                    "len": row.path.len(), "max": 32767,
                }),
            ));
        }
    };
    Err(error(
        "path_unsupported",
        "Worktree path is unsupported",
        json!({"reason": reason}),
    ))
}

/// The person's pin holds for whoever acts for them and for every removal by the list; the person
/// can still remove the folder from its own row (§4.4.9). A connection without the feature gets another code (`ipc::dispatch`).
fn check_pin(
    context: &GitContext<'_>,
    request: &OperationRequest,
    row: &WorktreeRecord,
    by_list: bool,
) -> Result<(), Error> {
    let person = !by_list
        && matches!(
            request.principal.kind,
            PrincipalKind::Owner | PrincipalKind::Phone
        );
    let pinned = context
        .store()?
        .worktree_pin(&row.id)
        .map_err(store_error)?
        .is_some();
    if person || !pinned {
        return Ok(());
    }
    Err(cleanup::refusal(FolderReason::Pinned, JsonObject::new()))
}

/// Added again outside ADE since the last reconciliation, a worktree can have the row's path and,
/// on Linux, its file id: the removal would delete another worktree. A disk that a restart gave
/// another number is no reason to refuse, but the object number alone is no proof across two disks:
/// then `checkout`, as Git read it in the folder, has to lead to this project's own record (§4.1).
pub(super) fn is_checkout_of(
    project: &ProjectRecord,
    row: &WorktreeRecord,
    checkout: &CheckoutIdentity,
) -> bool {
    let same_folder = row.file_id.as_ref().is_some_and(|recorded| {
        *recorded == checkout.file_id
            || (recorded.same_object(&checkout.file_id)
                && is_kept_at(project, row, &checkout.admin_dir))
    });
    same_folder && is_recorded(row, checkout)
}

/// Git's lock on the folder, unless it is the one ADE's own failed creation left.
pub(super) fn foreign_lock<'a>(row: &WorktreeRecord, lock: Option<&'a Lock>) -> Option<&'a Lock> {
    lock.filter(|_| !(row.state == State::Failed && owns_creation_lock(row, lock)))
}

fn worktree_mismatch(row: &WorktreeRecord, actual: Option<&CheckoutIdentity>) -> Error {
    error(
        "worktree_identity_mismatch",
        "Worktree identity changed",
        json!({
            "expected": {"path": row.canonical_path, "file_id": row.file_id}, "actual": actual,
        }),
    )
}

fn check_clean(status: &GitStatus) -> Result<(), Error> {
    if status.modified != 0 || !status.untracked.is_empty() {
        return Err(error(
            "worktree_dirty",
            "Worktree has modified or untracked files",
            json!({
                "modified": status.modified, "untracked": status.untracked.len(),
            }),
        ));
    }
    Ok(())
}

/// The ignored entries of a checkout without ADE's own `.adehq/`.
pub(super) fn foreign_ignored(status: &GitStatus) -> impl Iterator<Item = &[u8]> {
    status
        .ignored
        .iter()
        .map(Vec::as_slice)
        .filter(|path| *path != b".adehq" && !path.starts_with(b".adehq/"))
}

/// Ignored entries counted by their top folder or file, as a person reads them.
pub(super) fn grouped(paths: &[&[u8]]) -> crate::wire::control::ControlIgnored {
    use crate::wire::control::{ControlIgnored, ControlIgnoredGroup};

    let mut counts = BTreeMap::<&[u8], u64>::new();
    for path in paths {
        let group = path.split(|byte| *byte == b'/').next().unwrap_or(path);
        *counts.entry(group).or_default() += 1;
    }
    let groups = counts
        .iter()
        .take(100)
        .map(|(path, files)| ControlIgnoredGroup {
            path: String::from_utf8_lossy(path).chars().take(4096).collect(),
            files: *files,
        })
        .collect();
    ControlIgnored {
        count: paths.len() as u64,
        groups,
        truncated: counts.len() > 100,
    }
}

/// What the person agrees to when ignored files go with a checkout: exactly these entries.
pub(super) fn digest(ignored: &[&[u8]]) -> Result<String, Error> {
    let mut hasher = Sha256::new();
    for path in ignored {
        hasher.update(path);
        hasher.update([0]);
    }
    let mut digest = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(&mut digest, "{byte:02x}").map_err(|_| internal())?;
    }
    Ok(digest)
}

fn check_ignored(
    status: &GitStatus,
    confirmed: Option<&str>,
) -> Result<Option<crate::wire::control::ControlIgnored>, Error> {
    let ignored: Vec<_> = foreign_ignored(status).collect();
    if ignored.is_empty() {
        return Ok(None);
    }
    let digest = digest(&ignored)?;
    let ignored = grouped(&ignored);
    if confirmed == Some(digest.as_str()) {
        return Ok(Some(ignored));
    }
    Err(error(
        "worktree_has_ignored",
        "Ignored files need removal confirmation",
        json!({
            "count": ignored.count, "digest": digest, "groups": ignored.groups, "truncated": ignored.truncated,
        }),
    ))
}

pub(super) fn publication_evidence(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    checkout: &CheckoutIdentity,
    read: &CheckoutRead<'_>,
) -> Result<Evidence, Error> {
    let Some(head) = &checkout.head else {
        return Ok(Evidence {
            kind: EvidenceKind::Unborn,
            r#ref: None,
            commit: None,
        });
    };
    let runner = context.runner;
    let cwd = project.canonical_path.as_path();
    let mut checked = Vec::new();
    if let Some(default) = &project.default_branch
        && checkout.branch.as_ref() != Some(default)
    {
        let main = in_main(runner, cwd, default, head)?;
        if let Some(evidence) = main.evidence {
            return Ok(evidence);
        }
        checked = main.checked;
    }
    if let Some(branch) = &checkout.branch
        && let Some(reference) = upstream(read, branch)?
        // A branch made from `origin/main` can follow it, and that ref was just asked.
        && !checked.iter().any(|item| item["ref"] == reference)
        && let Some(commit) = resolve_ref(runner, cwd, &reference)?
    {
        if ancestor(runner, cwd, head, &commit)? {
            return Ok(Evidence {
                kind: EvidenceKind::Pushed,
                r#ref: Some(reference),
                commit: Some(commit),
            });
        }
        checked.push(json!({"ref": reference, "commit": commit}));
    }
    Err(error(
        "branch_not_merged_or_pushed",
        "Neither the main branch nor the branch's upstream contains the commit",
        json!({
            "branch": checkout.branch.as_deref().unwrap_or(""), "head": head, "checked": checked,
        }),
    ))
}

/// The answer of `in_main`: the ref that has the commit, or the refs that were asked.
pub(super) struct InMain {
    pub evidence: Option<Evidence>,
    checked: Vec<Value>,
}

/// Whether the project's main branch has the commit: the local one or, as last fetched, that of
/// its remote (§4.4.5, step 7). A team that branches from `origin/main` never updates the local
/// one. Folders, merge receipts and the deletion of a branch all ask here.
pub(super) fn in_main(
    runner: &GitRunner,
    cwd: &Path,
    default: &str,
    commit: &str,
) -> Result<InMain, Error> {
    let mut checked = Vec::new();
    for local in [true, false] {
        let reference = if local {
            format!("refs/heads/{default}")
        } else if let Some(remote) = main_remote(runner, cwd, default)? {
            format!("refs/remotes/{remote}/{default}")
        } else {
            break;
        };
        let Some(tip) = resolve_ref(runner, cwd, &reference)? else {
            continue;
        };
        if ancestor(runner, cwd, commit, &tip)? {
            return Ok(InMain {
                evidence: Some(Evidence {
                    kind: EvidenceKind::Merged,
                    r#ref: Some(reference),
                    commit: Some(tip),
                }),
                checked,
            });
        }
        checked.push(json!({"ref": reference, "commit": tip}));
    }
    Ok(InMain {
        evidence: None,
        checked,
    })
}

/// The remote whose main branch is the project's: the one the local main branch follows, else the
/// only one, else `origin`. A fork's main branch says nothing about the project's.
fn main_remote(runner: &GitRunner, cwd: &Path, default: &str) -> Result<Option<String>, Error> {
    let read = CheckoutRead {
        runner,
        path: cwd,
        record: None,
    };
    let mut names = remotes(&read)?;
    let followed = read.git(&["config", "--get", &format!("branch.{default}.remote")])?;
    if followed.exit_code() != Some(1) {
        let followed = followed.checked()?;
        let followed = String::from_utf8_lossy(&followed);
        let followed = followed.trim_end_matches(['\r', '\n']);
        if names.iter().any(|name| name == followed) {
            return Ok(Some(followed.to_owned()));
        }
    }
    if names.len() == 1 {
        return Ok(names.pop());
    }
    Ok(names.into_iter().find(|name| name == "origin"))
}

fn remotes(read: &CheckoutRead<'_>) -> Result<Vec<String>, Error> {
    let names = read.git(&["remote"])?.checked()?;
    Ok(String::from_utf8_lossy(&names)
        .lines()
        .map(str::to_owned)
        .collect())
}

fn upstream(read: &CheckoutRead<'_>, branch: &str) -> Result<Option<String>, Error> {
    let reference = format!("refs/heads/{branch}");
    let result = read
        .git(&[
            "for-each-ref",
            "--format=%(upstream)%00%(upstream:remotename)",
            "--",
            &reference,
        ])?
        .checked()?;
    let Ok(result) = std::str::from_utf8(&result) else {
        return Ok(None);
    };
    let Some((upstream, remote)) = result.trim_end_matches(['\r', '\n']).split_once('\0') else {
        return Ok(None);
    };
    if !upstream.starts_with("refs/remotes/") || remote.is_empty() || remote == "." {
        return Ok(None);
    }
    Ok(remotes(read)?
        .iter()
        .any(|name| name == remote)
        .then(|| upstream.to_owned()))
}

fn branch_tip(
    runner: &GitRunner,
    cwd: &Path,
    branch: Option<&str>,
) -> Result<Option<String>, Error> {
    match branch {
        Some(branch) => resolve_ref(runner, cwd, &format!("refs/heads/{branch}")),
        None => Ok(None),
    }
}

fn ancestor(runner: &GitRunner, cwd: &Path, commit: &str, target: &str) -> Result<bool, Error> {
    let result = git(
        runner,
        cwd,
        &["merge-base", "--is-ancestor", commit, target],
    )?;
    match result.exit_code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => result.checked().map(|_| false),
    }
}

fn delete_branch_step(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    operation: &mut Pending,
    listed: &[PorcelainWorktree],
) -> Result<BranchOutcome, Error> {
    let plan = remove_plan(operation)?.clone();
    let Some(branch) = plan.recorded.branch.as_ref().filter(|_| plan.delete_branch) else {
        return Ok(untried(&plan));
    };
    if listed
        .iter()
        .any(|item| item.branch.as_ref() == Some(branch))
    {
        return Ok(kept(KeepReason::CheckedOut));
    }
    let cwd = project.canonical_path.as_path();
    let Some(tip) = plan.branch_tip.as_ref() else {
        return Ok(outcome(BranchDisposition::NotFound));
    };
    let reference = format!("refs/heads/{branch}");
    match resolve_ref(context.runner, cwd, &reference) {
        Ok(None) => return Ok(outcome(BranchDisposition::NotFound)),
        Ok(Some(current)) if current != *tip => return Ok(kept(KeepReason::Moved)),
        Ok(Some(_)) => {}
        Err(failure) => return Ok(branch_failure(&failure)),
    }
    let Some(default) = plan.default_branch.as_ref() else {
        return Ok(kept(KeepReason::NotMerged));
    };
    match in_main(context.runner, cwd, default, tip) {
        Ok(main) if main.evidence.is_some() => {}
        Ok(_) => return Ok(kept(KeepReason::NotMerged)),
        Err(failure) => return Ok(branch_failure(&failure)),
    }
    operation.launch(context, "deleting_branch", &project.canonical_path)?;
    let args = [
        "update-ref".into(),
        "--no-deref".into(),
        "-d".into(),
        reference.into(),
        tip.into(),
    ];
    if let Err(failure) = operation.spawn(context, cwd, &args) {
        if operation.progress.survivors == Survivors::Possible {
            return Err(failure);
        }
        return Ok(branch_after_attempt(
            context.runner,
            cwd,
            &plan,
            Some(&failure),
        ));
    }

    if let Effect::Remove(plan) = &mut operation.plan.effect {
        plan.branch_deleted = true;
    }
    operation.set_phase(context, "deleting_branch")?;
    // The branch is gone all the same when this fails, and the next listing looks again.
    let _ = super::forget_gone(context, project);
    let section = format!("branch.{branch}");
    match branch_config_exists(context.runner, cwd, &section) {
        Ok(true) => {}
        Ok(false) => return Ok(outcome(BranchDisposition::Deleted)),
        Err(_) => {
            context.runner.platform.trace.emit(
                "git",
                None,
                ade_platform::Stage::Core("branch_config_cleanup_failed"),
            );
            return Ok(outcome(BranchDisposition::Deleted));
        }
    }
    operation.launch(context, "deleting_branch", &project.canonical_path)?;
    let args = [
        "config".into(),
        "--local".into(),
        "--remove-section".into(),
        section.into(),
    ];
    if let Err(failure) = operation.spawn(context, cwd, &args) {
        context.runner.platform.trace.emit(
            "git",
            None,
            ade_platform::Stage::Core("branch_config_cleanup_failed"),
        );
        if operation.progress.survivors == Survivors::Possible {
            return Err(failure);
        }
    }
    Ok(outcome(BranchDisposition::Deleted))
}

fn branch_config_exists(runner: &GitRunner, cwd: &Path, section: &str) -> Result<bool, Error> {
    let names = git(
        runner,
        cwd,
        &["config", "--local", "--null", "--name-only", "--list"],
    )?
    .checked()?;
    Ok(names.split(|byte| *byte == 0).any(|name| {
        std::str::from_utf8(name)
            .ok()
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(prefix, _)| prefix == section)
    }))
}

pub(super) fn finish_branch_with_survivors(
    context: &GitContext<'_>,
    operation: &mut Pending,
    failure: Error,
) -> Result<RemoveResult, Error> {
    let plan = remove_plan(operation)?;
    let branch = if plan.branch_deleted {
        outcome(BranchDisposition::Deleted)
    } else {
        kept(KeepReason::Interrupted)
    };
    let result = RemoveResult {
        removed_path: operation.row.path.clone(),
        evidence: plan.evidence.clone(),
        branch,
    };
    let (row, _) = operation.survivor_row(failure);
    operation.finish(context, Change::PutWorktree(&row), Ok(result))
}

pub(super) fn settle_remove(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    operation: &mut Pending,
    listed: &[PorcelainWorktree],
    cause: Error,
    row_only: bool,
) -> Result<RemoveResult, Error> {
    let plan = remove_plan(operation)?.clone();
    let mut cause = operation.settlement_error(cause);
    let phase = operation.progress.phase.as_deref().ok_or_else(internal)?;
    if phase == "tree_removed" || phase == "deleting_branch" {
        let branch = if plan.branch_deleted {
            outcome(BranchDisposition::Deleted)
        } else if phase == "deleting_branch" {
            let live = (cause.code != "interrupted").then_some(&cause);
            branch_after_attempt(
                context.runner,
                project.canonical_path.as_path(),
                &plan,
                live,
            )
        } else {
            untried(&plan)
        };
        return complete_remove(context, operation, branch, row_only);
    }
    let item = find_listed(context, &operation.row, listed)?;
    if phase == "checked" {
        if item.is_some() {
            let row = restored_row(operation)?;
            return super::recovery::finish(
                context,
                operation,
                Change::PutWorktree(&row),
                Err(cause),
                row_only,
            );
        }
        cause.details.insert("found".into(), json!("gone"));
    } else if item.is_some() {
        let made_at = plan.record.made_at.as_deref();
        if cleanup::is_left(context, project, &operation.row, made_at) {
            let mut row = restored_row(operation)?;
            if cleanup::is_partly_removed(context, plan.recorded.path.as_path()) {
                cause.admitted = true;
                cleanup::mark_cut_off(&mut cause, &plan.recorded, &plan.record);
                row.state = State::Failed;
                row.failure = Some(cause.clone());
            }
            return super::recovery::finish(
                context,
                operation,
                Change::PutWorktree(&row),
                Err(cause),
                row_only,
            );
        }
        cause
            .details
            .insert("leftover_path".into(), json!(operation.row.path));
    } else if !path_exists(plan.recorded.path.as_path())? {
        return complete_remove(context, operation, untried(&plan), row_only);
    } else {
        cause
            .details
            .insert("leftover_path".into(), json!(operation.row.path));
    }
    let id = operation.row.id.clone();
    super::recovery::finish(
        context,
        operation,
        Change::RemoveWorktree(&id),
        Err(cause),
        row_only,
    )
}

fn branch_after_attempt(
    runner: &GitRunner,
    cwd: &Path,
    plan: &RemovePlan,
    live: Option<&Error>,
) -> BranchOutcome {
    match branch_tip(runner, cwd, plan.recorded.branch.as_deref()) {
        Ok(None) => outcome(BranchDisposition::Deleted),
        Ok(tip) if tip != plan.branch_tip => kept(KeepReason::Moved),
        Ok(_) => live.map_or_else(|| kept(KeepReason::Interrupted), branch_failure),
        Err(failure) => branch_failure(&failure),
    }
}

fn branch_failure(error: &Error) -> BranchOutcome {
    let mut result = kept(KeepReason::GitFailed);
    result.detail = error
        .details
        .get("stderr_tail")
        .and_then(|tail| tail.as_str())
        .map(str::to_owned);
    result
}

fn outcome(outcome: BranchDisposition) -> BranchOutcome {
    BranchOutcome {
        outcome,
        reason: None,
        detail: None,
    }
}

fn kept(reason: KeepReason) -> BranchOutcome {
    BranchOutcome {
        outcome: BranchDisposition::Kept,
        reason: Some(reason),
        detail: None,
    }
}

fn untried(plan: &RemovePlan) -> BranchOutcome {
    if !plan.delete_branch {
        outcome(BranchDisposition::NotRequested)
    } else if plan.recorded.branch.is_none() || plan.branch_tip.is_none() {
        outcome(BranchDisposition::NotFound)
    } else {
        kept(KeepReason::NotTried)
    }
}

fn complete_remove(
    context: &GitContext<'_>,
    operation: &mut Pending,
    branch: BranchOutcome,
    row_only: bool,
) -> Result<RemoveResult, Error> {
    let result = RemoveResult {
        removed_path: operation.row.path.clone(),
        evidence: remove_plan(operation)?.evidence.clone(),
        branch,
    };
    let id = operation.row.id.clone();
    super::recovery::finish(
        context,
        operation,
        Change::RemoveWorktree(&id),
        Ok(result),
        row_only,
    )
}

fn removal_record(operation: &mut Pending) -> Result<&mut RemovalRecord, Error> {
    match &mut operation.plan.effect {
        Effect::Remove(plan) => Ok(&mut plan.record),
        _ => Err(internal()),
    }
}

fn remove_plan(operation: &Pending) -> Result<&RemovePlan, Error> {
    match &operation.plan.effect {
        Effect::Remove(plan) => Ok(plan),
        _ => Err(internal()),
    }
}

fn restored_row(operation: &Pending) -> Result<WorktreeRecord, Error> {
    let mut row = operation.row.clone();
    row.state = row.prior_state.take().ok_or_else(internal)?;
    row.failure
        .clone_from(&remove_plan(operation)?.prior_failure);
    row.updated_at = now();
    Ok(row)
}
