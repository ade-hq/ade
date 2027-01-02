//! Which step counts for a task, and the policy it gives (strictness.md 2 and 3).

use std::cell::OnceCell;

use super::makers;
use crate::{
    ipc::internal,
    pick::Risk,
    store::{Store, StoreError, tasks::TaskRecord},
    tasks::TaskFault,
    wire::{
        strictness::{
            Strictness, StrictnessCare, StrictnessCi, StrictnessInForce, StrictnessReview,
            StrictnessSource, StrictnessStep, StrictnessTests, StrictnessValues,
        },
        tasks::{TaskCiChecks, TaskIndependence, TaskKind, TaskPolicy, TaskSummary, TaskTarget},
    },
};

/// What a task is judged by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InForce {
    /// None: no step counts, and the policy holds as the person set it.
    pub(crate) step: Option<StrictnessInForce>,
    /// The project's policy with the task's target and its step laid over it.
    pub(crate) policy: TaskPolicy,
    /// Whether the task or a parent names the target.
    own_target: bool,
    /// The branch whose step counts, when it is a branch's. A part can keep the step of its
    /// parent's branch and be merged elsewhere.
    pub(super) branch: String,
    /// The checks in `policy.ci` that only the branch the task is merged into asks for, where the
    /// step of the task or of a task above it asks for none. None: the branch adds none.
    pub(crate) destination_checks: Option<TaskCiChecks>,
}

impl InForce {
    pub(crate) fn show(self, summary: &mut TaskSummary) {
        summary.target = self.own_target.then_some(self.policy.target);
        summary.strictness = self.step;
        summary.destination_checks = self.destination_checks;
    }

    /// Whether the step itself asks for them, whatever the policy says.
    pub(super) fn asks_for_all_checks(&self) -> bool {
        let step = self.step.as_ref();
        step.is_some_and(|step| step.values.ci == StrictnessCi::All)
    }

    /// Whether any value asks for less than it did in `before`.
    pub(crate) fn looser_than(&self, before: &Self) -> bool {
        let (now, then) = (self.values(), before.values());
        now.tests < then.tests
            || now.review < then.review
            || now.rounds < then.rounds
            || now.care < then.care
            || now.ci < then.ci
    }

    fn values(&self) -> StrictnessValues {
        let step = self.step.as_ref();
        step.map_or_else(|| without_step(&self.policy), |step| step.values)
    }
}

/// What one task on the line from the topmost parent chose for itself.
#[derive(Debug, Clone, Default)]
pub(crate) struct Link {
    pub(crate) target: Option<TaskTarget>,
    pub(crate) strictness: Option<Strictness>,
}

/// The steps of one project, read once for any number of its tasks.
pub(crate) struct Steps {
    policy: TaskPolicy,
    project: Option<Strictness>,
    branches: Vec<(String, Strictness)>,
    /// Counted for the first task it matters to.
    two_makers: OnceCell<bool>,
    previous_presets: bool,
}

impl Steps {
    /// None as long as nobody read or set the project's policy.
    pub(crate) fn load(store: &Store, project: &str) -> Result<Option<Self>, StoreError> {
        store
            .task_policy(project)?
            .map(|policy| Self::over(store, project, policy))
            .transpose()
    }

