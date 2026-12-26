use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use super::registry::{project, recognise_for_read, recognised};
use super::runner::BRANCH_REMOTE_BYTES;
use super::{GitContext, GitOutput, GitRunner, git, internal, store_error};
use crate::store::{ProjectRecord, Store};
use crate::supervisor::{Service, now};
use crate::wire::common::Error;
use crate::wire::events::SubscriptionData;
use crate::wire::projects::{
    BranchFailure, BranchRefresh, BranchRemote, BranchRow, BranchesArgs, BranchesResult,
    PrepareBranchArgs, PrepareBranchResult,
};
use crate::wire::tasks::TaskTarget;

const ROWS: usize = 200;
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const LIST_TIMEOUT: Duration = Duration::from_secs(5);
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(crate) struct Catalogue(Mutex<HashMap<String, ProjectCache>>);

#[derive(Default)]
struct ProjectCache {
    revision: u64,
    remotes: BTreeMap<String, RemoteCache>,
}

#[derive(Default)]
struct RemoteCache {
    started: Option<Instant>,
    asked_at: Option<i64>,
    checking: bool,
    answer: Option<Result<RemoteListing, BranchFailure>>,
}

struct RemoteListing {
    branches: BTreeSet<String>,
    cut: bool,
}

type Locations = BTreeMap<(String, Option<String>), Option<i64>>;

pub(crate) fn list(
    service: &Arc<Service>,
    store: &Mutex<Store>,
    args: &BranchesArgs,
) -> Result<BranchesResult, Error> {
    let (project, remotes, local, saved) = service.with_git_context(store, |context| {
        let project = recognise_for_read(context, project(context, &args.project_id)?)?;
        let path = project.canonical_path.as_path();
        let remotes = remote_names(context.runner, path)?;
        let local = local_refs(context.runner, path, &remotes)?;
        let saved = context
            .store()?
            .task_policy(&project.id)
            .map_err(store_error)?
            .map(|policy| policy.target);
        Ok::<_, Error>((project, remotes, local, saved))
    })?;
    let (answer, jobs) = {
        let mut projects = service.project_branches.0.lock().map_err(|_| internal())?;
        let cache = projects.entry(project.id.clone()).or_default();
        cache.remotes.retain(|name, _| remotes.contains(name));
        let mut jobs = Vec::new();
        for name in remotes {
            let remote = cache.remotes.entry(name.clone()).or_default();
            if args.refresh != BranchRefresh::None
                && !remote.checking
                && (args.refresh == BranchRefresh::Force
                    || remote
                        .started
                        .is_none_or(|at| at.elapsed() >= REFRESH_INTERVAL))
            {
                let started = Instant::now();
                remote.started = Some(started);
                remote.asked_at = Some(now());
                remote.checking = true;
                jobs.push((name, started));
            }
        }
        if !jobs.is_empty() {
            cache.revision += 1;
        }
        (
            cache.rows(&project, local, saved.as_ref(), &args.search),
            jobs,
        )
    };
    if !jobs.is_empty() {
        publish(service, &project.id, answer.revision);
    }
    for (remote, started) in jobs {
        let service = Arc::clone(service);
        let project = project.clone();
        drop(tokio::task::spawn_blocking(move || {
            let answer = read_remote(&service.git, project.canonical_path.as_path(), &remote);
            let revision = {
                let Ok(mut projects) = service.project_branches.0.lock() else {
                    return;
                };
                let Some(cache) = projects.get_mut(&project.id) else {
                    return;
                };
                let Some(current) = cache.remotes.get_mut(&remote) else {
                    return;
                };
                if current.started != Some(started) {
                    return;
                }
                current.checking = false;
                current.answer = Some(answer);
                cache.revision += 1;
                cache.revision
            };
            publish(&service, &project.id, revision);
        }));
    }
    Ok(answer)
}

