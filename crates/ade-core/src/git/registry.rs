use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use ade_platform::{CanonicalPath, Paths, PlatformError, metadata_uid};
use serde_json::json;
use uuid::Uuid;

use crate::store::{Change, Millis, ProjectRecord, WorktreeRecord};
use crate::wire::projects::{
    Project, ProjectState, ProjectSummary, TerminalCounts, WorktreeCounts,
};
use crate::wire::terminals;
use crate::wire::worktrees::{
    Holder, ListArgs, ListResult, Location, Origin, PathIssue, State, Worktree, WorktreeStatus,
};

use super::create::owns_creation_lock;
use super::holders::collect_holders;
use super::operation::{
    CheckoutIdentity, publish_removed, publish_summary, publish_worktree, summary,
};
use super::porcelain::status;
use super::runner::git_failure;
use super::{
    Error, GitContext, GitRunner, PorcelainWorktree, ReadGit, RegistrationProbe,
    RepositoryIdentity, RepositoryTurn, SubscriptionData, error, git, internal, now,
    platform_error, read_git_worktrees, store_error, timestamp,
};

/// Identify a registration candidate using the supervised Git runner (§4.3 step 4).
pub fn probe_registration(runner: &GitRunner, cwd: &Path) -> Result<RegistrationProbe, Error> {
    let bare = git(runner, cwd, &["rev-parse", "--is-bare-repository"])?;
    if bare.exit_code() == Some(128) && bare.stderr_tail.contains("not a git repository") {
        return Ok(RegistrationProbe::NoRepository);
    }
    match bare.checked()?.as_slice() {
        b"true\n" | b"true\r\n" => return Ok(RegistrationProbe::Bare),
        b"false\n" | b"false\r\n" => {}
        _ => return Err(git_failure("Git returned an invalid bare repository flag")),
    }
    let paths = runner.platform.paths.as_ref();
    let candidate = paths.canonicalize(cwd).map_err(platform_error)?;
    let toplevel = rev_path(runner, cwd, "--show-toplevel")?;
    let git_dir = rev_path(runner, cwd, "--git-dir")?;
    let common_dir = rev_path(runner, cwd, "--git-common-dir")?;
    if candidate != toplevel || git_dir != common_dir {
        Ok(RegistrationProbe::LinkedWorktree { toplevel })
    } else {
        Ok(RegistrationProbe::Ok {
            toplevel,
            git_dir,
            common_dir,
        })
    }
}

/// Check a committed, live project's main checkout and common directory in
/// its repository turn (§4.3). A missing or removed project ID returns an
/// internal error without writing. A missing checkout or different canonical
/// paths update the project's state before returning the corresponding error.
/// At unchanged paths, only reconciliation can re-verify changed file IDs.
/// Use `probe_registration` for registration candidates.
pub fn verify_identity(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &ProjectRecord,
) -> Result<RepositoryIdentity, Error> {
    verify_identity_with(context, turn, project, &|cwd, args| {
        git(context.runner, cwd, args)
    })
}

pub(crate) fn verify_identity_with(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &ProjectRecord,
    read: &ReadGit<'_>,
) -> Result<RepositoryIdentity, Error> {
    let mut project = live_project(context, &project.id)?.ok_or_else(internal)?;
    if !turn.matches(context.queue, &project.common_dir) {
        return Err(internal());
    }
    read_identity_with(context, &project, read).or_else(|unfit| {
        if let Some(state) = unfit.state {
            set_state(context, &mut project, state)?;
        }
        Err(unfit.error)
    })
}

/// The live project, recognised in its repository turn as `verify_identity` and a removal do, but
/// without writing what was found (§4.4.9).
pub(super) fn recognised(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    id: &str,
) -> Result<ProjectRecord, Error> {
    let project = project(context, id)?;
    if !turn.matches(context.queue, &project.common_dir) {
        return Err(internal());
    }
    recognise_for_read(context, project)
}

pub(super) fn recognise_for_read(
    context: &GitContext<'_>,
    project: ProjectRecord,
) -> Result<ProjectRecord, Error> {
    let identity = read_identity(context, &project).map_err(|unfit| unfit.error)?;
    if let RepositoryIdentity::ChangedFileIds {
        worktree,
        common_dir,
    } = &identity
    {
        return Err(repository_mismatch(
            &project,
            json!({"file_id": worktree, "common_dir_file_id": common_dir}),
        ));
    }
    Ok(project)
}

/// Why a project's checkout is not its repository, and the state that shows it.
struct Unfit {
    state: Option<ProjectState>,
    error: Error,
}

impl From<Error> for Unfit {
    fn from(error: Error) -> Self {
        Self { state: None, error }
    }
}

fn read_identity(
    context: &GitContext<'_>,
    project: &ProjectRecord,
) -> Result<RepositoryIdentity, Unfit> {
    read_identity_with(context, project, &|cwd, args| {
        git(context.runner, cwd, args)
    })
}

