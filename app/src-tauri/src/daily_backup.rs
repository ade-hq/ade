//! Offline daily recovery through the installed ade-core sibling.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ade_platform::portable::names::CORE_EXE;
use ade_platform::{HostOs, Platform, build_id, host_os, without_console};
use serde::{Deserialize, Serialize};
use tauri::{Manager, Webview};
use tokio::sync::oneshot;

use crate::bridge::{Bridge, Replacement};
use crate::upgrade::{VERSION_BOUND, parse_version};

const MAX_OUTPUT: usize = 4096;
const MAX_CHOICES: usize = 7;
// The helper gets 30 seconds for core work. Leave room for it to finish and report.
const OPERATION_BOUND: Duration = Duration::from_secs(35);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const SHUTDOWN_GRACE: Duration = Duration::from_millis(750);
static OPERATIONS: Operations = Operations::new();

struct Operations {
    slot: Mutex<Slot>,
    idle: Condvar,
}

struct Slot {
    shutting_down: bool,
    active: bool,
}

impl Operations {
    const fn new() -> Self {
        Self {
            slot: Mutex::new(Slot {
                shutting_down: false,
                active: false,
            }),
            idle: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn shutdown(&self, grace: Duration) {
        let mut slot = self.lock();
        slot.shutting_down = true;
        let _drained = self
            .idle
            .wait_timeout_while(slot, grace, |slot| slot.active);
    }
}

#[derive(Clone, Copy)]
struct Gate<'a> {
    operations: &'a Operations,
    closing_core: &'a AtomicBool,
}

impl<'a> Gate<'a> {
    fn open(self) -> bool {
        let slot = self.operations.lock();
        !slot.shutting_down && !self.closing_core.load(Ordering::Acquire)
    }

    fn admit(self) -> Result<Active<'a>, Status> {
        let mut slot = self.operations.lock();
        if slot.shutting_down || self.closing_core.load(Ordering::Acquire) {
            return Err(Status::Unavailable);
        }
        if slot.active {
            return Err(Status::Busy);
        }
        slot.active = true;
        Ok(Active(self.operations))
    }
}

struct Active<'a>(&'a Operations);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.lock().active = false;
        self.0.idle.notify_all();
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ready,
    Pending,
    Restored,
    Unsupported,
    Mismatch,
    Busy,
    Unavailable,
    Failed,
    RestartFailed,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    id: String,
    date: String,
    schema: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    status: Status,
    choices: Vec<Choice>,
}

impl Reply {
    fn without_choices(status: Status) -> Self {
        Self {
            status,
            choices: Vec::new(),
        }
    }
}

enum Operation {
    Status,
    List,
    Restore(String),
}

impl Operation {
    fn name(&self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::List => "list",
            Self::Restore(_) => "restore",
        }
    }
}

// Check that the fixed token carries only the agreed selection metadata. The
// matching core still owns schema support and verification of the selected bytes.
fn selection(id: &str) -> Option<(u64, String)> {
    let (basename, digest) = id.split_once('@')?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return None;
    }
    let (schema, rest) = basename.strip_prefix("ade-v")?.split_once("-daily-")?;
    let version: u64 = schema.parse().ok()?;
    if version == 0 || schema != version.to_string() {
        return None;
    }
    let (date, slot) = rest.strip_suffix(".sqlite3")?.split_once('-')?;
    if !matches!(slot.as_bytes(), [b'0'..=b'7'])
        || date.len() != 8
        || !date.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let year: u16 = date[..4].parse().ok()?;
    let month: usize = date[4..6].parse().ok()?;
    let day: u16 = date[6..].parse().ok()?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let month_days = [
        31,
        28 + u16::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=*month_days.get(month.checked_sub(1)?)?).contains(&day) {
        return None;
    }
    Some((version, format!("{year:04}-{month:02}-{day:02}")))
}

struct ChildReply {
    success: bool,
    stdout: Vec<u8>,
}

fn decode(operation: &Operation, child: ChildReply) -> Result<Reply, Status> {
    if child.stdout.len() > MAX_OUTPUT {
        return Err(Status::Failed);
    }
    let reply: Reply = serde_json::from_slice(&child.stdout).map_err(|_| Status::Failed)?;
    let count = reply.choices.len();
    let consistent = match (child.success, reply.status, operation) {
        (true, Status::Ready, Operation::Status) => count == 0,
        (true, Status::Ready, Operation::List) => count <= MAX_CHOICES,
        (true, Status::Pending, Operation::Status | Operation::List) => count == 1,
        (true, Status::Restored, Operation::Restore(_)) => count == 0,
        (
            false,
            Status::Unsupported
            | Status::Mismatch
            | Status::Busy
            | Status::Unavailable
            | Status::Failed,
            _,
        ) => count == 0,
        _ => false,
    };
    if !consistent {
        return Err(Status::Failed);
    }
    for (index, choice) in reply.choices.iter().enumerate() {
        if !selection(&choice.id)
            .is_some_and(|(schema, date)| schema == choice.schema && date == choice.date)
            || reply.choices[..index]
                .iter()
                .any(|previous| previous.id == choice.id || previous.date < choice.date)
        {
            return Err(Status::Failed);
        }
    }
    Ok(reply)
}