impl ProjectCache {
    fn rows(
        &self,
        project: &ProjectRecord,
        local: Locations,
        saved: Option<&TaskTarget>,
        search: &str,
    ) -> BranchesResult {
        let saved_key = saved.map(|target| (target.branch.clone(), target.remote.clone()));
        let mut locations = local.keys().cloned().collect::<BTreeSet<_>>();
        for (name, remote) in &self.remotes {
            if let Some(Ok(answer)) = &remote.answer {
                locations.extend(
                    answer
                        .branches
                        .iter()
                        .map(|branch| (branch.clone(), Some(name.clone()))),
                );
            }
        }
        if let Some(saved) = &saved_key {
            locations.insert(saved.clone());
        }
        let query = search.trim().to_lowercase();
        let mut branches: Vec<_> = locations
            .into_iter()
            .filter_map(|key| {
                let (name, remote) = &key;
                let is_saved = Some(&key) == saved_key.as_ref();
                let on_disk = local.contains_key(&key);
                let gone = match remote {
                    Some(remote) => matches!(
                        self.remotes.get(remote).and_then(|remote| remote.answer.as_ref()),
                        Some(Ok(answer)) if !answer.cut && !answer.branches.contains(name)
                    ),
                    None => !on_disk,
                };
                if (gone && !is_saved)
                    || !(query.is_empty()
                        || name.to_lowercase().contains(&query)
                        || remote
                            .as_ref()
                            .is_some_and(|remote| remote.to_lowercase().contains(&query)))
                {
                    return None;
                }
                Some(BranchRow {
                    name: name.clone(),
                    remote: remote.clone(),
                    last_commit_at: local.get(&key).copied().flatten(),
                    is_main: project.default_branch.as_ref() == Some(name),
                    on_disk,
                    gone,
                })
            })
            .collect();
        branches.sort_by(|left, right| {
            right
                .is_main
                .cmp(&left.is_main)
                .then_with(|| right.last_commit_at.cmp(&left.last_commit_at))
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.remote.cmp(&right.remote))
        });
        let remotes: Vec<_> = self
            .remotes
            .iter()
            .map(|(name, remote)| BranchRemote {
                name: name.clone(),
                asked_at: remote.asked_at,
                answered: remote.answer.as_ref().map(Result::is_ok),
                checking: remote.checking,
                cut: matches!(&remote.answer, Some(Ok(answer)) if answer.cut),
            })
            .collect();
        let cut = branches.len() > ROWS;
        if branches.len() > ROWS
            && query.is_empty()
            && let Some(index) = branches.iter().position(|row| {
                saved.is_some_and(|saved| row.name == saved.branch && row.remote == saved.remote)
            })
            && index >= ROWS
        {
            let saved = branches.remove(index);
            branches[ROWS - 1] = saved;
        }
        branches.truncate(ROWS);
        BranchesResult {
            revision: self.revision,
            branches,
            remotes,
            cut,
        }
    }
}

fn remote_names(runner: &GitRunner, path: &Path) -> Result<BTreeSet<String>, Error> {
    let stdout = git(runner, path, &["remote"])?.checked()?;
    Ok(String::from_utf8_lossy(&stdout)
        .lines()
        .map(str::to_owned)
        .collect())
}

fn local_refs(
    runner: &GitRunner,
    path: &Path,
    remotes: &BTreeSet<String>,
) -> Result<Locations, Error> {
    let stdout = runner
        .branch_local(
            path,
            &[
                "for-each-ref",
                "--format=%(refname)%00%(symref)%00%(committerdate:unix)",
                "refs/heads/",
                "refs/remotes/",
            ],
        )?
        .checked()?;
    Ok(stdout
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let mut fields = std::str::from_utf8(line)
                .ok()?
                .trim_end_matches('\r')
                .split('\0');
            let reference = fields.next()?;
            if !fields.next()?.is_empty() {
                return None;
            }
            let at = fields
                .next()?
                .parse::<i64>()
                .ok()
                .and_then(|seconds| seconds.checked_mul(1000));
            let key = if let Some(name) = reference.strip_prefix("refs/heads/") {
                (name.to_owned(), None)
            } else {
                let tracking = reference.strip_prefix("refs/remotes/")?;
                let (remote, name) = remotes
                    .iter()
                    .filter_map(|remote| {
                        tracking
                            .strip_prefix(remote)?
                            .strip_prefix('/')
                            .map(|name| (remote, name))
                    })
                    .max_by_key(|(remote, _)| remote.len())?;
                (name.to_owned(), Some(remote.clone()))
            };
            Some((key, at))
        })
        .collect())
}

