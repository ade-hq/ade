//! Native client, account, model and effort selection (docs/contracts/pick.md, R4).
//!
//! `policy` reads and validates the owner's policy file. `evaluate` picks a tuple from a
//! snapshot of the project's effective account plan. Nothing here starts an agent.

mod bans;
mod evaluate;
pub(crate) mod pace;
mod policy;
mod room;
#[cfg(test)]
mod tests;

pub(crate) use bans::{Allowed, Ban, Runs};
pub use evaluate::{
    Blocker, Candidate, CapacityBlock, Decision, Exception, Failure, Hold, Inputs, Intent, Lifts,
    LimitStop, Named, Need, Outcome, Pace, PlanAccount, Pool, Prior, Profile, RecentStart, Request,
    Reserve, Review, ReviewInput, Selection, SessionUse, SlowReason, SlowedFrom, Snapshot,
    Successor, Tuple, WeekSpare, WindowUse, evaluate,
};
pub(crate) use evaluate::{
    CAPACITY_BLOCK_MS, CLIENT_NOT_IN_TABLE, ForNewWorkers, HOSTED_MODELS, NO_ACCOUNT_IN_PLAN,
    NO_ELIGIBLE_OPTION, OVERLOADED, current_slowdown, evaluate_with_account_check,
    may_be_one_model,
};
pub use policy::{
    AccountRule, ActivePolicy, ClaudeReserve, ENGINE_VERSION, Effort, Kind, MAX_POLICY_BYTES,
    OverflowRule, OwnerPolicy, POLICY_FILE, PausedModel, PickOption, Policy, PolicyError,
    ProjectRule, Revision, Risk, load,
};
pub(crate) use policy::{
    PublishError, StagedPolicy, damaged_copy, for_edit, keep_damaged, named_reviewers,
    paused_projects, stage,
};
pub use room::{Purpose, Room};

/// What a test does right after the next choice for a project, given the chosen account, where a
/// person can change a hold before the start is admitted.
#[cfg(test)]
pub(crate) mod after_choice {
    use std::{collections::BTreeMap, sync::Mutex};

    type Step = Box<dyn FnOnce(&str) + Send>;

    static STEPS: Mutex<BTreeMap<String, Step>> = Mutex::new(BTreeMap::new());

    pub(crate) fn set(project: &str, step: impl FnOnce(&str) + Send + 'static) {
        let mut steps = STEPS.lock().unwrap();
        steps.insert(project.into(), Box::new(step));
    }

    pub(crate) fn run(project: &str, account: &str) {
        let step = STEPS.lock().unwrap().remove(project);
        if let Some(step) = step {
            step(account);
        }
    }
}
