use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock, mpsc};
use std::time::{Duration, Instant};

use ade_platform::{
    Containment, Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, ProcessTree, Signal,
};
use regex::Regex;
use serde_json::json;
use uuid::Uuid;

use crate::store::UnitKind;
use crate::wire::common::{Error, GitInfo};

use super::{error, internal};

const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);
const CLONE_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const STOP_GRACE: Duration = Duration::from_secs(2);
const STDERR_BYTES: usize = 64 * 1024;
const STDERR_TAIL_BYTES: usize = 2 * 1024;
const STDOUT_BYTES: usize = 32 * 1024 * 1024;
/// Config hooks (`hook.<name>.event`) run whatever `core.hooksPath` says, so each
/// event the core's commands trigger is switched off (§4.4.3). The list comes from
/// the ADE-10n probe (2026-12-09, Git 2.56.1): every command the core runs, with a
/// config hook on each githooks(5) event. Probe again when adding a Git command.
const CONFIG_HOOKS_OFF: [&str; 3] = [
    "hook.post-checkout.enabled=false",
    "hook.post-index-change.enabled=false",
    "hook.reference-transaction.enabled=false",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum GitMode<'a> {
    Normal,
    Isolated,
    Comparison,
    Patch,
    /// The files of a checkout against this copy of its index (§4.4.10).
    Checkout(&'a Path),
    Clone,
    BranchLocal,
    BranchNetwork {
        ssh_command: Option<&'a str>,
        listing: bool,
    },
}

pub(super) const PATCH_BYTES: usize = 4 * 1024 * 1024;
pub(super) const BRANCH_REMOTE_BYTES: usize = 4 * 1024 * 1024;

/// Git executable resolution and supervised command state (§4.4.3).
pub struct GitRunner {
    pub(super) platform: Arc<Platform>,
    unit_kind: Arc<Mutex<UnitKind>>,
    command: RwLock<Option<GitCommand>>,
    pending: Mutex<HashMap<String, Arc<dyn ProcessTree>>>,
    pub(super) read_timeout: Duration,
}

#[derive(Clone)]
struct GitCommand {
    program: PathBuf,
    environment: Environment,
}

impl GitRunner {
    /// Use the core-wide containment kind, initially `UnitKind::Unknown` (§4.5.10).
    pub fn new(platform: Arc<Platform>, unit_kind: Arc<Mutex<UnitKind>>) -> Self {
        Self {
            platform,
            unit_kind,
            command: RwLock::new(None),
            pending: Mutex::new(HashMap::new()),
            read_timeout: READ_TIMEOUT,
        }
    }

    /// Git environment overrides can change checkout discovery. Use its normal read in that case.
    pub(super) fn checkout_discovery_uid(&self) -> Option<u32> {
        if COMPARISON.get().is_some() || ISOLATED_READS.get() {
            return None;
        }
        let command = self.command.read().ok()?;
        if command.as_ref()?.environment.names().any(|name| {
            let name = name.to_string_lossy();
            name.starts_with("GIT_")
                && !matches!(
                    name.as_ref(),
                    "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM" | "GIT_CONFIG_NOSYSTEM"
                )
        }) {
            return None;
        }
        match self.platform.processes.current_user() {
            ade_platform::UserId::Uid(uid) => Some(uid),
            ade_platform::UserId::Sid(_) => None,
        }
    }

    pub(crate) fn unit_kind(&self) -> Result<UnitKind, Error> {
        self.unit_kind
            .lock()
            .map(|kind| *kind)
            .map_err(|_| internal())
    }

    pub(crate) fn live_tree_ended(&self, tag: &str) -> Result<Option<bool>, Error> {
        let tree = self
            .pending
            .lock()
            .map_err(|_| internal())?
            .get(tag)
            .cloned();
        let Some(tree) = tree else {
            return Ok(None);
        };
        let ended = tree.unit().is_ok_and(|state| state.proves_empty());
        Ok(Some(ended))
    }

    pub(super) fn release_tree(&self, tag: &str) -> Result<(), Error> {
        let tree = self.pending.lock().map_err(|_| internal())?.remove(tag);
        drop(tree);
        Ok(())
    }

    /// A mutating command of a creation: the owner's Git settings and inherited `GIT_*` variables
    /// stay out, as for the sandbox's Git (projects.md 4).
    pub(crate) fn mutate_isolated(
        &self,
        cwd: &Path,
        args: &[OsString],
        tag: String,
        record: impl FnOnce(&dyn ProcessTree) -> Result<(), Error>,
    ) -> CommandResult {
        self.execute(
            cwd,
            args,
            tag,
            WRITE_TIMEOUT,
            Some(record),
            GitMode::Isolated,
        )
    }

    /// A wizard clone can use the owner's Git credential helper and SSH agent.
    pub(crate) fn mutate_clone(
        &self,
        cwd: &Path,
        args: &[OsString],
        tag: String,
        record: impl FnOnce(&dyn ProcessTree) -> Result<(), Error>,
    ) -> CommandResult {
        let timeout = if crate::projects::create::fault::fails("clone_deadline") {
            Duration::from_secs(1)
        } else {
            CLONE_TIMEOUT
        };
        self.execute(cwd, args, tag, timeout, Some(record), GitMode::Clone)
    }

    pub(super) fn mutate(
        &self,
        cwd: &Path,
        args: &[OsString],
        tag: String,
        record: impl FnOnce(&dyn ProcessTree) -> Result<(), Error>,
    ) -> CommandResult {
        self.execute(cwd, args, tag, WRITE_TIMEOUT, Some(record), GitMode::Normal)
    }

    pub(super) fn branch_network(
        &self,
        cwd: &Path,
        args: &[&str],
        timeout: Duration,
        listing: bool,
    ) -> Result<GitOutput, Error> {
        let deadline = Instant::now() + timeout;
        let configured = run_git_read_bounded(
            self,
            cwd,
            &["config".into(), "--get".into(), "core.sshCommand".into()],
            timeout,
        )?;
        let configured = match configured.exit_code() {
            Some(0) => Some(
                std::str::from_utf8(&configured.stdout)
                    .map_err(|_| git_failure("Git returned a non-UTF-8 SSH command"))?
                    .trim_end_matches(['\r', '\n']),
            ),
            Some(1) => None,
            _ => return Err(git_failure("Git could not read its SSH command")),
        };
        let left = remaining(deadline);
        if left.is_zero() {
            return Err(git_timeout(timeout));
        }
        self.execute::<fn(&dyn ProcessTree) -> Result<(), Error>>(
            cwd,
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
            format!("git:branches:{}", Uuid::now_v7()),
            left,
            None,
            GitMode::BranchNetwork {
                ssh_command: configured,
                listing,
            },
        )
        .result
    }

    pub(super) fn branch_local(&self, cwd: &Path, args: &[&str]) -> Result<GitOutput, Error> {
        self.execute::<fn(&dyn ProcessTree) -> Result<(), Error>>(
            cwd,
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
            format!("git:branches-local:{}", Uuid::now_v7()),
            self.read_timeout,
            None,
            GitMode::BranchLocal,
        )
        .result
    }

    fn execute<F>(
        &self,
        cwd: &Path,
        args: &[OsString],
        tag: String,
        timeout: Duration,
        record: Option<F>,
        mode: GitMode<'_>,
    ) -> CommandResult
    where
        F: FnOnce(&dyn ProcessTree) -> Result<(), Error>,
    {
        let _spent = crate::meter::Spent::on(crate::meter::Part::Git);
        let write = record.is_some();
        let deadline = Instant::now() + timeout;
        let started = self.spawn(cwd, args, &tag, write, mode);
        let (mut child, deadline) = match started {
            Ok(child) => (child, deadline),
            Err(failure) => {
                return CommandResult {
                    result: Err(failure),
                    possible: false,
                };
            }
        };

        let kind = match child.tree.containment() {
            Containment::Cgroup { .. } => UnitKind::Cgroup,
            Containment::Job => UnitKind::Job,
            Containment::Session { .. } => UnitKind::Session,
        };
        let result = self
            .unit_kind
            .lock()
            .map_err(|_| internal())
            .map(|mut current| {
                if *current == UnitKind::Unknown {
                    *current = kind;
                }
            })
            .and_then(|()| {
                if let Some(record) = record {
                    record(child.tree.as_ref())?;
                }
                let stdout = read_pipe(
                    child.stdout.take(),
                    STDOUT_BYTES,
                    false,
                    matches!(mode, GitMode::Patch | GitMode::Checkout(_)),
                    matches!(mode, GitMode::BranchNetwork { listing: true, .. }),
                )?;
                let stderr = read_pipe(child.stderr.take(), STDERR_BYTES, true, false, false)?;
                let status = child
                    .tree
                    .wait(remaining(deadline))
                    .map_err(|_| git_failure("Git wait failed"))?
                    .ok_or_else(|| git_timeout(timeout))?;
                let stdout = receive(stdout, deadline, timeout)?;
                let stderr = receive(stderr, deadline, timeout)?;
                Ok(GitOutput {
                    status,
                    stdout: if mode == GitMode::Clone {
                        Vec::new()
                    } else {
                        stdout
                    },
                    stderr_tail: sanitize_stderr(&stderr, self.platform.paths.as_ref(), mode),
                })
            });

        let possible = match &result {
            Ok(output) if says_it_ended(args, output.exit_code()) => false,
            Ok(_) => !child.tree.unit().is_ok_and(|state| state.proves_empty()),
            Err(_) => !child
                .tree
                .stop(Signal::Terminate, STOP_GRACE)
                .is_ok_and(|report| report.unit.proves_empty()),
        };
        if possible
            && write
            && let Ok(mut pending) = self.pending.lock()
        {
            pending.insert(tag, Arc::from(child.tree));
        }
        CommandResult { result, possible }
    }

    fn spawn(
        &self,
        cwd: &Path,
        args: &[OsString],
        tag: &str,
        write: bool,
        mode: GitMode<'_>,
    ) -> Result<ade_platform::PipedChild, Error> {
        let command = self
            .command
            .read()
            .map_err(|_| internal())?
            .clone()
            .ok_or_else(|| {
                error(
                    "unavailable",
                    "Git is unavailable",
                    json!({"dependency": "git"}),
                )
            })?;
        let hooks = self
            .platform
            .paths
            .empty_dir()
            .map_err(super::platform_error)?;
        let mut hooks_arg = OsString::from("core.hooksPath=");
        hooks_arg.push(&hooks);
        let git_args = [
            "-c".into(),
            hooks_arg,
            "-c".into(),
            "core.fsmonitor=false".into(),
            "-c".into(),
            "submodule.recurse=false".into(),
            "-c".into(),
            "core.longpaths=true".into(),
        ]
        .into_iter()
        .chain(
            CONFIG_HOOKS_OFF
                .into_iter()
                .flat_map(|setting| ["-c".into(), setting.into()]),
        )
        .chain(
            matches!(mode, GitMode::Clone | GitMode::BranchNetwork { .. })
                .then_some([
                    "-c".into(),
                    "core.askPass=".into(),
                    "-c".into(),
                    "credential.interactive=false".into(),
                ])
                .into_iter()
                .flatten(),
        )
        .chain(args.iter().cloned())
        .collect();
        let mut env = command.environment;
        if !matches!(
            mode,
            GitMode::Normal
                | GitMode::Checkout(_)
                | GitMode::BranchLocal
                | GitMode::BranchNetwork { .. }
        ) {
            let git_variables: Vec<_> = env
                .names()
                .filter(|name| {
                    name.to_string_lossy()
                        .to_ascii_uppercase()
                        .starts_with("GIT_")
                })
                .map(std::ffi::OsStr::to_owned)
                .collect();
            for name in git_variables {
                env.remove(&name);
            }
        }
        match mode {
            GitMode::Normal => {}
            GitMode::BranchLocal => env.set("GIT_NO_LAZY_FETCH", "1"),
            GitMode::Checkout(index) => {
                env.set("GIT_INDEX_FILE", index);
                // A fetched object would be written into the repository.
                env.set("GIT_NO_LAZY_FETCH", "1");
            }
            GitMode::Isolated | GitMode::Comparison | GitMode::Patch => {
                env.set("GIT_CONFIG_NOSYSTEM", "1");
                env.set("GIT_CONFIG_GLOBAL", hooks.join("config").as_os_str());
                env.set("GIT_ALLOW_PROTOCOL", "");
                if mode != GitMode::Isolated {
                    env.set("GIT_NO_LAZY_FETCH", "1");
                    env.set("GIT_NO_REPLACE_OBJECTS", "1");
                }
                if mode == GitMode::Patch {
                    // Only committed trees participate, even for attribute lookup.
                    env.set("GIT_DIR", cwd);
                    env.set("GIT_WORK_TREE", &hooks);
                    env.set("GIT_INDEX_FILE", hooks.join("index"));
                    if let [.., head, _] = args {
                        env.set("GIT_ATTR_SOURCE", head);
                    }
                }
            }
            GitMode::Clone => {
                env.remove(std::ffi::OsStr::new("SSH_ASKPASS"));
                env.set("SSH_ASKPASS_REQUIRE", "never");
                env.set("GCM_INTERACTIVE", "never");
                env.set("NETRC", hooks.join("netrc").as_os_str());
                env.set("GIT_ALLOW_PROTOCOL", "https:ssh");
                // Git's environment settings also override URL-specific http config.
                env.set("GIT_HTTP_LOW_SPEED_LIMIT", "1024");
                let low_speed_time = if crate::projects::create::fault::fails("clone_low_speed") {
                    "1"
                } else {
                    "120"
                };
                env.set("GIT_HTTP_LOW_SPEED_TIME", low_speed_time);
                env.set("GIT_SSH_VARIANT", "ssh");
                env.set(
                    "GIT_SSH_COMMAND",
                    concat!(
                        "ssh -F none -o BatchMode=yes -o IdentityFile=none ",
                        "-o PreferredAuthentications=publickey -o ConnectTimeout=30 ",
                        "-o ServerAliveInterval=30 -o ServerAliveCountMax=4",
                    ),
                );
            }
            GitMode::BranchNetwork { ssh_command, .. } => {
                env.remove(OsStr::new("GIT_ASKPASS"));
                env.remove(OsStr::new("SSH_ASKPASS"));
                env.set("SSH_ASKPASS_REQUIRE", "never");
                env.set("GCM_INTERACTIVE", "never");
                let command = env
                    .get(OsStr::new("GIT_SSH_COMMAND"))
                    .or(ssh_command.map(OsStr::new));
                if let Some(command) = command {
                    if let Some(command) = command.to_str().filter(|command| openssh(command)) {
                        env.set("GIT_SSH_COMMAND", format!("{command} -o BatchMode=yes"));
                    }
                } else if let Some(program) = env.get(OsStr::new("GIT_SSH")) {
                    if let Some(program) = program.to_str().filter(|program| openssh_name(program))
                    {
                        let quoted = program.replace('\'', "'\\''");
                        env.set("GIT_SSH_COMMAND", format!("'{quoted}' -o BatchMode=yes"));
                    }
                } else {
                    env.set("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
                }
            }
        }
        env.set("LC_ALL", "C.UTF-8");
        env.remove(std::ffi::OsStr::new("LANGUAGE"));
        env.set("GIT_TERMINAL_PROMPT", "0");
        if !write {
            env.set("GIT_OPTIONAL_LOCKS", "0");
        }
        self.platform
            .processes
            .spawn_piped(
                &LaunchSpec {
                    program: command.program,
                    args: git_args,
                    cwd: cwd.to_owned(),
                    env,
                    tag: tag.into(),
                    sandbox: None,
                },
                PipedStdio {
                    stdin: false,
                    stdout: true,
                    stderr: true,
                },
            )
            .map_err(|failure| match failure {
                ade_platform::PlatformError::Timeout { .. } => {
                    git_timeout(ade_platform::SUPERVISOR_BOUND)
                }
                _ => git_failure("Git could not be started"),
            })
    }
}

/// A custom transport or shell wrapper owns its arguments. Add an OpenSSH
/// flag only when the command directly starts OpenSSH.
fn openssh(command: &str) -> bool {
    let command = command.trim_start();
    if command.contains([';', '|', '&', '\n', '\r']) {
        return false;
    }
    let program = match command.as_bytes().first() {
        Some(b'\'' | b'"') => command[1..].split(char::from(command.as_bytes()[0])).next(),
        _ => command.split_whitespace().next(),
    };
    program.is_some_and(openssh_name)
}

fn openssh_name(program: &str) -> bool {
    program.rsplit(['/', '\\']).next().is_some_and(|name| {
        name.eq_ignore_ascii_case("ssh") || name.eq_ignore_ascii_case("ssh.exe")
    })
}

/// Whether Git's exit alone says that nothing it started still runs, whatever the system can prove
/// (§4.4.8). Each named exit comes from a `return` that Git reaches only when its work is over; the
/// lines are those of Git 2.56.1. Any other says nothing: `die` can leave a child running.
///
/// - `worktree repair`, 1 (builtin/worktree.c:1487, 1509): a link that one step could not repair,
///   also when a later step did. It starts no program.
/// - `worktree remove`, 255 (builtin/worktree.c:1419, 1473, 1477): something could not be deleted.
///   Its only child, `git status`, was waited for before (1405).
/// - `worktree add`, 255: `git branch` failed (builtin/worktree.c:992), the new record or its HEAD
///   was not made (551, 557, 565), the checkout did not start (592), or a hook ended with it (621).
///   Each child was waited for. A checkout that dies gives 128, and a filter may outlive it.
pub(super) fn says_it_ended(args: &[OsString], code: Option<i64>) -> bool {
    let word = |at: usize| args.get(at).and_then(|word| word.to_str());
    matches!(
        (word(0), word(1), code),
        (_, _, Some(0))
            | (Some("worktree"), Some("repair"), Some(1))
            | (Some("worktree"), Some("remove" | "add"), Some(255))
    )
}

/// A completed Git read (§4.4.3). Callers interpret command-specific exit codes.
/// Only the sanitized stderr tail is exposed.
pub struct GitOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr_tail: String,
}

impl std::fmt::Debug for GitOutput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitOutput")
            .field("status", &self.status)
            .field("stdout_bytes", &self.stdout.len())
            .finish_non_exhaustive()
    }
}

