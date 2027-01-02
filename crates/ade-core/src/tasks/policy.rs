use std::{collections::BTreeSet, sync::Mutex};

use serde_json::json;

use super::{TaskFault, denied, project};
use crate::{
    ci::origin_url,
    git::{RepositoryIdentity, verify_identity},
    hosts::{Operation, Registry},
    ipc::{Caller, error, internal},
    store::{Change, ProjectRecord, Store},
    strictness,
    supervisor::Service,
    wire::{
        accounts::AccountClient,
        common::ErrorCode,
        tasks::{
            TaskCiChecks, TaskHandin, TaskIndependence, TaskPolicy, TaskPolicyResult,
            TaskPolicySetArgs, TaskTarget, TaskVendor,
        },
    },
};

#[derive(Clone, Copy)]
pub(crate) struct Origin {
    present: bool,
    commit_checks: bool,
}

impl Origin {
    fn resolve(hosts: &Registry, url: Option<&str>) -> Self {
        let binding = hosts.bind("origin", url);
        Self {
            present: url.is_some(),
            commit_checks: hosts.supports(binding.as_ref(), Operation::ReadCommitChecks),
        }
    }

    #[cfg(test)]
    fn from_url(url: Option<&str>) -> Self {
        Self::resolve(&Registry::default(), url)
    }
}

pub(crate) struct PolicySource {
    project: ProjectRecord,
    origin: Origin,
}

/// Capture Git evidence without holding the store lock. A concurrent call can
/// initialize or set the policy before the evidence is used.
pub(crate) fn source(
    service: &Service,
    store: &Mutex<Store>,
    caller: &Caller,
    op: &str,
    id: &str,
) -> Result<Option<PolicySource>, TaskFault> {
    let registered = {
        let store = store.lock().expect("store poisoned");
        let registered = project(&store, caller, op, id)?;
        if store.task_policy(id).map_err(|_| internal())?.is_some() {
            return Ok(None);
        }
        registered
    };
    let origin = read_origin(service, store, &registered)?;
    Ok(Some(PolicySource {
        project: registered,
        origin,
    }))
}

/// The same for the text of a launch, which holds the repository's turn already. None: Git does not
/// answer.
pub(crate) fn source_of(service: &Service, registered: &ProjectRecord) -> Option<PolicySource> {
    Some(PolicySource {
        project: registered.clone(),
        origin: origin(service, registered)?,
    })
}

/// Whether the checks of the origin can be read, for a text that speaks of them. While Git does not
/// answer they count as readable, and the merge says what it waits for.
pub(crate) fn checks_readable(service: &Service, registered: &ProjectRecord) -> bool {
    origin(service, registered).is_none_or(|origin| origin.commit_checks)
}

pub(crate) fn origin_has_no_ci(service: &Service, registered: &ProjectRecord) -> bool {
    origin(service, registered).is_some_and(|origin| !origin.present)
}

fn origin(service: &Service, registered: &ProjectRecord) -> Option<Origin> {
    let url = origin_url(&service.git, registered.canonical_path.as_path()).ok()?;
    Some(Origin::resolve(&service.hosts, url.as_deref()))
}

fn read_origin(
    service: &Service,
    store: &Mutex<Store>,
    registered: &ProjectRecord,
) -> Result<Origin, TaskFault> {
    service.with_git_context(store, |context| {
        let turn = context
            .queue
            .enter(&registered.common_dir)
            .map_err(|_| unavailable())?;
        if !matches!(
            verify_identity(context, &turn, registered),
            Ok(RepositoryIdentity::Unchanged)
        ) {
            return Err(unavailable());
        }
        origin_url(context.runner, registered.canonical_path.as_path())
            .map(|url| Origin::resolve(&service.hosts, url.as_deref()))
            .map_err(|()| unavailable())
    })
}

