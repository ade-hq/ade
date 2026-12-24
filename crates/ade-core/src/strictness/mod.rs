//! How strictly agents work, and how they are told (strictness.md).

mod chosen;
mod commits;
mod in_force;
mod makers;
pub(crate) mod text;

pub(crate) use chosen::{asks_for_checks, get, save, set, shown, usual};
pub(crate) use commits::{Commits, Offer, folder_target, strictest};
pub(crate) use in_force::{InForce, Link, Steps, in_force, judge, merge_checks, risk, show};
pub(crate) use makers::makers;