fn read_identity_with(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    read: &ReadGit<'_>,
) -> Result<RepositoryIdentity, Unfit> {
    let unfit = |state, error| Unfit {
        state: Some(state),
        error,
    };
    let paths = context.runner.platform.paths.as_ref();
    let cwd = Path::new(&project.path);
    if !cwd.try_exists().map_err(|_| platform_error_for_path())? {
        return Err(unfit(
            ProjectState::Missing,
            error(
                "not_found",
                "Project checkout is missing",
                json!({"kind": "project", "id": project.id}),
            ),
        ));
    }

    // Ask for one path at a time since each path can contain newlines.
    let top = read(
        cwd,
        &["rev-parse", "--path-format=absolute", "--show-toplevel"],
    )?;
    if top.exit_code() != Some(0) {
        let bare = read(cwd, &["rev-parse", "--is-bare-repository"])?;
        let no_repository =
            bare.exit_code() == Some(128) && bare.stderr_tail.contains("not a git repository");
        let is_bare = bare.exit_code() == Some(0)
            && matches!(bare.stdout.as_slice(), b"true\n" | b"true\r\n");
        if no_repository || is_bare {
            return Err(unfit(
                ProjectState::NotARepository,
                error(
                    "not_a_repository",
                    "Project is no longer a non-bare Git repository",
                    json!({"reason": if is_bare { "bare" } else { "no_git" }}),
                ),
            ));
        }
        return Err(top.checked().err().unwrap_or_else(internal).into());
    }
    let top = canonical_from_git(paths, &top.stdout)?;
    let common = read(
        cwd,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = canonical_from_git(paths, &common.checked()?)?;
    if top != project.canonical_path || common != project.common_dir {
        return Err(unfit(
            ProjectState::IdentityChanged,
            repository_mismatch(project, json!({"path": top, "common_dir": common})),
        ));
    }
    let main = paths.file_id(top.as_path()).map_err(platform_error)?;
    let shared = paths.file_id(common.as_path()).map_err(platform_error)?;
    if main == project.file_id && shared == project.common_dir_file_id {
        Ok(RepositoryIdentity::Unchanged)
    } else {
        Ok(RepositoryIdentity::ChangedFileIds {
            worktree: main,
            common_dir: shared,
        })
    }
}

pub(super) fn project(context: &GitContext<'_>, id: &str) -> Result<ProjectRecord, Error> {
    live_project(context, id)?.ok_or_else(|| {
        error(
            "not_found",
            "Project was not found",
            json!({"kind": "project", "id": id}),
        )
    })
}

fn live_project(context: &GitContext<'_>, id: &str) -> Result<Option<ProjectRecord>, Error> {
    Ok(context
        .store()?
        .project(id)
        .map_err(store_error)?
        .filter(|row| row.removed_at.is_none()))
}

pub(super) fn worktree(context: &GitContext<'_>, id: &str) -> Result<WorktreeRecord, Error> {
    context
        .store()?
        .worktree(id)
        .map_err(store_error)?
        .ok_or_else(|| {
            error(
                "not_found",
                "Worktree was not found",
                json!({"kind": "worktree", "id": id}),
            )
        })
}

/// Handle the worktree.list request (§4.4.1).
pub fn list_worktrees(context: &GitContext<'_>, args: ListArgs) -> Result<ListResult, Error> {
    list(context, args, ListMode::Request)
}

/// worktree.list for a paired device (§4.4.1, §4.7): after its wait in the lane it returns the
/// registry's rows and runs no Git, since Git runs only after the identity check, which may write
/// the project's state. A listing that waited past its device's revoke changes nothing.
pub fn read_worktrees(context: &GitContext<'_>, args: ListArgs) -> Result<ListResult, Error> {
    list(context, args, ListMode::Registry)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListMode {
    Request,
    Registry,
    Maintenance,
}

fn list(context: &GitContext<'_>, args: ListArgs, mode: ListMode) -> Result<ListResult, Error> {
    let common = project(context, &args.project_id)?.common_dir;
    let turn = context.queue.enter(&common)?;
    list_in_turn(context, &turn, args, mode)
}

fn list_in_turn(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    args: ListArgs,
    mode: ListMode,
) -> Result<ListResult, Error> {
    let mut project = project(context, &args.project_id)?;
    let reconciling = mode != ListMode::Registry;
    let listed = if reconciling {
        let before = summary(context, &args.project_id);
        let listed = reconcile_with_listing(context, turn, &mut project, false, mode)?;
        publish_summary(context, &args.project_id, before);
        listed
    } else {
        Vec::new()
    };

    let mut rows = context
        .store()?
        .worktrees(&args.project_id)
        .map_err(store_error)?;
    let order: Vec<_> = listed
        .iter()
        .map(|item| {
            listed_path(context, item).map(|(path, _)| (path, String::from_utf8_lossy(&item.path)))
        })
        .collect::<Result<_, _>>()?;
    // Stable: a device's listing has no Git order and keeps the registry's, main worktree first.
    rows.sort_by_key(|row| {
        order
            .iter()
            .position(|(path, display)| matches_path(row, path.as_ref(), display))
            .unwrap_or(usize::MAX)
    });
    let mut holders = super::project_holders(context, &args.project_id)?;
    let pins = context
        .store()?
        .worktree_pins(&args.project_id)
        .map_err(store_error)?;
    let mut worktrees = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut item = view(
            row,
            holders.remove(&row.id).unwrap_or_default(),
            pins.get(&row.id).copied(),
        );
        if reconciling
            && args.status == Some(true)
            && row.state == State::Ready
            && let Some(path) = &row.canonical_path
        {
            let counts = status(
                context.runner,
                path.as_path(),
                &[
                    "--branch",
                    "--untracked-files=normal",
                    "--ignored=traditional",
                ],
            )?;
            item.status = Some(WorktreeStatus {
                modified: counts.modified,
                untracked: counts.untracked.len() as u64,
                ignored: counts.ignored.len() as u64,
                upstream: counts.upstream,
                ahead: counts.ahead,
                behind: counts.behind,
                computed_at: timestamp(now()),
            });
        }
        worktrees.push(item);
    }
    Ok(ListResult { worktrees })
}

/// Reconcile a registered project's rows against Git, including after
/// project.register. The caller holds that repository's turn (§4.4.6, §4.4.7).
pub fn reconcile_project(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project_id: &str,
) -> Result<(), Error> {
    let mut project = project(context, project_id)?;
    reconcile(context, turn, &mut project, false).map(|_| ())
}

/// ADE-851: a switch in a terminal or an editor tells the core nothing. Each main folder's HEAD
/// file is read, which starts no process; only where it disagrees with the main row is the project
/// read as `worktree.list` reads it, which publishes what changed.
pub fn follow_main_folders(context: &GitContext<'_>) -> Result<(), Error> {
    let projects = context.store()?.projects(false).map_err(store_error)?;
    for project in projects {
        let rows = context
            .store()?
            .worktrees(&project.id)
            .map_err(store_error)?;
        let main = rows.iter().find(|row| row.location == Location::Main);
        if main.is_some_and(|main| !head_agrees(&project, main)) {
            // The turn is not waited for, so a busy repository keeps no other project waiting:
            // what holds it reads the rows itself, or the next look does.
            let Ok(turn) = context
                .queue
                .enter_with_timeout(&project.common_dir, Duration::ZERO)
            else {
                continue;
            };
            let args = ListArgs {
                project_id: project.id,
                status: None,
            };
            // Nor does one that cannot be read.
            let _ = list_in_turn(context, &turn, args, ListMode::Maintenance);
        }
    }
    Ok(())
}

/// Whether the main folder is still as its row says, as far as its HEAD file tells.
fn head_agrees(project: &ProjectRecord, main: &WorktreeRecord) -> bool {
    let head = std::fs::read(project.common_dir.as_path().join("HEAD"));
    match (project.state, head) {
        (ProjectState::Ok, Ok(head)) => {
            let head = String::from_utf8_lossy(&head);
            let head = head.trim_end_matches(['\r', '\n']);
            match head.strip_prefix("ref: ") {
                // A reftable repository keeps this placeholder here whatever it is on.
                Some("refs/heads/.invalid") => true,
                Some(name) => name.strip_prefix("refs/heads/") == main.branch.as_deref(),
                None => main.branch.is_none() && main.head.as_deref() == Some(head),
            }
        }
        // The folder went, or came back.
        (ProjectState::Ok, Err(_)) => false,
        (ProjectState::Missing, head) => head.is_err(),
        // Another repository at the path and the like wait for a `worktree.list`.
        _ => true,
    }
}

pub(super) fn reconcile(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &mut ProjectRecord,
    startup: bool,
) -> Result<Vec<PorcelainWorktree>, Error> {
    reconcile_with_listing(context, turn, project, startup, ListMode::Maintenance)
}

fn reconcile_with_listing(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &mut ProjectRecord,
    startup: bool,
    mode: ListMode,
) -> Result<Vec<PorcelainWorktree>, Error> {
    let original_ids = (project.file_id.clone(), project.common_dir_file_id.clone());
    let listed = read_for_project(context, turn, project, true)?;
    let settled = super::recovery::reconcile_operations(context, turn, project, &listed, startup)?;
    let use_pointers = mode == ListMode::Request
        && original_ids.0 == project.file_id
        && original_ids.1 == project.common_dir_file_id;
    reconcile_rows(context, project, &listed, &settled, use_pointers)?;
    // The folders are listed all the same when this look fails.
    let _ = super::forget_gone(context, project);
    Ok(listed)
}

pub(super) fn read_for_project(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    project: &mut ProjectRecord,
    reverify: bool,
) -> Result<Vec<PorcelainWorktree>, Error> {
    let identity = verify_identity(context, turn, project)?;
    if let RepositoryIdentity::ChangedFileIds {
        worktree,
        common_dir,
    } = &identity
        && (!reverify || !may_be_renumbered(context, project))
    {
        return Err(repository_mismatch(
            project,
            json!({"file_id": worktree, "common_dir_file_id": common_dir}),
        ));
    }

    let listed = read_git_worktrees(context.runner, project.canonical_path.as_path())?;
    if listed.first().is_some_and(|item| item.bare) {
        set_state(context, project, ProjectState::NotARepository)?;
        return Err(error(
            "not_a_repository",
            "Project repository is bare",
            json!({"reason": "bare"}),
        ));
    }
    if let RepositoryIdentity::ChangedFileIds {
        worktree,
        common_dir,
    } = identity
    {
        if !linked_admins_match(context, project, &listed)? {
            set_state(context, project, ProjectState::IdentityChanged)?;
            return Err(repository_mismatch(
                project,
                json!({
                    "file_id": worktree, "common_dir_file_id": common_dir,
                }),
            ));
        }
        project.file_id = worktree;
        project.common_dir_file_id = common_dir;
        project.state = ProjectState::Ok;
        put_project(context, project)?;
        context.runner.platform.trace.emit(
            "git",
            None,
            ade_platform::Stage::Core("identity_reverified"),
        );
    } else if reverify {
        set_state(context, project, ProjectState::Ok)?;
    }
    Ok(listed)
}

/// Whether a changed file id of the project may be stored at all. ADE deletes the demo project as a
/// whole, so there it has to be the same folder on a renumbered disk, with ADE's marker inside.
fn may_be_renumbered(context: &GitContext<'_>, project: &ProjectRecord) -> bool {
    let paths = context.runner.platform.paths.as_ref();
    project.origin != crate::wire::projects::ProjectOrigin::Sandbox
        || crate::projects::sandbox::verify_registration(paths, project).is_ok()
}

/// Whether every linked worktree of Git's list is the one its row records. In a folder that is gone,
/// or has lost its `.git` file, Git cannot say so, and its own record in the common directory
/// answers instead: one task folder deleted by hand must not close the whole project. A path without
/// a recorded directory was added since the last listing, or was gone when the project was added;
/// if it is there, it only has to belong to this repository.
fn linked_admins_match(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    listed: &[PorcelainWorktree],
) -> Result<bool, Error> {
    let rows = context
        .store()?
        .worktrees(&project.id)
        .map_err(store_error)?;
    let worktrees = project.common_dir.as_path().join("worktrees");
    for item in listed.iter().skip(1) {
        let (Some(path), _) = listed_path(context, item)? else {
            return Ok(false);
        };
        let recorded = rows
            .iter()
            .find(|row| row.canonical_path.as_ref() == Some(&path))
            .and_then(|row| Some((row, row.admin_dir.as_ref()?)));
        let gone = super::cleanup::git_file_is_gone(path.as_path());
        let current = || rev_path(context.runner, path.as_path(), "--git-dir").ok();
        let matches = match recorded {
            Some((row, recorded)) if gone => is_kept_at(project, row, recorded),
            Some((_, recorded)) => current().as_ref() == Some(recorded),
            None => {
                gone || current().is_some_and(|dir| dir.as_path().parent() == Some(&*worktrees))
            }
        };
        if !matches {
            return Ok(false);
        }
    }
    Ok(true)
}

fn set_state(
    context: &GitContext<'_>,
    row: &mut ProjectRecord,
    state: ProjectState,
) -> Result<(), Error> {
    if row.state != state {
        row.state = state;
        put_project(context, row)?;
    }
    Ok(())
}

fn put_project(context: &GitContext<'_>, row: &mut ProjectRecord) -> Result<(), Error> {
    let (trees, running, agent_mode, creation, terminal_history_lines) = {
        let mut store = context.store()?;
        let current = store
            .project(&row.id)
            .map_err(store_error)?
            .filter(|current| {
                current.removed_at.is_none()
                    && current.path == row.path
                    && current.common_dir == row.common_dir
                    && current.canonical_path == row.canonical_path
            })
            .ok_or_else(internal)?;
        row.updated_at = now();
        // `is_recorded_repository` compares the new directory's creation time with `seen_at`. When
        // only `.git` was restored, nothing else in the main row changes to renew it.
        let seen = if current.common_dir_file_id == row.common_dir_file_id {
            None
        } else {
            store
                .worktrees(&row.id)
                .map_err(store_error)?
                .into_iter()
                .find(|tree| tree.location == Location::Main)
                .map(|tree| WorktreeRecord {
                    seen_at: Some(row.updated_at),
                    ..tree
                })
        };
        let mut changes = vec![Change::PutProject(row)];
        changes.extend(seen.iter().map(Change::PutWorktree));
        store.apply(&changes).map_err(store_error)?;
        let trees = store.worktrees(&row.id).map_err(store_error)?;
        let terminals = store.terminals(Some(&row.id), false).map_err(store_error)?;
        let running = terminals
            .iter()
            .filter(|terminal| terminal.state == terminals::State::Running)
            .count() as u64;
        let (agent_mode, creation) =
            crate::projects::mode_and_creation(&store, &row.id).map_err(store_error)?;
        let terminal_history_lines = store.terminal_history(&row.id).map_err(store_error)?;
        (trees, running, agent_mode, creation, terminal_history_lines)
    };
    let possible_survivors = collect_holders(context, &trees)?
        .values()
        .filter(|holders| {
            holders
                .iter()
                .any(|holder| !matches!(holder, Holder::Terminal { .. }))
        })
        .count() as u64;
    (context.publish)(SubscriptionData::ProjectUpdated {
        project: Project {
            id: row.id.clone(),
            key: row.key.clone(),
            name: row.name.clone(),
            path: row.path.clone(),
            canonical_path: row.canonical_path.to_string(),
            common_dir: row.common_dir.to_string(),
            default_branch: row.default_branch.clone(),
            state: row.state,
            origin: Some(row.origin.public()),
            agent_mode,
            creation,
            terminal_history_lines,
            // The policy file is not in the store: `Service::mark_paused`.
            paused: None,
            sandbox: row.origin.sandbox(),
            summary: ProjectSummary {
                worktrees: WorktreeCounts {
                    total: trees.len() as u64,
                    sibling: trees
                        .iter()
                        .filter(|tree| tree.location == Location::Sibling)
                        .count() as u64,
                    external: trees
                        .iter()
                        .filter(|tree| tree.location == Location::External)
                        .count() as u64,
                    missing: trees
                        .iter()
                        .filter(|tree| tree.state == State::Missing)
                        .count() as u64,
                    possible_survivors,
                },
                terminals: TerminalCounts { running },
            },
            added_at: timestamp(row.added_at),
        },
    });
    Ok(())
}

fn repository_mismatch(project: &ProjectRecord, actual: serde_json::Value) -> Error {
    error(
        "repository_identity_mismatch",
        "Project repository identity changed",
        json!({
            "expected": {"path": project.canonical_path, "file_id": project.file_id,
                "common_dir": project.common_dir, "common_dir_file_id": project.common_dir_file_id},
            "actual": actual,
        }),
    )
}

fn platform_error_for_path() -> Error {
    error(
        "os_error",
        "Git path could not be inspected",
        json!({"platform_code": "io", "op": "git"}),
    )
}

pub(super) fn rev_path(
    runner: &GitRunner,
    cwd: &Path,
    field: &str,
) -> Result<CanonicalPath, Error> {
    let result = git(runner, cwd, &["rev-parse", "--path-format=absolute", field])?.checked()?;
    canonical_from_git(runner.platform.paths.as_ref(), &result)
}

fn canonical_from_git(paths: &dyn Paths, bytes: &[u8]) -> Result<CanonicalPath, Error> {
    let bytes = bytes
        .strip_suffix(b"\n")
        .ok_or_else(|| git_failure("Git returned an incomplete path"))?;
    let text = std::str::from_utf8(bytes).map_err(|_| {
        error(
            "path_unsupported",
            "Git path is not UTF-8",
            json!({"reason": "non_utf8"}),
        )
    })?;
    let path = Path::new(text);
    // Keep a literal trailing carriage return in a Unix path. Git can
    // terminate a Windows path with CRLF, where carriage returns are invalid.
    let path = if matches!(path.components().next(), Some(Component::Prefix(_))) {
        Path::new(text.strip_suffix('\r').unwrap_or(text))
    } else {
        path
    };
    paths.canonicalize(path).map_err(platform_error)
}

pub(crate) fn listed_path(
    context: &GitContext<'_>,
    item: &PorcelainWorktree,
) -> Result<(Option<CanonicalPath>, Option<PathIssue>), Error> {
    let Ok(text) = std::str::from_utf8(&item.path) else {
        return Ok((None, Some(PathIssue::NonUtf8)));
    };
    match context.runner.platform.paths.canonicalize(Path::new(text)) {
        Ok(path) => Ok((Some(path), None)),
        Err(PlatformError::PathTooLong { .. }) => Ok((None, Some(PathIssue::TooLong))),
        Err(PlatformError::UnsupportedPath {
            reason: ade_platform::PathRefusal::Unc,
        }) => Ok((None, Some(PathIssue::Unc))),
        Err(failure) => Err(platform_error(failure)),
    }
}

pub(super) fn find_listed<'a>(
    context: &GitContext<'_>,
    row: &WorktreeRecord,
    listed: &'a [PorcelainWorktree],
) -> Result<Option<&'a PorcelainWorktree>, Error> {
    for item in listed {
        let (canonical, _) = listed_path(context, item)?;
        if matches_path(
            row,
            canonical.as_ref(),
            &String::from_utf8_lossy(&item.path),
        ) {
            return Ok(Some(item));
        }
    }
    Ok(None)
}

