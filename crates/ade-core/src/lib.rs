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
pub use agents::hook_main;
pub use agents::mcp;
pub use notifications::Language;

/// Probe only: what happened to a terminal, an account or a core, in order.
static PROBE_LOG: std::sync::Mutex<Vec<(std::time::Instant, String, String)>> =
    std::sync::Mutex::new(Vec::new());

pub(crate) fn probe_note(tag: &str, text: String) {
    let mut log = PROBE_LOG.lock().unwrap_or_else(|one| one.into_inner());
    log.push((std::time::Instant::now(), tag.to_owned(), text));
}

#[cfg(test)]
pub(crate) fn probe_lines(tags: &[&str], back: std::time::Duration) -> Vec<String> {
    let now = std::time::Instant::now();
    let log = PROBE_LOG.lock().unwrap_or_else(|one| one.into_inner());
    log.iter()
        .filter(|(at, tag, _)| tags.contains(&tag.as_str()) && now.duration_since(*at) < back)
        .map(|(at, tag, text)| {
            let ago = now.duration_since(*at).as_micros();
            format!("-{ago} us {} {text}", &tag[tag.len().saturating_sub(6)..])
        })
        .collect()
}
