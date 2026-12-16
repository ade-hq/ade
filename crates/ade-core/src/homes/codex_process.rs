//! Which Codex process a report comes from (3.3). A home-level hook runs for every Codex process of
//! the home, so ADE admits a `codex_hook` report only from the exact native process N it
//! launched, by process id and start time, never by path.
//!
//! Two launch shapes bind: the native executable itself (N is the PTY's root process R), and the
//! npm launcher `bin/codex.js`, which replaces itself with the native executable X (`execve`, N is
//! R) or spawns X as R's only child (N is that child). Anything else records no N: the binding
//! stays `pending` with the reason `launch_shape`.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

/// A process by id and start time (`/proc/<pid>/stat` field 22), so a reused id never matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessStamp {
    pub pid: u32,
    pub start: u64,
}

pub trait Procs {
    /// The executable the process runs, resolved.
    fn exe(&self, pid: u32) -> Option<PathBuf>;
    fn children(&self, pid: u32) -> Vec<u32>;
    fn start_time(&self, pid: u32) -> Option<u64>;
}

/// The native executable X a program runs, by its shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// Not a `#!` script: N is R and X is the program's realpath.
    Native(PathBuf),
    /// The npm launcher: X as the launcher resolves it.
    NpmLauncher(PathBuf),
    /// A wrapper ADE does not recognise, or an X that cannot be resolved.
    Unresolved,
}

/// The platform package and target triple the npm launcher picks on this machine.
pub fn platform_package() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(("@openai/codex-linux-x64", "x86_64-unknown-linux-musl")),
        ("linux", "aarch64") => Some(("@openai/codex-linux-arm64", "aarch64-unknown-linux-musl")),
        _ => None,
    }
}

const PACKAGE_LIMIT: u64 = 64 * 1024;

fn package_name(dir: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(dir.join("package.json"))
        .ok()?
        .take(PACKAGE_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value.get("name")?.as_str().map(str::to_owned)
}

/// Resolves X for the program `account.detect` resolved on PATH (3.3 steps 1 and 2).
pub fn shape(program: &Path) -> Shape {
    shape_for(program, platform_package())
}

pub(crate) fn supported_launcher(path: &Path) -> bool {
    path.is_absolute() && ade_platform::is_runnable_file(path) && shape(path) != Shape::Unresolved
}

/// Find another installed launcher when PATH first reaches an unrecognised script.
pub(crate) fn alternative_launcher(
    platform: &ade_platform::Platform,
    env: &ade_platform::Environment,
) -> Option<PathBuf> {
    let program = platform
        .shells
        .resolve_program(OsStr::new("codex"), env)
        .ok()?;
    if shape(&program) != Shape::Unresolved {
        return None;
    }
    let home = platform.paths.home();
    let vendor_native = home.join(".local/bin/codex");
    let npm = home.join(".npm-global/bin/codex");
    env.get(OsStr::new("PATH"))
        .into_iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("codex"))
        .chain([npm, vendor_native.clone()])
        .find(|path| {
            path.is_absolute()
                && ade_platform::is_runnable_file(path)
                && match shape(path) {
                    Shape::NpmLauncher(_) => true,
                    Shape::Native(_) => *path == vendor_native,
                    Shape::Unresolved => false,
                }
        })
}

pub fn shape_for(program: &Path, platform: Option<(&str, &str)>) -> Shape {
    use std::io::Read;
    let Ok(real) = std::fs::canonicalize(program) else {
        return Shape::Unresolved;
    };
    let mut head = [0_u8; 2];
    let script = std::fs::File::open(&real)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && head == *b"#!";
    if !script {
        return Shape::Native(real);
    }
    let launcher = real.file_name().is_some_and(|name| name == "codex.js")
        && real
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "bin");
    let Some(package) = real.parent().and_then(Path::parent).filter(|_| launcher) else {
        return Shape::Unresolved;
    };
    if package_name(package).as_deref() != Some("@openai/codex") {
        return Shape::Unresolved;
    }
    let Some((platform, triple)) = platform else {
        return Shape::Unresolved;
    };
    let inside = |folder: &Path| folder.join("vendor").join(triple).join("bin").join("codex");
    package
        .ancestors()
        .map(|folder| inside(&folder.join("node_modules").join(platform)))
        .chain(std::iter::once(inside(package)))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| std::fs::canonicalize(candidate).ok())
        .map_or(Shape::Unresolved, Shape::NpmLauncher)
}