    pub(crate) fn over(
        store: &Store,
        project: &str,
        policy: TaskPolicy,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            policy,
            project: store.project_strictness(project)?,
            branches: store.strict_branches(project)?,
            two_makers: OnceCell::new(),
            previous_presets: false,
        })
    }

    pub(super) fn previous_presets(mut self) -> Self {
        self.previous_presets = true;
        self
    }

    /// The project's policy as the person set it, without a step.
    pub(crate) fn policy(&self) -> &TaskPolicy {
        &self.policy
    }

    /// For a task by its kind, its parent and what it chose itself. At `usual` money and data get a
    /// reviewer of another maker where the project has one.
    pub(crate) fn task(
        &self,
        store: &Store,
        task: &TaskSummary,
        own: Link,
    ) -> Result<InForce, StoreError> {
        let mut judged = self.under_kind(store, task.parent_id.as_deref(), own, task.kind)?;
        if task.kind == TaskKind::Critical
            && self.critical_apart(store, &task.project_id, &judged)?
            && let Some(step) = &mut judged.step
        {
            step.values.review = StrictnessReview::Vendor;
            judged.policy.independence = TaskIndependence::Vendor;
        }
        Ok(judged)
    }

    pub(super) fn of(&self, store: &Store, task: &TaskRecord) -> Result<InForce, StoreError> {
        let own = Link {
            target: task.own_target.clone(),
            strictness: task.own_strictness.clone(),
        };
        self.task(store, &task.summary, own)
    }

    /// Whether a critical task gets a reviewer of another maker here and the others do not.
    pub(super) fn critical_apart(
        &self,
        store: &Store,
        project: &str,
        judged: &InForce,
    ) -> Result<bool, StoreError> {
        let asks = judged.step.as_ref().is_some_and(|step| {
            step.values.review == StrictnessReview::Session
                && step.values.care >= StrictnessCare::Ask
        });
        Ok(asks && self.two_makers(store, project)?)
    }

    /// Review rules for a task being created or for an existing task.
    pub(crate) fn under_kind(
        &self,
        store: &Store,
        parent: Option<&str>,
        own: Link,
        kind: TaskKind,
    ) -> Result<InForce, StoreError> {
        let mut line = store.task_parents(parent)?;
        line.push(own);
        self.for_kind(line, kind == TaskKind::Critical)
    }

    /// Commit and folder rules, before there is a task kind to apply.
    pub(crate) fn under(
        &self,
        store: &Store,
        parent: Option<&str>,
        own: Link,
    ) -> Result<InForce, StoreError> {
        self.under_kind(store, parent, own, TaskKind::Routine)
    }

    fn two_makers(&self, store: &Store, project: &str) -> Result<bool, StoreError> {
        if let Some(counted) = self.two_makers.get() {
            return Ok(*counted);
        }
        let two = makers(store, project)?.len() > 1;
        Ok(*self.two_makers.get_or_init(|| two))
    }

    /// For the last task of `line`, which begins with its topmost parent.
    pub(crate) fn in_force(&self, line: Vec<Link>) -> Result<InForce, StoreError> {
        self.for_kind(line, false)
    }

    fn for_kind(&self, line: Vec<Link>, critical: bool) -> Result<InForce, StoreError> {
        let mut target = self.policy.target.clone();
        let mut own_target = false;
        let mut branch = target.branch.clone();
        let mut step = None;
        for (depth, link) in line.into_iter().enumerate() {
            let moved = link
                .target
                .as_ref()
                .is_some_and(|own| own.branch != target.branch);
            if let Some(own) = link.target {
                target = own;
                own_target = true;
            }
            step = if let Some(own) = &link.strictness {
                Some(self.counted(own, StrictnessSource::Task, critical)?)
            } else if depth == 0 {
                self.place(&target.branch, critical)?
            } else {
                let above = step.map(from_parent);
                if moved {
                    self.stricter(above, self.place(&target.branch, critical)?)
                } else {
                    above
                }
            };
            if depth == 0 || step == self.place(&target.branch, critical)? {
                branch.clone_from(&target.branch);
            }
        }
        let mut policy = self.policy.clone();
        policy.target = target;
        let mut destination_checks = None;
        if let Some(step) = &step {
            lay(&mut policy, &step.values);
            let of_place = matches!(
                step.source,
                StrictnessSource::Branch | StrictnessSource::Project
            );
            // What a task chose for itself, or took from a task above it, does not take away the
            // checks of the branch it is merged into. The hand-in keeps the rule of the step.
            if !of_place && policy.ci == TaskCiChecks::None {
                let mut place = self.policy.clone();
                if let Some(held) = self.place(&policy.target.branch, critical)? {
                    lay(&mut place, &held.values);
                }
                if place.ci != TaskCiChecks::None {
                    policy.ci.clone_from(&place.ci);
                    destination_checks = Some(place.ci);
                }
            }
        }
        Ok(InForce {
            step,
            policy,
            own_target,
            branch,
            destination_checks,
        })
    }

    /// For a role without a task, by the branch checked out in its folder.
    pub(super) fn folder(&self, branch: Option<&str>) -> Result<InForce, StoreError> {
        let target = branch
            .filter(|branch| self.branches.iter().any(|(name, _)| name == branch))
            .map(|branch| TaskTarget {
                branch: branch.into(),
                remote: None,
            });
        self.in_force(vec![Link {
            target,
            strictness: None,
        }])
    }

    fn place(&self, branch: &str, critical: bool) -> Result<Option<StrictnessInForce>, StoreError> {
        let held = self.branches.iter().find(|(name, _)| name == branch);
        match (held, &self.project) {
            (Some((_, held)), _) => self
                .counted(held, StrictnessSource::Branch, critical)
                .map(Some),
            (None, Some(held)) => self
                .counted(held, StrictnessSource::Project, critical)
                .map(Some),
            (None, None) => Ok(None),
        }
    }

    fn counted(
        &self,
        held: &Strictness,
        source: StrictnessSource,
        critical: bool,
    ) -> Result<StrictnessInForce, StoreError> {
        let mut values = held_values(held)?;
        if self.previous_presets {
            match held.step {
                StrictnessStep::Careful => values.tests = StrictnessTests::First,
                StrictnessStep::Maximum => {
                    values.review = StrictnessReview::Several;
                    values.care = StrictnessCare::Full;
                }
                _ => {}
            }
        } else if critical {
            match held.step {
                StrictnessStep::Usual => values.rounds = 4,
                StrictnessStep::Careful => values = values_for_maximum(),
                _ => {}
            }
        }
        Ok(StrictnessInForce {
            step: held.step,
            source,
            values,
            by: held.by.clone(),
            at: held.at.clone(),
        })
    }

    /// A part that is merged elsewhere than its parent loosens neither of the two places. One
    /// without a step counts with what its policy asks for. When both ask for the same, the step
    /// stays, since money and data go by it (`task`).
    fn stricter(
        &self,
        above: Option<StrictnessInForce>,
        place: Option<StrictnessInForce>,
    ) -> Option<StrictnessInForce> {
        let plain = without_step(&self.policy);
        let a = above.as_ref().map_or(plain, |step| step.values);
        let b = place.as_ref().map_or(plain, |step| step.values);
        let values = StrictnessValues {
            tests: a.tests.max(b.tests),
            review: a.review.max(b.review),
            rounds: a.rounds.max(b.rounds),
            care: a.care.max(b.care),
            ci: a.ci.max(b.ci),
        };
        if values == b && (place.is_some() || values != a) {
            return place;
        }
        if values == a {
            return above;
        }
        let later = above
            .into_iter()
            .chain(place)
            .max_by(|one, other| one.at.cmp(&other.at))?;
        Some(StrictnessInForce {
            step: named(&values),
            source: StrictnessSource::Mixed,
            values,
            by: later.by,
            at: later.at,
        })
    }
}