pub(crate) fn validate_ci_origin(
    service: &Service,
    store: &Mutex<Store>,
    caller: &Caller,
    args: &TaskPolicySetArgs,
) -> Result<(), TaskFault> {
    if !matches!(caller, Caller::Owner) {
        return Err(denied(caller, "task.policy.set", "owner_only"));
    }
    if args.policy.ci == TaskCiChecks::None && args.policy.handin.ci == TaskCiChecks::None {
        return Ok(());
    }
    let registered = project(
        &store.lock().expect("store poisoned"),
        caller,
        "task.policy.set",
        &args.project_id,
    )?;
    if read_origin(service, store, &registered)?.commit_checks {
        Ok(())
    } else {
        Err(error(
            ErrorCode::Conflict,
            "Task CI requires a GitHub origin",
            false,
            json!({"reason": "not_github"}),
        ))
    }
}

/// Whether the checks can be read that only the project's step asks for. Where they cannot, there is
/// no such lock (strictness.md 2). True also when the step asks for nothing of its own.
pub(crate) fn checks_of_step(
    service: &Service,
    store: &Mutex<Store>,
    caller: &Caller,
    op: &str,
    id: &str,
) -> Result<bool, TaskFault> {
    let registered = {
        let store = store.lock().expect("store poisoned");
        let registered = project(&store, caller, op, id)?;
        if !strictness::asks_for_checks(&store, id).map_err(|_| internal())? {
            return Ok(true);
        }
        registered
    };
    Ok(read_origin(service, store, &registered)?.commit_checks)
}

/// Returns the policy and whether it still needs to be persisted.
pub(crate) fn load(
    store: &Store,
    project: &ProjectRecord,
    source: Option<&PolicySource>,
) -> Result<(TaskPolicy, bool), TaskFault> {
    if let Some(policy) = store.task_policy(&project.id).map_err(|_| internal())? {
        return Ok((policy, false));
    }
    let source = source
        .filter(|source| {
            let registered = &source.project;
            registered.id == project.id
                && registered.canonical_path == project.canonical_path
                && registered.file_id == project.file_id
                && registered.common_dir_file_id == project.common_dir_file_id
                && registered.default_branch == project.default_branch
        })
        .ok_or_else(|| {
            error(
                ErrorCode::Conflict,
                "Project changed while reading task policy defaults",
                false,
                json!({"reason": "changed"}),
            )
        })?;
    let allowed = store
        .project_accounts(&project.id)
        .map_err(|_| internal())?;
    Ok((
        defaults(
            project,
            source.origin,
            allowed
                .allowed
                .into_iter()
                .filter_map(|account| account.client),
        ),
        true,
    ))
}

/// Stores the defaults of a project whose policy nobody has read, as the first `task.policy.get`
/// does. Without an answer from Git it stays as it is.
pub(crate) fn keep(
    service: &Service,
    store: &Mutex<Store>,
    caller: &Caller,
    op: &str,
    id: &str,
) -> Result<(), TaskFault> {
    let Some(source) = source(service, store, caller, op, id)? else {
        return Ok(());
    };
    let mut store = store.lock().expect("store poisoned");
    let registered = project(&store, caller, op, id)?;
    let (policy, initialize) = load(&store, &registered, Some(&source))?;
    if initialize {
        store.put_task_policy(id, &policy).map_err(|_| internal())?;
    }
    Ok(())
}

pub(crate) fn set(
    store: &mut Store,
    caller: &Caller,
    args: &TaskPolicySetArgs,
) -> Result<TaskPolicyResult, TaskFault> {
    const OP: &str = "task.policy.set";
    if !matches!(caller, Caller::Owner) {
        return Err(denied(caller, OP, "owner_only"));
    }
    project(store, caller, OP, &args.project_id)?;
    store
        .apply(&[Change::PutTaskPolicy(&args.project_id, &args.policy)])
        .map_err(|_| internal())?;
    Ok(TaskPolicyResult {
        policy: args.policy.clone(),
    })
}

fn unavailable() -> TaskFault {
    error(
        ErrorCode::Unavailable,
        "Git origin could not be read",
        false,
        json!({"dependency": "git"}),
    )
}

