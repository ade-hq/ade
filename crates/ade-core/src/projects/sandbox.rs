//! The demo repository and its fixed set of account-free role launches.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{FileId, Paths, PlatformError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    git::{self, GitContext},
    ipc::{Receipt, internal as ipc_internal, module_error, object},
    store::{OperationRequest, ProjectRecord, Store},
    supervisor::Service,
    wire::{
        JsonObject,
        agents::{AccountClient, AdapterCwd, RoleName, StartArgs},
        common::{Error, ErrorCode},
        events::SubscriptionData,
        projects::{
            Project, ProjectOrigin, RegisterArgs, RemoveArgs, SandboxCreateResult,
            SandboxRemoveArgs,
        },
    },
};

use super::{live_project, lock, receipt, register_as, remove_with, store_error};

const KEY: &str = "ade-sandbox";
const TITLE: &str = "Песочница ADE";
const REPLAY: &str = "ade-replay";
const WORKERS: [&str; 2] = ["task-counter", "task-styles"];

struct Seat {
    key: &'static str,
    title: &'static str,
    task: Option<usize>,
    steps: [&'static str; 5],
}

const SEATS: [Seat; 5] = [
    Seat {
        key: "pm",
        title: "PM",
        task: None,
        steps: [
            "I am putting together a plan for the demo app.",
            "Обновляю приоритеты задач.",
            "Передаю план лиду.",
            "Сверяю статус задач.",
            "Готовлю сводку для владельца.",
        ],
    },
    Seat {
        key: "lead",
        title: "Lead",
        task: None,
        steps: [
            "I am reviewing the project plan.",
            "Распределяю задачи по двум рабочим копиям.",
            "Проверяю границы изменений.",
            "Сверяю ход выполнения.",
            "Готовлю очередь ревью.",
        ],
    },
    Seat {
        key: "worker-1",
        title: "Worker 1",
        task: Some(0),
        steps: [
            "I am reading the counter task.",
            "Проверяю текущее поведение кнопки.",
            "Готовлю изменение счётчика.",
            "Проверяю сценарий сброса.",
            "Собираю описание для ревью.",
        ],
    },
    Seat {
        key: "worker-2",
        title: "Worker 2",
        task: Some(1),
        steps: [
            "I am reading the styles task.",
            "Проверяю мобильную ширину.",
            "Готовлю адаптивные стили.",
            "Проверяю фокус кнопки.",
            "Собираю описание для ревью.",
        ],
    },
    Seat {
        key: "reviewer",
        title: "Reviewer",
        task: None,
        steps: [
            "I am reading the acceptance criteria.",
            "Сверяю план с задачами.",
            "Составляю список проверок.",
            "Просматриваю демо-приложение.",
            "Записываю результаты ревью.",
        ],
    },
];

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Ownership {
    project_id: String,
    checkout: FileId,
    git_dir: FileId,
    sibling: FileId,
    workers: [WorkerOwnership; 2],
}

struct RemovalPaths {
    checkout: PathBuf,
    sibling: PathBuf,
    staged_checkout: PathBuf,
    staged_sibling: PathBuf,
    journal: PathBuf,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct WorkerOwnership {
    dir: FileId,
    git_link_hash: [u8; 32],
}

pub(crate) struct ReplayLaunch {
    pub program: PathBuf,
    pub home: PathBuf,
    pub scenario: PathBuf,
}

pub(crate) fn available(paths: &dyn Paths) -> bool {
    program(paths).is_ok()
}

pub(crate) fn create(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    receipt: &Receipt,
) -> Result<JsonObject, Error<ErrorCode>> {
    let _order = service
        .sandbox_operations
        .lock()
        .map_err(|_| ipc_internal())?;
    if let Some(result) = receipt.check(&*store.lock().map_err(|_| ipc_internal())?)? {
        return Ok(result);
    }
    let paths = service.platform.paths.as_ref();
    program(paths).map_err(module_error)?;
    let project = service
        .with_git_context(store, |context| {
            create_or_open(context, paths, &receipt.request)
        })
        .map_err(module_error)?;

    for seat in &SEATS {
        let cwd = {
            let store = store.lock().map_err(|_| ipc_internal())?;
            if store
                .roles(Some(&project.id), false)
                .map_err(|_| ipc_internal())?
                .iter()
                .any(|role| role.key == seat.key)
            {
                continue;
            }
            if let Some(index) = seat.task {
                let target = sibling_dir(Path::new(&project.canonical_path)).join(WORKERS[index]);
                let worktree = store
                    .worktrees(&project.id)
                    .map_err(|_| ipc_internal())?
                    .into_iter()
                    .find(|row| {
                        row.canonical_path
                            .as_ref()
                            .is_some_and(|path| path.as_path() == target)
                    })
                    .ok_or_else(|| module_error(identity_changed()))?;
                AdapterCwd::Worktree {
                    worktree_id: worktree.id,
                }
            } else {
                AdapterCwd::Project
            }
        };
        service.pty.start_role(
            service,
            store,
            &Receipt {
                request: child_request(&receipt.request, "agent.start"),
            },
            &StartArgs {
                local: None,
                sandbox: None,
                profile: None,
                managed: None,
                project_id: project.id.clone(),
                role: RoleName {
                    key: seat.key.into(),
                    title: Some(seat.title.into()),
                },
                client: Some(AccountClient::ClaudeCode),
                client_chosen: false,
                resume_past: None,
                resume_from_session: None,
                cwd: Some(cwd),
                account_id: None,
                by_plan: false,
                expect_account_id: None,
                payment_terms: None,
                confirm_full_limit: None,
                confirm_unknown_limit: None,
                model: None,
                effort: None,
                prompt: None,
                size: None,
                control: None,
                task: None,
            },
            false,
        )?;
    }

    service
        .with_git_context(store, |context| {
            let current = super::current(context, &project.id)?;
            let committed = receipt::commit(
                &mut *lock(store)?,
                &receipt.request,
                &project.id,
                SandboxCreateResult { project: current },
                &[],
            )?;
            if let Some(operation) = committed.updated {
                (context.publish)(SubscriptionData::OperationUpdated { operation });
            }
            committed.result.map(object)
        })
        .map_err(module_error)
}

fn create_or_open(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    request: &OperationRequest,
) -> Result<Project, Error> {
    let existing = lock(context.store)?
        .projects(false)
        .map_err(store_error)?
        .into_iter()
        .find(|project| project.origin == ProjectOrigin::Sandbox);
    if let Some(project) = existing {
        check_not_removing(paths, &project)?;
        read_ownership(paths, &project)?;
        let turn = context.queue.enter(&project.common_dir)?;
        git::reconcile_project(context, &turn, &project.id)?;
        return super::current(context, &project.id);
    }

    let checkout = context.projects_root.as_path().join(KEY);
    let sibling = sibling_dir(&checkout);
    let parent = sibling.parent().expect("sandbox worktree parent");
    if !missing(parent)? {
        check_dir(paths, parent, None)?;
    }
    if !missing(&checkout)? || !missing(&sibling)? {
        let ownership = recover_creation(context, paths, &checkout, &sibling)
            .map_err(|_| folders_taken(&checkout, &sibling))?;
        return register_seed(context, paths, request, &checkout, &ownership.project_id);
    }
    match fs::create_dir(parent) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(filesystem_error(error)),
    }
    check_dir(paths, parent, None)?;
    let id = Uuid::now_v7().to_string();
    let checkout_id = create_dir(paths, &checkout, &checkout, &sibling)?;
    let mut sibling_id = None;
    let provisioned = (|| {
        sibling_id = Some(create_dir(paths, &sibling, &checkout, &sibling)?);
        seed(context, &checkout, &sibling)?;
        let owned = Ownership {
            project_id: id.clone(),
            checkout: checkout_id.clone(),
            git_dir: check_dir(paths, &checkout.join(".git"), None)?,
            sibling: sibling_id.clone().expect("created sibling directory"),
            workers: [
                worker_identity(paths, &sibling.join(WORKERS[0]))?,
                worker_identity(paths, &sibling.join(WORKERS[1]))?,
            ],
        };
        publish_marker(paths, &marker(&checkout), &owned)?;
        register_seed(context, paths, request, &checkout, &id)
    })();
    if provisioned.is_err()
        && let Ok(common_dir) = paths.canonicalize(&checkout.join(".git"))
        && let Ok(_turn) = context.queue.enter(&common_dir)
        && let Ok(store) = lock(context.store)
        && let Ok(projects) = store.projects(false)
        && !projects.iter().any(|project| {
            project.common_dir == common_dir || project.canonical_path.as_path() == checkout
        })
    {
        if let Some(id) = sibling_id {
            cleanup_created(paths, &sibling, &id);
        }
        cleanup_created(paths, &checkout, &checkout_id);
    }
    provisioned
}

fn recover_creation(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    checkout: &Path,
    sibling: &Path,
) -> Result<Ownership, Error> {
    let git_dir = checkout.join(".git");
    check_dir(paths, checkout, None)?;
    check_dir(paths, &git_dir, None)?;
    let owned = read_marker(&marker(checkout))?;
    if !Uuid::parse_str(&owned.project_id)
        .is_ok_and(|id| id.get_version_num() == 7 && id.to_string() == owned.project_id)
    {
        return Err(identity_changed_at(checkout));
    }
    check_dir(paths, checkout, Some(&owned.checkout))?;
    check_dir(paths, &git_dir, Some(&owned.git_dir))?;
    if verify_workers(paths, sibling, &owned, false)? != WORKERS.len()
        || verify_git_worktrees(context, checkout, sibling)? != WORKERS.len() + 1
    {
        return Err(identity_changed_at(checkout));
    }
    let data = replay_dir(checkout);
    check_dir(paths, &data.join("home"), None)?;
    for seat in &SEATS {
        let scenario = data.join(format!("{}.json", seat.key));
        if !fs::symlink_metadata(&scenario).is_ok_and(|metadata| metadata.is_file()) {
            return Err(identity_changed_at(&scenario));
        }
    }
    Ok(owned)
}

fn register_seed(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    request: &OperationRequest,
    checkout: &Path,
    id: &str,
) -> Result<Project, Error> {
    Ok(register_as(
        context,
        paths,
        &child_request(request, "project.register"),
        RegisterArgs {
            path: path_text(checkout)?.into(),
            key: Some(KEY.into()),
            name: Some(TITLE.into()),
        },
        Some(id),
        None,
        false,
    )?
    .project)
}

fn seed(context: &GitContext<'_>, checkout: &Path, sibling: &Path) -> Result<(), Error> {
    let run = |args: &[&str]| git::sandbox_git(context.runner, checkout, args);
    run(&["init", "--template=", "-b", "main"])?;
    fs::write(
        checkout.join("index.html"),
        concat!(
            "<!doctype html><html lang=\"ru\"><meta charset=\"utf-8\">",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
            "<title>Счётчик</title><main><h1>Счётчик</h1><button type=\"button\">0</button></main>",
            "<script>document.querySelector('button').onclick = ({target}) => {",
            "target.textContent = Number(target.textContent) + 1; };</script>\n",
        ),
    )
    .map_err(filesystem_error)?;
    fs::write(
        checkout.join("TASKS.md"),
        concat!(
            "# ADE sandbox tasks\n\n",
            "- task-counter: add a button to reset the counter.\n",
            "- task-styles: style the interface for mobile widths.\n",
            "- review: check both tasks against their acceptance criteria.\n",
        ),
    )
    .map_err(filesystem_error)?;
    run(&["add", "--", "index.html", "TASKS.md"])?;
    run(&[
        "-c",
        "user.name=ADE Sandbox",
        "-c",
        "user.email=sandbox@example.invalid",
        "commit",
        "-m",
        "Create sandbox app",
    ])?;
    for task in WORKERS {
        let target = sibling.join(task);
        run(&[
            "worktree",
            "add",
            "-b",
            task,
            "--",
            path_text(&target)?,
            "HEAD",
        ])?;
    }
    let data = replay_dir(checkout);
    fs::create_dir(&data).map_err(filesystem_error)?;
    fs::create_dir(data.join("home")).map_err(filesystem_error)?;
    for seat in &SEATS {
        let mut steps = vec![json!({"kind": "prompt", "text": seat.steps[0]})];
        steps.extend(
            seat.steps[1..]
                .iter()
                .map(|text| json!({"kind": "output", "text": text})),
        );
        steps.push(json!({
            "kind": "reply",
            "text": "Демонстрационный сценарий завершён.",
            "usage": {
                "input_tokens": 0, "output_tokens": 0,
                "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0,
            }
        }));
        steps.push(json!({"kind": "idle"}));
        let scenario = json!({"name": seat.title, "pace_ms": 3500, "steps": steps});
        fs::write(
            data.join(format!("{}.json", seat.key)),
            scenario.to_string(),
        )
        .map_err(filesystem_error)?;
    }
    Ok(())
}

pub(crate) fn replay_launch(
    service: &Service,
    project: &ProjectRecord,
    key: &str,
    cwd: &Path,
) -> Result<ReplayLaunch, Error<ErrorCode>> {
    if project.origin != ProjectOrigin::Sandbox {
        return Err(module_error(identity_changed()));
    }
    let seat = SEATS.iter().find(|seat| seat.key == key).ok_or_else(|| {
        crate::ipc::error(
            ErrorCode::InvalidArgument,
            "Unknown sandbox role",
            false,
            json!({"pointer": "/args/role/key"}),
        )
    })?;
    let paths = service.platform.paths.as_ref();
    check_not_removing(paths, project).map_err(module_error)?;
    let ownership = read_ownership(paths, project).map_err(module_error)?;
    let checkout = project.canonical_path.as_path();
    let expected = match seat.task {
        Some(index) => {
            let sibling = sibling_dir(checkout);
            check_dir(paths, &sibling, Some(&ownership.sibling)).map_err(module_error)?;
            let worker = sibling.join(WORKERS[index]);
            check_worker(paths, &worker, &ownership.workers[index]).map_err(module_error)?;
            worker
        }
        None => checkout.to_owned(),
    };
    if cwd != expected {
        return Err(module_error(identity_changed()));
    }
    let data = replay_dir(checkout);
    let home = data.join("home");
    check_dir(paths, &home, None).map_err(module_error)?;
    let scenario = data.join(format!("{key}.json"));
    if !fs::symlink_metadata(&scenario).is_ok_and(|metadata| metadata.is_file()) {
        return Err(module_error(identity_changed()));
    }
    Ok(ReplayLaunch {
        program: program(paths).map_err(module_error)?,
        home,
        scenario,
    })
}

pub(crate) fn remove(
    service: &Service,
    store: &Arc<Mutex<Store>>,
    receipt: &Receipt,
    args: &SandboxRemoveArgs,
) -> Result<JsonObject, Error<ErrorCode>> {
    let _order = service
        .sandbox_operations
        .lock()
        .map_err(|_| ipc_internal())?;
    if let Some(result) = receipt.check(&*store.lock().map_err(|_| ipc_internal())?)? {
        return Ok(result);
    }
    let roles = service.pty.project_role_operations(&args.project_id);
    let _roles = roles.lock().map_err(|_| ipc_internal())?;
    let project = live_project(&*lock(store).map_err(module_error)?, &args.project_id)
        .map_err(module_error)?;
    if project.origin != ProjectOrigin::Sandbox || args.confirm_path != project.path {
        return Err(module_error(identity_changed_at(
            project.canonical_path.as_path(),
        )));
    }
    let paths = service.platform.paths.as_ref();
    // Validate before stopping roles, and again under the repository turn before deleting.
    service
        .with_git_context(store, |context| verify_removal(context, paths, &project))
        .map_err(module_error)?;
    service
        .pty
        .stop_sandbox_roles(service, store, &project.id)?;
    service
        .with_git_context(store, |context| {
            remove_with(
                context,
                &receipt.request,
                RemoveArgs {
                    project_id: project.id.clone(),
                },
                Some(|current: &ProjectRecord| {
                    if current.path != project.path {
                        return Err(identity_changed());
                    }
                    if let Some(ownership) = verify_removal(context, paths, current)? {
                        RemovalPaths::new(paths, current)?.delete(paths, &ownership)?;
                    }
                    Ok(())
                }),
            )
            .map(object)
        })
        .map_err(module_error)
}

fn verify_removal(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    project: &ProjectRecord,
) -> Result<Option<Ownership>, Error> {
    let plan = RemovalPaths::new(paths, project)?;
    if !missing(&plan.journal)? {
        let owned = read_marker(&plan.journal)?;
        check_project_ownership(project, &owned)?;
        plan.verify_staging(context, paths, project, &owned)?;
        return Ok(Some(owned));
    }
    for path in [&plan.staged_checkout, &plan.staged_sibling] {
        if !missing(path)? {
            return Err(identity_changed_at(path));
        }
    }
    if missing(&plan.checkout)? && missing(&plan.sibling)? {
        return Ok(None);
    }
    let ownership = read_ownership(paths, project)?;
    if !missing(&plan.sibling)? {
        verify_workers(paths, &plan.sibling, &ownership, false)?;
    }
    verify_git_worktrees(context, &plan.checkout, &plan.sibling)?;
    Ok(Some(ownership))
}

impl RemovalPaths {
    fn new(paths: &dyn Paths, project: &ProjectRecord) -> Result<Self, Error> {
        let checkout = project_checkout(project)?.to_owned();
        let sibling = sibling_dir(&checkout);
        let name = format!(".ade-sandbox-removing-{}", project.id);
        Ok(Self {
            staged_checkout: checkout.with_file_name(&name),
            staged_sibling: sibling.with_file_name(&name),
            journal: paths.dirs().state.join(format!("{name}.json")),
            checkout,
            sibling,
        })
    }

