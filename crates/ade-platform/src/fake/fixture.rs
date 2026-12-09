//! The fixture child's command line (contract 1.7), shared by the real binary
//! `ade-platform-fixture` and by the fakes, which emulate it, so one contract test drives either.
//!
//! ```text
//! ade-platform-fixture [--marker <path>] [mode ...]
//!   --echo               echo every chunk read from stdin to stdout (before --expect counts it)
//!   --raw                bytes as they arrive, 0x03 included: Unix: ISIG, ICANON and ECHO off,
//!                        VMIN 1, VTIME 0; Windows: ENABLE_PROCESSED_INPUT, ENABLE_LINE_INPUT and
//!                        ENABLE_ECHO_INPUT off
//!   --ignore-hup         record SIGHUP (Windows: CTRL_CLOSE) and keep running
//!   --ignore-term        record SIGTERM and keep running
//!   --grandchild         start a grandchild, which writes "grandchild <pid>"; it ignores HUP and TERM
//!     --setsid           the grandchild leaves the session (Unix)
//!     --double-fork      the grandchild starts its own child and exits; that one stays
//!     --breakaway        Windows: CREATE_BREAKAWAY_FROM_JOB; "grandchild-error <code>" if refused
//!   --query-cursor       write ESC [ 6 n after the ready line, then "query-sent"
//!   --flood <bytes>      write <bytes> bytes of the flood pattern, then "flooded <bytes>"
//!   --no-read            never read stdin
//!   --read-after <ms>    start reading stdin <ms> after the ready line
//!   --expect <bytes>     after <bytes> input bytes in total: "input <bytes> <fnv1a64>" and exit
//!   --report-size        "size <cols>x<rows>" at start and on every change
//!   --exit <code>        exit with <code> when setup is done (after --expect's input, if given)
//!   --list-fds           "fds <n,n,...>" (Unix) or "fds unsupported" (Windows)
//!   --core-like          act as a core (3.1, 3.3); --root <dir> and --suffix <s> pick a test instance,
//!                        else ADE_PLATFORM_TEST_ROOT and ADE_PLATFORM_TEST_SUFFIX
//!     --bind-after <ms>  wait this long between taking the lock and binding the endpoint
//!     --test-paths       use `fake::test_paths` under the root (or ADE_PLATFORM_TEST_PATHS=1), as
//!                        the test does when the row is not a paths card's own (decision 25)
//!   --service            the same as --core-like: what a platform's `start()` passes to the core
//!
//! ade-platform-fixture --ade-env-dump <file>
//!                        first thing, as the core's main() does: `env_dump_main` (5.3)
//! ```
//!
//! Marker lines, each appended and flushed on its own: `entry <pid>`, `ready`, `read <n>`,
//! `signal <NAME>`, `grandchild <pid>`, `grandchild-signal <NAME>`, `flooded <n>`, `size <c>x<r>`,
//! `input <n> <hash>`, `fds <list>`, `query-sent`, `locked`, `serving`, `stopping`, `exit <code>`.
//! The ready line on stdout is `ready` followed by a newline.

use std::io::Write;
use std::path::{Path, PathBuf};

/// The parsed command line. Unknown options are an error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FixtureArgs {
    pub marker: Option<PathBuf>,
    pub echo: bool,
    pub raw: bool,
    pub ignore_hup: bool,
    pub ignore_term: bool,
    pub grandchild: bool,
    pub setsid: bool,
    pub double_fork: bool,
    pub breakaway: bool,
    pub query_cursor: bool,
    pub flood: Option<u64>,
    pub no_read: bool,
    pub read_after_ms: Option<u64>,
    pub expect: Option<u64>,
    pub report_size: bool,
    /// Unix keeps the low 8 bits; Windows the whole value.
    pub exit: Option<u32>,
    pub list_fds: bool,
    pub core_like: bool,
    pub root: Option<PathBuf>,
    pub suffix: Option<String>,
    pub bind_after_ms: Option<u64>,
    pub test_paths: bool,
    /// Internal: this process is the grandchild.
    pub as_grandchild: bool,
}