fn run_operation<T>(
    gate: Gate<'_>,
    os: HostOs,
    operation: &Operation,
    prepare: impl FnOnce() -> Result<T, Status>,
    call: impl FnOnce(&T, &Operation) -> Result<ChildReply, Status>,
    restart: impl FnOnce(T) -> bool,
) -> Result<Reply, Status> {
    if os == HostOs::Windows {
        return Err(Status::Unsupported);
    }
    let _operation = gate.admit()?;
    if let Operation::Restore(id) = operation
        && selection(id).is_none()
    {
        return Err(Status::Failed);
    }
    let prepared = prepare()?;
    if !gate.open() {
        return Err(Status::Unavailable);
    }
    let reply = decode(operation, call(&prepared, operation)?)?;
    if reply.status == Status::Restored && !restart(prepared) {
        return Err(Status::RestartFailed);
    }
    Ok(reply)
}

fn start_after_restore(
    gate: Gate<'_>,
    probe: impl FnOnce() -> Result<(), Status>,
    start: impl FnOnce() -> bool,
) -> bool {
    gate.open() && probe().is_ok() && gate.open() && start()
}

// Read concurrently with the child so a full pipe cannot block its exit. Retain
// only enough to detect overflow. Drain excess output without closing the pipe
// under a restore that could still be installing the database.
fn read_output(mut reader: impl Read, tx: mpsc::Sender<io::Result<Vec<u8>>>) {
    let mut stdout = Vec::new();
    let result = reader
        .by_ref()
        .take(MAX_OUTPUT as u64 + 1)
        .read_to_end(&mut stdout)
        .map(|_| stdout);
    let oversized = result.as_ref().is_ok_and(|bytes| bytes.len() > MAX_OUTPUT);
    let _ = tx.send(result);
    if oversized {
        let _ = io::copy(&mut reader, &mut io::sink());
    }
}

// A restore may outlive its response deadline. Keep the operation slot until
// the child exits, and discard any late result. Reads and probes can be stopped.
fn capture(
    gate: Gate<'_>,
    mut command: Command,
    bound: Duration,
    allowed: impl FnOnce() -> bool,
    late_restore: Option<impl FnOnce()>,
) -> Option<ChildReply> {
    let deadline = Instant::now() + bound;
    let (reader, writer) = io::pipe().ok()?;
    let (tx, rx) = mpsc::channel();
    let output_reader = thread::Builder::new()
        .spawn(move || read_output(reader, tx))
        .ok()?;
    drop(output_reader);
    if !gate.open() || !allowed() {
        return None;
    }
    let child = without_console(&mut command)
        .stdin(Stdio::null())
        .stdout(Stdio::from(writer))
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    drop(command);
    supervise(gate, child, deadline, rx, late_restore)
}

trait RecoveryChild {
    fn poll_exit(&mut self) -> io::Result<Option<bool>>;
    fn kill(&mut self);
    fn reap(&mut self);
}

impl RecoveryChild for Child {
    fn poll_exit(&mut self) -> io::Result<Option<bool>> {
        self.try_wait()?
            .map(|status| {
                status.code().map(|code| code == 0).ok_or_else(|| {
                    io::Error::other("backup helper terminated without an exit code")
                })
            })
            .transpose()
    }

    fn kill(&mut self) {
        let _ = Child::kill(self);
    }

    fn reap(&mut self) {
        let _ = self.wait();
    }
}