    fn verify_staging(
        &self,
        context: &GitContext<'_>,
        paths: &dyn Paths,
        project: &ProjectRecord,
        owned: &Ownership,
    ) -> Result<(), Error> {
        // Live paths still need their original marks. The journal only stands in for
        // marks that can be lost while deleting directories already moved aside.
        let checkout_live = !missing(&self.checkout)?;
        let sibling_live = !missing(&self.sibling)?;
        if checkout_live {
            if !missing(&self.staged_checkout)? || read_ownership(paths, project)? != *owned {
                return Err(identity_changed_at(&self.checkout));
            }
            verify_git_worktrees(context, &self.checkout, &self.sibling)?;
        } else if !missing(&self.staged_checkout)? {
            check_dir(paths, &self.staged_checkout, Some(&owned.checkout))?;
        }
        if sibling_live {
            if !checkout_live || !missing(&self.staged_sibling)? {
                return Err(identity_changed_at(&self.sibling));
            }
            verify_workers(paths, &self.sibling, owned, false)?;
        } else if !missing(&self.staged_sibling)? {
            verify_workers(paths, &self.staged_sibling, owned, !checkout_live)?;
        }
        Ok(())
    }

    fn delete(&self, paths: &dyn Paths, owned: &Ownership) -> Result<(), Error> {
        // Keep the verified file IDs outside both trees until their removal is durable.
        if missing(&self.journal)? {
            publish_marker(paths, &self.journal, owned)?;
        }
        paths
            .sync_dir(&paths.dirs().state)
            .map_err(platform_filesystem_error)?;
        stage(paths, &self.sibling, &self.staged_sibling, &owned.sibling)?;
        stage(
            paths,
            &self.checkout,
            &self.staged_checkout,
            &owned.checkout,
        )?;
        if !missing(&self.staged_sibling)? {
            verify_workers(paths, &self.staged_sibling, owned, true)?;
            for (task, worker) in WORKERS.iter().zip(&owned.workers) {
                delete_owned_dir(paths, &self.staged_sibling.join(task), &worker.dir)?;
            }
            fs::remove_dir(&self.staged_sibling).map_err(filesystem_error)?;
        }
        delete_owned_dir(paths, &self.staged_checkout, &owned.checkout)?;
        for path in [&self.checkout, &self.sibling] {
            let parent = path.parent().expect("parent of sandbox folder");
            if !missing(parent)? {
                paths.sync_dir(parent).map_err(platform_filesystem_error)?;
            }
        }
        fs::remove_file(&self.journal).map_err(filesystem_error)?;
        paths
            .sync_dir(&paths.dirs().state)
            .map_err(platform_filesystem_error)
    }
}

fn stage(paths: &dyn Paths, live: &Path, staged: &Path, id: &FileId) -> Result<(), Error> {
    if !missing(live)? {
        check_dir(paths, live, Some(id))?;
        paths
            .durable_rename(live, staged)
            .map_err(|error| match error {
                PlatformError::Conflict { .. } => identity_changed_at(staged),
                _ => platform_filesystem_error(error),
            })?;
    }
    // A previous rename may have succeeded before its directory flush failed.
    if !missing(staged)? {
        check_dir(paths, staged, Some(id))?;
        paths
            .sync_dir(staged.parent().expect("parent of staged sandbox folder"))
            .map_err(platform_filesystem_error)?;
    }
    Ok(())
}

fn verify_workers(
    paths: &dyn Paths,
    sibling: &Path,
    owned: &Ownership,
    deleting: bool,
) -> Result<usize, Error> {
    check_dir(paths, sibling, Some(&owned.sibling))?;
    let mut count = 0;
    for entry in fs::read_dir(sibling).map_err(filesystem_error)? {
        let entry = entry.map_err(filesystem_error)?;
        let index = WORKERS
            .iter()
            .position(|key| entry.file_name() == *key)
            .ok_or_else(|| identity_changed_at(&entry.path()))?;
        let worker = &owned.workers[index];
        let path = entry.path();
        if deleting {
            check_dir(paths, &path, Some(&worker.dir))?;
        } else {
            check_worker(paths, &path, worker)?;
        }
        count += 1;
    }
    Ok(count)
}

fn verify_git_worktrees(
    context: &GitContext<'_>,
    checkout: &Path,
    sibling: &Path,
) -> Result<usize, Error> {
    let expected = [
        checkout.to_owned(),
        sibling.join(WORKERS[0]),
        sibling.join(WORKERS[1]),
    ];
    let list = git::read_git_worktrees(context.runner, checkout)?;
    for (index, entry) in list.iter().enumerate() {
        let path = git::listed_path(context, entry)?
            .0
            .ok_or_else(|| identity_changed_at(checkout))?;
        if !expected.iter().any(|expected| expected == path.as_path())
            || (index == 0 && path.as_path() != checkout)
        {
            return Err(identity_changed_at(path.as_path()));
        }
    }
    Ok(list.len())
}

fn delete_owned_dir(paths: &dyn Paths, path: &Path, id: &FileId) -> Result<(), Error> {
    if !missing(path)? {
        check_dir(paths, path, Some(id))?;
        fs::remove_dir_all(path).map_err(|error| {
            super::error(
                "os_error",
                &format!("Could not remove the sandbox folder {}", path.display()),
                json!({
                    "op": "sandbox",
                    "platform_code": format!("{:?}", error.kind()),
                    "path": path.to_string_lossy(),
                }),
            )
        })?;
    }
    Ok(())
}

fn project_checkout(project: &ProjectRecord) -> Result<&Path, Error> {
    let checkout = project.canonical_path.as_path();
    if project.origin != ProjectOrigin::Sandbox
        || checkout.file_name().is_none_or(|name| name != KEY)
        || Path::new(&project.path) != checkout
        || project.common_dir.as_path() != checkout.join(".git")
    {
        return Err(identity_changed_at(checkout));
    }
    Ok(checkout)
}

fn check_not_removing(paths: &dyn Paths, project: &ProjectRecord) -> Result<(), Error> {
    if !missing(&RemovalPaths::new(paths, project)?.journal)? {
        return Err(super::error(
            "conflict",
            "Finish removing the sandbox before starting it again",
            json!({"state": "sandbox_removing"}),
        ));
    }
    Ok(())
}

fn check_project_ownership(project: &ProjectRecord, owned: &Ownership) -> Result<(), Error> {
    if owned.project_id != project.id
        || !owned.checkout.same_object(&project.file_id)
        || !owned.git_dir.same_object(&project.common_dir_file_id)
    {
        return Err(identity_changed_at(project.canonical_path.as_path()));
    }
    Ok(())
}

fn read_ownership(paths: &dyn Paths, project: &ProjectRecord) -> Result<Ownership, Error> {
    let checkout = project_checkout(project)?;
    check_dir(paths, checkout, Some(&project.file_id))?;
    check_dir(
        paths,
        project.common_dir.as_path(),
        Some(&project.common_dir_file_id),
    )?;
    let owned = read_marker(&marker(checkout))?;
    check_project_ownership(project, &owned)?;
    Ok(owned)
}

/// Whether the project's folder is ADE's demo project, whatever number its disk has got since.
pub(crate) fn verify_registration(paths: &dyn Paths, project: &ProjectRecord) -> Result<(), Error> {
    read_ownership(paths, project).map(|_| ())
}

fn read_marker(path: &Path) -> Result<Ownership, Error> {
    if !fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= 4096)
    {
        return Err(identity_changed_at(path));
    }
    serde_json::from_slice(&fs::read(path).map_err(filesystem_error)?)
        .map_err(|_| identity_changed_at(path))
}

