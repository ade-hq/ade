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
    client.home_variable()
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
            home.programs.is_empty()
                || table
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
                // Without the client's programs, only a process that names this home counts.
                Ok(None) => !home.programs.is_empty() && home.home == home.plain,
                Err(Unreadable) => false,
            }
        })
        .collect()
}

/// `/proc` on Linux. Elsewhere it lists nothing; the platform cards bring their own tables.
pub struct ProcTable;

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
            programs.extend(
                line.split(|byte| *byte == 0)
                    .take(2)
                    .filter_map(|argument| std::str::from_utf8(argument).ok())
                    .map(Path::new)
                    .filter(|argument| argument.is_absolute())
                    .filter_map(|argument| std::fs::canonicalize(argument).ok()),
            );
        }
        programs
    }

    fn variable(&self, pid: u32, name: &str) -> Result<Option<OsString>, Unreadable> {
        let environment = std::fs::read(format!("/proc/{pid}/environ")).map_err(|_| Unreadable)?;
        let prefix = format!("{name}=");
        Ok(environment
            .split(|byte| *byte == 0)
            .find_map(|entry| entry.strip_prefix(prefix.as_bytes()))
            .and_then(|value| String::from_utf8(value.to_vec()).ok())
            .map(OsString::from))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    struct Table(BTreeMap<u32, (PathBuf, Option<PathBuf>)>);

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
                .and_then(|(_, home)| home.clone().map(PathBuf::into_os_string)))
        }
    }

    /// A Unix absolute path as an absolute path of this platform: the gate counts only a home
    /// variable that is absolute, and on Windows that needs a drive.
    fn absolute(unix: &str) -> PathBuf {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            PathBuf::from(format!("C:{}", unix.replace('/', "\\")))
        } else {
            PathBuf::from(unix)
        }
    }

    #[test]
    fn only_the_clients_program_with_this_home_counts() {
        let (codex, shell) = (absolute("/opt/codex"), absolute("/bin/sh"));
        let (own, other) = (
            absolute("/d/accounts/codex/a1"),
            absolute("/d/accounts/codex/a2"),
        );
        let home = ClientHome {
            client: Client::Codex,
            home: own.clone(),
            plain: absolute("/u/.codex"),
            programs: vec![codex.clone()],
        };
        let table = Table(BTreeMap::from([
            (1, (codex.clone(), Some(own.clone()))),
            (2, (codex.clone(), Some(other))),
            (3, (codex, None)),
            (4, (shell, Some(own))),
        ]));
        assert_eq!(processes_in_home(&table, &home), vec![1]);
        let plain = ClientHome {
            home: absolute("/u/.codex"),
            ..home
        };
        assert_eq!(processes_in_home(&table, &plain), vec![3]);
    }
}
