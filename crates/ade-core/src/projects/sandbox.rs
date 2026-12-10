//! The demo repository and its fixed set of account-free role launches.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{FileId, Paths};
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
            "Собираю план для демо-приложения.",
            "Обновляю приоритеты задач.",
            "Передаю план лиду.",
            "Сверяю статус задач.",
            "Готовлю сводку для владельца.",
        ],
    },
    Seat {
        key: "lead",
        title: "Лид",
        task: None,
        steps: [
            "Разбираю план проекта.",
            "Распределяю задачи по двум рабочим копиям.",
            "Проверяю границы изменений.",
            "Сверяю ход выполнения.",
            "Готовлю очередь ревью.",
        ],
    },
    Seat {
        key: "worker-1",
        title: "Разработчик 1",
        task: Some(0),
        steps: [
            "Читаю задачу про счётчик.",
            "Проверяю текущее поведение кнопки.",
            "Готовлю изменение счётчика.",
            "Проверяю сценарий сброса.",
            "Собираю описание для ревью.",
        ],
    },
    Seat {
        key: "worker-2",
        title: "Разработчик 2",
        task: Some(1),
        steps: [
            "Читаю задачу про стили.",
            "Проверяю мобильную ширину.",
            "Готовлю адаптивные стили.",
            "Проверяю фокус кнопки.",
            "Собираю описание для ревью.",
        ],
    },
    Seat {
        key: "reviewer",
        title: "Ревьюер",
        task: None,
        steps: [
            "Читаю условия приёмки.",
            "Сверяю план с задачами.",
            "Составляю список проверок.",
            "Просматриваю демо-приложение.",
            "Записываю результаты ревью.",
        ],
    },
];

#[derive(Serialize, Deserialize)]
struct Ownership {
    project_id: String,
    checkout: FileId,
    git_dir: FileId,
    sibling: FileId,
    workers: [WorkerOwnership; 2],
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
                project_id: project.id.clone(),
                role: RoleName {
                    key: seat.key.into(),
                    title: seat.title.into(),
                },
                client: AccountClient::ClaudeCode,
                cwd: Some(cwd),
                account_id: None,
                model: None,
                effort: None,
                prompt: None,
                size: None,
            },
        )?;
    }

    service
        .with_git_context(store, |context| {
            let mut current = super::current(context, &project.id)?;
            current.sandbox = None;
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
        read_ownership(paths, &project)?;
        let turn = context.queue.enter(&project.common_dir)?;
        git::reconcile_project(context, &turn, &project.id)?;
        return super::current(context, &project.id);
    }

    let checkout = context.projects_root.as_path().join(KEY);
    let sibling = sibling_dir(&checkout);
    let parent = sibling.parent().expect("sandbox worktree parent");
    match fs::create_dir(parent) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(filesystem_error(error)),
    }
    check_dir(paths, parent, None)?;
    let id = Uuid::now_v7().to_string();
    let checkout_id = create_dir(paths, &checkout)?;
    let mut sibling_id = None;
    let provisioned = (|| {
        sibling_id = Some(create_dir(paths, &sibling)?);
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
        fs::write(
            marker(&checkout),
            serde_json::to_vec(&owned).map_err(|_| identity_changed())?,
        )
        .map_err(filesystem_error)?;
        Ok(register_as(
            context,
            paths,
            &child_request(request, "project.register"),
            RegisterArgs {
                path: path_text(&checkout)?.into(),
                key: Some(KEY.into()),
                name: Some(TITLE.into()),
            },
            Some(&id),
        )?
        .project)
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
            "# Задачи песочницы ADE\n\n",
            "- task-counter: добавить кнопку сброса счётчика.\n",
            "- task-styles: оформить интерфейс на мобильной ширине.\n",
            "- review: проверить обе задачи по условиям приёмки.\n",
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
        return Err(module_error(identity_changed()));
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
                        delete(paths, current, &ownership)?;
                    }
                    Ok(())
                }),
            )
            .map(object)
        })
        .map_err(module_error)
}

