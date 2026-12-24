//! Process trees, containment and survivors (contract 1.5).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::api::ipc::UserId;
use crate::api::paths::CanonicalPath;
use crate::error::PlatformError;
use crate::types::{BootId, Containment, ExitStatus, LaunchSpec, ProcessIdentity, Signal};

/// How long `ProcessTree::members` and `ProcessTree::unit` may block (1.5).
pub const MEMBERS_BOUND: Duration = Duration::from_secs(1);
/// How long `ProcessSupervisor::spawn_piped` and `find_survivors` may block (1.5).
pub const SUPERVISOR_BOUND: Duration = Duration::from_secs(5);
/// After the kill step of a stop, how long the platform waits for the root and the unit (1.4.3).
pub const KILL_WAIT: Duration = Duration::from_secs(2);
/// The grace of the close sequence a Windows `signal(Hangup)` queues on a PTY tree (1.6).
pub const WINDOWS_HANGUP_GRACE: Duration = Duration::from_secs(3);

/// One containment unit: the first process (the root) and everything it starts.
pub trait ProcessTree: Send + Sync {
    fn identity(&self) -> &ProcessIdentity;
    fn containment(&self) -> &Containment;
    /// Membership in this unit: the cgroup on Linux, the session and its descendants on macOS
    /// (control 3.3). An unavailable observation returns `None`.
    fn contains(&self, _pid: u32) -> Option<bool> {
        None
    }
    /// `contains`, where on macOS a process on the line that was started with every one of
    /// `variables` is inside too (control 3.3). The variables only find a member, never prove
    /// that the unit is empty. Systems that do not read them answer `contains`.
    fn contains_started_with(&self, pid: u32, _variables: &[(&str, &str)]) -> Option<bool> {
        self.contains(pid)
    }
    /// Blocking, bounded by 1 s. Live members, the root included while it lives. Past the bound:
    /// what was found so far, with `complete: false`.
    fn members(&self) -> Result<Members, PlatformError>;
    /// The parent of a member, by the rules of `process_facts`.
    fn parent(&self, pid: u32) -> Option<u32> {
        process_facts(pid).map(|facts| facts.parent)
    }
    /// To every member, mapped per 1.6.
    fn signal(&self, signal: Signal) -> Result<(), PlatformError>;
    /// The root's exit status, without blocking.
    fn try_wait(&self) -> Result<Option<ExitStatus>, PlatformError>;
    /// Blocking up to `timeout`: the root's exit status.
    fn wait(&self, timeout: Duration) -> Result<Option<ExitStatus>, PlatformError>;
    /// Blocking, bounded by 1 s: whether anything of the unit still lives. The root can exit first.
    /// May be called again after a stop to clear an earlier `Unknown`.
    fn unit(&self) -> Result<UnitState, PlatformError>;
    /// Blocking, bounded by grace + 4 s. Piped tree: `first` (Hangup or Terminate) to every member, up to
    /// `grace` for the unit to empty, then Kill. PTY tree: the close sequence of 1.4.3, whose first
    /// step is the hangup. Idempotent. Timeout or any other error means the stop proved nothing.
    fn stop(&self, first: Signal, grace: Duration) -> Result<StopReport, PlatformError>;
    /// What the core stores so a restarted core can find survivors (1.5.2).
    fn record(&self) -> Result<RecordedTree, PlatformError>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Members {
    pub processes: Vec<ProcessIdentity>,
    pub complete: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum UnitState {
    /// Proven empty by a complete check made after the stop: the cgroup's `cgroup.events` reads
    /// `populated 0` (which covers its whole subtree), or the job's `ActiveProcesses` is 0.
    Empty,
    /// Proven: this many members live (cgroup or job).
    Live { members: usize },
    /// Session mode: nothing found, which does not prove the unit is empty; on macOS the proof of
    /// 1.5.1 failed or did not finish.
    NoneFound,
    /// macOS session mode: the proof of 1.5.1 holds. The terminal's session, its kept groups and
    /// every member any check has seen are gone; a process that left the session while no check
    /// saw it may still live, so this does not prove the unit empty.
    SessionEmpty,
    /// Session mode: these members were found.
    Found { members: Vec<ProcessIdentity> },
    /// The check could not finish: it timed out, an OS call failed, or the unit was still being
    /// killed when the bound passed. Proves nothing.
    Unknown { reason: &'static str },
}

impl UnitState {
    /// True only for Empty, never for SessionEmpty. The single test behind the core's `none`
    /// (decision 16).
    pub fn proves_empty(&self) -> bool {
        matches!(self, UnitState::Empty)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StopReport {
    /// The root's own status, recorded when it exited, before or during the stop. Unknown only when
    /// the root could not be reaped within the bound.
    pub root: ExitStatus,
    /// True when the platform had to kill.
    pub forced: bool,
    pub unit: UnitState,
}

/// Whether S1 crash recovery may call `ProcessSupervisor::kill_survivor`
/// on this host. macOS cannot fence PID reuse across check and kill
/// (platform.md §1.5.2).
pub const fn can_kill_recovery_survivors() -> bool {
    cfg!(any(target_os = "linux", target_os = "windows"))
}

/// What the OS shows about one process; both values belong to the same process (1.5.4).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProcessFacts {
    pub parent: u32,
    /// In the unit of `ProcessIdentity::started`, so a caller can compare the two.
    pub start: u64,
}

/// The parent and start time of any process of this user. `None` when it is gone or the OS does not
/// show it. On Linux and macOS an ended process that its parent has not reaped still has its facts.
/// On Windows the parent may have ended long ago and its id may name another process by now, one
/// that started after `pid` did.
pub fn process_facts(pid: u32) -> Option<ProcessFacts> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::process_facts(pid)
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::process_facts(pid)
    }
    #[cfg(windows)]
    {
        crate::windows::process_facts(pid)
    }
}

/// Whether the process with this id and start time still runs, whatever became of its program file.
/// One that has ended does not, even while its parent has not reaped it.
pub fn process_runs(pid: u32, start: u64) -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::linux::process_runs(pid, start)
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::process_runs(pid, start)
    }
    #[cfg(windows)]
    {
        crate::windows::process_runs(pid, start)
    }
}

