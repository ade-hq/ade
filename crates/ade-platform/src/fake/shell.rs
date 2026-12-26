//! The fake shells (contract section 5): one login shell, an environment built from the test
//! process's PATH with the fake home and the Unix locale fallback (5.4), and a PATH search that also
//! finds the programs registered with the fake machine.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;

use super::{Instance, program};
use crate::api::shell::{BaseEnvironment, EnvSource, ShellInfo, ShellKind, Shells};
use crate::error::PlatformError;
use crate::types::Environment;

pub(crate) struct FakeShells {
    inst: Arc<Instance>,
}

impl FakeShells {
    pub(crate) fn new(inst: Arc<Instance>) -> Self {
        FakeShells { inst }
    }
}

fn names_utf8(value: Option<&OsStr>) -> bool {
    value
        .and_then(OsStr::to_str)
        .is_some_and(|v| v.to_ascii_uppercase().replace('-', "").contains("UTF8"))
}

impl Shells for FakeShells {
    /// The login shell at `<root>/bin/bash`. A real default shell is an absolute path (5.1), and
    /// a path under the fake's root is absolute on every host, where `/bin/bash` is not on
    /// Windows. A test that starts the default shell registers its program at this path.
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        Ok(ShellInfo {
            kind: ShellKind::Bash,
            program: self.inst.root.join("bin").join("bash"),
            args: vec![OsString::from("-l")],
            version: None,
        })
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        Ok(vec![self.default_shell()?])
    }

    fn claude_registry_policy_seen(&self) -> bool {
        self.inst.faults().claude_registry_policy_seen
    }

    fn base_environment(&self, _refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut env = Environment::new();
        if let Some(path) = std::env::var_os("PATH") {
            env.set("PATH", path);
        }
        env.set("HOME", self.inst.root.join("home").into_os_string());
        // ADE-49: a Windows profile block names `ProgramFiles`, where Claude Code keeps its
        // managed settings, and the core refuses to verify a Claude billing route without it. On
        // a Windows host the fake names an empty folder of its own, as a real block would name
        // a folder without managed settings.
        if cfg!(windows) {
            env.set(
                "ProgramFiles",
                self.inst.root.join("ProgramFiles").into_os_string(),
            );
        }
        let windows = self.inst.world.lock().containment == super::FakeContainment::Job;
        if !windows
            && !["LC_ALL", "LC_CTYPE", "LANG"]
                .iter()
                .any(|name| names_utf8(env.get(OsStr::new(name))))
        {
            env.set("LANG", "C.UTF-8");
        }
        Ok(BaseEnvironment {
            env,
            source: EnvSource::LoginShell {
                kind: ShellKind::Bash,
            },
            warnings: Vec::new(),
        })
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        let as_path = PathBuf::from(name);
        if as_path.components().count() > 1 {
            if as_path.is_absolute() && as_path.is_file() {
                return Ok(as_path);
            }
            return Err(PlatformError::NotFound {
                what: "program",
                detail: as_path.display().to_string(),
            });
        }
        let registered: Vec<PathBuf> = self.inst.world.lock().programs.keys().cloned().collect();
        let dirs: Vec<PathBuf> = env
            .get(OsStr::new("PATH"))
            .map(|path| std::env::split_paths(path).collect())
            .unwrap_or_default();
        for dir in dirs.iter().filter(|d| d.is_absolute()) {
            let candidate = dir.join(name);
            if candidate.is_file() || registered.contains(&program::key(&candidate)) {
                return Ok(candidate);
            }
        }
        Err(PlatformError::NotFound {
            what: "program",
            detail: name.to_string_lossy().into_owned(),
        })
    }
}
