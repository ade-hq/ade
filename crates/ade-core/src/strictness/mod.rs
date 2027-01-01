//! How strictly agents work, and how they are told (strictness.md).

mod changed;
mod chosen;
mod commits;
mod in_force;
mod makers;
mod same_maker;
pub(crate) mod text;
mod told;

pub(crate) use changed::{Heard, before, presets_upgraded};
pub(crate) use chosen::{
    Proposal, accepted, asks_for_checks, choices, get, propose, proposed, proposed_for_task, save,
    set, set_task, shown, task_step, usual,
};
pub(crate) use commits::{Commits, Offer, folder_target, strictest};
pub(crate) use in_force::{InForce, Link, Steps, in_force, judge, merge_checks, risk, show};
pub(crate) use makers::{by_account, makers};
pub(crate) use same_maker::{another_maker, same_maker};
pub(crate) use told::{at_launch, checks_of_task, in_brief};