/// The executable a process runs, with links resolved. `None` as for `process_facts`, and for an
/// ended process.
pub fn process_program(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::process_program(pid)
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::process_program(pid)
    }
    #[cfg(windows)]
    {
        crate::windows::process_program(pid)
    }
}

/// Whether the program a process runs, as `process_program` names it, is the file at `expected`,
/// a resolved path. macOS can name one file by two paths (letter case, hard links), so there the
/// device and inode decide when the paths differ.
pub fn is_same_program(running: &Path, expected: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        running == expected || crate::macos::is_same_file(running, expected)
    }
    #[cfg(not(target_os = "macos"))]
    {
        running == expected
    }
}

/// The direct children of a process, in ascending order. Empty when they cannot be read.
pub fn process_children(pid: u32) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::process_children(pid)
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::process_children(pid)
    }
    #[cfg(windows)]
    {
        crate::windows::process_children(pid)
    }
}

/// One process `processes_in` found. The name is the system's short name of it, for a person to
/// recognise; it proves nothing about the program.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProcessIn {
    pub pid: u32,
    pub name: String,
}

/// This user's processes whose working directory is `dir` or below it (1.5.4). A process that
/// hides its working directory is left out. `None`: this system cannot tell.
pub fn processes_in(dir: &CanonicalPath) -> Option<Vec<ProcessIn>> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::processes_in(dir.as_path())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        None
    }
}

pub trait ProcessSupervisor: Send + Sync {
    /// Compare a peer with a cgroup that may have survived an earlier core instance.
    fn recorded_cgroup_contains(&self, _path: &str, _pid: u32) -> Option<bool> {
        None
    }

    /// Blocking, bounded by 5 s. A child with pipes instead of a PTY (Git, a client's JSON-RPC server,
    /// the shell probe of 5.3), in its own containment unit, with no console window on Windows.
    fn spawn_piped(
        &self,
        spec: &LaunchSpec,
        stdio: PipedStdio,
    ) -> Result<PipedChild, PlatformError>;
    /// Blocking, bounded by 5 s. After a core restart: for each record, the live processes that
    /// provably belong to it (1.5.2).
    fn find_survivors(&self, recorded: &[RecordedTree]) -> Result<Vec<Survivors>, PlatformError>;
    /// Kills one survivor only if it is still that process (1.5.2). Takes only an `exact` entry;
    /// `related` entries are bare identities and cannot be passed.
    fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError>;
    /// The calling process.
    fn current(&self) -> Result<ProcessIdentity, PlatformError>;
    /// The current boot (1.3, decision 18). Linux and macOS: Known; Windows: Unknown.
    fn boot_id(&self) -> BootId;
    /// The OS user this process runs as; equal to `PeerIdentity::user` of a same-user peer (2.2).
    fn current_user(&self) -> UserId;
    /// The free function of the same name (1.5.4). It is here so that the fakes can be a system
    /// that cannot tell.
    fn processes_in(&self, dir: &CanonicalPath) -> Option<Vec<ProcessIn>> {
        processes_in(dir)
    }
}

/// false: the stream goes to the null device.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PipedStdio {
    pub stdin: bool,
    pub stdout: bool,
    pub stderr: bool,
}

