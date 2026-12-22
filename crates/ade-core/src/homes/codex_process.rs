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

/// A process by id and start time (`ade_platform::ProcessFacts::start`), so a reused id never
/// matches.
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
    package_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// The names in the npm registry's `optionalDependencies` of `@openai/codex` 0.179.0, and the
/// triples of its launcher `bin/codex.js` (3.3).
fn package_for(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    match (os, arch) {
        ("linux", "x86_64") => Some(("@openai/codex-linux-x64", "x86_64-unknown-linux-musl")),
        ("linux", "aarch64") => Some(("@openai/codex-linux-arm64", "aarch64-unknown-linux-musl")),
        ("macos", "aarch64") => Some(("@openai/codex-darwin-arm64", "aarch64-apple-darwin")),
        ("macos", "x86_64") => Some(("@openai/codex-darwin-x64", "x86_64-apple-darwin")),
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
    // The start time is read on both sides of the program, so the two belong to one process.
    let running = |pid, native: &PathBuf| {
        let start = procs.start_time(pid)?;
        let runs_native = procs
            .exe(pid)
            .is_some_and(|exe| ade_platform::is_same_program(&exe, native));
        (runs_native && procs.start_time(pid) == Some(start)).then_some(ProcessStamp { pid, start })
    };
    match shape {
        // R itself, once it runs X: a wrapper that execs something else never matches.
        Shape::Native(native) => running(root, native),
        Shape::NpmLauncher(native) => {
            running(root, native).or_else(|| match procs.children(root).as_slice() {
                [child] => running(*child, native),
                _ => None,
            })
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

/// The parent of a process with its start time.
pub fn parent_of(pid: u32) -> Option<ProcessStamp> {
    let parent = ade_platform::process_facts(pid)?.parent;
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

/// The processes of this machine, as ade-platform reads them (platform.md 1.5.4).
pub struct ProcProcs;

impl Procs for ProcProcs {
    fn exe(&self, pid: u32) -> Option<PathBuf> {
        ade_platform::process_program(pid)
    }

    fn children(&self, pid: u32) -> Vec<u32> {
        ade_platform::process_children(pid)
    }

    fn start_time(&self, pid: u32) -> Option<u64> {
        start_time(pid)
    }
}

pub fn start_time(pid: u32) -> Option<u64> {
    ade_platform::process_facts(pid).map(|facts| facts.start)
}

/// The hook host of the running forwarder: its parent, which the `exec` in ADE's command makes
/// the Codex process that ran the hook. `None` where ade-platform reads no process facts.
pub fn hook_host() -> Option<ProcessStamp> {
    parent_of(std::process::id())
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

    #[test]
    fn the_npm_launcher_resolves_the_packages_of_apple_silicon_and_intel() {
        for (arch, package, triple) in [
            (
                "aarch64",
                "@openai/codex-darwin-arm64",
                "aarch64-apple-darwin",
            ),
            ("x86_64", "@openai/codex-darwin-x64", "x86_64-apple-darwin"),
        ] {
            assert_eq!(package_for("macos", arch), Some((package, triple)));
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (launcher, _) = launcher_tree(&root);
            // Only another system's package is installed: X stays unresolved.
            assert_eq!(
                shape_for(&launcher, package_for("macos", arch)),
                Shape::Unresolved
            );
            let native = root
                .join("lib/node_modules")
                .join(package)
                .join("vendor")
                .join(triple)
                .join("bin/codex");
            std::fs::create_dir_all(native.parent().unwrap()).unwrap();
            std::fs::write(&native, b"\xcf\xfa\xed\xfe").unwrap();
            assert_eq!(
                shape_for(&launcher, package_for("macos", arch)),
                Shape::NpmLauncher(native)
            );
        }
    }

    /// A process id whose owner changes between two reads.
    struct Changing {
        native: PathBuf,
        reads: std::cell::Cell<u64>,
    }

    impl Procs for Changing {
        fn exe(&self, _: u32) -> Option<PathBuf> {
            Some(self.native.clone())
        }

        fn children(&self, _: u32) -> Vec<u32> {
            vec![11]
        }

        fn start_time(&self, _: u32) -> Option<u64> {
            self.reads.set(self.reads.get() + 1);
            Some(self.reads.get())
        }
    }

    #[test]
    fn a_process_that_changes_between_two_reads_is_not_confirmed() {
        let native = PathBuf::from("/opt/codex");
        let procs = Changing {
            native: native.clone(),
            reads: std::cell::Cell::new(0),
        };
        assert_eq!(observe(&procs, 10, &Shape::Native(native.clone())), None);
        assert_eq!(observe(&procs, 10, &Shape::NpmLauncher(native)), None);
    }

    // Stand-ins for a real Codex and for ADE's forwarder: this test binary under the program's
    // path, told its part by the environment. They run where ade-platform reads process facts.

    const PART: &str = "ADE_TEST_CODEX_PART";
    const FOLDER: &str = "ADE_TEST_CODEX_FOLDER";
    const NATIVE: &str = "ADE_TEST_CODEX_NATIVE";
    /// Every part of a stand-in ends once this file of its folder is gone.
    const RUNNING: &str = "running";
    const REPORT: &str = "report";
    const WAIT: Duration = Duration::from_secs(30);

    fn stand_in_args() -> [String; 2] {
        let (_, module) = module_path!().split_once("::").unwrap();
        ["--exact".into(), format!("{module}::stand_in")]
    }

    /// Plays the part the environment names. An ordinary run of the tests names none.
    #[test]
    fn stand_in() {
        let Some(part) = std::env::var_os(PART) else {
            return;
        };
        let folder = PathBuf::from(std::env::var_os(FOLDER).unwrap());
        let own = std::env::current_exe().unwrap();
        let mut command = match part.to_str().unwrap() {
            // Codex runs ADE's hook: a shell that replaces itself with the forwarder.
            "codex" => {
                let [exact, name] = stand_in_args();
                let mut shell = std::process::Command::new("/bin/sh");
                shell.arg("-c").arg(format!(
                    "exec {} {exact} {name}",
                    ade_platform::quote_hook_argument(&own.to_string_lossy())
                ));
                shell.env(PART, "forwarder");
                Some(shell)
            }
            // Codex whose tool starts a second Codex of the same installation.
            "outer" => {
                let mut nested = std::process::Command::new(&own);
                nested.args(stand_in_args()).env(PART, "codex");
                Some(nested)
            }
            "forwarder" => {
                let report = serde_json::to_vec(&(std::process::id(), hook_host())).unwrap();
                let unfinished = folder.join("unfinished");
                std::fs::write(&unfinished, report).unwrap();
                std::fs::rename(unfinished, folder.join(REPORT)).unwrap();
                None
            }
            other => panic!("unknown part {other}"),
        };
        let child = command.as_mut().map(|command| command.spawn().unwrap());
        let deadline = std::time::Instant::now() + 2 * WAIT;
        while folder.join(RUNNING).exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        if let Some(mut child) = child {
            child.wait().unwrap();
        }
    }

    struct StandIn {
        child: std::process::Child,
        folder: PathBuf,
    }

    impl StandIn {
        fn start(mut command: std::process::Command, part: &str, folder: PathBuf) -> Self {
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join(RUNNING), "").unwrap();
            let child = command
                .args(stand_in_args())
                .env(PART, part)
                .env(FOLDER, &folder)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            Self { child, folder }
        }

        fn pid(&self) -> u32 {
            self.child.id()
        }

        /// What its forwarder sent: the forwarder's process id and the host it names.
        fn report(&self) -> (u32, Option<ProcessStamp>) {
            let deadline = std::time::Instant::now() + WAIT;
            loop {
                if let Ok(report) = std::fs::read(self.folder.join(REPORT)) {
                    return serde_json::from_slice(&report).unwrap();
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "no report from the stand-in"
                );
                std::thread::sleep(POLL);
            }
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.folder.join(RUNNING));
            let _ = self.child.wait();
        }
    }

    /// A folder beside the test binary, so one file system holds both. `None` on Windows.
    fn stand_in_root() -> Option<(tempfile::TempDir, PathBuf)> {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            return None;
        }
        let own = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(own.parent().unwrap()).unwrap();
        let root = dir.path().canonicalize().unwrap();
        Some((dir, root))
    }

    /// Puts the stand-in at `path`. Linux gets a link, because a file another test's child still
    /// holds open for writing does not start there. macOS may name a linked file by its other path.
    fn install(path: &Path) {
        let own = std::env::current_exe().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if ade_platform::host_os() == ade_platform::HostOs::Linux {
            std::fs::hard_link(own, path).unwrap();
        } else {
            std::fs::copy(own, path).unwrap();
        }
        // macOS examines a new program at its first start. That must not use up the poll's 5 s.
        let first = std::process::Command::new(path)
            .args(stand_in_args())
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(first.success());
    }

    fn native_program(root: &Path) -> PathBuf {
        let program = root.join("codex");
        install(&program);
        program
    }

    fn native(recorded: Recorded) -> ProcessStamp {
        match recorded {
            Recorded::Native(native) => native,
            Recorded::LaunchShape => panic!("the stand-in was not recorded"),
        }
    }

    /// The core's answer to a report, with the forwarder's parent read as at a connection.
    fn answer(recorded: ProcessStamp, (forwarder, host): (u32, Option<ProcessStamp>)) -> Admission {
        admit_report(Some(Recorded::Native(recorded)), parent_of(forwarder), host)
    }

    #[test]
    fn a_native_stand_in_codex_is_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let program = native_program(&root);
        assert_eq!(shape(&program), Shape::Native(program.clone()));
        let codex = StandIn::start(
            std::process::Command::new(&program),
            "codex",
            root.join("tab"),
        );
        let recorded = native(record_at_launch(codex.pid(), &program));
        assert_eq!(recorded.pid, codex.pid());
        let report = codex.report();
        assert_eq!(report.1, Some(recorded));
        assert_eq!(answer(recorded, report), Admission::Admitted);
    }

    /// The npm launcher's tree with the platform package of this machine. A shell script stands
    /// for `codex.js`, which Node would run.
    fn npm_stand_in(root: &Path, script: &str) -> (PathBuf, StandIn) {
        let (platform, triple) = platform_package().expect("a platform package for this machine");
        let package = root.join("lib/node_modules/@openai/codex");
        let launcher = package.join("bin/codex.js");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name": "@openai/codex"}"#).unwrap();
        std::fs::write(&launcher, format!("#!/bin/sh\n{script}\n")).unwrap();
        let program = package
            .join("node_modules")
            .join(platform)
            .join("vendor")
            .join(triple)
            .join("bin/codex");
        install(&program);
        assert_eq!(shape(&launcher), Shape::NpmLauncher(program.clone()));
        let mut command = std::process::Command::new("/bin/sh");
        command.arg(&launcher).env(NATIVE, &program);
        let codex = StandIn::start(command, "codex", root.join("tab"));
        (launcher, codex)
    }

    #[test]
    fn an_npm_stand_in_codex_that_replaces_its_launcher_is_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let (launcher, codex) = npm_stand_in(&root, &format!("exec \"${NATIVE}\" \"$@\""));
        let recorded = native(record_at_launch(codex.pid(), &launcher));
        assert_eq!(recorded.pid, codex.pid());
        let report = codex.report();
        assert_eq!(report.1, Some(recorded));
        assert_eq!(answer(recorded, report), Admission::Admitted);
    }

    #[test]
    fn an_npm_stand_in_codex_that_is_its_launchers_child_is_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let (launcher, codex) = npm_stand_in(&root, &format!("\"${NATIVE}\" \"$@\"\nexit $?"));
        let recorded = native(record_at_launch(codex.pid(), &launcher));
        assert_eq!(
            parent_of(recorded.pid).map(|parent| parent.pid),
            Some(codex.pid())
        );
        let report = codex.report();
        assert_eq!(report.1, Some(recorded));
        assert_eq!(answer(recorded, report), Admission::Admitted);
    }

    #[test]
    fn a_nested_stand_in_codex_is_not_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let program = native_program(&root);
        let codex = StandIn::start(
            std::process::Command::new(&program),
            "outer",
            root.join("tab"),
        );
        let recorded = native(record_at_launch(codex.pid(), &program));
        let (forwarder, host) = codex.report();
        // The nested process runs the same program and is a child of N, and is still not N.
        let nested = host.expect("the nested codex is the hook host");
        assert_eq!(parent_of(nested.pid), Some(recorded));
        assert_eq!(ProcProcs.exe(nested.pid), Some(program));
        assert_eq!(answer(recorded, (forwarder, host)), Admission::Dropped);
        // Naming N does not help: the forwarder's own parent is the nested process.
        assert_eq!(
            answer(recorded, (forwarder, Some(recorded))),
            Admission::Dropped
        );
    }

    #[test]
    fn a_reused_process_id_is_not_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let program = native_program(&root);
        let codex = StandIn::start(
            std::process::Command::new(&program),
            "codex",
            root.join("tab"),
        );
        let live = native(record_at_launch(codex.pid(), &program));
        let report = codex.report();
        // N was an earlier process with the id the live one has now.
        let earlier = ProcessStamp {
            start: live.start - 1,
            ..live
        };
        assert_eq!(answer(earlier, report), Admission::Dropped);
        assert_eq!(
            answer(earlier, (report.0, Some(earlier))),
            Admission::Dropped
        );
        assert_eq!(answer(live, report), Admission::Admitted);
    }

    #[test]
    fn a_report_with_a_foreign_parent_is_not_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let program = native_program(&root);
        let codex = StandIn::start(
            std::process::Command::new(&program),
            "codex",
            root.join("tab"),
        );
        let recorded = native(record_at_launch(codex.pid(), &program));
        // A forwarder that this test started, not the recorded Codex.
        let foreign = StandIn::start(
            std::process::Command::new(&program),
            "forwarder",
            root.join("foreign"),
        );
        let (forwarder, host) = foreign.report();
        assert_eq!(forwarder, foreign.pid());
        assert_eq!(host.map(|host| host.pid), Some(std::process::id()));
        assert_eq!(answer(recorded, (forwarder, host)), Admission::Dropped);
        assert_eq!(
            answer(recorded, (forwarder, Some(recorded))),
            Admission::Dropped
        );
    }

    #[test]
    fn an_ended_stand_in_codex_is_not_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let program = native_program(&root);
        let codex = StandIn::start(
            std::process::Command::new(&program),
            "codex",
            root.join("tab"),
        );
        let recorded = native(record_at_launch(codex.pid(), &program));
        let report = codex.report();
        drop(codex);
        assert_eq!(start_time(recorded.pid), None);
        assert_eq!(ProcProcs.exe(recorded.pid), None);
        assert!(ProcProcs.children(recorded.pid).is_empty());
        assert_eq!(
            observe(&ProcProcs, recorded.pid, &Shape::Native(program)),
            None
        );
        assert_eq!(answer(recorded, report), Admission::Dropped);
    }

    /// macOS can name the program by either path of the file, and both are the same program.
    #[test]
    fn a_hard_linked_stand_in_codex_is_confirmed_on_macos() {
        if ade_platform::host_os() != ade_platform::HostOs::Macos {
            return;
        }
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let program = native_program(&root);
        let linked = root.join("linked");
        std::fs::hard_link(&program, &linked).unwrap();
        assert_eq!(shape(&linked), Shape::Native(linked.clone()));
        let codex = StandIn::start(
            std::process::Command::new(&program),
            "codex",
            root.join("tab"),
        );
        // Whichever path the kernel reports, one of these two differs from it.
        let recorded = native(record_at_launch(codex.pid(), &linked));
        assert_eq!(native(record_at_launch(codex.pid(), &program)), recorded);
        assert_eq!(recorded.pid, codex.pid());
        assert_eq!(answer(recorded, codex.report()), Admission::Admitted);
    }

    #[test]
    fn a_copy_of_the_stand_in_codex_is_not_confirmed() {
        let Some((_dir, root)) = stand_in_root() else {
            return;
        };
        let program = native_program(&root);
        let copy = root.join("copy");
        std::fs::copy(&program, &copy).unwrap();
        let codex = StandIn::start(
            std::process::Command::new(&program),
            "codex",
            root.join("tab"),
        );
        let recorded = native(record_at_launch(codex.pid(), &program));
        assert_eq!(recorded.pid, codex.pid());
        assert_eq!(shape(&copy), Shape::Native(copy.clone()));
        assert_eq!(
            observe(&ProcProcs, codex.pid(), &Shape::Native(copy.clone())),
            None
        );
        // A path that cannot be read is no match either.
        std::fs::remove_file(&copy).unwrap();
        assert_eq!(observe(&ProcProcs, codex.pid(), &Shape::Native(copy)), None);
    }

    /// macOS names the program of another user's process and hides its start time.
    #[test]
    fn a_process_of_another_user_is_not_confirmed_on_macos() {
        if ade_platform::host_os() != ade_platform::HostOs::Macos {
            return;
        }
        let launchd = Shape::Native(PathBuf::from("/sbin/launchd"));
        assert_eq!(observe(&ProcProcs, 1, &launchd), None);
    }
}