fn supervise(
    gate: Gate<'_>,
    mut child: impl RecoveryChild,
    deadline: Instant,
    output: mpsc::Receiver<io::Result<Vec<u8>>>,
    late_restore: Option<impl FnOnce()>,
) -> Option<ChildReply> {
    while gate.open() && Instant::now() < deadline {
        match child.poll_exit() {
            Ok(Some(success)) => {
                while gate.open() && Instant::now() < deadline {
                    let left = deadline.saturating_duration_since(Instant::now());
                    match output.recv_timeout(left.min(POLL_INTERVAL)) {
                        Ok(stdout) if gate.open() && Instant::now() < deadline => {
                            return Some(ChildReply {
                                success,
                                stdout: stdout.ok()?,
                            });
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        _ => return None,
                    }
                }
                return None;
            }
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(_) => break,
        }
    }
    if let Some(report_failure) = late_restore {
        report_failure();
    } else {
        child.kill();
    }
    child.reap();
    None
}

fn sibling(platform: &Platform) -> Result<PathBuf, Status> {
    platform
        .paths
        .bundled_exe(CORE_EXE)
        .map_err(|_| Status::Unavailable)
}

fn matching_build(gate: Gate<'_>, core: &Path) -> Result<(), Status> {
    let mut command = Command::new(core);
    command.arg("--version");
    let output =
        capture(gate, command, VERSION_BOUND, || true, None::<fn()>).ok_or(Status::Unavailable)?;
    validate_build(output, build_id())
}

fn validate_build(output: ChildReply, own: &str) -> Result<(), Status> {
    if !output.success || output.stdout.len() > MAX_OUTPUT {
        return Err(Status::Unavailable);
    }
    let build = std::str::from_utf8(&output.stdout)
        .ok()
        .filter(|text| text.lines().count() == 1)
        .and_then(parse_version);
    compare_build(build.as_deref(), own)
}

fn compare_build(found: Option<&str>, own: &str) -> Result<(), Status> {
    match found {
        Some(build) if build == own => Ok(()),
        Some(_) => Err(Status::Mismatch),
        None => Err(Status::Unavailable),
    }
}

fn call_core(
    gate: Gate<'_>,
    core: &Path,
    operation: &Operation,
    replacement: Option<&Replacement<'_>>,
    report_late_restore: impl FnOnce(),
) -> Result<ChildReply, Status> {
    let mut command = Command::new(core);
    command.args(["--desktop-daily", build_id(), operation.name()]);
    let late_restore = if let Operation::Restore(id) = operation {
        command.arg(id);
        Some(report_late_restore)
    } else {
        None
    };
    capture(
        gate,
        command,
        OPERATION_BOUND,
        || replacement.is_none_or(|owner| owner.check().is_ok()),
        late_restore,
    )
    .ok_or(Status::Failed)
}

fn is_main_webview(webview: &str, window: &str) -> bool {
    webview == "main" && window == "main"
}

// Tauri checks the invoking frame's origin before dispatch. These commands have
// no remote capability and accept only the main webview.
async fn invoke(webview: Webview, operation: Operation) -> Reply {
    if !is_main_webview(webview.label(), webview.window().label()) {
        return Reply::without_choices(Status::Unavailable);
    }
    let app = webview.app_handle().clone();
    let (tx, rx) = oneshot::channel();
    // The blocking worker owns the child and the operation slot even if the
    // invoking webview disappears before it receives a reply.
    let _worker = tauri::async_runtime::spawn_blocking(move || {
        let mut tx = Some(tx);
        let bridge = app.state::<Bridge>();
        let gate = Gate {
            operations: &OPERATIONS,
            closing_core: &bridge.core_starts.closing_core,
        };
        let result = run_operation(
            gate,
            host_os(),
            &operation,
            || {
                let replacement = if matches!(&operation, Operation::Restore(_)) {
                    let starts = &bridge.core_starts;
                    let admission = starts.admit().map_err(|_| Status::Busy)?;
                    Some(
                        starts
                            .begin_replacement(admission)
                            .map_err(|_| Status::Busy)?,
                    )
                } else {
                    None
                };
                let platform = bridge.platform().map_err(|_| Status::Unavailable)?;
                let core = sibling(&platform)?;
                matching_build(gate, &core)?;
                Ok((platform, core, replacement))
            },
            |(_, core, replacement), operation| {
                call_core(gate, core, operation, replacement.as_ref(), || {
                    if let Some(tx) = tx.take() {
                        let _ = tx.send(Reply::without_choices(Status::Failed));
                    }
                })
            },
            |(platform, _, replacement)| {
                let Some(replacement) = replacement else {
                    return false;
                };
                if replacement.check().is_err() {
                    return false;
                }
                start_after_restore(
                    gate,
                    || sibling(&platform).and_then(|core| matching_build(gate, &core)),
                    || replacement.start(&platform).is_ok(),
                )
            },
        );
        if let Some(tx) = tx {
            let _ = tx.send(result.unwrap_or_else(Reply::without_choices));
        }
    });
    rx.await
        .unwrap_or_else(|_| Reply::without_choices(Status::Failed))
}

// At final Tauri exit, close admission and give cancellable children time to
// be reaped. An outliving restore keeps its own lifetime guard and journal.
pub(crate) fn shutdown() {
    OPERATIONS.shutdown(SHUTDOWN_GRACE);
}

#[tauri::command]
pub(crate) async fn daily_backup_status(webview: Webview) -> Reply {
    invoke(webview, Operation::Status).await
}

#[tauri::command]
pub(crate) async fn daily_backup_list(webview: Webview) -> Reply {
    invoke(webview, Operation::List).await
}

#[tauri::command]
pub(crate) async fn daily_backup_restore(webview: Webview, id: String) -> Reply {
    invoke(webview, Operation::Restore(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{CoreStarts, StartAttempt};
    use ade_platform::{InstancePhase, PlatformError, START_BOUND, Started, Stopped};
    use serde_json::json;
    use std::sync::Arc;

    fn test_gate(operations: &Operations) -> Gate<'_> {
        static CORE_OPEN: AtomicBool = AtomicBool::new(false);
        Gate {
            operations,
            closing_core: &CORE_OPEN,
        }
    }

    fn child(success: bool, stdout: impl Into<Vec<u8>>) -> ChildReply {
        ChildReply {
            success,
            stdout: stdout.into(),
        }
    }

    fn id(date: &str) -> String {
        format!("ade-v27-daily-{date}-0.sqlite3@{}", "a".repeat(64))
    }

    fn listed(date: &str, day: &str) -> serde_json::Value {
        json!({"id": id(day), "date": date, "schema": 27})
    }

    #[test]
    fn a_pending_choice_can_be_read_and_retried_without_listing() {
        let pending = json!({
            "status": "pending",
            "choices": [listed("2026-12-20", "20261220")]
        });
        for operation in [Operation::Status, Operation::List] {
            let reply = run_operation(
                test_gate(&Operations::new()),
                HostOs::Linux,
                &operation,
                || Ok(()),
                |(), _| Ok(child(true, pending.to_string())),
                |()| panic!("reading pending recovery started the core"),
            )
            .unwrap();
            assert_eq!(reply.status, Status::Pending);
            assert_eq!(reply.choices[0].id, id("20261220"));
        }
        let selected = pending["choices"][0]["id"].as_str().unwrap();
        let reply = run_operation(
            test_gate(&Operations::new()),
            HostOs::Macos,
            &Operation::Restore(selected.to_owned()),
            || Ok(()),
            |(), operation| {
                assert!(matches!(operation, Operation::Restore(value) if value == selected));
                Ok(child(true, r#"{"status":"restored","choices":[]}"#))
            },
            |()| true,
        )
        .unwrap();
        assert_eq!(reply.status, Status::Restored);
    }

    #[test]
    fn malformed_extra_and_oversized_output_fail_closed() {
        for output in [
            "",
            "{}",
            r#"{"status":"unknown","choices":[]}"#,
            r#"{"status":"ready","choices":[],"detail":"private"}"#,
            r#"{"status":"ready","choices":[]} {}"#,
            r#"{"status":"ready","choices":[],"choices":[]}"#,
        ] {
            assert_eq!(
                decode(&Operation::List, child(true, output)).unwrap_err(),
                Status::Failed
            );
        }
        let ready = br#"{"status":"ready","choices":[]}"#;
        let mut output = ready.to_vec();
        output.resize(MAX_OUTPUT, b' ');
        assert_eq!(
            decode(&Operation::List, child(true, output.clone()))
                .unwrap()
                .status,
            Status::Ready
        );
        output.push(b' ');
        let (tx, rx) = mpsc::channel();
        read_output(output.as_slice(), tx);
        assert_eq!(
            decode(&Operation::List, child(true, rx.recv().unwrap().unwrap())).unwrap_err(),
            Status::Failed
        );
    }

    #[test]
    fn reply_must_agree_with_the_operation_exit_and_choice_metadata() {
        let older = listed("2026-12-19", "20261219");
        let newer = listed("2026-12-20", "20261220");
        let mut wrong_schema = newer.clone();
        wrong_schema["schema"] = json!(26);
        let mut path = newer.clone();
        path["id"] = json!("../backup.sqlite3");
        for (status, choices) in [
            ("ready", vec![older.clone(), newer.clone()]),
            ("ready", vec![newer.clone(), newer.clone()]),
            ("ready", vec![newer.clone(); 8]),
            ("ready", vec![wrong_schema]),
            ("ready", vec![path]),
            ("ready", vec![listed("2026-02-29", "20260229")]),
            ("pending", Vec::new()),
            ("pending", vec![newer.clone(), older]),
            ("restored", Vec::new()),
            ("restart_failed", Vec::new()),
        ] {
            let value = json!({ "status": status, "choices": choices });
            assert_eq!(
                decode(&Operation::List, child(true, value.to_string())).unwrap_err(),
                Status::Failed
            );
        }
        let value = json!({ "status": "ready", "choices": [newer] });
        assert_eq!(
            decode(&Operation::Status, child(true, value.to_string())).unwrap_err(),
            Status::Failed
        );
        let unavailable = r#"{"status":"unavailable","choices":[]}"#;
        assert_eq!(
            decode(&Operation::Status, child(false, unavailable))
                .unwrap()
                .status,
            Status::Unavailable
        );
        assert_eq!(
            decode(&Operation::Status, child(true, unavailable)).unwrap_err(),
            Status::Failed
        );
    }

    #[test]
    fn absent_and_wrong_builds_do_not_invoke_the_operation() {
        for (build, status) in [
            (None, Status::Unavailable),
            (Some("stale"), Status::Mismatch),
        ] {
            assert_eq!(
                run_operation(
                    test_gate(&Operations::new()),
                    HostOs::Linux,
                    &Operation::Restore(id("20261220")),
                    || compare_build(build, "matching"),
                    |(), _| panic!("called a missing or mismatched sibling"),
                    |()| panic!("startup after a build refusal"),
                )
                .unwrap_err(),
                status
            );
        }
    }

    #[test]
    fn failed_child_never_starts_the_core() {
        let operation = Operation::Restore(id("20261220"));
        let restored = r#"{"status":"restored","choices":[]}"#;
        for output in [
            Ok(child(false, restored)),
            Ok(child(true, r#"{"status":"ready","choices":[]}"#)),
            Err(Status::Failed),
        ] {
            assert_eq!(
                run_operation(
                    test_gate(&Operations::new()),
                    HostOs::Linux,
                    &operation,
                    || Ok(()),
                    |(), _| output,
                    |()| panic!("startup after an unsuccessful restore"),
                )
                .unwrap_err(),
                Status::Failed
            );
        }
    }

    #[test]
    fn other_requests_are_busy_while_restore_owns_the_slot() {
        let operations = Operations::new();
        let active = Operation::Restore(id("20261220"));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        thread::scope(|scope| {
            let restore = scope.spawn({
                let operations = &operations;
                let active = &active;
                move || {
                    run_operation(
                        test_gate(operations),
                        HostOs::Linux,
                        active,
                        || Ok(()),
                        |(), _| {
                            entered_tx.send(()).unwrap();
                            release_rx.recv().unwrap();
                            Ok(child(true, r#"{"status":"restored","choices":[]}"#))
                        },
                        |()| true,
                    )
                }
            });
            entered_rx.recv().unwrap();
            let during = [
                Operation::Status,
                Operation::List,
                Operation::Restore(id("20261219")),
            ]
            .map(|operation| {
                run_operation(
                    test_gate(&operations),
                    HostOs::Linux,
                    &operation,
                    || Ok(()),
                    |(), _| Ok(child(true, r#"{"status":"ready","choices":[]}"#)),
                    |()| false,
                )
            });
            release_tx.send(()).unwrap();
            assert_eq!(restore.join().unwrap().unwrap().status, Status::Restored);
            for result in during {
                assert_eq!(result.unwrap_err(), Status::Busy);
            }
        });
    }

    #[test]
    fn startup_failure_after_installation_has_its_own_status() {
        let calls = std::cell::Cell::new(0);
        let result = run_operation(
            test_gate(&Operations::new()),
            HostOs::Macos,
            &Operation::Restore(id("20261220")),
            || Ok(()),
            |(), _| {
                calls.set(calls.get() + 1);
                Ok(child(true, r#"{"status":"restored","choices":[]}"#))
            },
            |()| false,
        )
        .unwrap_or_else(Reply::without_choices);
        assert_eq!(calls.get(), 1);
        assert_eq!(result.status, Status::RestartFailed);
        assert!(result.choices.is_empty());
    }

    #[test]
    fn windows_is_unsupported_before_touching_the_sibling() {
        for operation in [
            Operation::Status,
            Operation::List,
            Operation::Restore(id("20261220")),
        ] {
            assert_eq!(
                run_operation(
                    test_gate(&Operations::new()),
                    HostOs::Windows,
                    &operation,
                    || -> Result<(), Status> { panic!("Windows started recovery preparation") },
                    |(), _| panic!("Windows spawned a recovery child"),
                    |()| panic!("Windows attempted startup"),
                )
                .unwrap_err(),
                Status::Unsupported
            );
        }
    }

    #[test]
    fn invalid_restore_id_is_refused_before_preparing_the_sibling() {
        let result = run_operation(
            test_gate(&Operations::new()),
            HostOs::Linux,
            &Operation::Restore("../backup.sqlite3".to_owned()),
            || -> Result<(), Status> { panic!("prepared an invalid restore") },
            |(), _| panic!("called an invalid restore"),
            |()| panic!("started core after an invalid restore"),
        );
        assert_eq!(result.unwrap_err(), Status::Failed);
    }

    #[test]
    fn matching_version_line_with_extra_output_is_unavailable() {
        assert_eq!(
            validate_build(child(true, "ade-core current\n"), "current"),
            Ok(())
        );
        assert_eq!(
            validate_build(child(true, "ade-core current\nextra\n"), "current"),
            Err(Status::Unavailable)
        );
    }

    #[test]
    fn daily_commands_require_both_main_labels() {
        assert!(is_main_webview("main", "main"));
        assert!(!is_main_webview("qwen-console", "main"));
        assert!(!is_main_webview("main", "qwen-console"));
    }

    #[test]
    fn close_and_stop_refuses_admission_and_a_restore_after_its_initial_probe() {
        let operations = Operations::new();
        let closing_core = AtomicBool::new(true);
        let gate = Gate {
            operations: &operations,
            closing_core: &closing_core,
        };
        let restore = Operation::Restore(id("20261220"));
        let refused = run_operation(
            gate,
            HostOs::Linux,
            &restore,
            || -> Result<(), Status> { panic!("prepared while stopping core") },
            |(), _| panic!("called restore while stopping core"),
            |()| panic!("started core while stopping core"),
        );
        assert_eq!(refused.unwrap_err(), Status::Unavailable);

        closing_core.store(false, Ordering::Release);
        let refused = run_operation(
            gate,
            HostOs::Linux,
            &restore,
            || {
                closing_core.store(true, Ordering::Release);
                Ok(())
            },
            |(), _| panic!("called restore after close during the build probe"),
            |()| panic!("started core after close during the build probe"),
        );
        assert_eq!(refused.unwrap_err(), Status::Unavailable);
    }

    #[test]
    fn close_and_stop_wins_before_and_during_the_restart_probe() {
        let operations = Operations::new();
        let closing_core = AtomicBool::new(true);
        let gate = Gate {
            operations: &operations,
            closing_core: &closing_core,
        };
        assert!(!start_after_restore(
            gate,
            || panic!("probed during core shutdown"),
            || panic!("started during core shutdown"),
        ));

        closing_core.store(false, Ordering::Release);
        let result = run_operation(
            gate,
            HostOs::Linux,
            &Operation::Restore(id("20261220")),
            || Ok(()),
            |(), _| Ok(child(true, r#"{"status":"restored","choices":[]}"#)),
            |()| {
                start_after_restore(
                    gate,
                    || {
                        closing_core.store(true, Ordering::Release);
                        Ok(())
                    },
                    || panic!("started core after close during the restart probe"),
                )
            },
        );
        assert_eq!(result.unwrap_err(), Status::RestartFailed);
    }

    struct StalledChild<F> {
        first_poll: Option<mpsc::Sender<()>>,
        killed: bool,
        on_reap: F,
    }

    impl<F: FnMut(bool)> RecoveryChild for StalledChild<F> {
        fn poll_exit(&mut self) -> io::Result<Option<bool>> {
            if let Some(tx) = self.first_poll.take() {
                let _ = tx.send(());
            }
            Ok(None)
        }

        fn kill(&mut self) {
            self.killed = true;
        }

        fn reap(&mut self) {
            (self.on_reap)(self.killed);
        }
    }

    #[test]
    fn shutdown_is_bounded_while_a_timed_out_restore_still_owns_the_slot() {
        let operations = Operations::new();
        let gate = test_gate(&operations);
        let (late_tx, late_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (reap_tx, reap_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = mpsc::channel();
        thread::scope(|scope| {
            let restore = scope.spawn(move || {
                let _active = gate.admit().unwrap();
                let (output_tx, output_rx) = mpsc::channel();
                output_tx
                    .send(Ok(br#"{"status":"restored","choices":[]}"#.to_vec()))
                    .unwrap();
                supervise(
                    gate,
                    StalledChild {
                        first_poll: None,
                        killed: false,
                        on_reap: |killed| {
                            release_rx.recv().unwrap();
                            reap_tx.send(killed).unwrap();
                        },
                    },
                    Instant::now(),
                    output_rx,
                    Some(|| late_tx.send(()).unwrap()),
                )
            });
            let late = late_rx.recv_timeout(Duration::from_secs(2));
            let busy = gate.admit().err();
            scope.spawn(|| {
                operations.shutdown(Duration::from_millis(20));
                let _ = shutdown_tx.send(());
            });
            let drained = shutdown_rx.recv_timeout(Duration::from_secs(2));
            let during_shutdown = drained.is_ok().then(|| {
                let active = operations.lock().active;
                (active, gate.admit().err())
            });
            let _ = release_tx.send(());
            assert!(restore.join().unwrap().is_none());
            assert!(!reap_rx.recv().unwrap());
            assert_eq!(late, Ok(()));
            assert_eq!(busy, Some(Status::Busy));
            assert_eq!(drained, Ok(()));
            assert_eq!(during_shutdown, Some((true, Some(Status::Unavailable))));
        });
        assert!(!operations.lock().active);
    }

    #[test]
    fn shutdown_cancels_and_reaps_a_stalled_read_or_probe() {
        let operations = Operations::new();
        let gate = test_gate(&operations);
        let (poll_tx, poll_rx) = mpsc::channel();
        let (reap_tx, reap_rx) = mpsc::channel();
        thread::scope(|scope| {
            let read = scope.spawn(move || {
                let _active = gate.admit().unwrap();
                let (_output_tx, output_rx) = mpsc::channel();
                supervise(
                    gate,
                    StalledChild {
                        first_poll: Some(poll_tx),
                        killed: false,
                        on_reap: |killed| {
                            reap_tx.send(killed).unwrap();
                        },
                    },
                    Instant::now() + Duration::from_secs(3),
                    output_rx,
                    None::<fn()>,
                )
            });
            poll_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            operations.shutdown(SHUTDOWN_GRACE);
            assert_eq!(reap_rx.try_recv(), Ok(true));
            assert!(!operations.lock().active);
            assert!(read.join().unwrap().is_none());
            assert_eq!(gate.admit().err(), Some(Status::Unavailable));
        });
    }

    #[test]
    fn a_late_install_cannot_submit_after_close_even_if_stop_fails() {
        for stop_succeeds in [true, false] {
            let starts = Arc::new(CoreStarts::default());
            let admission = starts.admit().unwrap();
            let start = starts.start(
                admission,
                || {
                    // Installation began before close. The stop completes
                    // before the installation returns to its start caller.
                    let closing = starts.begin_close().unwrap();
                    assert!(starts.admit().is_err());
                    let stopped = closing.stop_after_starts(
                        Duration::ZERO,
                        || panic!("there was no submitted start to observe"),
                        || {
                            if stop_succeeds {
                                Ok(Stopped::NotRunning)
                            } else {
                                Err(PlatformError::Unsupported { what: "test stop" })
                            }
                        },
                    );
                    assert_eq!(stopped.is_ok(), stop_succeeds);
                    if stop_succeeds {
                        closing.keep_closed();
                    }
                    Ok(())
                },
                || panic!("the late install did not submit a start"),
                || panic!("submitted a start after close"),
                Instant::now,
            );
            assert!(matches!(start, Err(PlatformError::Closed { .. })));
            assert_eq!(starts.admit().is_ok(), !stop_succeeds);
        }
    }

    #[test]
    fn submitted_start_requires_a_live_record_and_an_actual_stop() {
        let starts = Arc::new(CoreStarts::default());
        let start = starts.start(
            starts.admit().unwrap(),
            || Ok(()),
            || panic!("no prior start to observe"),
            || {
                let closing = starts.begin_close().unwrap();
                let stopped = closing.stop_after_starts(
                    Duration::ZERO,
                    || panic!("the submission has not returned"),
                    || panic!("stop cannot settle an in-flight submission"),
                );
                assert!(matches!(stopped, Err(PlatformError::Timeout { .. })));
                StartAttempt::Started(Started::ServiceManager)
            },
            Instant::now,
        );
        assert!(matches!(start, Err(PlatformError::Closed { .. })));

        let stale_observation = starts.start(
            starts.admit().unwrap(),
            || Ok(()),
            || {
                let closing = starts.begin_close().unwrap();
                let stopped = closing.stop_after_starts(
                    Duration::ZERO,
                    || Ok(Some(InstancePhase::Serving)),
                    || Ok(Stopped::NotRunning),
                );
                assert!(matches!(stopped, Err(PlatformError::Timeout { .. })));
                Ok(true)
            },
            || panic!("submitted another start while the first was unresolved"),
            Instant::now,
        );
        assert!(matches!(
            stale_observation,
            Err(PlatformError::Closed { .. })
        ));

        let closing = starts.begin_close().unwrap();
        assert!(matches!(
            closing.stop_after_starts(
                Duration::ZERO,
                || Ok(None),
                || panic!("stop cannot confirm a launch with no live record"),
            ),
            Err(PlatformError::Timeout { .. })
        ));
        drop(closing);

        let closing = starts.begin_close().unwrap();
        assert!(matches!(
            closing.stop_after_starts(
                Duration::ZERO,
                || Ok(Some(InstancePhase::Serving)),
                || Ok(Stopped::NotRunning)
            ),
            Err(PlatformError::Timeout { .. })
        ));
        drop(closing);

        let closing = starts.begin_close().unwrap();
        closing
            .stop_after_starts(
                Duration::ZERO,
                || Ok(Some(InstancePhase::Serving)),
                || Ok(Stopped::Graceful),
            )
            .unwrap();
        closing.keep_closed();
        assert!(starts.admit().is_err());
    }

    #[test]
    fn ambiguous_submission_error_allows_bounded_retry_without_losing_stop_evidence() {
        let starts = Arc::new(CoreStarts::default());
        let clock = std::cell::Cell::new(Instant::now());
        let now = || clock.get();
        let attempt = |submit: fn() -> StartAttempt| {
            starts.start(
                starts.admit().unwrap(),
                || Ok(()),
                || Ok(false),
                submit,
                now,
            )
        };
        let wait_for_start = PlatformError::Timeout {
            what: "submit the native start",
            after: START_BOUND,
        };
        assert!(matches!(
            starts.start(
                starts.admit().unwrap(),
                || Ok(()),
                || panic!("first submission has no prior launch"),
                || StartAttempt::Uncertain(wait_for_start),
                now,
            ),
            Err(PlatformError::Timeout { .. })
        ));

        let unobserved_close = || {
            let closing = starts.begin_close().unwrap();
            let stopped = closing.stop_after_starts(
                Duration::ZERO,
                || Ok(None),
                || panic!("stop cannot settle a launch without a record"),
            );
            assert!(matches!(stopped, Err(PlatformError::Timeout { .. })));
        };
        unobserved_close();
        assert!(matches!(
            attempt(|| panic!("retried before the observation window elapsed")),
            Err(PlatformError::Conflict { .. })
        ));

        clock.set(now() + START_BOUND);
        assert!(matches!(
            attempt(|| StartAttempt::Refused(PlatformError::Unsupported {
                what: "test start after timeout",
            })),
            Err(PlatformError::Unsupported { .. })
        ));
        unobserved_close();

        // The repaired start succeeds while the earlier manager submission
        // still lacks a confirmed instance.
        attempt(|| StartAttempt::Started(Started::Detached { pid: 42 })).unwrap();
        unobserved_close();
        let closing = starts.begin_close().unwrap();
        closing
            .stop_after_starts(
                Duration::ZERO,
                || Ok(Some(InstancePhase::Serving)),
                || Ok(Stopped::Graceful),
            )
            .unwrap();
        closing.keep_closed();
        assert!(starts.admit().is_err());
    }

    #[test]
    fn definite_start_refusal_without_a_prior_submission_leaves_close_idle() {
        let starts = Arc::new(CoreStarts::default());
        assert!(matches!(
            starts.start(
                starts.admit().unwrap(),
                || Ok(()),
                || panic!("first submission has no prior launch"),
                || StartAttempt::from_native(
                    HostOs::Windows,
                    Err(PlatformError::Unsupported { what: "test start" }),
                ),
                Instant::now,
            ),
            Err(PlatformError::Unsupported { .. })
        ));
        let closing = starts.begin_close().unwrap();
        closing
            .stop_after_starts(
                Duration::ZERO,
                || panic!("a definite refusal created an outstanding launch"),
                || Ok(Stopped::NotRunning),
            )
            .unwrap();
    }

    #[test]
    fn offline_restore_fences_reconnect_and_can_replace_an_accepted_launch_immediately() {
        let starts = CoreStarts::default();
        let stale_reconnect = starts.admit().unwrap();
        let now = Instant::now();
        starts
            .start(
                starts.admit().unwrap(),
                || Ok(()),
                || panic!("there is no previous launch"),
                || StartAttempt::Started(Started::ServiceManager),
                || now,
            )
            .unwrap();
        let submissions = std::cell::Cell::new(0);
        let result = run_operation(
            test_gate(&Operations::new()),
            HostOs::Linux,
            &Operation::Restore(id("20261220")),
            || Ok(starts.begin_replacement(starts.admit().unwrap()).unwrap()),
            |replacement, _| {
                replacement.check().unwrap();
                assert!(starts.admit().is_err());
                let stale = starts.start(
                    stale_reconnect,
                    || panic!("stale reconnect reached installation during restore"),
                    || panic!("stale reconnect reached observation during restore"),
                    || panic!("stale reconnect submitted during restore"),
                    || now,
                );
                assert!(matches!(stale, Err(PlatformError::Closed { .. })));
                Ok(child(true, r#"{"status":"restored","choices":[]}"#))
            },
            |replacement| {
                replacement
                    .start_with(|starts, admission| {
                        starts.start(
                            admission,
                            || {
                                assert!(starts.admit().is_err());
                                Ok(())
                            },
                            || panic!("the replacement reused the pre-restore launch"),
                            || {
                                submissions.set(submissions.get() + 1);
                                StartAttempt::Started(Started::ServiceManager)
                            },
                            || now,
                        )
                    })
                    .is_ok()
            },
        );
        assert_eq!(result.unwrap().status, Status::Restored);
        assert_eq!(submissions.get(), 1);

        starts
            .start(
                starts.admit().unwrap(),
                || panic!("a caller joining an accepted launch attempted installation"),
                || Ok(false),
                || panic!("a caller joining an accepted launch submitted another start"),
                || now,
            )
            .unwrap();
    }

    #[test]
    fn upgrade_fences_a_late_install_through_stop_and_the_replacement_start() {
        let starts = CoreStarts::default();
        let now = Instant::now();
        let stale = starts.start(
            starts.admit().unwrap(),
            || {
                let upgrade = starts.begin_replacement(starts.admit().unwrap()).unwrap();
                upgrade
                    .stop_after_starts(
                        Duration::ZERO,
                        || panic!("no startup was submitted before upgrade"),
                        || {
                            assert!(starts.admit().is_err());
                            Ok(Stopped::Graceful)
                        },
                    )
                    .unwrap();
                upgrade
                    .start_with(|starts, admission| {
                        starts.start(
                            admission,
                            || Ok(()),
                            || panic!("an upgrade should submit its replacement"),
                            || {
                                assert!(starts.admit().is_err());
                                StartAttempt::Started(Started::ServiceManager)
                            },
                            || now,
                        )
                    })
                    .unwrap();
                Ok(())
            },
            || panic!("stale reconnect joined a replacement against an old ticket"),
            || panic!("late installation resurrected a pre-upgrade start"),
            || now,
        );
        assert!(matches!(stale, Err(PlatformError::Closed { .. })));
        starts
            .start(
                starts.admit().unwrap(),
                || panic!("accepted upgrade launch should proceed to IPC"),
                || Ok(false),
                || panic!("reconnect attempted a duplicate upgrade launch"),
                || now,
            )
            .unwrap();
    }

    #[test]
    fn detached_restore_retains_replacement_admission_after_a_failed_close() {
        let starts = Arc::new(CoreStarts::default());
        starts
            .start(
                starts.admit().unwrap(),
                || Ok(()),
                || panic!("there is no previous launch"),
                || StartAttempt::Started(Started::ServiceManager),
                Instant::now,
            )
            .unwrap();
        let operations = Operations::new();
        let gate = test_gate(&operations);
        let (late_tx, late_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        thread::scope(|scope| {
            let worker_starts = starts.clone();
            let worker = scope.spawn(move || {
                let owner = worker_starts
                    .begin_replacement(worker_starts.admit().unwrap())
                    .unwrap();
                let (_output_tx, output_rx) = mpsc::channel();
                let result = supervise(
                    gate,
                    StalledChild {
                        first_poll: None,
                        killed: false,
                        on_reap: |killed: bool| {
                            assert!(!killed);
                            release_rx.recv().unwrap();
                        },
                    },
                    Instant::now(),
                    output_rx,
                    Some(|| late_tx.send(()).unwrap()),
                );
                (result.is_none(), owner.check().is_err())
            });
            let reported = late_rx.recv_timeout(Duration::from_secs(2));
            let before_close = starts.admit().is_err();
            let denied_close = starts.begin_close().map(|closing| {
                closing.stop_after_starts(
                    Duration::ZERO,
                    || Ok(None),
                    || panic!("an unobserved start cannot be stopped"),
                )
            });
            let after_close = starts.admit().is_err();
            let _ = release_tx.send(());
            assert_eq!(worker.join().unwrap(), (true, true));
            assert_eq!(reported, Ok(()));
            assert!(before_close && after_close);
            assert!(matches!(
                denied_close,
                Ok(Err(PlatformError::Timeout { .. }))
            ));
        });

        assert!(starts.admit().is_ok());
        let closing = starts.begin_close().unwrap();
        closing
            .stop_after_starts(
                Duration::ZERO,
                || Ok(Some(InstancePhase::Stopping)),
                || Ok(Stopped::Graceful),
            )
            .unwrap();
        closing.keep_closed();
    }

    #[test]
    fn native_start_errors_require_evidence_of_the_submission_stage() {
        let previous_core_timeout = || PlatformError::Timeout {
            what: "wait for the previous core",
            after: START_BOUND,
        };
        let detached_spawn_error = || PlatformError::Io {
            op: "start detached core",
            source: io::Error::from(io::ErrorKind::PermissionDenied),
        };
        assert!(matches!(
            StartAttempt::from_native(HostOs::Linux, Err(previous_core_timeout())),
            StartAttempt::Refused(_)
        ));
        assert!(matches!(
            StartAttempt::from_native(HostOs::Macos, Err(previous_core_timeout())),
            StartAttempt::Refused(_)
        ));
        assert!(matches!(
            StartAttempt::from_native(HostOs::Linux, Err(detached_spawn_error())),
            StartAttempt::Refused(_)
        ));
        assert!(matches!(
            StartAttempt::from_native(HostOs::Macos, Err(detached_spawn_error())),
            StartAttempt::Uncertain(_)
        ));
        assert!(matches!(
            StartAttempt::from_native(
                HostOs::Linux,
                Err(PlatformError::Timeout {
                    what: "systemctl --user",
                    after: START_BOUND
                })
            ),
            StartAttempt::Uncertain(_)
        ));
    }
}