pub struct PipedChild {
    pub stdin: Option<Box<dyn Write + Send>>,
    pub stdout: Option<Box<dyn Read + Send>>,
    pub stderr: Option<Box<dyn Read + Send>>,
    pub tree: Box<dyn ProcessTree>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct RecordedTree {
    pub tag: String,
    /// Kind and id of the unit.
    pub containment: Containment,
    pub root: ProcessIdentity,
    /// Members seen when the record was taken, with their start times.
    pub members: Vec<ProcessIdentity>,
}

#[derive(Debug)]
pub struct Survivors {
    pub tag: String,
    /// Live processes whose identity equals a recorded root or member exactly. The only ones
    /// `kill_survivor` accepts.
    pub exact: Vec<ExactSurvivor>,
    /// Live processes tied to the record only by session or terminal number and start time. Such
    /// numbers can be reused after a crash, so these are evidence for `possible`, never for a kill.
    pub related: Vec<ProcessIdentity>,
    /// True only when the check finished and left out or skipped no process; an empty complete
    /// answer needs `populated 0`, a proven-absent cgroup or `ActiveProcesses` 0 (1.5.2).
    pub complete: bool,
}

/// Made only by `find_survivors`. It has no `Deserialize`, so it cannot come from the store or the
/// wire.
#[derive(Debug, PartialEq, Eq)]
pub struct ExactSurvivor {
    identity: ProcessIdentity,
    tag: String,
}

impl ExactSurvivor {
    /// Only this crate's `find_survivors` implementations make one.
    pub(crate) fn new(identity: ProcessIdentity, tag: String) -> Self {
        ExactSurvivor { identity, tag }
    }

    pub fn identity(&self) -> &ProcessIdentity {
        &self.identity
    }

    pub fn tag(&self) -> &str {
        &self.tag
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KillOutcome {
    Killed,
    AlreadyGone,
    NotSameProcess,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_empty_proves_empty() {
        assert!(UnitState::Empty.proves_empty());
        assert!(!UnitState::Live { members: 0 }.proves_empty());
        assert!(!UnitState::NoneFound.proves_empty());
        assert!(!UnitState::Found { members: vec![] }.proves_empty());
        assert!(!UnitState::Unknown { reason: "x" }.proves_empty());
    }

    #[test]
    fn recorded_tree_json_matches_the_contract() {
        let json = r#"{"tag":"term_01J:3","containment":{"kind":"session","sid":48211,"tty":34817},"root":{"pid":48211,"started":"1765185600123456","boot":"6fd5a44b-35f4-4ad4-a9b9-6b9be13e1fe9"},"members":[{"pid":48230,"started":"1765185603000001","boot":"6fd5a44b-35f4-4ad4-a9b9-6b9be13e1fe9"}]}"#;
        let tree: RecordedTree = serde_json::from_str(json).unwrap();
        assert_eq!(tree.root.pid, 48211);
        assert_eq!(serde_json::to_string(&tree).unwrap(), json);
    }
}

#[cfg(test)]
mod recovery_tests {
    #[test]
    fn survivor_kill_requires_a_platform_that_can_fence_pid_reuse() {
        match std::env::consts::OS {
            "linux" | "windows" => assert!(super::can_kill_recovery_survivors()),
            _ => assert!(!super::can_kill_recovery_survivors()),
        }
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_is_found_by_its_folder_or_one_below_and_not_by_a_folder_with_a_longer_name() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("ade-processes-in-{}", std::process::id()));
        let (inside, beside) = (root.join("task/sub"), root.join("task-2"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&beside).unwrap();
        let sleep = |dir: &Path| {
            std::process::Command::new("/bin/sleep")
                .arg("30")
                .current_dir(dir)
                .spawn()
                .unwrap()
        };
        let mut children = [sleep(&inside), sleep(&beside)];
        let dir = CanonicalPath::new(root.join("task").to_str().unwrap().into());
        let found = processes_in(&dir);
        for child in &mut children {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert_eq!(
            found,
            Some(vec![ProcessIn {
                pid: children[0].id(),
                name: "sleep".into(),
            }])
        );
        assert_eq!(processes_in(&dir), Some(Vec::new()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_system_that_cannot_tell_says_so() {
        assert_eq!(processes_in(&CanonicalPath::new("/work".into())), None);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod facts_tests {
    use super::*;

    #[test]
    fn a_child_is_read_with_its_parent_start_and_program_until_it_is_reaped() {
        let own = std::process::id();
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        let facts = process_facts(pid);
        let program = process_program(pid);
        let children = process_children(own);
        child.kill().unwrap();
        child.wait().unwrap();

        let facts = facts.expect("facts of a live child");
        assert_eq!(facts.parent, own);
        assert!(facts.start >= process_facts(own).unwrap().start);
        assert_eq!(program, std::fs::canonicalize("/bin/sleep").ok());
        assert!(children.contains(&pid), "{children:?}");

        assert_eq!(process_facts(pid), None);
        assert_eq!(process_program(pid), None);
        assert!(process_children(pid).is_empty());
        assert!(!process_children(own).contains(&pid));
    }

    #[test]
    fn an_ended_child_no_longer_runs_before_it_is_reaped() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        let start = process_facts(pid).expect("facts of a live child").start;
        let live = process_runs(pid, start);
        let reused = process_runs(pid, start - 1);
        child.kill().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while process_runs(pid, start) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let ended = !process_runs(pid, start);
        let facts = process_facts(pid);
        child.wait().unwrap();

        assert!(live);
        assert!(!reused);
        assert!(ended);
        assert_eq!(facts.map(|facts| facts.start), Some(start));
        assert!(!process_runs(pid, start));
    }
}
