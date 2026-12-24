//! How strictly agents work, and how they are told (strictness.md).

mod in_force;
pub(crate) mod text;

pub(crate) use in_force::{InForce, Link, Steps, in_force, show};