fn publish_marker(paths: &dyn Paths, path: &Path, owned: &Ownership) -> Result<(), Error> {
    let temporary = path.with_extension(format!("{}.tmp", Uuid::now_v7()));
    let mut file = fs::File::create_new(&temporary).map_err(filesystem_error)?;
    let result = (|| {
        paths
            .ensure_private_file(&file)
            .map_err(platform_filesystem_error)?;
        let contents = serde_json::to_vec(owned).map_err(|_| identity_changed_at(path))?;
        file.write_all(&contents).map_err(filesystem_error)?;
        paths.sync_file(&file).map_err(platform_filesystem_error)?;
        paths
            .durable_rename(&temporary, path)
            .map_err(platform_filesystem_error)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn worker_identity(paths: &dyn Paths, path: &Path) -> Result<WorkerOwnership, Error> {
    let dir = check_dir(paths, path, None)?;
    let git_link = path.join(".git");
    if !fs::symlink_metadata(&git_link)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= 8192)
    {
        return Err(identity_changed_at(path));
    }
    let bytes = fs::read(git_link).map_err(filesystem_error)?;
    Ok(WorkerOwnership {
        dir,
        git_link_hash: Sha256::digest(bytes).into(),
    })
}

fn check_worker(paths: &dyn Paths, path: &Path, expected: &WorkerOwnership) -> Result<(), Error> {
    let found = worker_identity(paths, path)?;
    if !found.dir.same_object(&expected.dir) || found.git_link_hash != expected.git_link_hash {
        return Err(identity_changed_at(path));
    }
    Ok(())
}

fn create_dir(
    paths: &dyn Paths,
    dir: &Path,
    checkout: &Path,
    sibling: &Path,
) -> Result<FileId, Error> {
    fs::create_dir(dir).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            folders_taken(checkout, sibling)
        } else {
            filesystem_error(error)
        }
    })?;
    check_dir(paths, dir, None)
}

