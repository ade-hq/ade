//! "Client stopped" (1.8): no process of the client's program whose home is this one. A process's
//! home is the value of the client's home variable in its environment, or the plain home when the
//! variable is absent. On Linux the core reads that one variable from `/proc/<pid>/environ` in
//! memory and keeps nothing else.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use super::Client;

/// A process environment that cannot be read, such as another user's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// The processes of the machine, as the gate needs them. The fixtures supply a fake one.
pub trait ProcessTable: Send + Sync {
    /// The process ids alive now.
    fn pids(&self) -> Vec<u32>;
    /// The programs a process runs, resolved: its executable, and for an interpreted script the
    /// script named first on its command line.
    fn programs(&self, pid: u32) -> Vec<PathBuf>;
    /// One variable of the process's environment. `Ok(None)` when it is not set, `Err` when the
    /// environment cannot be read (a process of another user).
    fn variable(&self, pid: u32, name: &str) -> Result<Option<OsString>, Unreadable>;
}

/// The variable a client reads its home from (accounts.md 1.2). Antigravity has none.
pub fn home_variable(client: Client) -> Option<&'static str> {
    match client {
        Client::ClaudeCode => Some("CLAUDE_CONFIG_DIR"),
        Client::Codex => Some("CODEX_HOME"),
        Client::QwenCode => Some("QWEN_HOME"),
        Client::Antigravity => None,
    }
}

/// A home and the programs of its client.
#[derive(Debug, Clone)]
pub struct ClientHome {
    pub client: Client,
    /// The home, canonical.
    pub home: PathBuf,
    /// The client's plain home, canonical: where a process without the variable runs.
    pub plain: PathBuf,
    /// The client's programs, canonical: the program the account resolved and, for the Codex npm
    /// launcher, its native executable (3.3).
    pub programs: Vec<PathBuf>,
}

fn resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// The ids of the client's processes whose home is this one.
pub fn processes_in_home(table: &dyn ProcessTable, home: &ClientHome) -> Vec<u32> {
    table
        .pids()
        .into_iter()
        .filter(|pid| {
            table
                .programs(*pid)
                .iter()
                .any(|program| home.programs.contains(program))
        })
        .filter(|pid| {
            let Some(name) = home_variable(home.client) else {
                return home.home == home.plain;
            };
            match table.variable(*pid, name) {
                Ok(Some(value)) => {
                    let value = PathBuf::from(value);
                    value.is_absolute() && resolved(&value) == home.home
                }
                Ok(None) => home.home == home.plain,
                Err(Unreadable) => false,
            }
        })
        .collect()
}

/// `/proc` on Linux.
pub struct ProcTable;

#[cfg(target_os = "linux")]
impl ProcessTable for ProcTable {
    fn pids(&self) -> Vec<u32> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect()
    }

    fn programs(&self, pid: u32) -> Vec<PathBuf> {
        let mut programs = Vec::new();
        if let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) {
            programs.push(exe);
        }
        if let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) {
            use std::os::unix::ffi::OsStrExt;
            programs.extend(
                line.split(|byte| *byte == 0)
                    .take(2)
                    .map(|argument| Path::new(std::ffi::OsStr::from_bytes(argument)))
                    .filter(|argument| argument.is_absolute())
                    .filter_map(|argument| std::fs::canonicalize(argument).ok()),
            );
        }
        programs
    }

    fn variable(&self, pid: u32, name: &str) -> Result<Option<OsString>, Unreadable> {
        use std::os::unix::ffi::OsStrExt;
        let environment = std::fs::read(format!("/proc/{pid}/environ")).map_err(|_| Unreadable)?;
        let prefix = format!("{name}=");
        Ok(environment
            .split(|byte| *byte == 0)
            .find_map(|entry| entry.strip_prefix(prefix.as_bytes()))
            .map(|value| std::ffi::OsStr::from_bytes(value).to_owned()))
    }
}

#[cfg(not(target_os = "linux"))]
impl ProcessTable for ProcTable {
    fn pids(&self) -> Vec<u32> {
        Vec::new()
    }

    fn programs(&self, _pid: u32) -> Vec<PathBuf> {
        Vec::new()
    }

    fn variable(&self, _pid: u32, _name: &str) -> Result<Option<OsString>, Unreadable> {
        Err(Unreadable)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    struct Table(BTreeMap<u32, (PathBuf, Option<&'static str>)>);

    impl ProcessTable for Table {
        fn pids(&self) -> Vec<u32> {
            self.0.keys().copied().collect()
        }

        fn programs(&self, pid: u32) -> Vec<PathBuf> {
            self.0
                .get(&pid)
                .map(|(exe, _)| vec![exe.clone()])
                .unwrap_or_default()
        }

        fn variable(&self, pid: u32, _name: &str) -> Result<Option<OsString>, Unreadable> {
            Ok(self
                .0
                .get(&pid)
                .and_then(|(_, home)| home.map(OsString::from)))
        }
    }

    #[test]
    fn only_the_clients_program_with_this_home_counts() {
        let home = ClientHome {
            client: Client::Codex,
            home: PathBuf::from("/d/accounts/codex/a1"),
            plain: PathBuf::from("/u/.codex"),
            programs: vec![PathBuf::from("/opt/codex")],
        };
        let table = Table(BTreeMap::from([
            (
                1,
                (PathBuf::from("/opt/codex"), Some("/d/accounts/codex/a1")),
            ),
            (
                2,
                (PathBuf::from("/opt/codex"), Some("/d/accounts/codex/a2")),
            ),
            (3, (PathBuf::from("/opt/codex"), None)),
            (4, (PathBuf::from("/bin/sh"), Some("/d/accounts/codex/a1"))),
        ]));
        assert_eq!(processes_in_home(&table, &home), vec![1]);
        let plain = ClientHome {
            home: PathBuf::from("/u/.codex"),
            ..home
        };
        assert_eq!(processes_in_home(&table, &plain), vec![3]);
    }
}