/// If cleanup was interrupted after the last deletion, retry can still settle the registry.
fn verify_removal(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    project: &ProjectRecord,
) -> Result<Option<Ownership>, Error> {
    let checkout = project.canonical_path.as_path();
    let sibling = sibling_dir(checkout);
    if missing(checkout)? && missing(&sibling)? {
        return Ok(None);
    }
    let ownership = read_ownership(paths, project)?;
    if !missing(&sibling)? {
        check_dir(paths, &sibling, Some(&ownership.sibling))?;
        for entry in fs::read_dir(&sibling).map_err(filesystem_error)? {
            let entry = entry.map_err(filesystem_error)?;
            let index = WORKERS
                .iter()
                .position(|key| entry.file_name() == *key)
                .ok_or_else(identity_changed)?;
            check_worker(paths, &entry.path(), &ownership.workers[index])?;
        }
    }
    let expected = [
        checkout.to_owned(),
        sibling.join(WORKERS[0]),
        sibling.join(WORKERS[1]),
    ];
    let list = git::read_git_worktrees(context.runner, checkout)?;
    for (index, entry) in list.iter().enumerate() {
        let path = git::listed_path(context, entry)?
            .0
            .ok_or_else(identity_changed)?;
        if !expected.iter().any(|expected| expected == path.as_path())
            || (index == 0 && path.as_path() != checkout)
        {
            return Err(identity_changed());
        }
    }
    Ok(Some(ownership))
}

fn delete(paths: &dyn Paths, project: &ProjectRecord, ownership: &Ownership) -> Result<(), Error> {
    let checkout = project.canonical_path.as_path();
    let sibling = sibling_dir(checkout);
    if !missing(&sibling)? {
        check_dir(paths, &sibling, Some(&ownership.sibling))?;
        for (index, task) in WORKERS.iter().enumerate() {
            let worker = sibling.join(task);
            if !missing(&worker)? {
                check_worker(paths, &worker, &ownership.workers[index])?;
                fs::remove_dir_all(worker).map_err(filesystem_error)?;
            }
        }
        fs::remove_dir(&sibling).map_err(filesystem_error)?;
    }
    check_dir(paths, checkout, Some(&ownership.checkout))?;
    check_dir(
        paths,
        project.common_dir.as_path(),
        Some(&ownership.git_dir),
    )?;
    fs::remove_dir_all(checkout).map_err(filesystem_error)
}

fn read_ownership(paths: &dyn Paths, project: &ProjectRecord) -> Result<Ownership, Error> {
    let checkout = project.canonical_path.as_path();
    let git_dir = checkout.join(".git");
    if project.origin != ProjectOrigin::Sandbox
        || checkout.file_name().is_none_or(|name| name != KEY)
        || Path::new(&project.path) != checkout
        || project.common_dir.as_path() != git_dir
    {
        return Err(identity_changed());
    }
    check_dir(paths, checkout, Some(&project.file_id))?;
    check_dir(paths, &git_dir, Some(&project.common_dir_file_id))?;
    let marker = marker(checkout);
    if !fs::symlink_metadata(&marker)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= 4096)
    {
        return Err(identity_changed());
    }
    let owned: Ownership = serde_json::from_slice(&fs::read(marker).map_err(filesystem_error)?)
        .map_err(|_| identity_changed())?;
    if owned.project_id != project.id
        || owned.checkout != project.file_id
        || owned.git_dir != project.common_dir_file_id
    {
        return Err(identity_changed());
    }
    Ok(owned)
}

fn worker_identity(paths: &dyn Paths, path: &Path) -> Result<WorkerOwnership, Error> {
    let dir = check_dir(paths, path, None)?;
    let git_link = path.join(".git");
    if !fs::symlink_metadata(&git_link)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= 8192)
    {
        return Err(identity_changed());
    }
    let bytes = fs::read(git_link).map_err(filesystem_error)?;
    Ok(WorkerOwnership {
        dir,
        git_link_hash: Sha256::digest(bytes).into(),
    })
}

fn check_worker(paths: &dyn Paths, path: &Path, expected: &WorkerOwnership) -> Result<(), Error> {
    if worker_identity(paths, path)? != *expected {
        return Err(identity_changed());
    }
    Ok(())
}

fn create_dir(paths: &dyn Paths, dir: &Path) -> Result<FileId, Error> {
    fs::create_dir(dir).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            super::error(
                "already_exists",
                "The sandbox folder already exists",
                json!({"kind": "folder"}),
            )
        } else {
            filesystem_error(error)
        }
    })?;
    check_dir(paths, dir, None)
}

fn check_dir(paths: &dyn Paths, path: &Path, expected: Option<&FileId>) -> Result<FileId, Error> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
        || !paths
            .canonicalize(path)
            .is_ok_and(|canonical| canonical.as_path() == path)
    {
        return Err(identity_changed());
    }
    let id = paths.file_id(path).map_err(|_| identity_changed())?;
    if expected.is_some_and(|expected| *expected != id) {
        return Err(identity_changed());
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
        "conflict",
        "The sandbox folders do not match the ones ADE created",
        json!({"reason": "sandbox_identity"}),
    )
}

fn filesystem_error(error: io::Error) -> Error {
    super::error(
        "os_error",
        "Could not change the sandbox folders",
        json!({"reason": format!("{:?}", error.kind())}),
    )
}
