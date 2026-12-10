//! Shells and the environment agents start from (contract section 5).

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::error::PlatformError;
use crate::portable::names::ENV_DUMP_FLAG;
use crate::types::{Environment, ExitStatus};

/// How long `Shells::base_environment` may block (5.1).
pub const BASE_ENVIRONMENT_BOUND: Duration = Duration::from_secs(10);

/// Quote an argument in an agent hook's shell command.
pub fn quote_hook_argument(value: &str) -> String {
    if cfg!(windows) {
        format!("\"{value}\"")
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Build a shell invocation for a configured agent hook command.
pub fn hook_shell_command(command: OsString) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut shell = Command::new("cmd.exe");
        shell.args(["/D", "/S", "/C"]).raw_arg(command);
        shell
    }
    #[cfg(not(windows))]
    {
        let mut shell = Command::new("/bin/sh");
        shell.arg("-c").arg(command);
        shell
    }
}

pub trait Shells: Send + Sync {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError>;
    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError>;
    /// The environment a new terminal or agent starts from (5.3). Linux and macOS: the probe's result,
    /// cached; `refresh` probes again. Windows: rebuilt from the registry on every call, `refresh` or
    /// not, because that costs no process start. Blocking, bounded by 10 s. Never fails for a probe
    /// problem: it falls back and says why. Carries the locale fallback of 5.4; sets no terminal
    /// variable.
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError>;
    /// Searches PATH (and PATHEXT on Windows) in `env`. Returns an absolute path.
    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError>;
}

#[derive(Clone, Debug)]
pub struct BaseEnvironment {
    pub env: Environment,
    pub source: EnvSource,
    pub warnings: Vec<EnvWarning>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum EnvSource {
    LoginShell { kind: ShellKind },
    UserProfileBlock,
    Inherited,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum EnvWarning {
    ProbeTimedOut {
        after: Duration,
    },
    ProbeExited {
        status: ExitStatus,
    },
    ProbeOutputMissing,
    /// The profile wrote to stdout or stderr; only the byte count is kept.
    ProbeNoise {
        bytes: usize,
    },
}

/// Called by the core binary's main() first thing when argv[1] is `--ade-env-dump`: writes the process
/// environment, NUL-separated, to the file named by argv[2] and exits.
///
/// The platform creates that file with mode 0600 before the probe starts (5.3), so this opens it
/// without creating it. Exit codes: 0 written, 2 bad arguments, 1 the write failed.
pub fn env_dump_main() -> ! {
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    let target = args.next();
    let target = match (flag, target) {
        (Some(flag), Some(target)) if flag == OsStr::new(ENV_DUMP_FLAG) => target,
        _ => std::process::exit(2),
    };
    let code = match write_env_dump(&target, std::env::vars_os()) {
        Ok(()) => 0,
        Err(_) => 1,
    };
    std::process::exit(code)
}

/// `NAME=value\0` for each variable, in the encoding the OS gives (WTF-8 on Windows).
pub(crate) fn encode_env_dump(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in vars {
        out.extend_from_slice(name.as_encoded_bytes());
        out.push(b'=');
        out.extend_from_slice(value.as_encoded_bytes());
        out.push(0);
    }
    out
}

fn write_env_dump(
    target: &OsStr,
    vars: impl Iterator<Item = (OsString, OsString)>,
) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(target)?;
    file.write_all(&encode_env_dump(vars))?;
    file.sync_all()
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ShellInfo {
    pub kind: ShellKind,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub version: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
    Sh,
    Pwsh,
    WindowsPowerShell,
    Cmd,
    GitBash,
    Other(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_dump_is_nul_separated() {
        let vars = vec![
            (OsString::from("A"), OsString::from("1")),
            (OsString::from("B"), OsString::from("x=y")),
        ];
        assert_eq!(encode_env_dump(vars.into_iter()), b"A=1\0B=x=y\0");
    }
}
