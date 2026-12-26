use std::ffi::OsString;
use std::path::Path;

use serde_json::json;
use uuid::Uuid;

use crate::store::{Change, OperationRequest, ProjectRecord, WorktreeRecord};
use crate::wire::terminals::Survivors;
use crate::wire::worktrees::{BranchMode, CreateArgs, CreateResult, Location, Origin, State};

use super::operation::{CheckoutIdentity, CreatePlan, Effect, Pending, lookup};
use super::porcelain::status;
use super::registry::{
    discovered, find_listed, inspect_checkout, project, read_for_project, rev_path, seen_now, view,
};
use super::runner::git_failure;
use super::{
    Error, GitContext, GitRunner, PorcelainWorktree, error, git, internal, now, platform_error,
    read_git_worktrees, store_error,
};

/// Handle worktree.create with the dispatcher's authorized operation identity (§4.4.4, §2.8).
pub fn create_worktree(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: CreateArgs,
) -> Result<CreateResult, Error> {
    create_worktree_with_approval(context, request, args, None)
}

pub(crate) fn create_worktree_with_approval(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: CreateArgs,
    approval: Option<super::operation::Approval<'_>>,
) -> Result<CreateResult, Error> {
    if let Some(replay) = lookup(context, request)? {
        return Ok(replay);
    }
    let paths = context.runner.platform.paths.as_ref();
    paths.check_slug(&args.task).map_err(|_| {
        error(
            "invalid_argument",
            "Task must be a portable folder slug",
            json!({"pointer": "/args/task"}),
        )
    })?;
    if (args.branch.mode == BranchMode::New) != args.base.is_some() {
        return Err(error(
            "invalid_argument",
            "Base applies to a new branch",
            json!({"pointer": "/args/base"}),
        ));
    }
    let initial = project(context, &args.project_id)?;
    if initial.origin.sandbox().is_some() {
        return Err(error(
            "unsupported",
            "This sandbox only supports its two seeded worktrees",
            json!({"what": "sandbox_worktree_create"}),
        ));
    }
    let target = context
        .projects_root
        .as_path()
        .join(".worktrees")
        .join(&initial.key)
        .join(&args.task);

    let turn = context.queue.enter(&initial.common_dir)?;
    if let Some(replay) = lookup(context, request)? {
        return Ok(replay);
    }
    let mut project = project(context, &args.project_id)?;
    if project.key != initial.key {
        return Err(error(
            "conflict",
            "Project key changed while queued",
            json!({"state": "project_key_changed"}),
        ));
    }
    let listed = read_for_project(context, &turn, &mut project, false)?;
    let cwd = project.canonical_path.as_path();
    let checked_name = git(
        context.runner,
        cwd,
        &["check-ref-format", "--branch", &args.branch.name],
    )?;
    let checked_branch = checked_name
        .stdout
        .strip_suffix(b"\r\n")
        .or_else(|| checked_name.stdout.strip_suffix(b"\n"));
    if checked_name.exit_code() != Some(0) || checked_branch != Some(args.branch.name.as_bytes()) {
        return Err(branch_error(
            "invalid_branch_name",
            "Git refused the branch name",
            &args.branch.name,
        ));
    }
    let path = paths.canonicalize(&target).map_err(platform_error)?;
    if !paths.is_within(context.projects_root, &path) || path == *context.projects_root {
        return Err(error(
            "path_outside_root",
            "Worktree path leaves the projects root",
            json!({
                "root": context.projects_root,
            }),
        ));
    }
    let taken = context
        .store()?
        .worktrees(&project.id)
        .map_err(store_error)?
        .iter()
        .any(|row| row.canonical_path.as_ref() == Some(&path));
    if taken || path_exists(&target)? || path_exists(path.as_path())? {
        return Err(error(
            "worktree_path_taken",
            "Worktree path already exists",
            json!({"path": target}),
        ));
    }

    let branch_ref = format!("refs/heads/{}", args.branch.name);
    let branch_tip = resolve_ref(context.runner, cwd, &branch_ref)?;
    let commit = if let Some(base) = &args.base {
        let spec = format!("{}^{{commit}}", base.r#ref);
        let commit = resolve_ref(context.runner, cwd, &spec)?.ok_or_else(|| {
            error(
                "base_not_found",
                "Git could not resolve the base commit",
                json!({"ref": base.r#ref}),
            )
        })?;
        if base
            .expect_commit
            .as_ref()
            .is_some_and(|expected| *expected != commit)
        {
            return Err(error(
                "base_moved",
                "Base commit changed",
                json!({"actual": commit}),
            ));
        }
        if branch_tip.is_some() {
            return Err(branch_error(
                "branch_exists",
                "Branch already exists",
                &args.branch.name,
            ));
        }
        commit
    } else {
        let tip = branch_tip.ok_or_else(|| {
            branch_error(
                "branch_not_found",
                "Branch was not found",
                &args.branch.name,
            )
        })?;
        if let Some(checked_out) = listed
            .iter()
            .find(|item| item.branch.as_ref() == Some(&args.branch.name))
        {
            return Err(error(
                "branch_checked_out",
                "Branch is already checked out",
                json!({
                    "branch": args.branch.name, "worktree_path": String::from_utf8_lossy(&checked_out.path),
                }),
            ));
        }
        tip
    };
    let at = now();
    let row = WorktreeRecord {
        id: Uuid::now_v7().to_string(),
        project_id: project.id.clone(),
        path: target.to_string_lossy().into_owned(),
        canonical_path: Some(path),
        file_id: None,
        admin_dir: None,
        location: Location::Sibling,
        origin: Origin::Ade,
        task: Some(args.task),
        branch: Some(args.branch.name.clone()),
        head: None,
        base_commit: Some(commit.clone()),
        state: State::Creating,
        prior_state: None,
        locked: None,
        prunable_reason: None,
        path_issue: None,
        failure: None,
        created_op: Some(request.op_id),
        created_at: at,
        updated_at: at,
        seen_at: None,
    };
    let effect = Effect::Create(CreatePlan {
        branch: args.branch.name,
        mode: args.branch.mode,
        commit,
        verified: None,
    });
    let mut operation = Pending::new(request, row, "prepared", effect)?;
    let approval = approval.map(|approval| {
        let terms = crate::control::approvals::Terms {
            project: project.id.clone(),
            subject: crate::wire::control::ControlApprovalSubject {
                worktree_path: Some(operation.row.path.clone()),
                branch: operation.row.branch.clone(),
                ..Default::default()
            },
            reasons: approval.1.cli_write(),
        };
        (approval, terms)
    });
    if let Some(replay) = operation.admit_with_approval(
        context,
        Some(Change::PutWorktree(&operation.row)),
        approval,
    )? {
        return Ok(replay);
    }

    let plan = create_plan(&operation)?;
    let mut command: Vec<OsString> = ["worktree", "add", "--lock", "--reason"]
        .into_iter()
        .map(Into::into)
        .collect();
    command.push(creation_lock(request.op_id).into());
    if plan.mode == BranchMode::New {
        command.extend(["-b".into(), OsString::from(&plan.branch)]);
    }
    command.push("--".into());
    command.push(target.into_os_string());
    command.push(
        if plan.mode == BranchMode::New {
            &plan.commit
        } else {
            &plan.branch
        }
        .into(),
    );
    operation.launch(context, "adding", &project.canonical_path)?;
    let cause = match operation.spawn(context, cwd, &command) {
        Ok(_) => git_failure("Git returned an incomplete worktree checkout"),
        Err(failure) if operation.progress.survivors == Survivors::Possible => {
            return operation.fail_with_survivors(context, failure);
        }
        Err(failure) => failure,
    };
    operation.set_phase(context, "adding")?;
    let listed = read_git_worktrees(context.runner, cwd).map_err(admitted)?;
    let result = settle_create(context, &project, &mut operation, &listed, cause, false)?;
    crate::projects::create::fault::point("worktree_create_before_answer");
    Ok(result)
}

pub(super) fn settle_create(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    operation: &mut Pending,
    listed: &[PorcelainWorktree],
    cause: Error,
    row_only: bool,
) -> Result<CreateResult, Error> {
    let plan = create_plan(operation)?.clone();
    let mut cause = operation.settlement_error(cause);
    let found = find_listed(context, &operation.row, listed)?;
    let Some(item) = found else {
        if plan.verified.is_some() {
            cause.details.insert("found".into(), json!("gone"));
        } else {
            if plan.mode == BranchMode::New
                && resolve_ref(
                    context.runner,
                    project.canonical_path.as_path(),
                    &format!("refs/heads/{}", plan.branch),
                )?
                .is_some()
            {
                cause
                    .details
                    .insert("leftover_branch".into(), json!(plan.branch));
            }
            if path_exists(Path::new(&operation.row.path))? {
                cause
                    .details
                    .insert("leftover_path".into(), json!(operation.row.path));
            }
        }
        let id = operation.row.id.clone();
        let outcome = super::recovery::finish(
            context,
            operation,
            Change::RemoveWorktree(&id),
            Err(cause),
            row_only,
        );
        return outcome;
    };
    let reason = creation_lock(operation.request.op_id);
    let owns_lock =
        item.locked.as_ref().and_then(|lock| lock.reason.as_deref()) == Some(reason.as_str());
    let previously_verified = plan.verified.is_some();
    let evidence = if let Some(verified) = &plan.verified {
        inspect_checkout(context, item)
            .ok()
            .filter(|identity| identity == verified)
    } else if owns_lock && operation.progress.phase.as_deref() == Some("adding") {
        check_complete(context, project, &operation.row, item, &plan).ok()
    } else {
        None
    };
    if let Some(evidence) = evidence
        && (owns_lock || item.locked.is_none())
    {
        let mut row = operation.row.clone();
        row.path = String::from_utf8_lossy(&item.path).into_owned();
        row.file_id = Some(evidence.file_id.clone());
        row.admin_dir = Some(evidence.admin_dir.clone());
        row.head = evidence.head.clone();
        row.branch = evidence.branch.clone();
        row.state = State::Ready;
        row.prior_state = None;
        row.failure = None;
        row.locked.clone_from(&item.locked);
        row.seen_at = Some(seen_now(row.admin_dir.as_ref()));
        row.updated_at = now();

        if owns_lock && !row_only {
            if let Effect::Create(plan) = &mut operation.plan.effect {
                plan.verified = Some(evidence);
            }
            operation.clear_launch();
            operation.launch(context, "verified", &project.canonical_path)?;
            let command = [
                "worktree".into(),
                "unlock".into(),
                "--".into(),
                OsString::from(&row.path),
            ];
            match operation.spawn(context, project.canonical_path.as_path(), &command) {
                Ok(_) => row.locked = None,
                Err(failure) if operation.progress.survivors == Survivors::Possible => {
                    return operation.fail_with_survivors(context, failure);
                }
                Err(_) => {}
            }
        }
        let result = CreateResult {
            worktree: view(&row, Vec::new(), None),
        };
        return super::recovery::finish(
            context,
            operation,
            Change::PutWorktree(&row),
            Ok(result),
            row_only,
        );
    }

    if owns_lock || (previously_verified && item.locked.is_none()) {
        let mut row = operation.row.clone();
        row.state = State::Failed;
        row.prior_state = None;
        row.locked.clone_from(&item.locked);
        row.head.clone_from(&item.head);
        row.branch.clone_from(&item.branch);
        if let Ok(identity) = inspect_checkout(context, item) {
            row.file_id = Some(identity.file_id);
            row.seen_at = Some(seen_now(Some(&identity.admin_dir)));
            row.admin_dir = Some(identity.admin_dir);
        }
        cause.admitted = true;
        cause.details.insert(
            "finding".into(),
            json!(if previously_verified {
                "identity_mismatch"
            } else {
                "incomplete_checkout"
            }),
        );
        row.failure = Some(cause.clone());
        row.updated_at = now();
        return super::recovery::finish(
            context,
            operation,
            Change::PutWorktree(&row),
            Err(cause),
            row_only,
        );
    }

    let mut row = discovered(context, project, item, false)?;
    row.id.clone_from(&operation.row.id);
    row.created_at = operation.row.created_at;
    cause.details.insert("found".into(), json!("foreign"));
    super::recovery::finish(
        context,
        operation,
        Change::PutWorktree(&row),
        Err(cause),
        row_only,
    )
}

fn check_complete(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: &WorktreeRecord,
    item: &PorcelainWorktree,
    plan: &CreatePlan,
) -> Result<CheckoutIdentity, Error> {
    let evidence = inspect_checkout(context, item)?;
    let path = evidence.path.as_path();
    if row.canonical_path.as_ref() != Some(&evidence.path)
        || evidence.branch.as_ref() != Some(&plan.branch)
        || evidence.head.as_ref() != Some(&plan.commit)
        || rev_path(context.runner, path, "--git-common-dir")? != project.common_dir
    {
        return Err(git_failure("Checkout does not match its creation plan"));
    }
    let clean = status(context.runner, path, &["--untracked-files=no"])?;
    if clean.modified != 0 {
        return Err(git_failure("Checkout is incomplete"));
    }
    Ok(evidence)
}

fn create_plan(operation: &Pending) -> Result<&CreatePlan, Error> {
    match &operation.plan.effect {
        Effect::Create(plan) => Ok(plan),
        _ => Err(internal()),
    }
}

pub(super) fn path_exists(path: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(error(
            "os_error",
            "Path could not be checked",
            json!({"platform_code": "io", "op": "metadata"}),
        )),
    }
}

pub(super) fn resolve_ref(
    runner: &GitRunner,
    cwd: &Path,
    reference: &str,
) -> Result<Option<String>, Error> {
    let output = git(
        runner,
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            reference,
        ],
    )?;
    if output.exit_code() == Some(1) {
        return Ok(None);
    }
    let bytes = output.checked()?;
    let value = std::str::from_utf8(&bytes)
        .map_err(|_| git_failure("Git returned an invalid object ID"))?
        .trim();
    if matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(Some(value.to_owned()))
    } else {
        Err(git_failure("Git returned an invalid object ID"))
    }
}

pub(super) fn creation_lock(op_id: Uuid) -> String {
    format!("ade:creating:{op_id}")
}

pub(super) fn owns_creation_lock(
    row: &WorktreeRecord,
    lock: Option<&crate::wire::worktrees::Lock>,
) -> bool {
    let Some(reason) = lock.and_then(|lock| lock.reason.as_deref()) else {
        return false;
    };
    if row.origin != Origin::Ade {
        return false;
    }
    if let Some(op_id) = row.created_op {
        return reason == creation_lock(op_id);
    }
    // Store retention can clear created_op after the checkout and its lock
    // were recorded. The persisted ADE lock is still evidence of ownership.
    lock == row.locked.as_ref()
        && reason
            .strip_prefix("ade:creating:")
            .and_then(|id| Uuid::parse_str(id).ok())
            .is_some_and(|id| id.get_version_num() == 7)
}

fn branch_error(code: &str, message: &str, branch: &str) -> Error {
    error(code, message, json!({"branch": branch}))
}

pub(super) fn admitted(mut error: Error) -> Error {
    error.admitted = true;
    error
}