/// A restart can give the disk another number, so only the object's own is compared (core-ipc.md
/// 4.1). It is no proof that the folder is ADE's: that is the marker, the hash of a task folder's
/// `.git` file or, for a folder moved aside, the name with the project's id.
fn check_dir(paths: &dyn Paths, path: &Path, expected: Option<&FileId>) -> Result<FileId, Error> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
        || !paths
            .canonicalize(path)
            .is_ok_and(|canonical| canonical.as_path() == path)
    {
        return Err(identity_changed_at(path));
    }
    let id = paths.file_id(path).map_err(|_| identity_changed_at(path))?;
    if expected.is_some_and(|expected| !expected.same_object(&id)) {
        return Err(identity_changed_at(path));
    }
    Ok(id)
}

fn missing(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(filesystem_error(error)),
    }
}

fn cleanup_created(paths: &dyn Paths, path: &Path, id: &FileId) {
    if check_dir(paths, path, Some(id)).is_ok()
        && let Err(error) = fs::remove_dir_all(path)
    {
        eprintln!("Sandbox setup cleanup failed: {:?}", error.kind());
    }
}

fn sibling_dir(checkout: &Path) -> PathBuf {
    checkout
        .parent()
        .expect("sandbox projects root")
        .join(".worktrees")
        .join(KEY)
}

