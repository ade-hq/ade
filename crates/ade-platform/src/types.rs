//! Shared types (contract 1.3).

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::api::sandbox::SandboxLaunch;
use crate::error::PlatformError;
use crate::portable::env::{self as env_rule, NameRule};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PtySize {
    cols: u16,
    rows: u16,
    pixel_width: u16,
    pixel_height: u16,
}

impl PtySize {
    pub const COLS: RangeInclusive<u16> = 2..=500;
    pub const ROWS: RangeInclusive<u16> = 1..=500;

    /// InvalidInput outside COLS or ROWS.
    pub fn new(
        cols: u16,
        rows: u16,
        pixel_width: u16,
        pixel_height: u16,
    ) -> Result<Self, PlatformError> {
        if !Self::COLS.contains(&cols) {
            return Err(PlatformError::InvalidInput {
                what: "terminal size",
                reason: format!("{cols} columns is outside 2..=500"),
            });
        }
        if !Self::ROWS.contains(&rows) {
            return Err(PlatformError::InvalidInput {
                what: "terminal size",
                reason: format!("{rows} rows is outside 1..=500"),
            });
        }
        Ok(PtySize {
            cols,
            rows,
            pixel_width,
            pixel_height,
        })
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    pub fn pixels(&self) -> (u16, u16) {
        (self.pixel_width, self.pixel_height)
    }
}

/// This OS's rule for environment names: case-insensitive on Windows only.
#[cfg(windows)]
pub(crate) const NATIVE_NAME_RULE: NameRule = NameRule::CaseInsensitive;
#[cfg(not(windows))]
pub(crate) const NATIVE_NAME_RULE: NameRule = NameRule::CaseSensitive;

/// The complete environment of a child; nothing is inherited implicitly.
/// Names compare case-sensitively on Linux and macOS and case-insensitively on Windows
/// (src/portable/env.rs). `Debug` prints names only, never values.
#[derive(Clone)]
pub struct Environment {
    vars: env_rule::OrderedEnv,
}

impl Environment {
    pub fn new() -> Self {
        Environment {
            vars: env_rule::OrderedEnv::new(NATIVE_NAME_RULE),
        }
    }

    pub fn get(&self, name: &OsStr) -> Option<&OsStr> {
        self.vars.get(name)
    }

    /// Replaces an existing name that is equal under this OS's rule.
    pub fn set(&mut self, name: impl Into<OsString>, value: impl Into<OsString>) {
        self.vars.set(name.into(), value.into());
    }

    pub fn remove(&mut self, name: &OsStr) {
        self.vars.remove(name);
    }

    pub fn names(&self) -> impl Iterator<Item = &OsStr> {
        self.vars.iter().map(|(name, _)| name)
    }

    /// Names and values in insertion order, for the platform's own spawn code.
    pub fn iter(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> {
        self.vars.iter()
    }

    pub fn len(&self) -> usize {
        self.vars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vars.len() == 0
    }

    /// Whether `name` starts with ADE's reserved prefix `ADE_` in any letter case, on every OS
    /// (`ade_home` and `Ade_x` count on Linux too), so a name refused on one OS is refused on all.
    /// ADE-9b's refusal of caller names uses it.
    pub fn is_reserved(name: &OsStr) -> bool {
        env_rule::is_reserved(name)
    }
}

impl Default for Environment {
    fn default() -> Self {
        Environment::new()
    }
}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Environment")
            .field("names", &self.names().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Clone)]
pub struct LaunchSpec {
    /// Absolute path. The platform never searches PATH; callers use Shells::resolve_program.
    pub program: PathBuf,
    /// argv[1..]. On Windows the platform builds the command line (1.5).
    pub args: Vec<OsString>,
    /// Absolute path of an existing directory.
    pub cwd: PathBuf,
    pub env: Environment,
    /// Opaque ADE ids (terminal id and generation) for traces and records.
    pub tag: String,
    /// Set only by Sandbox::wrap (section 7).
    pub sandbox: Option<SandboxLaunch>,
}

impl fmt::Debug for LaunchSpec {
    /// Argument and environment values never appear; their counts and names do (section 0).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchSpec")
            .field("program", &self.program)
            .field("args", &self.args.len())
            .field("cwd", &self.cwd)
            .field("env", &self.env)
            .field("tag", &self.tag)
            .field("sandbox", &self.sandbox.is_some())
            .finish()
    }
}

