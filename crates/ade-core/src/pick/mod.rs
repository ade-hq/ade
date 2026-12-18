//! Native client, account, model and effort selection (docs/contracts/pick.md, R4).
//!
//! `policy` reads and validates the owner's policy file. `evaluate` picks a tuple from a
//! snapshot of the project's effective account plan. Nothing here starts an agent.

mod evaluate;
mod policy;
#[cfg(test)]
mod tests;

pub(crate) use evaluate::evaluate_with_account_check;
pub use evaluate::{
    Blocker, Candidate, CapacityBlock, Decision, Exception, Failure, Hold, Inputs, Intent, Lifts,
    LimitStop, Need, Outcome, Pace, PlanAccount, Pool, Prior, Profile, RecentStart, Request,
    Reserve, Review, ReviewInput, Selection, SessionUse, Snapshot, Tuple, WindowUse, evaluate,
};
pub(crate) use policy::for_edit;
pub use policy::{
    AccountRule, ActivePolicy, ClaudeReserve, ENGINE_VERSION, Effort, Kind, MAX_POLICY_BYTES,
    OverflowRule, OwnerPolicy, POLICY_FILE, PausedModel, PickOption, Policy, PolicyError,
    ProjectRule, Revision, Risk, load,
};
