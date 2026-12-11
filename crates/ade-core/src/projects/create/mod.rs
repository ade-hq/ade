//! A new local project from the wizard (projects.md, core IPC §15). This card holds the planner
//! and the views of a creation; the steps, recovery and cancel come with the next card.

mod plan;
mod view;

pub(crate) use plan::plan;
pub(crate) use view::{creation_view, mode_and_creation};

/// The first commit's subject and the trailer that marks a repository as this creation's own
/// (projects.md 3 and 7.2).
pub(crate) const INITIAL_COMMIT: &str = "Initial commit";
pub(crate) const TRAILER: &str = "ADE-Create";

/// The author of the first commit when the owner's global Git config has no complete identity: one
/// name and an address under the reserved `.invalid` domain (RFC 2606), projects.md 3.
pub(crate) const FALLBACK_NAME: &str = "ADE";
pub(crate) const FALLBACK_EMAIL: &str = "ade@example.invalid";