impl LaunchSpec {
    /// The checks every implementation makes before it starts anything: an absolute program,
    /// an absolute cwd, and a supported sandbox (section 7).
    pub(crate) fn check(&self) -> Result<(), PlatformError> {
        if !self.program.is_absolute() {
            return Err(PlatformError::InvalidInput {
                what: "program",
                reason: "the program must be an absolute path".into(),
            });
        }
        if !self.cwd.is_absolute() {
            return Err(PlatformError::InvalidInput {
                what: "cwd",
                reason: "the working directory must be an absolute path".into(),
            });
        }
        #[cfg(not(target_os = "linux"))]
        if self.sandbox.is_some() {
            return Err(PlatformError::InvalidInput {
                what: "sandbox",
                reason: "sandbox unavailable on this platform".into(),
            });
        }
        Ok(())
    }
}

/// Enough to recognise the same process later and never to signal a reused pid.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Decimal string: the Windows value exceeds JSON's safe integer range.
    pub started: String,
    /// `BootId::as_str` of the boot the process was seen in: a boot UUID, or "unknown".
    pub boot: String,
}

/// Decision 18. The only evidence of a reboot the platform gives.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BootId {
    Known(String),
    Unknown,
}

impl BootId {
    const UNKNOWN: &'static str = "unknown";

    /// Known: the OS's UUID. Unknown: "unknown".
    pub fn as_str(&self) -> &str {
        match self {
            BootId::Known(id) => id,
            BootId::Unknown => Self::UNKNOWN,
        }
    }

    /// "unknown" and the empty string read as Unknown, which disables every reboot-dependent path.
    pub fn parse(stored: &str) -> BootId {
        if stored.is_empty() || stored == Self::UNKNOWN {
            BootId::Unknown
        } else {
            BootId::Known(stored.to_owned())
        }
    }

    /// True only when both are Known and differ. Unknown on either side means "assume no reboot".
    pub fn proves_reboot_since(&self, earlier: &BootId) -> bool {
        match (self, earlier) {
            (BootId::Known(now), BootId::Known(then)) => now != then,
            _ => false,
        }
    }
}

/// One tagged form for the wire (decision 6). The platform returns it; the core forwards it unchanged.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExitStatus {
    /// Unix: exited with this code.
    UnixCode { code: u8 },
    /// Unix: ended by a signal. `name` is this OS's name for the number ("SIGTERM").
    UnixSignal {
        signal: i32,
        name: Option<String>,
        core_dumped: bool,
    },
    /// Windows: the full 32-bit exit code.
    WindowsCode { code: u32 },
    /// Gone and its status cannot be read: not our child, recorded before a core restart,
    /// or not reaped within a bound.
    Unknown,
}

/// The wire's S1 signals (decision 5): INT, HUP, TERM, KILL. Mapping per OS in 1.6.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Signal {
    Interrupt,
    Hangup,
    Terminate,
    Kill,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Containment {
    /// Linux under the systemd user unit: the cgroup's path below /sys/fs/cgroup. Its last component
    /// is derived from the tree's tag (terminal id and generation), so no later tree reuses the path.
    Cgroup { path: String },
    /// Linux without a systemd user manager, and macOS. `sid` is the session id (the root's pid);
    /// `tty` is the terminal's device for a PTY tree (Linux `tty_nr`, macOS `e_tdev`), None for a piped tree.
    Session { sid: u32, tty: Option<u64> },
    /// Windows. The job is unnamed and ends with the core's handle, so no id outlives the core.
    Job,
}

