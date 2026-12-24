//! The branch that a task names as its target (strictness.md 3).

use std::sync::Mutex;

use super::{TaskFault, project, record, returns::git_unavailable};
use crate::{
    git::MergeRead,
    ipc::{Caller, internal, not_found},
    store::{ProjectRecord, Store},
    supervisor::Service,
    wire::{
        requests::Request,
        tasks::{TaskRef, TaskTarget},
    },
};

/// What a request changes about the target of its task. The outer None: nothing; the inner one: the
/// task goes where its parent goes. Read before the store lock, since it asks Git.
pub(crate) fn named(
    service: &Service,
    store: &Mutex<Store>,
    caller: &Caller,
    op: &str,
    request: &Request,
) -> Result<Option<Option<TaskTarget>>, TaskFault> {
    let (project, branch) = match request {
        Request::TaskCreate(call) => match &call.args.target {
            Some(branch) => (call.args.project_id.clone(), branch),
            None => return Ok(None),
        },
        Request::TaskUpdate(call) => match &call.args.target {
            Some(Some(branch)) => {
                let task_id = call.args.task_id.clone();
                let store = store.lock().expect("store poisoned");
                let task = record::find(&store, caller, op, &TaskRef::Id { task_id })?;
                (task.summary.project_id, branch)
            }
            Some(None) => return Ok(Some(None)),
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    resolve(service, store, caller, op, &project, branch).map(|target| Some(Some(target)))
}

/// The remote is the policy's when the branch is there too, as last fetched, else none. A branch
/// that is nowhere is refused: no merge of the task could ever find it.
fn resolve(
    service: &Service,
    store: &Mutex<Store>,
    caller: &Caller,
    op: &str,
    id: &str,
    branch: &str,
) -> Result<TaskTarget, TaskFault> {
    let (registered, policy) = {
        let store = store.lock().expect("store poisoned");
        let registered = project(&store, caller, op, id)?;
        (registered, store.task_policy(id).map_err(|_| internal())?)
    };
    let remote = match policy {
        Some(policy) if policy.target.branch == branch => return Ok(policy.target),
        Some(policy) => policy.target.remote,
        // The defaults of a project that nobody asked about yet.
        None => Some("origin".into()),
    };
    let places = places(service, &registered, branch)?;
    let remote = if remote.is_some() && places.contains(&remote) {
        remote
    } else if places.contains(&None) {
        None
    } else {
        return Err(not_found("branch", branch));
    };
    Ok(TaskTarget {
        branch: branch.into(),
        remote,
    })
}

/// Refuses a branch that is neither here nor on a remote, as last fetched.
pub(crate) fn known(
    service: &Service,
    store: &Mutex<Store>,
    caller: &Caller,
    op: &str,
    id: &str,
    branch: &str,
) -> Result<(), TaskFault> {
    let registered = project(&store.lock().expect("store poisoned"), caller, op, id)?;
    if places(service, &registered, branch)?.is_empty() {
        return Err(not_found("branch", branch));
    }
    Ok(())
}

/// None: in this repository. Else the remote that has the branch.
fn places(
    service: &Service,
    project: &ProjectRecord,
    branch: &str,
) -> Result<Vec<Option<String>>, TaskFault> {
    let read = MergeRead {
        runner: &service.git,
        path: project.canonical_path.as_path(),
    };
    let places = read.branches(&[branch]).map_err(|_| git_unavailable())?;
    Ok(places.into_iter().map(|(_, place)| place).collect())
}