fn matches_path(row: &WorktreeRecord, canonical: Option<&CanonicalPath>, display: &str) -> bool {
    match (&row.canonical_path, canonical) {
        (Some(left), Some(right)) => left == right,
        (None, None) => row.path == display,
        _ => false,
    }
}

pub(super) fn inspect_checkout(
    context: &GitContext<'_>,
    item: &PorcelainWorktree,
) -> Result<CheckoutIdentity, Error> {
    let (path, _) = listed_path(context, item)?;
    let path = path.ok_or_else(|| git_failure("Worktree has no supported path"))?;
    let file_id = context
        .runner
        .platform
        .paths
        .file_id(path.as_path())
        .map_err(platform_error)?;
    let admin_dir = rev_path(context.runner, path.as_path(), "--git-dir")?;
    Ok(CheckoutIdentity {
        path,
        file_id,
        admin_dir,
        branch: item.branch.clone(),
        head: item.head.clone(),
    })
}

/// Reuse the list's branch and HEAD for an ordinary recorded checkout with live, reciprocal
/// pointers. Changed or unusual layouts go through Git's checkout discovery.
fn inspect_listed_checkout(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    item: &PorcelainWorktree,
    path: &CanonicalPath,
    row: &WorktreeRecord,
    uid: u32,
    main: bool,
) -> Option<CheckoutIdentity> {
    if row.state != State::Ready
        || row.canonical_path.as_ref() != Some(path)
        || item.path.as_slice() != path.as_str().as_bytes()
        || item.locked.is_some()
        || row.locked.is_some()
        || main != (row.location == Location::Main)
    {
        return None;
    }

    let checkout = std::fs::symlink_metadata(path.as_path()).ok()?;
    if !checkout.is_dir() || metadata_uid(&checkout) != Some(uid) {
        return None;
    }
    let paths = context.runner.platform.paths.as_ref();
    let file_id = paths.file_id(path.as_path()).ok()?;
    if row.file_id.as_ref() != Some(&file_id) {
        return None;
    }
    let admin_dir = row.admin_dir.as_ref()?;
    let admin = admin_dir.as_path();
    let gitfile = path.as_path().join(".git");
    let admin_metadata = std::fs::symlink_metadata(admin).ok()?;
    if !admin_metadata.is_dir() || metadata_uid(&admin_metadata) != Some(uid) {
        return None;
    }
    if main {
        if path != &project.canonical_path
            || admin_dir != &project.common_dir
            || admin != gitfile.as_path()
            || file_id != project.file_id
        {
            return None;
        }
    } else {
        let worktrees = project.common_dir.as_path().join("worktrees");
        if admin.parent() != Some(worktrees.as_path())
            || paths.canonicalize(admin).ok().as_ref() != Some(admin_dir)
            || read_git_line(&gitfile, uid)?.strip_prefix("gitdir: ")? != admin_dir.as_str()
            || read_git_line(&admin.join("gitdir"), uid)? != gitfile.to_str()?
            || read_git_line(&admin.join("commondir"), uid)? != "../.."
        {
            return None;
        }
    }

    // Per-worktree Git configuration and unfamiliar HEAD formats need Git's own checks.
    if !std::fs::symlink_metadata(admin.join("config.worktree"))
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return None;
    }
    let head = read_git_line(&admin.join("HEAD"), uid)?;
    let same_head = if let Some(branch) = &item.branch {
        head.strip_prefix("ref: refs/heads/") == Some(branch.as_str())
    } else {
        item.head.as_deref() == Some(head.as_str())
            && matches!(head.len(), 40 | 64)
            && head.bytes().all(|byte| byte.is_ascii_hexdigit())
    };
    (same_head && (main || written_before_seen(row, admin))).then(|| CheckoutIdentity {
        path: path.clone(),
        file_id,
        admin_dir: admin_dir.clone(),
        branch: item.branch.clone(),
        head: item.head.clone(),
    })
}