impl Containment {
    /// Cgroup and Job: true. Session: false (1.5.1). This is the kind's ability; whether one stop
    /// proved the unit empty is `UnitState::Empty` (1.5.1, "Evidence").
    pub fn proves_completeness(&self) -> bool {
        match self {
            Containment::Cgroup { .. } | Containment::Job => true,
            Containment::Session { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pty_size_range() {
        assert!(PtySize::new(2, 1, 0, 0).is_ok());
        assert!(PtySize::new(500, 500, 0, 0).is_ok());
        assert_eq!(
            PtySize::new(1, 1, 0, 0).unwrap_err().code(),
            "invalid_input"
        );
        assert_eq!(
            PtySize::new(501, 1, 0, 0).unwrap_err().code(),
            "invalid_input"
        );
        assert_eq!(
            PtySize::new(80, 0, 0, 0).unwrap_err().code(),
            "invalid_input"
        );
        assert_eq!(
            PtySize::new(80, 501, 0, 0).unwrap_err().code(),
            "invalid_input"
        );
        let size = PtySize::new(80, 24, 640, 480).unwrap();
        assert_eq!(
            (size.cols(), size.rows(), size.pixels()),
            (80, 24, (640, 480))
        );
    }

    #[test]
    fn exit_status_json() {
        let cases = [
            (
                ExitStatus::UnixCode { code: 0 },
                r#"{"kind":"unix_code","code":0}"#,
            ),
            (
                ExitStatus::UnixSignal {
                    signal: 15,
                    name: Some("SIGTERM".into()),
                    core_dumped: false,
                },
                r#"{"kind":"unix_signal","signal":15,"name":"SIGTERM","core_dumped":false}"#,
            ),
            (
                ExitStatus::WindowsCode { code: 3221225786 },
                r#"{"kind":"windows_code","code":3221225786}"#,
            ),
            (ExitStatus::Unknown, r#"{"kind":"unknown"}"#),
        ];
        for (status, json) in cases {
            assert_eq!(serde_json::to_string(&status).unwrap(), json);
            assert_eq!(serde_json::from_str::<ExitStatus>(json).unwrap(), status);
        }
    }

    #[test]
    fn boot_id_rules() {
        let a = BootId::Known("a".into());
        let b = BootId::Known("b".into());
        assert!(b.proves_reboot_since(&a));
        assert!(!a.proves_reboot_since(&a));
        assert!(!BootId::Unknown.proves_reboot_since(&a));
        assert!(!a.proves_reboot_since(&BootId::Unknown));
        assert_eq!(BootId::parse("unknown"), BootId::Unknown);
        assert_eq!(BootId::parse(""), BootId::Unknown);
        assert_eq!(BootId::parse(a.as_str()), a);
        assert_eq!(BootId::Unknown.as_str(), "unknown");
    }

    #[test]
    fn containment_json_and_completeness() {
        let session = Containment::Session {
            sid: 48211,
            tty: Some(34817),
        };
        assert_eq!(
            serde_json::to_string(&session).unwrap(),
            r#"{"kind":"session","sid":48211,"tty":34817}"#
        );
        assert_eq!(
            serde_json::to_string(&Containment::Job).unwrap(),
            r#"{"kind":"job"}"#
        );
        assert!(!session.proves_completeness());
        assert!(Containment::Job.proves_completeness());
        assert!(Containment::Cgroup { path: "x".into() }.proves_completeness());
    }

    #[test]
    fn launch_spec_debug_hides_values() {
        let mut env = Environment::new();
        env.set("TOKEN_NAME", "canary-value-1234");
        let spec = LaunchSpec {
            program: PathBuf::from("/bin/true"),
            args: vec![OsString::from("canary-arg-5678")],
            cwd: PathBuf::from("/"),
            env,
            tag: "t".into(),
            sandbox: None,
        };
        let text = format!("{spec:?}");
        assert!(text.contains("TOKEN_NAME"));
        assert!(!text.contains("canary-value-1234"));
        assert!(!text.contains("canary-arg-5678"));
    }
}
