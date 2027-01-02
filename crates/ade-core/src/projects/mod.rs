//! The projects registry (core IPC §4.3). The dispatcher validates and
//! authorizes the requests and their receipts before calling these handlers.

pub(crate) mod create;
mod receipt;
mod repository;
pub(crate) mod sandbox;

use std::collections::BTreeMap;
use std::sync::Mutex;

use ade_platform::Paths;
use chrono::{SecondsFormat, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::git::{self, GitContext, RepositoryTurn};
use crate::store::{
    Change, Millis, OperationRequest, ProjectRecord, Store, StoreError, WorktreeRecord,
};
use crate::wire::JsonObject;
use crate::wire::common::Error;
use crate::wire::events::SubscriptionData;
use crate::wire::projects::{
    ListResult, Project, ProjectOrigin, ProjectState, ProjectSummary, RegisterArgs,
    RegisterOutcome, RegisterResult, RemoveArgs, RemoveResult, TerminalCounts, WorktreeCounts,
};
use crate::wire::requests::EmptyArgs;
use crate::wire::terminals;
use crate::wire::worktrees::{Holder, Location, State};

pub(crate) use self::create::mode_and_creation;
use self::receipt::{commit, replay};
use self::repository::{Repository, default_branch};

/// Handle `project.list` using the registry, without entering a repository queue.
pub fn list(context: &GitContext<'_>, _args: EmptyArgs) -> Result<ListResult, Error> {
    let snapshots = {
        let store = context.store.lock().map_err(|_| poisoned_store())?;
        store
            .projects(false)
            .map_err(store_error)?
            .into_iter()
            .map(|project| snapshot(&store, project))
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut projects = Vec::with_capacity(snapshots.len());
    for snapshot in snapshots {
        projects.push(with_holders(context, snapshot)?);
    }
    Ok(ListResult {
        root: context.projects_root.as_str().to_owned(),
        projects,
        creations: None,
    })
}

/// `project.list` on a connection without feature `create_project`: no creation is shown.
pub fn list_without_creations(
    context: &GitContext<'_>,
    args: EmptyArgs,
) -> Result<ListResult, Error> {
    let mut result = list(context, args)?;
    for project in &mut result.projects {
        project.creation = None;
    }
    Ok(result)
}

/// `project.list` on a connection with feature `create_project`: the creations that are not done
/// or dismissed (projects.md 2.6).
pub fn list_with_creations(context: &GitContext<'_>, args: EmptyArgs) -> Result<ListResult, Error> {
    let mut result = list(context, args)?;
    let store = context.store.lock().map_err(|_| poisoned_store())?;
    result.creations = Some(
        store
            .open_creations()
            .map_err(store_error)?
            .iter()
            .map(create::creation_view)
            .collect(),
    );
    Ok(result)
}

/// Handle `project.register` with the dispatcher's authorized operation identity.
pub fn register(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    request: &OperationRequest,
    args: RegisterArgs,
) -> Result<RegisterResult, Error> {
    register_as(context, paths, request, args, None, None, false)
}

/// The same over a connection that knows the steps: a project that is new here starts with `usual`
/// (strictness.md 3).
pub(crate) fn register_with_step(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    request: &OperationRequest,
    args: RegisterArgs,
) -> Result<RegisterResult, Error> {
    register_as(context, paths, request, args, None, None, true)
}

/// The registration step of a creation: the same checks and the same transaction as
/// `project.register`, with the project's mode and the creation's journal written in it
/// (projects.md 5, 7.1).
pub(crate) fn register_for_creation(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    request: &OperationRequest,
    args: RegisterArgs,
    binding: &create::CreationBinding,
) -> Result<RegisterResult, Error> {
    register_as(context, paths, request, args, None, Some(binding), false)
}

fn register_as(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    request: &OperationRequest,
    args: RegisterArgs,
    sandbox_id: Option<&str>,
    creation: Option<&create::CreationBinding>,
    step: bool,
) -> Result<RegisterResult, Error> {
    {
        let store = lock(context.store)?;
        if let Some(result) = replay(&store, request)? {
            return Ok(result);
        }
    }
    let repository = Repository::discover(context, paths, &args.path)?;
    let turn = context.queue.enter(&repository.common_dir)?;
    let (mut project, outcome) = {
        let store = lock(context.store)?;
        if let Some(result) = replay(&store, request)? {
            return Ok(result);
        }
        registration(
            &store,
            paths,
            &repository,
            &args,
            Utc::now().timestamp_millis(),
        )?
    };
    if let Some(id) = sandbox_id {
        if outcome != RegisterOutcome::Registered {
            return Err(sandbox::identity_changed());
        }
        project.id = id.into();
        project.origin = ProjectOrigin::Sandbox;
    }
    project.default_branch = default_branch(context.runner, project.canonical_path.as_path())?;
    let holders = match outcome {
        RegisterOutcome::Registered => BTreeMap::new(),
        RegisterOutcome::Restored | RegisterOutcome::Relocated => {
            git::project_holders(context, &project.id)?
        }
    };
    if let Some(binding) = creation {
        binding.verify(context, &repository, outcome, &project.id)?;
    }
    repository.recheck(context, paths, &args.path)?;
    if sandbox_id.is_some() {
        sandbox::verify_registration(paths, &project)?;
    }
    let committed = {
        let mut store = lock(context.store)?;
        if let Some(result) = replay(&store, request)? {
            return Ok(result);
        }
        // Another repository's turn can commit a competing key while Git runs.
        let (current, current_outcome) =
            registration(&store, paths, &repository, &args, project.updated_at)?;
        if current_outcome != outcome
            || (outcome != RegisterOutcome::Registered && current.id != project.id)
        {
            return Err(error(
                "conflict",
                "The project registry changed during registration",
                json!({"state": "registry_changed"}),
            ));
        }
        let (mut wire_project, worktrees) = snapshot(&store, project.clone())?;
        wire_project.summary.worktrees.possible_survivors = count_survivors(&worktrees, &holders);
        // A restored project keeps its place in the policy.
        wire_project.paused = crate::pick::paused_projects(&paths.dirs().config)
            .contains(&wire_project.id)
            .then_some(true);
        let result = RegisterResult {
            project: wire_project,
            outcome,
        };
        // The creation's row is read again here, under the store lock that commits the
        // registration, so a cancel that committed first is seen (projects.md 7.4).
        let registered = creation
            .map(|binding| binding.registered(&store, &project.id, project.updated_at))
            .transpose()?;
        let usual = crate::strictness::usual(project.updated_at);
        let mut changes = vec![Change::PutProject(&project)];
        if let Some(binding) = creation {
            changes.push(Change::SetAgentMode {
                project: &project.id,
                mode: binding.mode,
            });
        }
        if let Some(record) = &registered {
            // A restored or a relocated project keeps the accounts it had.
            if outcome == RegisterOutcome::Registered {
                changes.push(Change::SnapshotAccountPlan(&project.id));
            }
            changes.push(Change::PutCreation(record));
        }
        let step = step || registered.as_ref().is_some_and(|record| record.steps.usual);
        if step && outcome == RegisterOutcome::Registered {
            changes.push(Change::SetStrictness {
                project: &project.id,
                branch: None,
                strictness: Some(&usual),
            });
        }
        commit(&mut store, request, &project.id, result, &changes)?
    };
    if let Some(operation) = committed.updated {
        if let Ok(result) = &committed.result
            && let Err(error) = publish_registration(context, &turn, result)
        {
            // The receipt is already durable. A later reconciliation can
            // refresh the registry when Git is accessible again.
            eprintln!(
                "Project {} reconciliation after registration: {}",
                result.project.id, error.code
            );
        }
        (context.publish)(SubscriptionData::OperationUpdated { operation });
    }
    committed.result
}

fn publish_registration(
    context: &GitContext<'_>,
    turn: &RepositoryTurn<'_>,
    result: &RegisterResult,
) -> Result<(), Error> {
    let event = match result.outcome {
        RegisterOutcome::Registered => SubscriptionData::ProjectAdded {
            project: result.project.clone(),
        },
        RegisterOutcome::Restored | RegisterOutcome::Relocated => {
            SubscriptionData::ProjectUpdated {
                project: result.project.clone(),
            }
        }
    };
    (context.publish)(event);
    git::reconcile_project(context, turn, &result.project.id)?;
    let snapshot = {
        let store = lock(context.store)?;
        snapshot(&store, live_project(&store, &result.project.id)?)?
    };
    let project = with_holders(context, snapshot)?;
    if project.summary != result.project.summary {
        (context.publish)(SubscriptionData::ProjectUpdated { project });
    }
    Ok(())
}

/// The project as `project.list` shows it. A worktree operation compares its
/// summary before and after a change and publishes `project.updated` when the
/// counts differ (§7.1).
pub(crate) fn current(context: &GitContext<'_>, project_id: &str) -> Result<Project, Error> {
    let snapshot = {
        let store = lock(context.store)?;
        snapshot(&store, live_project(&store, project_id)?)?
    };
    with_holders(context, snapshot)
}

/// Handle `project.remove`. The repository turn serializes the holder check
/// with terminal reservations. All changes are to registry rows.
pub fn remove(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: RemoveArgs,
) -> Result<RemoveResult, Error> {
    remove_with(
        context,
        request,
        args,
        None::<fn(&ProjectRecord) -> Result<(), Error>>,
    )
}

fn remove_with(
    context: &GitContext<'_>,
    request: &OperationRequest,
    args: RemoveArgs,
    sandbox: Option<impl FnOnce(&ProjectRecord) -> Result<(), Error>>,
) -> Result<RemoveResult, Error> {
    let project_id = args.project_id;
    let common_dir = {
        let store = lock(context.store)?;
        if let Some(result) = replay(&store, request)? {
            return Ok(result);
        }
        live_project(&store, &project_id)?.common_dir
    };
    let _turn = context.queue.enter(&common_dir)?;
    let (committed, closed, roles, unfinished) = {
        let mut store = lock(context.store)?;
        if let Some(result) = replay(&store, request)? {
            return Ok(result);
        }
        let mut project = live_project(&store, &project_id)?;
        if (project.origin == ProjectOrigin::Sandbox) != sandbox.is_some() {
            return Err(error(
                "unsupported",
                "Use the sandbox removal operation for a sandbox project",
                json!({"what": "sandbox_remove"}),
            ));
        }
        if project.common_dir != common_dir {
            return Err(error(
                "conflict",
                "The project moved while removal waited for its turn",
                json!({"state": "relocated"}),
            ));
        }
        let mut terminals = store
            .terminals(Some(&project_id), false)
            .map_err(store_error)?;
        let handovers = store.handover_terminals().map_err(store_error)?;
        let live: Vec<_> = terminals
            .iter()
            .filter(|row| {
                matches!(
                    row.state,
                    terminals::State::Starting | terminals::State::Running
                ) || handovers.contains(&row.id)
            })
            .map(|row| &row.id)
            .collect();
        if !live.is_empty() {
            return Err(error(
                "project_has_live_terminals",
                "Close the project's live terminals before removing it",
                json!({"terminal_ids": live}),
            ));
        }
        if let Some(remove) = sandbox {
            for terminal in store
                .terminals(Some(&project_id), true)
                .map_err(store_error)?
            {
                let sandbox_role = store.role_id(&terminal.id).map_err(store_error)?.is_some();
                if (!sandbox_role || terminal.state == terminals::State::Lost)
                    && store
                        .generations(Some(&terminal.id))
                        .map_err(store_error)?
                        .iter()
                        .any(|generation| generation.survivors == terminals::Survivors::Possible)
                {
                    return Err(error(
                        "project_has_live_terminals",
                        "The sandbox still has a terminal with possible survivors",
                        json!({"terminal_ids": [terminal.id]}),
                    ));
                }
            }
            remove(&project)?;
        }
        let now = Utc::now().timestamp_millis();
        project.removed_at = Some(now);
        project.updated_at = now;
        for terminal in &mut terminals {
            terminal.state = terminals::State::Closed;
            terminal.updated_at = now;
            terminal.closed_at = Some(now);
        }
        // An unfinished creation of this project fails here, in the same transaction, with
        // `removed: true` (core IPC 15.5); one that is being cancelled is that cancel's own undo.
        let mut unfinished = store
            .creation_of_project(&project_id)
            .map_err(store_error)?
            .filter(|record| {
                matches!(
                    record.state,
                    crate::wire::projects::CreationState::Running
                        | crate::wire::projects::CreationState::Failed
                )
            });
        if let Some(record) = &mut unfinished {
            let step = create::current_step(record);
            let mut failure = error(
                "conflict",
                "The project was removed before its creation finished",
                json!({
                    "creation_id": record.id,
                    "step": create::step_text(step),
                    "removed": true,
                }),
            );
            failure.admitted = true;
            record.state = crate::wire::projects::CreationState::Failed;
            record.updated_at = now;
            record.failure = Some(crate::wire::projects::CreationFailure {
                step,
                error: failure,
                next: Vec::new(),
            });
        }
        let mut changes = vec![Change::PutProject(&project)];
        changes.extend(unfinished.iter().map(Change::PutCreation));
        changes.extend(terminals.iter().map(Change::PutTerminal));
        let roles = store.live_role_ids(&project_id).map_err(store_error)?;
        changes.push(Change::RemoveProjectRoles {
            project_id: &project_id,
            at: now,
        });
        let since = store.task_max_event().map_err(store_error)?;
        let committed = commit(
            &mut store,
            request,
            &project_id,
            RemoveResult {
                project_id: project_id.clone(),
            },
            &changes,
        )?;
        if committed.updated.is_some() && committed.result.is_ok() {
            crate::tasks::publish_events(&store, since, context.publish);
            for role in &roles {
                crate::handover::remove_role_packs(&mut store, role);
            }
        }
        (committed, terminals, roles, unfinished)
    };
    if let Some(operation) = committed.updated {
        if committed.result.is_ok() {
            for terminal in closed {
                (context.publish)(SubscriptionData::TerminalRemoved {
                    terminal_id: terminal.id,
                });
            }
            for role_id in roles {
                (context.publish)(SubscriptionData::RoleRemoved {
                    role_id,
                    project_id: project_id.clone(),
                });
            }
            if let Some(record) = &unfinished {
                (context.publish)(SubscriptionData::ProjectCreationUpdated {
                    creation: create::creation_view(record),
                });
            }
            (context.publish)(SubscriptionData::ProjectRemoved { project_id });
        }
        (context.publish)(SubscriptionData::OperationUpdated { operation });
    }
    committed.result
}

pub(crate) fn set_agent_mode(
    service: &crate::supervisor::Service,
    context: &GitContext<'_>,
    principal: &crate::wire::common::Principal,
    args: &crate::wire::control::SetAgentModeArgs,
) -> Result<crate::wire::control::SetAgentModeResult, Error> {
    use crate::wire::{agents::AdapterAgentMode, control::SetAgentModeResult};

    let operations = service.pty.project_role_operations(&args.project_id);
    let _roles = operations.lock().expect("role operations poisoned");
    let common_dir = {
        let store = lock(context.store)?;
        live_project(&store, &args.project_id)?.common_dir
    };
    let _turn = context.queue.enter(&common_dir)?;
    let mut store = lock(context.store)?;
    let _pass = service
        .lan
        .fence
        .pass(principal)
        .map_err(|_| error("capability_revoked", "The device was revoked", json!({})))?;
    let row = live_project(&store, &args.project_id)?;
    if args.mode == AdapterAgentMode::Single
        && store
            .live_role_ids(&args.project_id)
            .map_err(store_error)?
            .len()
            > 1
    {
        return Err(error(
            "conflict",
            "The project has several roles",
            json!({"state": "several_roles"}),
        ));
    }
    let mut project = crate::supervisor::project_view(service, &store, row).map_err(store_error)?;
    if project.agent_mode != Some(args.mode) {
        store
            .apply(&[Change::SetAgentMode {
                project: &args.project_id,
                mode: args.mode,
            }])
            .map_err(store_error)?;
        project.agent_mode = Some(args.mode);
        (context.publish)(SubscriptionData::ProjectUpdated {
            project: project.clone(),
        });
    }
    Ok(SetAgentModeResult { project })
}

/// The `terminal_history_lines` setting (core-ipc 20, 24.1): the registry holds
/// the value to its bound; terminals started after the change take it.
pub(crate) fn set_terminal_history(
    service: &crate::supervisor::Service,
    context: &GitContext<'_>,
    principal: &crate::wire::common::Principal,
    project_id: &str,
    lines: u32,
) -> Result<(), Error> {
    let common_dir = {
        let store = lock(context.store)?;
        live_project(&store, project_id)?.common_dir
    };
    let _turn = context.queue.enter(&common_dir)?;
    let mut store = lock(context.store)?;
    let _pass = service
        .lan
        .fence
        .pass(principal)
        .map_err(|_| error("capability_revoked", "The device was revoked", json!({})))?;
    let row = live_project(&store, project_id)?;
    let mut project = crate::supervisor::project_view(service, &store, row).map_err(store_error)?;
    if project.terminal_history_lines != Some(lines) {
        store
            .apply(&[Change::SetTerminalHistory {
                project: project_id,
                lines,
            }])
            .map_err(store_error)?;
        service.pty.set_history(project_id, lines);
        project.terminal_history_lines = Some(lines);
        (context.publish)(SubscriptionData::ProjectUpdated {
            project: project.clone(),
        });
    }
    Ok(())
}

fn live_project(store: &Store, id: &str) -> Result<ProjectRecord, Error> {
    store
        .project(id)
        .map_err(store_error)?
        .filter(|project| project.removed_at.is_none())
        .ok_or_else(|| {
            error(
                "not_found",
                "Project not found",
                json!({"kind": "project", "id": id}),
            )
        })
}

fn registration(
    store: &Store,
    paths: &dyn Paths,
    repository: &Repository,
    args: &RegisterArgs,
    now: Millis,
) -> Result<(ProjectRecord, RegisterOutcome), Error> {
    let projects = store.projects(true).map_err(store_error)?;
    let same_path = |row: &&ProjectRecord| row.common_dir == repository.common_dir;
    let live = |row: &&ProjectRecord| row.removed_at.is_none();
    if let Some(existing) = projects.iter().filter(live).find(same_path) {
        return Err(error(
            "already_exists",
            "This repository is already registered",
            json!({"kind": "project", "id": existing.id}),
        ));
    }
    let mut recorded = Vec::new();
    for row in &projects {
        if row.common_dir_file_id == repository.common_dir_file_id {
            let worktrees = store.worktrees(&row.id).map_err(store_error)?;
            if git::is_recorded_repository(row, &worktrees, repository.common_dir.as_path()) {
                recorded.push(row);
            }
        }
    }
    let restored = recorded
        .iter()
        .copied()
        .filter(same_path)
        .filter(|row| row.removed_at.is_some() && row.origin != ProjectOrigin::Sandbox)
        .max_by_key(|row| row.removed_at);
    let relocated = recorded.iter().copied().filter(live).find(|row| {
        row.common_dir != repository.common_dir
            && (row.state == ProjectState::Missing
                || matches!(row.canonical_path.as_path().try_exists(), Ok(false)))
    });
    let (previous, outcome) = if let Some(row) = restored {
        (Some(row), RegisterOutcome::Restored)
    } else if let Some(row) = relocated {
        (Some(row), RegisterOutcome::Relocated)
    } else {
        (None, RegisterOutcome::Registered)
    };
    if previous.is_some_and(|row| row.origin == ProjectOrigin::Sandbox) {
        return Err(sandbox::identity_changed());
    }
    let directory = repository
        .canonical_path
        .as_path()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("/name", "directory_name"))?;
    let key = match (&args.key, previous) {
        (Some(key), _) => key.clone(),
        (None, Some(row)) => row.key.clone(),
        (None, None) => derive_key(directory).ok_or_else(|| invalid("/key", "cannot_derive"))?,
    };
    paths
        .check_slug(&key)
        .map_err(|_| invalid("/key", "invalid_slug"))?;
    if let Some(existing) = projects
        .iter()
        .filter(live)
        .find(|row| row.key == key && previous.is_none_or(|previous| previous.id != row.id))
    {
        return Err(error(
            "project_key_taken",
            "A live project already uses this key",
            json!({"project_id": existing.id}),
        ));
    }
    let name = args
        .name
        .as_deref()
        .or_else(|| previous.map(|row| row.name.as_str()))
        .unwrap_or(directory);
    if name.is_empty() || name.chars().count() > 255 {
        return Err(invalid("/name", "length"));
    }
    let project = ProjectRecord {
        id: previous.map_or_else(|| Uuid::now_v7().to_string(), |row| row.id.clone()),
        key,
        name: name.to_owned(),
        path: args.path.clone(),
        canonical_path: repository.canonical_path.clone(),
        file_id: repository.file_id.clone(),
        common_dir: repository.common_dir.clone(),
        common_dir_file_id: repository.common_dir_file_id.clone(),
        default_branch: None,
        state: ProjectState::Ok,
        origin: previous.map_or(ProjectOrigin::Local, |row| row.origin.clone()),
        added_at: previous.map_or(now, |row| row.added_at),
        updated_at: now,
        removed_at: None,
    };
    Ok((project, outcome))
}

fn derive_key(directory: &str) -> Option<String> {
    let mut slug = String::new();
    let mut separator = false;
    for character in directory.chars() {
        if !character.is_ascii_alphanumeric() {
            separator = !slug.is_empty();
            continue;
        }
        if separator {
            slug.push('-');
            separator = false;
        }
        slug.push(character.to_ascii_lowercase());
        if slug.len() >= 64 {
            slug.truncate(64);
            break;
        }
    }
    (!slug.is_empty()).then_some(slug)
}

fn snapshot(store: &Store, row: ProjectRecord) -> Result<(Project, Vec<WorktreeRecord>), Error> {
    let worktrees = store.worktrees(&row.id).map_err(store_error)?;
    let terminals = store.terminals(Some(&row.id), false).map_err(store_error)?;
    let mut counts = WorktreeCounts {
        total: worktrees.len() as u64,
        sibling: 0,
        external: 0,
        missing: 0,
        possible_survivors: 0,
    };
    for worktree in &worktrees {
        match worktree.location {
            Location::Main => {}
            Location::Sibling => counts.sibling += 1,
            Location::External => counts.external += 1,
        }
        if worktree.state == State::Missing {
            counts.missing += 1;
        }
    }
    let running = terminals
        .iter()
        .filter(|row| row.state == terminals::State::Running)
        .count() as u64;
    let (agent_mode, creation) = mode_and_creation(store, &row.id).map_err(store_error)?;
    let terminal_history_lines = store.terminal_history(&row.id).map_err(store_error)?;
    let project = Project {
        id: row.id,
        key: row.key,
        name: row.name,
        path: row.path,
        canonical_path: row.canonical_path.as_str().to_owned(),
        common_dir: row.common_dir.as_str().to_owned(),
        default_branch: row.default_branch,
        state: row.state,
        agent_mode,
        creation,
        terminal_history_lines,
        // The policy file is not in the store: `Service::mark_paused`.
        paused: None,
        sandbox: row.origin.sandbox(),
        origin: Some(row.origin.public()),
        summary: ProjectSummary {
            worktrees: counts,
            terminals: TerminalCounts { running },
        },
        added_at: timestamp(row.added_at)?,
    };
    Ok((project, worktrees))
}

fn count_survivors(worktrees: &[WorktreeRecord], holders: &BTreeMap<String, Vec<Holder>>) -> u64 {
    worktrees
        .iter()
        .filter(|row| {
            holders.get(&row.id).is_some_and(|holders| {
                holders.iter().any(|holder| {
                    matches!(
                        holder,
                        Holder::PossibleSurvivors { .. } | Holder::PossibleGitSurvivors { .. }
                    )
                })
            })
        })
        .count() as u64
}

fn with_holders(
    context: &GitContext<'_>,
    (mut project, worktrees): (Project, Vec<WorktreeRecord>),
) -> Result<Project, Error> {
    let holders = git::project_holders(context, &project.id)?;
    project.summary.worktrees.possible_survivors = count_survivors(&worktrees, &holders);
    Ok(project)
}

fn lock(store: &Mutex<Store>) -> Result<std::sync::MutexGuard<'_, Store>, Error> {
    store.lock().map_err(|_| poisoned_store())
}

fn timestamp(at: Millis) -> Result<String, Error> {
    chrono::DateTime::from_timestamp_millis(at)
        .map(|time| time.to_rfc3339_opts(SecondsFormat::Millis, true))
        .ok_or_else(|| internal("Invalid registry timestamp"))
}

fn poisoned_store() -> Error {
    internal("Project store lock was poisoned")
}

fn store_error(_cause: StoreError) -> Error {
    internal("Project store transaction failed")
}

fn internal(message: &str) -> Error {
    error(
        "internal",
        message,
        json!({"incident": Uuid::now_v7().to_string()}),
    )
}

fn invalid(pointer: &str, reason: &str) -> Error {
    error(
        "invalid_argument",
        "Invalid project argument",
        json!({"pointer": pointer, "reason": reason}),
    )
}

fn error(code: &str, message: &str, details: serde_json::Value) -> Error {
    Error {
        code: code.to_owned(),
        message: message.to_owned(),
        retryable: false,
        admitted: false,
        details: match details {
            serde_json::Value::Object(details) => details,
            _ => JsonObject::new(),
        },
    }
}