impl GitOutput {
    pub(crate) fn exit_code(&self) -> Option<i64> {
        match self.status {
            ExitStatus::UnixCode { code } => Some(i64::from(code)),
            ExitStatus::WindowsCode { code } => Some(i64::from(code)),
            ExitStatus::UnixSignal { signal, .. } => Some(128 + i64::from(signal)),
            ExitStatus::Unknown => None,
        }
    }

    pub(crate) fn checked(self) -> Result<Vec<u8>, Error> {
        if self.exit_code() == Some(0) {
            Ok(self.stdout)
        } else {
            Err(error(
                "git_failed",
                "Git exited unsuccessfully",
                json!({
                    "exit_code": self.exit_code().unwrap_or(-1),
                    "stderr_tail": self.stderr_tail,
                }),
            ))
        }
    }
}

pub(crate) struct CommandResult {
    pub result: Result<GitOutput, Error>,
    pub possible: bool,
}

/// Install and probe the Git executable resolved by the caller with `Shells`
/// at start-up and on environment reload (§4.2, §4.4.3). `None` means unavailable.
pub fn refresh_git(
    runner: &GitRunner,
    cwd: &Path,
    program: Option<PathBuf>,
    environment: Environment,
) -> Result<GitInfo, Error> {
    let available = program.is_some();
    *runner.command.write().map_err(|_| internal())? = program.map(|program| GitCommand {
        program,
        environment,
    });
    let version = if available {
        let output = run_git_read(runner, cwd, &["--version".into()])?.checked()?;
        Some(String::from_utf8_lossy(&output).trim().to_owned())
    } else {
        None
    };
    Ok(GitInfo { available, version })
}