fn read_git_line(path: &Path, uid: u32) -> Option<String> {
    const MAX_BYTES: u64 = 4096;
    let file = ade_platform::open_regular_nofollow(path).ok()?;
    if metadata_uid(&file.metadata().ok()?) != Some(uid) {
        return None;
    }
    let mut line = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut line).ok()?;
    if line.len() as u64 > MAX_BYTES || !line.ends_with('\n') {
        return None;
    }
    line.pop();
    (!line.contains(['\n', '\r', '\0'])).then_some(line)
}

/// When `git worktree add` made this administrative directory. Git writes `commondir` there once
/// and removes it with the worktree; `move`, `repair`, `lock` and a change of branch leave it
/// alone, and a copy that keeps modification times keeps this one. None when it cannot be read.
fn admin_written(admin_dir: &Path) -> Option<Millis> {
    millis(std::fs::metadata(admin_dir.join("commondir")).and_then(|file| file.modified()))
}

fn millis(time: std::io::Result<std::time::SystemTime>) -> Option<Millis> {
    let since = time.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// Whether a common directory with the project's recorded file id is the project's own (§4.3).
/// Linux can give a freed inode to the next directory, so it must also have been made no later
/// than the project last saw its own. Git makes this directory once, while ordinary work rewrites
/// every file it keeps there. A restored copy is made later, but it has another file id, and
/// reconciliation renews the main row's `seen_at` in the write that stores it. A creation time that
/// cannot be read proves nothing.
pub(crate) fn is_recorded_repository(
    project: &ProjectRecord,
    rows: &[WorktreeRecord],
    common_dir: &Path,
) -> bool {
    let seen = rows
        .iter()
        .filter(|row| row.location == Location::Main)
        .filter_map(|row| row.seen_at)
        .fold(project.added_at, Millis::max);
    made(common_dir).is_some_and(|made| made <= seen)
}

fn made(dir: &Path) -> Option<Millis> {
    millis(std::fs::metadata(dir).and_then(|dir| dir.created()))
}

/// When a folder was made. A restart leaves it alone, and so does the deletion of what is inside.
/// None where the file system keeps no such time; some then say 1970.
pub(super) fn folder_made(folder: &Path) -> Option<String> {
    made(folder).filter(|made| *made > 0).map(timestamp)
}

/// The time to store with a checkout just inspected. A network folder stamps files by its server's
/// clock, which can run ahead of ours, so the time is never before Git's own record.
pub(super) fn seen_now(admin_dir: Option<&CanonicalPath>) -> Millis {
    let at = now();
    admin_dir
        .and_then(|admin_dir| admin_written(admin_dir.as_path()))
        .map_or(at, |written| written.max(at))
}

/// Whether a linked checkout is the one this row records (§4.1): Git keeps it under the recorded
/// administrative name, and that record already existed when the row last saw the checkout. A
/// worktree removed and added again outside ADE can repeat the path, the administrative directory,
/// the branch and, on Linux, the file id, but Git writes its record anew. Whatever cannot be read
/// proves nothing.
pub(super) fn is_recorded(row: &WorktreeRecord, checkout: &CheckoutIdentity) -> bool {
    let same_name = match &row.admin_dir {
        // The name alone: the directory above it moves with the project's folder.
        Some(recorded) => {
            recorded.as_path().file_name() == checkout.admin_dir.as_path().file_name()
        }
        // First listed while its folder was away, on a disk that was not mounted for example.
        None => row.canonical_path.as_ref() == Some(&checkout.path),
    };
    same_name && written_before_seen(row, checkout.admin_dir.as_path())
}

fn written_before_seen(row: &WorktreeRecord, admin_dir: &Path) -> bool {
    // A failed creation stored by an earlier version has an identity but no `seen_at`.
    let seen = row.seen_at.unwrap_or(row.updated_at);
    admin_written(admin_dir).is_some_and(|written| written <= seen)
}

/// Whether Git still keeps the recorded worktree at some path, read without its checkout.
fn git_keeps(project: &ProjectRecord, row: &WorktreeRecord) -> bool {
    kept_record(project, row).is_some()
}

/// Git's own record of the row's worktree, proven without its checkout as `is_recorded` does.
pub(super) fn kept_record(project: &ProjectRecord, row: &WorktreeRecord) -> Option<PathBuf> {
    let name = row.admin_dir.as_ref()?.as_path().file_name()?;
    let admin_dir = project.common_dir.as_path().join("worktrees").join(name);
    written_before_seen(row, &admin_dir).then_some(admin_dir)
}

/// Whether this is Git's record of the row's worktree in this very project, by its whole path. A
/// second copy of the repository keeps a worktree under the same name.
pub(super) fn is_kept_at(
    project: &ProjectRecord,
    row: &WorktreeRecord,
    admin_dir: &CanonicalPath,
) -> bool {
    kept_record(project, row).is_some_and(|record| record == admin_dir.as_path())
}

/// The location of a listed path and, for a sibling, its folder under the project's worktrees.
fn place(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    canonical_path: Option<&CanonicalPath>,
    main: bool,
) -> (Location, Option<String>) {
    let paths = context.runner.platform.paths.as_ref();
    let sibling = context
        .projects_root
        .as_path()
        .join(".worktrees")
        .join(&project.key);
    let sibling = paths
        .canonicalize(&sibling)
        .ok()
        .filter(|root| paths.is_within(context.projects_root, root));
    if main {
        (Location::Main, None)
    } else if let Some((root, path)) = sibling.as_ref().zip(canonical_path)
        && paths.is_within(root, path)
        && root != path
    {
        let task = path
            .as_path()
            .strip_prefix(root.as_path())
            .ok()
            .and_then(|relative| relative.components().next())
            .map(|component| component.as_os_str().to_string_lossy().into_owned());
        (Location::Sibling, task)
    } else {
        (Location::External, None)
    }
}

pub(super) fn discovered(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    item: &PorcelainWorktree,
    main: bool,
) -> Result<WorktreeRecord, Error> {
    let (canonical_path, _) = listed_path(context, item)?;
    let checkout = if canonical_path.is_some() && item.prunable.is_none() {
        Some(inspect_checkout(context, item)?)
    } else {
        None
    };
    new_row(context, project, item, main, checkout)
}

fn new_row(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    item: &PorcelainWorktree,
    main: bool,
    checkout: Option<CheckoutIdentity>,
) -> Result<WorktreeRecord, Error> {
    let (canonical_path, path_issue) = listed_path(context, item)?;
    let (location, task) = place(context, project, canonical_path.as_ref(), main);
    let seen_at = seen_now(checkout.as_ref().map(|identity| &identity.admin_dir));
    let at = now();
    Ok(WorktreeRecord {
        id: Uuid::now_v7().to_string(),
        project_id: project.id.clone(),
        path: String::from_utf8_lossy(&item.path).into_owned(),
        canonical_path,
        file_id: checkout.as_ref().map(|identity| identity.file_id.clone()),
        admin_dir: checkout.map(|identity| identity.admin_dir),
        location,
        origin: Origin::Discovered,
        task,
        branch: item.branch.clone(),
        head: item.head.clone(),
        base_commit: None,
        state: if item.prunable.is_some() {
            State::Missing
        } else {
            State::Ready
        },
        prior_state: None,
        locked: item.locked.clone(),
        prunable_reason: item.prunable.clone(),
        path_issue,
        failure: None,
        created_op: None,
        created_at: at,
        updated_at: at,
        seen_at: Some(seen_at),
    })
}

/// One worktree of Git's list and the row reconciliation gives it.
struct Entry<'a> {
    item: &'a PorcelainWorktree,
    main: bool,
    canonical: Option<CanonicalPath>,
    /// Read only where the row's identity is to be judged.
    checkout: Option<CheckoutIdentity>,
    row: Option<WorktreeRecord>,
}