impl FixtureArgs {
    pub fn parse<I, S>(args: I) -> Result<FixtureArgs, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = FixtureArgs::default();
        let mut args = args.into_iter().map(|a| a.as_ref().to_owned());
        while let Some(arg) = args.next() {
            let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
            match arg.as_str() {
                "--marker" => out.marker = Some(PathBuf::from(value("--marker")?)),
                "--echo" => out.echo = true,
                "--raw" => out.raw = true,
                "--ignore-hup" => out.ignore_hup = true,
                "--ignore-term" => out.ignore_term = true,
                "--grandchild" => out.grandchild = true,
                "--setsid" => out.setsid = true,
                "--double-fork" => out.double_fork = true,
                "--breakaway" => out.breakaway = true,
                "--query-cursor" => out.query_cursor = true,
                "--flood" => out.flood = Some(number(&value("--flood")?)?),
                "--no-read" => out.no_read = true,
                "--read-after" => out.read_after_ms = Some(number(&value("--read-after")?)?),
                "--expect" => out.expect = Some(number(&value("--expect")?)?),
                "--report-size" => out.report_size = true,
                "--exit" => {
                    let code = value("--exit")?;
                    out.exit = Some(code.parse().map_err(|_| format!("bad exit code {code}"))?);
                }
                "--list-fds" => out.list_fds = true,
                "--core-like" | "--service" => out.core_like = true,
                "--bind-after" => out.bind_after_ms = Some(number(&value("--bind-after")?)?),
                "--root" => out.root = Some(PathBuf::from(value("--root")?)),
                "--suffix" => out.suffix = Some(value("--suffix")?),
                "--test-paths" => out.test_paths = true,
                "--as-grandchild" => out.as_grandchild = true,
                other => return Err(format!("unknown option {other}")),
            }
        }
        Ok(out)
    }

    /// The command line of the grandchild this fixture starts.
    pub fn grandchild_args(&self) -> Vec<String> {
        let mut args = vec!["--as-grandchild".to_owned()];
        if let Some(marker) = &self.marker {
            args.push("--marker".into());
            args.push(marker.display().to_string());
        }
        if self.setsid {
            args.push("--setsid".into());
        }
        if self.double_fork {
            args.push("--double-fork".into());
        }
        args
    }

    /// Whether the fixture reads stdin at all.
    pub fn reads(&self) -> bool {
        !self.no_read
    }

    /// Whether the fixture exits as soon as its setup is done.
    pub fn exits_after_setup(&self) -> bool {
        self.exit.is_some() && self.expect.is_none()
    }
}

fn number(text: &str) -> Result<u64, String> {
    text.parse().map_err(|_| format!("bad number {text}"))
}

/// Where a core-like fixture started without `--root` and `--suffix` finds its test instance.
pub const TEST_ROOT_ENV: &str = "ADE_PLATFORM_TEST_ROOT";
pub const TEST_SUFFIX_ENV: &str = "ADE_PLATFORM_TEST_SUFFIX";
/// `1`: the same as `--test-paths`, for a core started by `CoreLifetime::start` under
/// `PlatformConfig::paths_override`.
pub const TEST_PATHS_ENV: &str = "ADE_PLATFORM_TEST_PATHS";

/// The ready line the fixture writes to stdout.
pub const READY_LINE: &[u8] = b"ready\n";
/// The cursor position query of `--query-cursor`.
pub const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// Byte `i` of the flood pattern: `0` to `o` repeating, no newline, carriage return or tab, so a
/// terminal passes it through unchanged.
pub fn flood_byte(i: u64) -> u8 {
    b'0' + (i % 64) as u8
}

/// FNV-1a, 64 bits, for `--expect`'s marker.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = Fnv1a64::new();
    hash.update(bytes);
    hash.finish()
}

#[derive(Clone, Copy, Debug)]
pub struct Fnv1a64(u64);

impl Default for Fnv1a64 {
    fn default() -> Self {
        Self::new()
    }
}

impl Fnv1a64 {
    pub fn new() -> Self {
        Fnv1a64(0xcbf2_9ce4_8422_2325)
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// Appends one marker line and flushes it to the OS.
pub fn append_marker(path: &Path, line: &str) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(format!("{line}\n").as_bytes())?;
    file.flush()
}

/// Every marker line written so far.
pub fn read_markers(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_option() {
        let args = FixtureArgs::parse([
            "--marker",
            "/m",
            "--echo",
            "--raw",
            "--ignore-hup",
            "--ignore-term",
            "--grandchild",
            "--setsid",
            "--double-fork",
            "--breakaway",
            "--query-cursor",
            "--flood",
            "10",
            "--no-read",
            "--read-after",
            "5",
            "--expect",
            "7",
            "--report-size",
            "--exit",
            "3",
            "--list-fds",
            "--core-like",
            "--root",
            "/r",
            "--suffix",
            "s1",
            "--test-paths",
        ])
        .unwrap();
        assert_eq!(args.marker.as_deref(), Some(Path::new("/m")));
        assert!(args.echo && args.raw && args.ignore_hup && args.ignore_term);
        assert!(args.grandchild && args.setsid && args.double_fork && args.breakaway);
        assert!(args.query_cursor && args.no_read && args.report_size && args.list_fds);
        assert_eq!(
            (args.flood, args.read_after_ms, args.expect, args.exit),
            (Some(10), Some(5), Some(7), Some(3))
        );
        assert!(args.core_like && args.test_paths);
        assert_eq!(args.suffix.as_deref(), Some("s1"));
        assert!(FixtureArgs::parse(["--nope"]).is_err());
        assert!(FixtureArgs::parse(["--exit"]).is_err());
        assert!(FixtureArgs::parse(["--exit", "-1"]).is_err());
    }

    #[test]
    fn grandchild_inherits_marker_and_mode() {
        let args =
            FixtureArgs::parse(["--marker", "/m", "--grandchild", "--setsid", "--exit", "7"])
                .unwrap();
        assert_eq!(
            args.grandchild_args(),
            ["--as-grandchild", "--marker", "/m", "--setsid"]
        );
    }

    #[test]
    fn hashes_and_pattern() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert!((0..256).map(flood_byte).all(|b| (b'0'..=b'o').contains(&b)));
    }
}