fn publish(service: &Service, project_id: &str, revision: u64) {
    service.hub.publish(
        SubscriptionData::ProjectBranchesUpdated {
            project_id: project_id.to_owned(),
            revision,
        },
        None,
    );
}

fn read_remote(
    runner: &GitRunner,
    path: &Path,
    remote: &str,
) -> Result<RemoteListing, BranchFailure> {
    let output = runner
        .branch_network(
            path,
            &[
                "-c",
                "protocol.ext.allow=never",
                "ls-remote",
                "--heads",
                "--",
                remote,
            ],
            LIST_TIMEOUT,
            true,
        )
        .map_err(command_failure)?;
    let mut cut = output.stdout.len() > BRANCH_REMOTE_BYTES;
    if !cut && output.exit_code() != Some(0) {
        return Err(network_failure(&output));
    }
    let prefix = &output.stdout[..output.stdout.len().min(BRANCH_REMOTE_BYTES)];
    let mut branches = BTreeSet::new();
    for line in prefix.split_inclusive(|byte| *byte == b'\n') {
        let Some(line) = line.strip_suffix(b"\n") else {
            cut = true;
            continue;
        };
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let name = std::str::from_utf8(line).ok().and_then(|line| {
            let (oid, reference) = line.split_once('\t')?;
            super::review::oid(oid.as_bytes()).ok()?;
            reference
                .strip_prefix("refs/heads/")
                .filter(|name| !name.is_empty())
        });
        if let Some(name) = name {
            branches.insert(name.to_owned());
        } else {
            cut = true;
        }
    }
    Ok(RemoteListing { branches, cut })
}