thread_local! {
    static ISOLATED_READS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static COMPARISON: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Share a deadline and isolate all synchronous metadata reads of one comparison.
pub(crate) struct ComparisonReads(Option<Instant>);

impl ComparisonReads {
    pub(crate) fn enter() -> Self {
        Self::within(READ_TIMEOUT)
    }

    pub(super) fn within(bound: Duration) -> Self {
        Self(COMPARISON.replace(Some(Instant::now() + bound)))
    }

    /// The time that is left for Git and for what the core reads itself.
    pub(super) fn left(&self, runner: &GitRunner) -> Result<Duration, Error> {
        let left = remaining(COMPARISON.get().ok_or_else(internal)?).min(runner.read_timeout);
        if left.is_zero() {
            return Err(git_timeout(left));
        }
        Ok(left)
    }

    /// Compare or list the files of a checkout through a copy of its index. The owner's Git settings
    /// apply: without them files of Git LFS and Windows line ends show as changed (§4.4.10).
    pub(super) fn checkout(
        &self,
        runner: &GitRunner,
        cwd: &Path,
        index: &Path,
        args: &[OsString],
    ) -> Result<GitOutput, Error> {
        self.read(runner, cwd, args, GitMode::Checkout(index))
    }

    pub(super) fn patch(
        &self,
        runner: &GitRunner,
        cwd: &Path,
        args: &[OsString],
    ) -> Result<Vec<u8>, Error> {
        self.read(runner, cwd, args, GitMode::Patch)?.checked()
    }

    fn read(
        &self,
        runner: &GitRunner,
        cwd: &Path,
        args: &[OsString],
        mode: GitMode<'_>,
    ) -> Result<GitOutput, Error> {
        runner
            .execute::<fn(&dyn ProcessTree) -> Result<(), Error>>(
                cwd,
                args,
                format!("git:read:{}", Uuid::now_v7()),
                self.left(runner)?,
                None,
                mode,
            )
            .result
    }
}

impl Drop for ComparisonReads {
    fn drop(&mut self) {
        COMPARISON.set(self.0);
    }
}

/// While it lives, every `run_git_read` of this thread runs with the isolated environment of a
/// repository ADE has just created (no inherited `GIT_*`, no owner configuration): the creation's
/// own evidence and its registration must not depend on the owner's shell.
pub(crate) struct IsolatedReads(bool);

impl IsolatedReads {
    pub(crate) fn enter() -> Self {
        Self(ISOLATED_READS.with(|flag| flag.replace(true)))
    }
}

impl Drop for IsolatedReads {
    fn drop(&mut self) {
        ISOLATED_READS.with(|flag| flag.set(self.0));
    }
}

/// Run a read-only Git command, including registration's `rev-parse` (§4.3, §4.4.3).
/// Receives only core-selected commands and structured arguments.
pub fn run_git_read(runner: &GitRunner, cwd: &Path, args: &[OsString]) -> Result<GitOutput, Error> {
    run_git_read_bounded(runner, cwd, args, runner.read_timeout)
}

pub(crate) fn run_git_read_bounded(
    runner: &GitRunner,
    cwd: &Path,
    args: &[OsString],
    timeout: Duration,
) -> Result<GitOutput, Error> {
    let mut timeout = timeout.min(runner.read_timeout);
    let mode = if let Some(deadline) = COMPARISON.get() {
        timeout = timeout.min(remaining(deadline));
        GitMode::Comparison
    } else if ISOLATED_READS.with(std::cell::Cell::get) {
        GitMode::Isolated
    } else {
        GitMode::Normal
    };
    if timeout.is_zero() {
        return Err(git_timeout(timeout));
    }
    runner
        .execute::<fn(&dyn ProcessTree) -> Result<(), Error>>(
            cwd,
            args,
            format!("git:read:{}", Uuid::now_v7()),
            timeout,
            None,
            mode,
        )
        .result
}

/// A read of a repository ADE has just created, without the owner's Git configuration.
pub(crate) fn read_isolated(
    runner: &GitRunner,
    cwd: &Path,
    args: &[&str],
) -> Result<GitOutput, Error> {
    let args = args.iter().map(OsString::from).collect::<Vec<_>>();
    runner
        .execute::<fn(&dyn ProcessTree) -> Result<(), Error>>(
            cwd,
            &args,
            format!("git:read:{}", Uuid::now_v7()),
            runner.read_timeout,
            None,
            GitMode::Isolated,
        )
        .result
}

/// Bootstrap and inspect an ADE-owned demo repository without the owner's Git configuration.
pub(crate) fn sandbox_git(runner: &GitRunner, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let args = args.iter().map(OsString::from).collect::<Vec<_>>();
    runner
        .execute::<fn(&dyn ProcessTree) -> Result<(), Error>>(
            cwd,
            &args,
            format!("git:sandbox:{}", Uuid::now_v7()),
            READ_TIMEOUT,
            None,
            GitMode::Isolated,
        )
        .result?
        .checked()
}

fn git_timeout(timeout: Duration) -> Error {
    error(
        "timeout",
        "Git timed out",
        json!({"what": "git", "after_ms": timeout.as_millis() as u64}),
    )
}

pub(super) fn git_failure(message: &str) -> Error {
    error(
        "git_failed",
        message,
        json!({"exit_code": -1, "stderr_tail": ""}),
    )
}

fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

fn read_pipe(
    stream: Option<Box<dyn Read + Send>>,
    capacity: usize,
    tail: bool,
    patch: bool,
    branch_listing: bool,
) -> Result<mpsc::Receiver<io::Result<Vec<u8>>>, Error> {
    let mut stream = stream.ok_or_else(|| git_failure("Git pipe is missing"))?;
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("ade-git-pipe".into())
        .spawn(move || {
            let result = if branch_listing {
                let mut bytes = Vec::new();
                stream
                    .take((BRANCH_REMOTE_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map(|_| bytes)
            } else if patch {
                // Retain one extra byte to distinguish an exact fit from a prefix.
                // Drain the rest under the same process deadline, preserving Git failures.
                let mut bytes = Vec::new();
                stream
                    .by_ref()
                    .take((PATCH_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .and_then(|_| io::copy(&mut stream, &mut io::sink()))
                    .map(|_| bytes)
            } else {
                drain(&mut stream, capacity, tail)
            };
            let _ = send.send(result);
        })
        .map_err(|_| git_failure("Git pipe reader could not be started"))?;
    Ok(receive)
}

fn drain(stream: &mut dyn Read, capacity: usize, tail: bool) -> io::Result<Vec<u8>> {
    let mut buffer = [0; 8192];
    let mut bytes = VecDeque::new();
    loop {
        let count = match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(failure) if failure.kind() == io::ErrorKind::Interrupted => continue,
            Err(failure) => return Err(failure),
        };
        if count > capacity - bytes.len() {
            if !tail {
                return Err(io::Error::other("Git stdout limit exceeded"));
            }
            bytes.drain(..count - (capacity - bytes.len()));
        }
        bytes.extend(&buffer[..count]);
    }
    Ok(bytes.into())
}

fn receive(
    receiver: mpsc::Receiver<io::Result<Vec<u8>>>,
    deadline: Instant,
    timeout: Duration,
) -> Result<Vec<u8>, Error> {
    match receiver.recv_timeout(remaining(deadline)) {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(git_failure("Git output could not be read"))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => Err(git_timeout(timeout)),
    }
}

fn sanitize_stderr(bytes: &[u8], paths: &dyn ade_platform::Paths, mode: GitMode<'_>) -> String {
    // A full clone buffer may start partway through a URL. Drop its first partial line
    // before looking for URLs, then truncate the redacted text.
    let bytes = if mode == GitMode::Clone && bytes.len() == STDERR_BYTES {
        bytes
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(&[][..], |end| &bytes[end + 1..])
    } else {
        bytes
    };
    let decoded = String::from_utf8_lossy(bytes);
    let mut cleaned = if mode == GitMode::Clone {
        redact_clone_urls(&decoded)
    } else {
        redact_url_userinfo(&decoded)
    };
    let home = paths.home();
    if let Some(home_text) = home.to_str().filter(|value| !value.is_empty())
        && !cleaned.is_empty()
    {
        let physical = paths.canonicalize(home).ok();
        let physical = physical.as_ref().and_then(|path| path.as_path().to_str());
        shorten_home(&mut cleaned, home_text, physical);
    }
    let mut start = cleaned.len().saturating_sub(STDERR_TAIL_BYTES);
    while !cleaned.is_char_boundary(start) {
        start += 1;
    }
    cleaned[start..].to_owned()
}

/// The physical home can include the lexical alias as a suffix on macOS.
fn shorten_home(text: &mut String, home: &str, physical: Option<&str>) {
    let (first, second) = match physical {
        Some(path) if path.len() > home.len() => (path, Some(home)),
        Some(path) if path != home => (home, Some(path)),
        _ => (home, None),
    };
    let windows = ade_platform::host_os() == ade_platform::HostOs::Windows;
    for path in std::iter::once(first).chain(second) {
        // Git for Windows can report the same home with different separators.
        let prefix = if windows {
            path.split(['/', '\\'])
                .next()
                .filter(|part| !part.is_empty())
                .unwrap_or(path)
        } else {
            path
        };
        let ranges = text
            .match_indices(prefix)
            .filter_map(|(start, _)| {
                let end = start + path.len();
                let matched = text.get(start..end)?;
                let separator = |byte| matches!(byte, b'/' | b'\\');
                let same_path = matched == path
                    || (windows
                        && matched.bytes().zip(path.bytes()).all(|(actual, expected)| {
                            actual == expected || (separator(actual) && separator(expected))
                        }));
                if !same_path {
                    return None;
                }
                let at_start = text[..start].chars().next_back().is_none_or(|before| {
                    before.is_whitespace()
                        || matches!(before, '\'' | '"' | '(' | '[' | '=' | ':' | ',' | ';')
                });
                // A space can continue a directory name. A separated URL starts a new item.
                let tail = &text[end..];
                let next_item = tail.trim_start_matches([' ', '\t']);
                let before_url = next_item.len() < tail.len()
                    && (next_item.starts_with("https://") || next_item.starts_with("http://"));
                let at_end = before_url
                    || tail.chars().next().is_none_or(|after| {
                        matches!(
                            after,
                            '/' | '\\'
                                | '\''
                                | '"'
                                | ')'
                                | ']'
                                | '='
                                | ':'
                                | ','
                                | ';'
                                | '\r'
                                | '\n'
                        )
                    });
                (at_start && at_end).then_some(start..end)
            })
            .collect::<Vec<_>>();
        for range in ranges.into_iter().rev() {
            text.replace_range(range, "~");
        }
    }
}

fn redact_clone_urls(text: &str) -> String {
    static REMOTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)[a-z][a-z0-9+.-]*://[^\s"'<>]*|[a-z0-9_.+-]+@(?:\[[0-9a-f:]+\]|[a-z0-9.-]+):[^\s"'<>]*"#,
        )
        .expect("Git remote URL pattern")
    });
    REMOTE
        .replace_all(text, |matched: &regex::Captures<'_>| {
            let remote = &matched[0];
            let host = if let Some((_, authority)) = remote.split_once("://") {
                let authority = authority.split(['/', '?', '#']).next().unwrap_or_default();
                authority.rsplit('@').next().unwrap_or_default()
            } else {
                remote.split_once('@').map_or("", |(_, host)| host)
            };
            if let Some(host) = host.strip_prefix('[')
                && let Some((address, _)) = host.split_once(']')
            {
                return format!("[{address}]");
            }
            let host = host.split(':').next().unwrap_or_default();
            if host.is_empty() {
                "[URL]".into()
            } else {
                host.to_owned()
            }
        })
        .into_owned()
}

