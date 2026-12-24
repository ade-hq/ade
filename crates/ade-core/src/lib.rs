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
pub mod pick;
pub mod project_run;
pub mod projects;
pub mod pty;
mod remote;
pub mod runtime_packages;
mod search;
mod settings;
pub mod store;
pub mod supervisor;
mod tasks;
mod usage;
pub mod wire;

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

/// Probe only: whether this run asks for this change (`ADE_PROBE`, parted by commas).
pub(crate) fn probe(name: &str) -> bool {
    std::env::var("ADE_PROBE").is_ok_and(|all| all.split(',').any(|one| one == name))
}

/// Probe only: one line into the file that the loop reads after each run.
#[cfg(test)]
pub(crate) fn probe_out(line: &str) {
    use std::io::Write as _;
    if let Some(path) = std::env::var_os("ADE_PROBE_FILE") {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        let _ = file.and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()));
    }
}
pub use agents::hook_main;
pub use agents::mcp;
pub use notifications::Language;
