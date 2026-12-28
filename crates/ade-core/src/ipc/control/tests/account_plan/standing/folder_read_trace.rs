use std::{ffi::OsStr, path::Path, sync::Mutex, time::Instant};

use ade_platform::fake::ProcCtx;

pub(super) struct Reads {
    start: Instant,
    entries: Mutex<Vec<Reading>>,
}

struct Reading {
    fixture: &'static str,
    command: &'static str,
    account: &'static str,
    pid: u32,
    opened_ms: u128,
    closed_ms: Option<u128>,
}

pub(super) struct Open<'a> {
    reads: &'a Reads,
    index: usize,
}

pub(super) fn account(folder: &Path) -> &'static str {
    match folder.file_name().and_then(OsStr::to_str) {
        Some("first") => "first",
        Some("second") => "second",
        _ => "other",
    }
}

impl Reads {
    pub(super) fn new() -> Self {
        Self {
            start: Instant::now(),
            entries: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn open(
        &self,
        fixture: &'static str,
        ctx: &ProcCtx,
        args: &[&str],
    ) -> Option<Open<'_>> {
        let command = match args {
            ["mcp", "serve"] => "mcp serve",
            ["auth", "status"] => "auth status",
            ["--safe-mode", "auth", "status"] => "--safe-mode auth status",
            ["--version"] => "--version",
            ["--safe-mode", ..] => "--safe-mode (stream)",
            _ => return None,
        };
        let account = ctx
            .environment()
            .get(OsStr::new("CLAUDE_CONFIG_DIR"))
            .map_or("none", |folder| account(Path::new(folder)));
        let mut entries = self.entries.lock().unwrap();
        let index = entries.len();
        entries.push(Reading {
            fixture,
            command,
            account,
            pid: ctx.pid(),
            opened_ms: self.start.elapsed().as_millis(),
            closed_ms: None,
        });
        Some(Open { reads: self, index })
    }

    pub(super) fn print(&self, phase: &str) {
        for reader in self.entries.lock().unwrap().iter() {
            println!(
                "folder reader: phase={phase} fixture={} command={:?} account={} pid={} opened_ms={} closed_ms={:?}",
                reader.fixture,
                reader.command,
                reader.account,
                reader.pid,
                reader.opened_ms,
                reader.closed_ms
            );
        }
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.reads.entries.lock().unwrap()[self.index].closed_ms =
            Some(self.reads.start.elapsed().as_millis());
    }
}