impl Entry<'_> {
    /// Git lists the row's worktree at another path than the row has.
    fn moved(&self) -> bool {
        self.row
            .as_ref()
            .is_some_and(|row| row.canonical_path != self.canonical)
    }
}

fn reconcile_rows(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    listed: &[PorcelainWorktree],
    settled: &BTreeSet<String>,
    use_pointers: bool,
) -> Result<(), Error> {
    let uid = use_pointers
        .then(|| context.runner.checkout_discovery_uid())
        .flatten()
        .filter(|_| {
            context
                .runner
                .platform
                .paths
                .file_id(project.common_dir.as_path())
                .is_ok_and(|id| id == project.common_dir_file_id)
        });
    let rows = context
        .store()?
        .worktrees(&project.id)
        .map_err(store_error)?;
    let holders = collect_holders(context, &rows)?;
    let frozen = |row: &WorktreeRecord| {
        matches!(row.state, State::Creating | State::Removing)
            || holders.get(&row.id).is_some_and(|holders| {
                holders
                    .iter()
                    .any(|holder| matches!(holder, Holder::PossibleGitSurvivors { .. }))
            })
    };
    let settled_state =
        |row: &WorktreeRecord| !frozen(row) && matches!(row.state, State::Ready | State::Missing);
    let mut remaining = rows;
    let mut replaced = Vec::new();
    let mut unread = None;
    let mut entries = Vec::with_capacity(listed.len());
    for (index, item) in listed.iter().enumerate() {
        let main = index == 0;
        let (canonical, _) = listed_path(context, item)?;
        let display = String::from_utf8_lossy(&item.path);
        let mut row = remaining
            .iter()
            .position(|row| matches_path(row, canonical.as_ref(), &display))
            .or_else(|| {
                // `verify_identity` has judged the main checkout, so its row follows a project
                // whose folder was moved and registered again.
                remaining
                    .iter()
                    .position(|row| main && row.location == Location::Main && settled_state(row))
            })
            .map(|position| remaining.remove(position));
        let checkout = if canonical.is_some()
            && item.prunable.is_none()
            && row.as_ref().is_none_or(settled_state)
        {
            let from_list = uid
                .zip(canonical.as_ref())
                .zip(row.as_ref().filter(|row| !settled.contains(&row.id)))
                .and_then(|((uid, path), row)| {
                    inspect_listed_checkout(context, project, item, path, row, uid, main)
                });
            match from_list {
                Some(checkout) => Some(checkout),
                None => match inspect_checkout(context, item) {
                    Ok(checkout) => {
                        if !main && row.as_ref().is_some_and(|row| !is_recorded(row, &checkout)) {
                            replaced.extend(row.take());
                        }
                        Some(checkout)
                    }
                    // A locked worktree on a disk that is away, for example: Git does not call it
                    // prunable. The other worktrees are still reconciled before this is returned.
                    Err(failure) => {
                        unread.get_or_insert(failure);
                        remaining.extend(row);
                        continue;
                    }
                },
            }
        } else {
            None
        };
        entries.push(Entry {
            item,
            main,
            canonical,
            checkout,
            row,
        });
    }
    // `git worktree move`, or a folder moved by hand and repaired: Git lists the recorded
    // checkout at another path.
    for entry in entries.iter_mut().filter(|entry| !entry.main) {
        if entry.row.is_none()
            && let Some(checkout) = &entry.checkout
        {
            entry.row = [&mut replaced, &mut remaining]
                .into_iter()
                .find_map(|rows| {
                    let position = rows.iter().position(|row| {
                        row.location != Location::Main
                            && settled_state(row)
                            && is_recorded(row, checkout)
                    })?;
                    Some(rows.remove(position))
                });
        }
    }
    if unread.is_some() {
        // A row whose worktree Git still keeps may belong to the checkout that was not read. It
        // stays where it is, and so does every row that would have to take its path.
        let (kept, gone): (Vec<_>, Vec<_>) = replaced
            .into_iter()
            .partition(|row| git_keeps(project, row));
        replaced = gone;
        let mut held: Vec<_> = kept
            .into_iter()
            .filter_map(|row| row.canonical_path)
            .collect();
        while let Some(path) = held.pop() {
            entries.retain(|entry| {
                let free = entry.canonical.as_ref() != Some(&path);
                if !free && let Some(row) = &entry.row {
                    held.extend(row.canonical_path.clone());
                }
                free
            });
        }
    }

    // Replaced and moved rows change in one transaction: a replacement never leaves its path
    // without a row, and a project's canonical paths are unique, while one worktree can take
    // another's.
    let (placed, unmoved): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| {
        entry.moved()
            || replaced
                .iter()
                .any(|row| row.canonical_path == entry.canonical)
    });
    let mut parked = Vec::new();
    let mut rows = Vec::with_capacity(placed.len());
    for mut entry in placed {
        let moved = entry.moved();
        if let Some(row) = entry.row.as_mut().filter(|_| moved) {
            parked.push(WorktreeRecord {
                canonical_path: None,
                ..row.clone()
            });
            row.path = String::from_utf8_lossy(&entry.item.path).into_owned();
            row.canonical_path.clone_from(&entry.canonical);
            (row.location, row.task) =
                place(context, project, entry.canonical.as_ref(), entry.main);
        }
        rows.push(match entry.row {
            Some(row) => (
                refreshed(context, project, row, entry.item, entry.checkout, settled),
                false,
            ),
            None => {
                let row = new_row(context, project, entry.item, entry.main, entry.checkout)?;
                (row, true)
            }
        });
    }
    if !rows.is_empty() || !replaced.is_empty() {
        apply_rows(context, &replaced, &parked, &rows)?;
    }
    for (row, _) in rows.iter().filter(|(row, _)| row.state == State::Ready) {
        super::recovery::retry_unlock(context, project, row)?;
    }

    for entry in unmoved {
        let Some(row) = entry.row else {
            let tree = new_row(context, project, entry.item, entry.main, entry.checkout)?;
            apply_rows(context, &[], &[], &[(tree, true)])?;
            continue;
        };
        if frozen(&row) {
            continue;
        }
        let row = refreshed_if_changed(context, project, row, entry.item, entry.checkout, settled)?;
        if row.state == State::Ready {
            super::recovery::retry_unlock(context, project, &row)?;
        }
    }
    // An unlisted row's worktree can be the one that was not read.
    if let Some(failure) = unread {
        return Err(failure);
    }
    for row in remaining.iter().filter(|row| !frozen(row)) {
        context
            .store()?
            .apply(&[Change::RemoveWorktree(&row.id)])
            .map_err(store_error)?;
        publish_removed(context, row);
    }
    Ok(())
}