pub(crate) fn in_force(store: &Store, task: &TaskRecord) -> Result<InForce, TaskFault> {
    judge(store, task)
        .map_err(crate::store::dispatch_journal::at!())?
        .ok_or_else(internal)
}

/// Puts what counts for the task into its summary.
pub(crate) fn show(store: &Store, task: &mut TaskRecord) -> Result<(), StoreError> {
    if let Some(judged) = judge(store, task)? {
        judged.show(&mut task.summary);
    }
    Ok(())
}

/// None as long as the project has no policy.
pub(crate) fn judge(store: &Store, task: &TaskRecord) -> Result<Option<InForce>, StoreError> {
    Steps::load(store, &task.summary.project_id)?
        .map(|steps| steps.of(store, task))
        .transpose()
}

/// The checks a task asks for before a merge, by the step its summary shows and by the branch it is
/// merged into.
pub(crate) fn merge_checks(policy: &TaskPolicy, task: &TaskSummary) -> TaskCiChecks {
    let mut policy = policy.clone();
    if let Some(step) = &task.strictness {
        lay(&mut policy, &step.values);
    }
    match &task.destination_checks {
        Some(kept) if policy.ci == TaskCiChecks::None => kept.clone(),
        _ => policy.ci,
    }
}

/// The risk of a start for a task on this step when nobody names one. None: as its kind has it.
pub(crate) fn risk(kind: TaskKind, step: StrictnessStep) -> Option<Risk> {
    match step {
        StrictnessStep::Maximum => Some(Risk::High),
        StrictnessStep::Draft | StrictnessStep::Fast if kind != TaskKind::Critical => {
            Some(Risk::Low)
        }
        _ => None,
    }
}