/// One look at the root process R: N, when the shape shows it now.
pub fn observe(procs: &dyn Procs, root: u32, shape: &Shape) -> Option<ProcessStamp> {
    let stamp = |pid| {
        procs
            .start_time(pid)
            .map(|start| ProcessStamp { pid, start })
    };
    match shape {
        // R itself, once it runs X: a wrapper that execs something else never matches.
        Shape::Native(native) if procs.exe(root).as_ref() == Some(native) => stamp(root),
        Shape::Native(_) => None,
        Shape::NpmLauncher(native) => {
            if procs.exe(root).as_ref() == Some(native) {
                return stamp(root);
            }
            match procs.children(root).as_slice() {
                [child] if procs.exe(*child).as_ref() == Some(native) => stamp(*child),
                _ => None,
            }
        }
        Shape::Unresolved => None,
    }
}

/// What the core recorded for a launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    Native(ProcessStamp),
    /// No N: the binding stays `pending` with `launch_shape`.
    LaunchShape,
}

pub const POLL: Duration = Duration::from_millis(50);
pub const DEADLINE: Duration = Duration::from_secs(5);

/// Polls every 50 ms for at most 5 s after the spawn (3.3). `sleep` is the clock, so the fixtures
/// run without waiting.
pub fn record(procs: &dyn Procs, root: u32, shape: &Shape, sleep: &dyn Fn(Duration)) -> Recorded {
    if *shape == Shape::Unresolved {
        return Recorded::LaunchShape;
    }
    let rounds = DEADLINE.as_millis() / POLL.as_millis();
    for round in 0..=rounds {
        if let Some(stamp) = observe(procs, root, shape) {
            return Recorded::Native(stamp);
        }
        if round < rounds {
            sleep(POLL);
        }
    }
    Recorded::LaunchShape
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// The report's hook host is N.
    Admitted,
    /// Another process's report, such as a nested `codex` from the tab's tool shell: dropped and
    /// counted, and the binding is not marked `unverified`.
    Dropped,
    /// No N was recorded: the binding stays `pending` (`launch_shape`).
    Pending,
}

/// The rule for each report inside the tab: its hook host must be exactly N.
pub fn admit(recorded: Option<Recorded>, host: Option<ProcessStamp>) -> Admission {
    match recorded {
        Some(Recorded::Native(native)) if host == Some(native) => Admission::Admitted,
        Some(Recorded::Native(_)) => Admission::Dropped,
        Some(Recorded::LaunchShape) | None => Admission::Pending,
    }
}

/// The launch-time poll of 3.3 for the tab whose PTY root process is `root`, run at the spawn
/// with the program ADE started there: a wrapper script resolves to no X and ends in
/// `launch_shape`.
pub fn record_at_launch(root: u32, program: &Path) -> Recorded {
    record(&ProcProcs, root, &shape(program), &std::thread::sleep)
}

/// The parent of a process with its start time, from `/proc/<pid>/stat` (field 4).
pub fn parent_of(pid: u32) -> Option<ProcessStamp> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    let parent: u32 = rest.split_whitespace().nth(1)?.parse().ok()?;
    start_time(parent).map(|start| ProcessStamp { pid: parent, start })
}

/// A report on the core's socket: admitted only when the parent of the kernel's peer (the
/// forwarder), read when the core accepted the connection, is the recorded N and the host the
/// report names.
pub fn admit_report(
    recorded: Option<Recorded>,
    peer_parent: Option<ProcessStamp>,
    host: Option<ProcessStamp>,
) -> Admission {
    match admit(recorded, host) {
        Admission::Admitted if peer_parent.is_some() && peer_parent == host => Admission::Admitted,
        Admission::Admitted => Admission::Dropped,
        other => other,
    }
}

/// `/proc` on Linux.
pub struct ProcProcs;

