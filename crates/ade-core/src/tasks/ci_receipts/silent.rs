//! Whether a commit without checks will still get any (tasks.md 5.3). What cannot be read counts
//! as a check that may come.

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};

use super::Target;
use crate::{
    git::{MergeRead, fetched_ref},
    hosts::{HostError, Place, ProjectBinding},
    store::{ProjectRecord, Store, StoreError},
    strictness::Commits,
    supervisor::Service,
};

/// An app outside GitHub Actions opens its suite with the push and may add its checks minutes
/// later.
const LATE_MS: i64 = 10 * 60 * 1000;
/// How long the background uses "nothing reports here" again for the same tip of a target branch.
const TIP_PERIOD: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(super) struct Memory {
    /// The last answer for each branch that work goes to, by project and reference.
    tips: HashMap<(String, String), Tip>,
    /// The commits that wait for nothing, since their repository has no checks.
    commits: HashSet<Target>,
}

struct Tip {
    sha: String,
    reports: bool,
    read: Instant,
}

impl Memory {
    pub(super) fn note(&mut self, target: &Target, no_checks: bool) {
        if no_checks {
            self.commits.insert(target.clone());
        } else {
            self.commits.remove(target);
        }
    }

    pub(super) fn has(&self, target: &Target) -> bool {
        self.commits.contains(target)
    }

    pub(super) fn retain(&mut self, known: impl Fn(&Target) -> bool) {
        self.commits.retain(known);
    }
}

/// Asked only for a commit without a single check. The workflow files are read here, so a
/// repository that has them costs no request. `background`: nobody decides by the answer.
pub(super) fn expected(
    service: &Service,
    store: &Mutex<Store>,
    project: &ProjectRecord,
    binding: &ProjectBinding,
    target: &Target,
    at: i64,
    background: bool,
) -> Result<bool, HostError> {
    let repo = MergeRead {
        runner: &service.git,
        path: project.canonical_path.as_path(),
    };
    let mut tips = Vec::new();
    for reference in references(store, target).map_err(|_| HostError::ProviderUnavailable)? {
        // A branch that was never fetched says nothing about its workflows.
        let tip = repo
            .resolve(&reference)
            .map_err(|_| HostError::ProviderUnavailable)?
            .ok_or(HostError::Stale)?;
        tips.push((reference, tip));
    }
    // A pull request runs the workflows of its merge with the target, so both sides count.
    for commit in tips.iter().map(|(_, tip)| tip).chain([&target.head]) {
        let workflow = repo.has_workflow(commit);
        if workflow.map_err(|_| HostError::ProviderUnavailable)? {
            return Ok(true);
        }
    }
    for (reference, tip) in tips {
        if tip_reports(
            service,
            binding,
            &target.project,
            reference,
            tip,
            background,
        )? {
            return Ok(true);
        }
    }
    let place = Place::Commit {
        young_since: at.saturating_sub(LATE_MS),
    };
    service
        .hosts
        .reports(&service.platform, binding, &target.head, place)
}

/// The branches that the work on a commit goes to.
fn references(store: &Mutex<Store>, target: &Target) -> Result<Vec<String>, StoreError> {
    let store = store.lock().expect("store poisoned");
    let mut commits = Commits::one(&store, &target.project, &target.head)?;
    let mut targets = commits.targets(&target.project, &target.head)?;
    if targets.is_empty() {
        // Nobody offers it yet, as while a hand-in is judged.
        let policy = commits.policy(&target.project)?;
        targets.extend(policy.map(|policy| policy.target.clone()));
    }
    let mut references: Vec<_> = targets.iter().map(fetched_ref).collect();
    references.sort_unstable();
    references.dedup();
    Ok(references)
}

/// What reports on the tip of the target branch will report on the commit too. A tip that has
/// something keeps its answer. One that has nothing yet is asked about again, for a merge or a
/// hand-in each time, since the first report comes some time after the push.
fn tip_reports(
    service: &Service,
    binding: &ProjectBinding,
    project: &str,
    reference: String,
    sha: String,
    background: bool,
) -> Result<bool, HostError> {
    let memory = &service.ci_receipts.silent;
    let key = (project.to_owned(), reference);
    if let Some(tip) = memory.lock().expect("CI memory poisoned").tips.get(&key)
        && tip.sha == sha
        && (tip.reports || background && tip.read.elapsed() < TIP_PERIOD)
    {
        return Ok(tip.reports);
    }
    let reports = service
        .hosts
        .reports(&service.platform, binding, &sha, Place::Target)?;
    let tip = Tip {
        sha,
        reports,
        read: Instant::now(),
    };
    let mut memory = memory.lock().expect("CI memory poisoned");
    memory.tips.insert(key, tip);
    Ok(reports)
}