/// Store and publish the row where Git's list or its checkout changed it.
fn refreshed_if_changed(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    row: WorktreeRecord,
    item: &PorcelainWorktree,
    checkout: Option<CheckoutIdentity>,
    settled: &BTreeSet<String>,
) -> Result<WorktreeRecord, Error> {
    let next = refreshed(context, project, row.clone(), item, checkout, settled);
    let unchanged = WorktreeRecord {
        updated_at: row.updated_at,
        seen_at: row.seen_at,
        ..next.clone()
    };
    if unchanged == row {
        return Ok(row);
    }
    apply_rows(context, &[], &[], &[(next.clone(), false)])?;
    Ok(next)
}

/// The row as Git's list and its checkout show it now.
fn refreshed(
    context: &GitContext<'_>,
    project: &ProjectRecord,
    mut row: WorktreeRecord,
    item: &PorcelainWorktree,
    checkout: Option<CheckoutIdentity>,
    settled: &BTreeSet<String>,
) -> WorktreeRecord {
    if item.prunable.is_some() {
        // Git says this of a folder without its `.git` file too. What a cut-off removal left stays
        // a failure, or nobody would finish it (§4.4.6).
        if super::cleanup::is_left_over(context, project, &row) {
            return row;
        }
        row.state = State::Missing;
        row.prunable_reason.clone_from(&item.prunable);
        row.failure = None;
    } else if matches!(row.state, State::Ready | State::Missing) {
        if let Some(checkout) = checkout {
            if row
                .file_id
                .as_ref()
                .is_some_and(|file_id| *file_id != checkout.file_id)
            {
                context.runner.platform.trace.emit(
                    "git",
                    None,
                    ade_platform::Stage::Core("identity_reverified"),
                );
            }
            row.file_id = Some(checkout.file_id);
            row.admin_dir = Some(checkout.admin_dir);
        }
        row.state = State::Ready;
        row.prunable_reason = None;
        row.head.clone_from(&item.head);
        row.branch.clone_from(&item.branch);
        // Step settlement can unlock a checkout after the one Git list
        // read for this reconciliation.
        if !(settled.contains(&row.id)
            && row.locked.is_none()
            && owns_creation_lock(&row, item.locked.as_ref()))
        {
            row.locked.clone_from(&item.locked);
        }
    }
    row.updated_at = now();
    // A folder that is away was not seen: it may be another worktree by now.
    if item.prunable.is_none() {
        row.seen_at = Some(seen_now(row.admin_dir.as_ref()));
    }
    row
}