fn replay_dir(checkout: &Path) -> PathBuf {
    checkout.join(".git").join(REPLAY)
}

fn marker(checkout: &Path) -> PathBuf {
    checkout.join(".git").join("ade-sandbox.json")
}

fn path_text(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(identity_changed)
}

fn child_request(parent: &OperationRequest, op: &str) -> OperationRequest {
    let mut request = parent.clone();
    request.op = op.into();
    request.op_id = Uuid::now_v7();
    request
}

fn program(paths: &dyn Paths) -> Result<PathBuf, Error> {
    if cfg!(feature = "sandbox")
        && let Ok(program) = paths.bundled_exe(REPLAY)
    {
        return Ok(program);
    }
    Err(super::error(
        "unsupported",
        "The sandbox bundle is unavailable",
        json!({"what": "sandbox"}),
    ))
}

pub(super) fn identity_changed() -> Error {
    super::error(
        "repository_identity_mismatch",
        "The sandbox folders do not match the ones ADE created",
        json!({"reason": "sandbox_identity", "expected": "sandbox", "actual": null}),
    )
}

fn identity_changed_at(path: &Path) -> Error {
    super::error(
        "repository_identity_mismatch",
        &format!("ADE could not verify this sandbox path: {}", path.display()),
        json!({"reason": "sandbox_identity", "expected": "sandbox", "actual": null, "paths": [path.to_string_lossy()]}),
    )
}

fn folders_taken(checkout: &Path, sibling: &Path) -> Error {
    super::error(
        "already_exists",
        &format!(
            "ADE could not verify the existing sandbox folders. Inspect {} and {}.",
            checkout.display(),
            sibling.display(),
        ),
        json!({"kind": "folder", "id": KEY, "reason": "sandbox_identity", "paths": [checkout, sibling]}),
    )
}

fn platform_filesystem_error(error: PlatformError) -> Error {
    super::error(
        "os_error",
        "Could not change the sandbox folders",
        json!({"op": "sandbox", "platform_code": error.code(), "reason": error.to_string()}),
    )
}

fn filesystem_error(error: io::Error) -> Error {
    super::error(
        "os_error",
        "Could not change the sandbox folders",
        json!({"op": "sandbox", "platform_code": format!("{:?}", error.kind())}),
    )
}