pub(crate) fn redact_url_userinfo(mut rest: &str) -> String {
    let mut cleaned = String::new();
    while let Some(scheme) = rest.find("://") {
        let (prefix, authority) = rest.split_at(scheme + 3);
        cleaned.push_str(prefix);
        let authority_end = authority
            .find(|character: char| {
                matches!(character, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
                    || character.is_whitespace()
            })
            .unwrap_or(authority.len());
        let (host, remainder) = authority.split_at(authority_end);
        if let Some((_, host)) = host.rsplit_once('@') {
            cleaned.push_str("***@");
            cleaned.push_str(host);
        } else {
            cleaned.push_str(host);
        }
        rest = remainder;
    }
    cleaned.push_str(rest);
    cleaned
}

#[cfg(test)]
mod tests {
    use super::{GitMode, sanitize_stderr, shorten_home};

    #[test]
    fn home_redaction_finds_the_physical_directory_behind_a_link() {
        let folder = tempfile::tempdir().unwrap();
        let paths = ade_platform::fake::test_paths(folder.path(), "homeredaction").unwrap();
        let physical = folder.path().join("owner-files");
        std::fs::create_dir(&physical).unwrap();
        ade_platform::fixture_fs::link_directory(&physical, paths.home()).unwrap();
        let resolved = paths.canonicalize(paths.home()).unwrap();
        let physical_config = resolved.as_path().join(".gitconfig");
        let diagnostic = format!(
            "fatal: bad config line 1 in file {}",
            physical_config.display()
        );
        assert!(!diagnostic.contains(&*paths.home().to_string_lossy()));
        let expected = std::path::Path::new("~").join(".gitconfig");
        assert_eq!(
            sanitize_stderr(diagnostic.as_bytes(), paths.as_ref(), GitMode::Normal),
            format!("fatal: bad config line 1 in file {}", expected.display())
        );
    }

    #[test]
    fn home_redaction_prefers_a_longer_alias_over_its_physical_prefix() {
        let mut diagnostic =
            "fatal: bad config line 1 in file /tmp/owner/alias/.gitconfig".to_owned();
        shorten_home(&mut diagnostic, "/tmp/owner/alias", Some("/tmp/owner"));
        assert_eq!(diagnostic, "fatal: bad config line 1 in file ~/.gitconfig");
    }

    #[test]
    fn home_redaction_keeps_the_reported_windows_filename_spelling() {
        if ade_platform::host_os() != ade_platform::HostOs::Windows {
            ade_platform::fixture_fs::left_out("the case checks Windows Git path separators");
            return;
        }
        let mut diagnostic =
            r"fatal: bad config line 1 in file Q:/owner\fixture/settings\included.gitconfig"
                .to_owned();
        shorten_home(&mut diagnostic, r"Q:\owner\fixture", None);
        assert_eq!(
            diagnostic,
            r"fatal: bad config line 1 in file ~/settings\included.gitconfig"
        );
    }

    #[test]
    fn home_redaction_does_not_shorten_neighbouring_paths() {
        let original =
            "fatal: /private/tmp/x/scratch2/.gitconfig and /parent/private/tmp/x/scratch";
        let mut diagnostic = original.to_owned();
        shorten_home(
            &mut diagnostic,
            "/tmp/x/scratch",
            Some("/private/tmp/x/scratch"),
        );
        assert_eq!(diagnostic, original);
    }

    #[test]
    fn home_redaction_handles_the_physical_home_and_the_alias() {
        let mut diagnostic = "fatal: bad config line 1 in file /private/tmp/x/scratch/.gitconfig\nerror: unable to access '/tmp/x/scratch/other': Permission denied".to_owned();
        shorten_home(
            &mut diagnostic,
            "/tmp/x/scratch",
            Some("/private/tmp/x/scratch"),
        );
        assert_eq!(
            diagnostic,
            "fatal: bad config line 1 in file ~/.gitconfig\nerror: unable to access '~/other': Permission denied"
        );
    }

    #[test]
    fn home_redaction_handles_git_argument_and_diagnostic_separators() {
        let mut diagnostic = r"--git-dir=Q:\fixtures\scratch;safe.directory:Q:\fixtures\scratch,Q:\fixtures\scratch2;Q:\fixtures\scratch:Q:\fixtures\scratch\config;Q:\fixtures\scratch space".to_owned();
        shorten_home(&mut diagnostic, r"Q:\fixtures\scratch", None);
        assert_eq!(
            diagnostic,
            r"--git-dir=~;safe.directory:~,Q:\fixtures\scratch2;~:~\config;Q:\fixtures\scratch space"
        );
    }
}