/// Commit removed rows, parked rows (their paths freed for others) and stored rows together, then
/// publish. A stored row's flag says whether it is new.
fn apply_rows(
    context: &GitContext<'_>,
    removed: &[WorktreeRecord],
    parked: &[WorktreeRecord],
    rows: &[(WorktreeRecord, bool)],
) -> Result<(), Error> {
    let changes: Vec<_> = removed
        .iter()
        .map(|row| Change::RemoveWorktree(&row.id))
        .chain(parked.iter().map(Change::PutWorktree))
        .chain(rows.iter().map(|(row, _)| Change::PutWorktree(row)))
        .collect();
    {
        let mut store = context.store()?;
        let since = store.task_max_event().map_err(store_error)?;
        store.apply(&changes).map_err(store_error)?;
        crate::tasks::publish_events(&store, since, context.publish);
    }
    for row in removed {
        publish_removed(context, row);
    }
    for (row, added) in rows {
        publish_worktree(context, Change::PutWorktree(row), *added);
    }
    Ok(())
}

pub(super) fn view(
    row: &WorktreeRecord,
    holders: Vec<Holder>,
    pinned_at: Option<Millis>,
) -> Worktree {
    Worktree {
        id: row.id.clone(),
        project_id: row.project_id.clone(),
        path: row.path.clone(),
        canonical_path: row.canonical_path.as_ref().map(ToString::to_string),
        location: row.location,
        origin: row.origin,
        task: row.task.clone(),
        branch: row.branch.clone(),
        head: row.head.clone(),
        base_commit: row.base_commit.clone(),
        state: row.state,
        locked: row.locked.clone(),
        prunable: row.prunable_reason.clone(),
        path_issue: row.path_issue,
        failure: row.failure.clone(),
        holders,
        status: None,
        pinned_at: Some(pinned_at.map(timestamp)),
        created_at: timestamp(row.created_at),
        updated_at: timestamp(row.updated_at),
    }
}

