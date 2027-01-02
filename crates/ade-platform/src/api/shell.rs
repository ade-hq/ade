//! Shells and the environment agents start from (contract section 5).

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use crate::error::PlatformError;
use crate::host::{HostOs, host_os};
use crate::portable::names::ENV_DUMP_FLAG;
use crate::types::{Environment, ExitStatus};

/// How long `Shells::base_environment` may block (5.1).
pub const BASE_ENVIRONMENT_BOUND: Duration = Duration::from_secs(10);

/// Quote an argument in an agent hook's shell command.
pub fn quote_hook_argument(value: &str) -> String {
    quote_hook_argument_for(host_os(), value)
}

/// `quote_hook_argument` for the shell of `os`: double quotes for Windows, single quotes for the
/// POSIX shells.
pub fn quote_hook_argument_for(os: HostOs, value: &str) -> String {
    if os == HostOs::Windows {
        format!("\"{value}\"")
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// One Claude Code hook entry that runs `forwarder` with `args`, as the platform `os` needs it.
///
/// Windows: the exec form, `{"type":"command","command":"<forwarder as is>","args":[...]}`. No
/// shell starts, so a path with a space needs no quoting and neither PowerShell nor Git Bash
/// matters (the shape Qwen Code's entries already have).
///
/// Linux and macOS: one string for the shell, `<quoted forwarder> <args separated by one space>`.
pub fn hook_entry(os: HostOs, forwarder: &str, args: &[&str]) -> Value {
    if os == HostOs::Windows {
        return json!({ "type": "command", "command": forwarder, "args": args });
    }
    let mut command = quote_hook_argument_for(os, forwarder);
    for arg in args {
        command.push(' ');
        command.push_str(arg);
    }
    json!({ "type": "command", "command": command })
}

/// Whether a path written with forward slashes needs no quotes in PowerShell, `cmd.exe` and Git
/// Bash: only ASCII letters and digits and `: / . _ - ~`, nothing a shell reads as an operator.
pub fn is_plain_hook_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '-' | '~'))
}

/// The string that starts `program` with `args` as a Codex hook on Windows (homes.md 3.2), where
/// PowerShell runs it and `cmd.exe` is the fallback. A plain path goes without quotes and with
/// forward slashes, which both start. Any other path needs PowerShell's call operator, and a
/// backtick before each `$` and backtick, which PowerShell would expand inside the quotes.
pub fn windows_shell_hook_command(program: &str, args: &[&str]) -> String {
    let slashes = program.replace('\\', "/");
    let mut command = if is_plain_hook_path(&slashes) {
        slashes
    } else {
        let literal = program.replace('`', "``").replace('$', "`$");
        format!("& {}", quote_hook_argument_for(HostOs::Windows, &literal))
    };
    for arg in args {
        command.push(' ');
        command.push_str(arg);
    }
    command
}

/// `command` as `cmd.exe /S /C` needs it. `/S` takes the first and the last quote off the line, so
/// one outer pair goes around the whole command and its own quotes stay. A command that starts with
/// two quotes and ends with one brings that pair itself and is passed on as it is.
#[cfg(any(windows, test))]
fn in_outer_quotes(command: OsString) -> OsString {
    let bytes = command.as_encoded_bytes();
    if bytes.starts_with(b"\"\"") && bytes.ends_with(b"\"") {
        return command;
    }
    let mut line = OsString::from("\"");
    line.push(command);
    line.push("\"");
    line
}