impl Procs for ProcProcs {
    fn exe(&self, pid: u32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok()
    }

    fn children(&self, pid: u32) -> Vec<u32> {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            return Vec::new();
        };
        let mut children: Vec<u32> = tasks
            .filter_map(Result::ok)
            .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
            .flat_map(|line| {
                line.split_whitespace()
                    .filter_map(|pid| pid.parse().ok())
                    .collect::<Vec<u32>>()
            })
            .collect();
        children.sort_unstable();
        children.dedup();
        children
    }

    fn start_time(&self, pid: u32) -> Option<u64> {
        start_time(pid)
    }
}

/// Field 22 of `/proc/<pid>/stat`, counted after the command name's closing parenthesis.
pub fn start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// The hook host of the running forwarder: its parent, which the `exec` in ADE's command makes
/// the Codex process that ran the hook. Read from `/proc/self/stat` (field 4); `None` elsewhere.
pub fn hook_host() -> Option<ProcessStamp> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    let pid: u32 = rest.split_whitespace().nth(1)?.parse().ok()?;
    start_time(pid).map(|start| ProcessStamp { pid, start })
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::BTreeMap};

    use super::*;

    #[derive(Default)]
    struct Table {
        exe: BTreeMap<u32, PathBuf>,
        children: BTreeMap<u32, Vec<u32>>,
        /// The rounds after which a process appears, to model a spawn that takes time.
        appears: BTreeMap<u32, u32>,
        round: RefCell<u32>,
    }

    impl Procs for Table {
        fn exe(&self, pid: u32) -> Option<PathBuf> {
            let round = *self.round.borrow();
            (self.appears.get(&pid).copied().unwrap_or(0) <= round)
                .then(|| self.exe.get(&pid).cloned())
                .flatten()
        }

        fn children(&self, pid: u32) -> Vec<u32> {
            let round = *self.round.borrow();
            self.children
                .get(&pid)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|child| self.appears.get(child).copied().unwrap_or(0) <= round)
                .collect()
        }

        fn start_time(&self, pid: u32) -> Option<u64> {
            Some(u64::from(pid) * 1000)
        }
    }

    fn run(table: &Table, root: u32, shape: &Shape) -> Recorded {
        record(table, root, shape, &|_| *table.round.borrow_mut() += 1)
    }

    fn launcher_tree(root: &Path) -> (PathBuf, PathBuf) {
        let package = root.join("lib/node_modules/@openai/codex");
        std::fs::create_dir_all(package.join("bin")).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name": "@openai/codex"}"#).unwrap();
        let launcher = package.join("bin/codex.js");
        std::fs::write(&launcher, "#!/usr/bin/env node\n").unwrap();
        let native = root
            .join("lib/node_modules/@openai/codex/node_modules/@openai/codex-linux-x64")
            .join("vendor/x86_64-unknown-linux-musl/bin/codex");
        std::fs::create_dir_all(native.parent().unwrap()).unwrap();
        std::fs::write(&native, b"\x7fELF").unwrap();
        (launcher, native)
    }

    #[test]
    fn the_launch_shapes_bind_or_stay_launch_shape() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let platform = Some(("@openai/codex-linux-x64", "x86_64-unknown-linux-musl"));

        // The native executable as the program: N is R.
        let native_program = root.join("codex");
        std::fs::write(&native_program, b"\x7fELF").unwrap();
        let shape = shape_for(&native_program, platform);
        assert_eq!(shape, Shape::Native(native_program.clone()));
        let mut table = Table::default();
        table.exe.insert(10, native_program.clone());
        assert_eq!(
            run(&table, 10, &shape),
            Recorded::Native(ProcessStamp {
                pid: 10,
                start: 10_000
            })
        );
        // R running another program than X is no native launch.
        let mut other = Table::default();
        other.exe.insert(11, PathBuf::from("/usr/bin/bash"));
        assert_eq!(run(&other, 11, &shape), Recorded::LaunchShape);

        // The npm launcher with execve: R becomes X under the same id after a few polls.
        let (launcher, native) = launcher_tree(&root);
        let shape = shape_for(&launcher, platform);
        assert_eq!(shape, Shape::NpmLauncher(native.clone()));
        let mut table = Table::default();
        table.exe.insert(20, native.clone());
        table.appears.insert(20, 3);
        assert_eq!(
            run(&table, 20, &shape),
            Recorded::Native(ProcessStamp {
                pid: 20,
                start: 20_000
            })
        );

        // The npm launcher spawning X as its only child.
        let mut table = Table::default();
        table.exe.insert(30, PathBuf::from("/usr/bin/node"));
        table.exe.insert(31, native.clone());
        table.children.insert(30, vec![31]);
        assert_eq!(
            run(&table, 30, &shape),
            Recorded::Native(ProcessStamp {
                pid: 31,
                start: 31_000
            })
        );

        // Several children, or a child that never runs X within 5 s: launch_shape.
        let mut table = Table::default();
        table.exe.insert(40, PathBuf::from("/usr/bin/node"));
        table
            .exe
            .extend([(41, native.clone()), (42, native.clone())]);
        table.children.insert(40, vec![41, 42]);
        assert_eq!(run(&table, 40, &shape), Recorded::LaunchShape);
        assert_eq!(*table.round.borrow(), 100);

        // A wrapper shape, such as a version manager's shim script.
        let shim = root.join("shim");
        std::fs::write(&shim, "#!/bin/sh\nexec codex \"$@\"\n").unwrap();
        assert_eq!(shape_for(&shim, platform), Shape::Unresolved);
        assert_eq!(
            run(&Table::default(), 50, &Shape::Unresolved),
            Recorded::LaunchShape
        );
    }

    #[test]
    fn only_the_recorded_native_process_is_admitted() {
        let native = ProcessStamp {
            pid: 31,
            start: 31_000,
        };
        let recorded = Some(Recorded::Native(native));
        assert_eq!(admit(recorded, Some(native)), Admission::Admitted);
        // A nested codex of the same or a second installation inside the tab is its own host.
        assert_eq!(
            admit(
                recorded,
                Some(ProcessStamp {
                    pid: 77,
                    start: 77_000
                })
            ),
            Admission::Dropped
        );
        // A reused process id with another start time never matches.
        assert_eq!(
            admit(recorded, Some(ProcessStamp { pid: 31, start: 1 })),
            Admission::Dropped
        );
        // A shell that does not honour exec leaves the shell as the parent: no host match.
        assert_eq!(admit(recorded, None), Admission::Dropped);
        assert_eq!(
            admit(Some(Recorded::LaunchShape), Some(native)),
            Admission::Pending
        );
        // The report's forwarder must be N's child, read when the core accepted it: a report
        // naming N from any other process, or whose forwarder had gone, is dropped.
        assert_eq!(
            admit_report(recorded, Some(native), Some(native)),
            Admission::Admitted
        );
        assert_eq!(
            admit_report(recorded, None, Some(native)),
            Admission::Dropped
        );
        assert_eq!(
            admit_report(
                recorded,
                Some(ProcessStamp {
                    pid: 77,
                    start: 77_000
                }),
                Some(native)
            ),
            Admission::Dropped
        );
    }

    /// The production poll on real processes, from the program ADE started: a wrapper script is
    /// `launch_shape` even when its process now runs a binary (it exec'd one); a native program
    /// ADE started is N once its process runs it.
    #[test]
    fn a_wrapper_script_is_a_launch_shape_and_a_native_program_is_n() {
        let sleep = Path::new("/bin/sleep");
        if !Path::new("/proc/self/stat").exists() || !sleep.exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("codex");
        std::fs::write(&wrapper, "#!/bin/sh\nexec /bin/sleep \"$@\"\n").unwrap();
        let mut child = std::process::Command::new(sleep).arg("5").spawn().unwrap();
        let pid = child.id();
        let wrapped = record_at_launch(pid, &wrapper);
        let native = record_at_launch(pid, sleep);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(wrapped, Recorded::LaunchShape);
        assert!(
            matches!(native, Recorded::Native(stamp) if stamp.pid == pid),
            "{native:?}"
        );
    }
}