impl GitRunner {
    /// Read the layout through the same supervised Git as registration. Do not let a
    /// login shell's GIT_DIR or GIT_WORK_TREE select a different repository.
    pub fn sandbox_branch(
        &self,
        project: &Path,
        checkout: &Path,
        common: &Path,
        admin: &Path,
    ) -> Result<String, Error> {
        let _isolated = super::runner::IsolatedReads::enter();
        let invalid = || git_failure("The sandbox needs a linked worktree on a local branch");
        if admin.parent() != Some(common.join("worktrees").as_path())
            || rev_path(self, project, "--show-toplevel")?.as_path() != project
            || rev_path(self, project, "--git-common-dir")?.as_path() != common
            || rev_path(self, checkout, "--show-toplevel")?.as_path() != checkout
            || rev_path(self, checkout, "--git-common-dir")?.as_path() != common
            || rev_path(self, checkout, "--git-dir")?.as_path() != admin
            || common.join("reftable").exists()
        {
            return Err(invalid());
        }
        let head = git(
            self,
            checkout,
            &["symbolic-ref", "--quiet", "--no-recurse", "HEAD"],
        )?
        .checked()?;
        let branch = std::str::from_utf8(&head)
            .ok()
            .and_then(|s| s.strip_suffix('\n'))
            .and_then(|s| s.strip_prefix("refs/heads/"))
            .filter(|s| {
                !s.is_empty()
                    && Path::new(s)
                        .components()
                        .all(|c| matches!(c, Component::Normal(_)))
            })
            .ok_or_else(invalid)?;
        git(self, checkout, &["rev-parse", "--verify", "HEAD^{commit}"])?.checked()?;
        Ok(branch.to_owned())
    }
}
