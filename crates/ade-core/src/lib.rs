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
mod strictness;
pub mod supervisor;
mod tasks;
mod usage;
pub mod wire;

/// ADE-859 probe only: takes a check out of the product from the point where a case holds a look.
#[cfg(test)]
pub(crate) mod w859 {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    static ARMED: AtomicBool = AtomicBool::new(false);
    static LAST: Mutex<String> = Mutex::new(String::new());

    pub(crate) fn arm(armed: bool) {
        ARMED.store(armed, Ordering::SeqCst);
    }

    pub(crate) fn off(check: &str) -> bool {
        ARMED.load(Ordering::SeqCst)
            && std::env::var("W859_OFF").is_ok_and(|off| off.split(',').any(|one| one == check))
    }

    /// A line that repeats the last one is left out.
    pub(crate) fn say(line: String) {
        let mut last = LAST.lock().expect("probe line poisoned");
        if *last != line {
            eprintln!("{line}");
            *last = line;
        }
    }
}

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