pub(crate) fn prepare(
    service: &Service,
    context: &GitContext<'_>,
    args: &PrepareBranchArgs,
    admit: impl FnOnce() -> bool,
) -> Result<PrepareBranchResult, Error> {
    use PrepareBranchResult::{Ready, Refused};
    let initial = project(context, &args.project_id)?;
    let turn = context.queue.enter(&initial.common_dir)?;
    let project = recognised(context, &turn, &args.project_id)?;
    let path = project.canonical_path.as_path();
    let source = format!("refs/heads/{}", args.name);
    let reference = match &args.remote {
        Some(remote) => format!("refs/remotes/{remote}/{}", args.name),
        None => source.clone(),
    };
    for name in [&source, &reference] {
        if git(context.runner, path, &["check-ref-format", name])?.exit_code() != Some(0) {
            return Err(super::error(
                "invalid_argument",
                "Invalid branch reference",
                json!({"pointer": "/args/name"}),
            ));
        }
    }
    let on_disk = resolves(context.runner, path, &reference)?;
    let Some(remote) = &args.remote else {
        return Ok(if on_disk {
            Ready { r#ref: reference }
        } else {
            Refused {
                reason: BranchFailure::Gone,
            }
        });
    };
    if !remote_names(context.runner, path)?.contains(remote) {
        return Ok(Refused {
            reason: BranchFailure::Failed,
        });
    }
    let advertised = {
        let projects = service.project_branches.0.lock().map_err(|_| internal())?;
        match projects
            .get(&project.id)
            .and_then(|cache| cache.remotes.get(remote))
            .and_then(|remote| remote.answer.as_ref())
        {
            Some(Ok(answer)) if answer.branches.contains(&args.name) => Ok(true),
            Some(Ok(answer)) if !answer.cut => Err(BranchFailure::Gone),
            Some(Err(reason)) if !on_disk => Err(*reason),
            _ => Ok(false),
        }
    };
    match advertised {
        Err(reason) => return Ok(Refused { reason }),
        Ok(_) if on_disk => return Ok(Ready { r#ref: reference }),
        Ok(false) => {
            return Ok(Refused {
                reason: BranchFailure::Failed,
            });
        }
        Ok(true) => {}
    }
    if !admit() {
        return Err(super::error(
            "capability_revoked",
            "The connection was revoked",
            json!({}),
        ));
    }
    let refspec = format!("{source}:{reference}");
    let output = context.runner.branch_network(
        path,
        &[
            "-c",
            "protocol.ext.allow=never",
            "fetch",
            "--atomic",
            "--no-tags",
            "--no-prune",
            "--no-prune-tags",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--no-write-fetch-head",
            "--refmap=",
            "--",
            remote,
            &refspec,
        ],
        FETCH_TIMEOUT,
        false,
    );
    match output {
        Err(error) => {
            return Ok(Refused {
                reason: command_failure(error),
            });
        }
        Ok(output) if output.exit_code() != Some(0) => {
            return Ok(Refused {
                reason: network_failure(&output),
            });
        }
        Ok(_) => {}
    }
    if !resolves(context.runner, path, &reference)? {
        return Ok(Refused {
            reason: BranchFailure::Failed,
        });
    }
    let revision = {
        let mut projects = service.project_branches.0.lock().map_err(|_| internal())?;
        let cache = projects.entry(project.id.clone()).or_default();
        cache.revision += 1;
        cache.revision
    };
    publish(service, &project.id, revision);
    Ok(Ready { r#ref: reference })
}

fn command_failure(error: Error) -> BranchFailure {
    if error.code == "timeout" {
        BranchFailure::Timeout
    } else {
        BranchFailure::Failed
    }
}

fn resolves(runner: &GitRunner, path: &Path, reference: &str) -> Result<bool, Error> {
    let commit = format!("{reference}^{{commit}}");
    let output = runner.branch_local(
        path,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &commit,
        ],
    )?;
    if output.exit_code() == Some(1) {
        return Ok(false);
    }
    super::review::oid(&output.checked()?).map(|_| true)
}

fn network_failure(output: &GitOutput) -> BranchFailure {
    let text = output.stderr_tail.to_ascii_lowercase();
    let contains = |patterns: &[&str]| patterns.iter().any(|pattern| text.contains(pattern));
    if contains(&["timed out", "operation timeout", "connection timeout"]) {
        BranchFailure::Timeout
    } else if contains(&[
        "could not resolve host",
        "could not resolve hostname",
        "network is unreachable",
        "no route to host",
        "failed to connect",
        "connection refused",
    ]) {
        BranchFailure::Offline
    } else if contains(&[
        "authentication failed",
        "terminal prompts disabled",
        "permission denied (publickey",
        "could not read username",
        "could not read password",
        "returned error: 401",
    ]) {
        BranchFailure::SignInRequired
    } else if contains(&["couldn't find remote ref"]) {
        BranchFailure::Gone
    } else {
        BranchFailure::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_platform::ExitStatus;

    #[test]
    fn branch_fetch_classifies_git_and_ssh_refusals() {
        use BranchFailure::{Failed, Gone, Offline, SignInRequired, Timeout};
        for (stderr, reason) in [
            (
                "ssh: connect to host fixture port 22: Connection timed out",
                Timeout,
            ),
            ("fatal: unable to access URL: Operation timeout", Timeout),
            ("fatal: unable to access URL: Connection timeout", Timeout),
            (
                "fatal: unable to access URL: Could not resolve host: fixture",
                Offline,
            ),
            ("ssh: Could not resolve hostname fixture", Offline),
            (
                "ssh: connect to host fixture port 22: Network is unreachable",
                Offline,
            ),
            (
                "ssh: connect to host fixture port 22: No route to host",
                Offline,
            ),
            (
                "fatal: unable to access URL: Failed to connect to fixture",
                Offline,
            ),
            (
                "ssh: connect to host fixture port 22: Connection refused",
                Offline,
            ),
            ("fatal: Authentication failed for URL", SignInRequired),
            ("fatal: terminal prompts disabled", SignInRequired),
            (
                "git@fixture: Permission denied (publickey).",
                SignInRequired,
            ),
            ("fatal: could not read Username for URL", SignInRequired),
            ("fatal: could not read Password for URL", SignInRequired),
            (
                "fatal: The requested URL returned error: 401",
                SignInRequired,
            ),
            ("fatal: couldn't find remote ref refs/heads/removed", Gone),
            ("fatal: the remote end hung up unexpectedly", Failed),
        ] {
            let output = GitOutput {
                status: ExitStatus::UnixCode { code: 128 },
                stdout: Vec::new(),
                stderr_tail: stderr.to_owned(),
            };
            assert_eq!(network_failure(&output), reason, "{stderr}");
        }
        let elapsed = super::super::error("timeout", "Git reached its deadline", json!({}));
        assert_eq!(command_failure(elapsed), Timeout);
    }
}