/// The table of strictness.md 2. None for `own`, which holds its values itself.
pub(crate) fn values(step: StrictnessStep) -> Option<StrictnessValues> {
    use StrictnessStep::{Careful, Draft, Fast, Maximum, Own, Usual};
    use {
        StrictnessCare as Care, StrictnessCi as Ci, StrictnessReview as Review,
        StrictnessTests as Tests,
    };
    let (tests, review, rounds, care, ci) = match step {
        Draft => (Tests::None, Review::None, 1, Care::Go, Ci::Skip),
        Fast => (Tests::None, Review::Session, 1, Care::Look, Ci::Skip),
        Usual => (Tests::OwnChange, Review::Session, 2, Care::Ask, Ci::Project),
        Careful => (Tests::OwnChange, Review::Vendor, 2, Care::Plan, Ci::All),
        Maximum => return Some(values_for_maximum()),
        Own => return None,
    };
    Some(StrictnessValues {
        tests,
        review,
        rounds,
        care,
        ci,
    })
}

fn values_for_maximum() -> StrictnessValues {
    StrictnessValues {
        tests: StrictnessTests::First,
        review: StrictnessReview::Vendor,
        rounds: 4,
        care: StrictnessCare::Plan,
        ci: StrictnessCi::All,
    }
}

pub(super) fn named(given: &StrictnessValues) -> StrictnessStep {
    use StrictnessStep::{Careful, Draft, Fast, Maximum, Own, Usual};
    [Draft, Fast, Usual, Careful, Maximum]
        .into_iter()
        .find(|step| values(*step).as_ref() == Some(given))
        .unwrap_or(Own)
}

pub(super) fn held_values(held: &Strictness) -> Result<StrictnessValues, StoreError> {
    values(held.step)
        .or(held.own)
        .ok_or(StoreError::InvalidData("a step of its own without values"))
}

fn from_parent(mut step: StrictnessInForce) -> StrictnessInForce {
    if step.source == StrictnessSource::Task {
        step.source = StrictnessSource::Parent;
    }
    step
}

/// What a place without a step asks for, to compare it with one. Only the policy is a lock there;
/// the tests and the care are those of `usual`.
fn without_step(policy: &TaskPolicy) -> StrictnessValues {
    StrictnessValues {
        tests: StrictnessTests::OwnChange,
        review: review_of(policy.independence),
        rounds: policy.max_review_rounds,
        care: StrictnessCare::Ask,
        ci: StrictnessCi::Project,
    }
}

pub(super) fn review_of(independence: TaskIndependence) -> StrictnessReview {
    match independence {
        TaskIndependence::None => StrictnessReview::None,
        TaskIndependence::Role => StrictnessReview::Session,
        TaskIndependence::Vendor => StrictnessReview::Vendor,
    }
}

/// What the values do to the policy (strictness.md 2).
pub(super) fn lay(policy: &mut TaskPolicy, values: &StrictnessValues) {
    policy.independence = match values.review {
        StrictnessReview::None => TaskIndependence::None,
        StrictnessReview::Session => TaskIndependence::Role,
        StrictnessReview::Vendor | StrictnessReview::Several => TaskIndependence::Vendor,
    };
    if values.review == StrictnessReview::None {
        // Without a review no report can name a file.
        policy.require_files_named = false;
    }
    policy.max_review_rounds = values.rounds;
    match values.ci {
        StrictnessCi::Skip => {
            policy.ci = TaskCiChecks::None;
            policy.handin.ci = TaskCiChecks::None;
        }
        StrictnessCi::All if policy.ci == TaskCiChecks::None => policy.ci = TaskCiChecks::All,
        StrictnessCi::Project | StrictnessCi::All => {}
    }
}

#[cfg(test)]
mod tests;
