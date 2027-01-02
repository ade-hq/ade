mod accounts;
pub mod ade_mcp;
mod agents;
mod ci;
pub mod cli;
pub mod clients;
mod control;
pub mod desktop_daily;
pub mod dialogue;
pub mod events;
#[doc(hidden)]
pub mod gateway;
pub mod git;
pub mod handover;
pub mod homes;
mod hosts;
pub mod installer;
pub mod ipc;
mod lan;
mod local_models;
pub mod log;
mod meetings;
mod meter;
pub mod pick;
pub mod project_run;
pub mod projects;
pub mod pty;
mod remote;
mod role_titles;
pub mod runtime_packages;
mod search;
mod settings;
pub mod speech;
pub mod store;
mod strictness;
pub mod supervisor;
mod tasks;
mod usage;
pub mod wire;

#[cfg(test)]
#[path = "../tests/fixtures/claude/question.rs"]
mod claude_answers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotImplemented;

impl std::fmt::Display for NotImplemented {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("not implemented")
    }
}

impl std::error::Error for NotImplemented {}

mod notifications;

pub use accounts::{codex, scan};
pub use agents::claude;
pub use agents::hook_main;
pub use agents::mcp;
pub use notifications::Language;