/// Build a shell invocation for a configured agent hook command.
pub fn hook_shell_command(command: OsString) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut shell = Command::new("cmd.exe");
        shell
            .args(["/D", "/S", "/C"])
            .raw_arg(in_outer_quotes(command));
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
    /// Whether the registry holds Claude Code managed settings or cannot be read.
    fn claude_registry_policy_seen(&self) -> bool {
        crate::claude_registry_policy_seen()
    }
    /// The environment a new terminal or agent starts from (5.3). Linux and macOS: the probe's result,
    /// cached; `refresh` probes again. Windows: rebuilt from the registry on every call, `refresh` or
    /// not, because that costs no process start. Blocking, bounded by 10 s. Never fails for a probe
    /// problem: it falls back and says why. Carries the locale fallback of 5.4; sets no terminal
    /// variable.
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError>;
    /// Searches PATH (and PATHEXT on Windows) in `env`. Returns an absolute path.
    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError>;
    /// Every program the search meets, the one `resolve_program` returns first. Windows, where a
    /// command file can hide a program further along PATH. Elsewhere only that one.
    fn find_programs(&self, name: &OsStr, env: &Environment) -> Vec<PathBuf> {
        self.resolve_program(name, env).into_iter().collect()
    }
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

    #[test]
    fn a_windows_hook_entry_is_the_exec_form_and_never_quotes() {
        let entry = hook_entry(
            HostOs::Windows,
            r"C:\Program Files\ade\ade-core.exe",
            &["--ade-hook", "claude_hook", "SessionStart", "compact"],
        );
        assert_eq!(
            entry,
            json!({
                "type": "command",
                "command": r"C:\Program Files\ade\ade-core.exe",
                "args": ["--ade-hook", "claude_hook", "SessionStart", "compact"],
            })
        );
        assert!(entry.get("shell").is_none());
    }

    #[test]
    fn a_posix_hook_entry_is_one_quoted_string() {
        for os in [HostOs::Linux, HostOs::Macos] {
            assert_eq!(
                hook_entry(
                    os,
                    "/home/user/o'neil/ade core/ade-core",
                    &["--ade-hook", "x", "Stop"]
                ),
                json!({
                    "type": "command",
                    "command": "'/home/user/o'\\''neil/ade core/ade-core' --ade-hook x Stop",
                })
            );
            assert_eq!(
                hook_entry(os, "/a", &[]),
                json!({"type": "command", "command": "'/a'"})
            );
        }
    }

    #[test]
    fn a_windows_codex_hook_quotes_only_a_path_that_is_not_plain() {
        let args = ["--ade-hook", "codex_hook", "SessionStart"];
        for (program, start) in [
            (
                r"D:\data\ade\bin\ade-hook.exe",
                "D:/data/ade/bin/ade-hook.exe",
            ),
            (r"D:\RUNNER~1\a_b-c.d.exe", "D:/RUNNER~1/a_b-c.d.exe"),
            (
                r"D:\with a space\ade\bin\ade-hook.exe",
                r#"& "D:\with a space\ade\bin\ade-hook.exe""#,
            ),
            (r"C:\R&D\ade-hook.exe", r#"& "C:\R&D\ade-hook.exe""#),
            (
                r"D:\$team\a`b\ade-hook.exe",
                r#"& "D:\`$team\a``b\ade-hook.exe""#,
            ),
            (
                "C:\\Jos\u{e9}\\ade-hook.exe",
                "& \"C:\\Jos\u{e9}\\ade-hook.exe\"",
            ),
        ] {
            assert_eq!(
                windows_shell_hook_command(program, &args),
                format!("{start} --ade-hook codex_hook SessionStart")
            );
        }
        assert!(!is_plain_hook_path(""));
    }

    #[test]
    fn a_command_for_cmd_has_exactly_one_outer_pair_of_quotes() {
        for (command, line) in [
            ("echo hi", r#""echo hi""#),
            (
                r#""C:\Program Files\x.exe" --a "b c""#,
                r#"""C:\Program Files\x.exe" --a "b c"""#,
            ),
            (
                r#""C:\Program Files\x.exe""#,
                r#"""C:\Program Files\x.exe"""#,
            ),
            (
                r#"""C:\Program Files\x.exe" --a""#,
                r#"""C:\Program Files\x.exe" --a""#,
            ),
        ] {
            assert_eq!(in_outer_quotes(command.into()), OsString::from(line));
        }
    }

    #[test]
    fn quoting_follows_the_platform_given_not_the_host() {
        assert_eq!(
            quote_hook_argument_for(HostOs::Windows, r"C:\a b\c"),
            r#""C:\a b\c""#
        );
        assert_eq!(quote_hook_argument_for(HostOs::Linux, "a b"), "'a b'");
    }
}
