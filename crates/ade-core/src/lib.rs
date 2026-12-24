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

/// Probe only: terminals the core restarted and types into at its next look.
#[cfg(test)]
pub(crate) static PROBE_TYPES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Probe only: what happened to a terminal, an account or a core, in order.
static PROBE_LOG: std::sync::Mutex<Vec<(std::time::Instant, String, String)>> =
    std::sync::Mutex::new(Vec::new());

pub(crate) fn probe_note(tag: &str, text: String) {
    let mut log = PROBE_LOG.lock().unwrap_or_else(|one| one.into_inner());
    log.push((std::time::Instant::now(), tag.to_owned(), text));
}

/// Probe only: whether this run asks for this change (`ADE_PROBE`, parted by commas).
pub(crate) fn probe(name: &str) -> bool {
    std::env::var("ADE_PROBE").is_ok_and(|all| all.split(',').any(|one| one == name))
}

/// Probe only: one line into the file that the loop reads after each run.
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

/// Probe only: a value a test helper writes into a generation, and the one it had.
#[derive(Clone)]
pub(crate) struct ProbeWrite {
    pub(crate) tag: String,
    pub(crate) generation: i64,
    pub(crate) path: String,
    pub(crate) before: Option<String>,
    pub(crate) value: String,
    pub(crate) case: String,
    pub(crate) at: std::time::Instant,
}

pub(crate) static PROBE_WRITES: std::sync::Mutex<Vec<ProbeWrite>> =
    std::sync::Mutex::new(Vec::new());

/// Probe only: the latest write of one path of one generation, or of one account's reading.
#[cfg(test)]
pub(crate) fn probe_write(
    tag: &str,
    generation: i64,
    path: &str,
    before: Option<String>,
    value: &str,
) {
    let mut writes = PROBE_WRITES.lock().unwrap_or_else(|one| one.into_inner());
    writes.retain(|one| one.tag != tag || one.generation != generation || one.path != path);
    writes.push(ProbeWrite {
        tag: tag.into(),
        generation,
        path: path.into(),
        before,
        value: value.into(),
        case: std::thread::current().name().unwrap_or("?").into(),
        at: std::time::Instant::now(),
    });
}

pub(crate) fn probe_writes(tag: &str, generation: i64) -> Vec<ProbeWrite> {
    let writes = PROBE_WRITES.lock().unwrap_or_else(|one| one.into_inner());
    let of_this = |one: &&ProbeWrite| one.tag == tag && one.generation == generation;
    writes.iter().filter(of_this).cloned().collect()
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