fn prefix(key: &str) -> String {
    let alphanumeric: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(10)
        .map(|letter| letter.to_ascii_uppercase())
        .collect();
    let prefix = alphanumeric.trim_start_matches(|letter: char| letter.is_ascii_digit());
    if prefix.is_empty() {
        "TASK".into()
    } else {
        prefix.into()
    }
}

/// Where the project's tasks go as long as nobody chose otherwise.
pub(crate) fn default_target(project: &ProjectRecord, has_origin: bool) -> TaskTarget {
    TaskTarget {
        branch: project
            .default_branch
            .clone()
            .unwrap_or_else(|| "main".into()),
        remote: has_origin.then(|| "origin".into()),
    }
}

fn defaults(
    project: &ProjectRecord,
    origin: Origin,
    clients: impl Iterator<Item = AccountClient>,
) -> TaskPolicy {
    let makers: BTreeSet<_> = clients
        .map(|client| match client {
            AccountClient::ClaudeCode => TaskVendor::Anthropic,
            AccountClient::Codex => TaskVendor::Openai,
            AccountClient::QwenCode => TaskVendor::Alibaba,
            AccountClient::Antigravity => TaskVendor::Google,
            AccountClient::OpenCode2 => TaskVendor::Unknown,
        })
        .collect();
    TaskPolicy {
        prefix: prefix(&project.key),
        target: default_target(project, origin.present),
        independence: if makers.len() >= 2 {
            TaskIndependence::Vendor
        } else {
            TaskIndependence::Role
        },
        max_review_rounds: 2,
        handin: TaskHandin {
            pushed: false,
            ci: TaskCiChecks::None,
        },
        ci: if origin.commit_checks {
            TaskCiChecks::All
        } else {
            TaskCiChecks::None
        },
        refuse_attribution: false,
        require_files_named: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::projects::{ProjectOrigin, ProjectState};

    #[test]
    fn prefixes_follow_the_folder_key() {
        for (folder, expected) in [
            ("shop", "SHOP"),
            ("2-go", "GO"),
            ("12345", "TASK"),
            ("12-ab-cdefghijk", "ABCDEFGH"),
        ] {
            assert_eq!(prefix(folder), expected);
        }
    }

    #[test]
    fn defaults_follow_makers_and_github_origin_independently() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) =
            ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(root.path())).unwrap();
        let path = platform.paths.canonicalize(root.path()).unwrap();
        let file_id = platform.paths.file_id(path.as_path()).unwrap();
        let project = ProjectRecord {
            id: "project".into(),
            key: "shop".into(),
            name: "Shop".into(),
            path: path.as_str().into(),
            canonical_path: path.clone(),
            common_dir: path,
            file_id: file_id.clone(),
            common_dir_file_id: file_id,
            default_branch: Some("release".into()),
            state: ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: 1,
            updated_at: 1,
            removed_at: None,
        };
        for (clients, independence) in [
            (
                [AccountClient::Codex, AccountClient::Codex],
                TaskIndependence::Role,
            ),
            (
                [AccountClient::Codex, AccountClient::ClaudeCode],
                TaskIndependence::Vendor,
            ),
        ] {
            for (url, remote, ci) in [
                (None, None, TaskCiChecks::None),
                (
                    Some("https://example.com/shop.git"),
                    Some("origin"),
                    TaskCiChecks::None,
                ),
                (
                    Some("https://github.com/example/shop.git"),
                    Some("origin"),
                    TaskCiChecks::All,
                ),
            ] {
                let policy = defaults(&project, Origin::from_url(url), clients.into_iter());
                assert_eq!(policy.independence, independence);
                assert_eq!(policy.target.branch, "release");
                assert_eq!(policy.target.remote.as_deref(), remote);
                assert_eq!(policy.ci, ci);
                assert_eq!(policy.max_review_rounds, 2);
                assert_eq!(
                    policy.handin,
                    TaskHandin {
                        pushed: false,
                        ci: TaskCiChecks::None
                    }
                );
                assert!(!policy.refuse_attribution);
                assert!(!policy.require_files_named);
            }
        }
    }
}
