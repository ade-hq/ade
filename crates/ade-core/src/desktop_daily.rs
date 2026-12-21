//! The matching desktop sibling's local daily backup commands.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ade_platform::{CoreLifetime, HostOs, Paths, Platform, PlatformConfig, PlatformError};
use serde::Serialize;

use crate::store::{StoreError, daily, desktop_pending_daily, restore_daily};

const BUDGET: Duration = Duration::from_secs(30);
const MAX_OUTPUT: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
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
}

impl From<StoreError> for Status {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Platform(PlatformError::Unsupported { .. }) => Self::Unsupported,
            StoreError::Platform(
                PlatformError::Conflict { .. } | PlatformError::AlreadyRunning { .. },
            ) => Self::Busy,
            _ => Self::Failed,
        }
    }
}

#[derive(Serialize)]
struct Choice {
    id: String,
    date: String,
    schema: u64,
}

impl From<(daily::Candidate, String)> for Choice {
    fn from((candidate, id): (daily::Candidate, String)) -> Self {
        Self {
            id,
            date: candidate.date.format("%Y-%m-%d").to_string(),
            schema: candidate.schema_version,
        }
    }
}

#[derive(Serialize)]
struct Reply {
    status: Status,
    choices: Vec<Choice>,
}

impl Reply {
    fn empty(status: Status) -> Self {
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

fn select(
    mut args: impl Iterator<Item = OsString>,
    build: &str,
    os: HostOs,
) -> Result<Operation, Status> {
    let supplied_build = args.next().ok_or(Status::Failed)?;
    let operation = args.next();
    let id = args.next();
    if args.next().is_some() {
        return Err(Status::Failed);
    }
    let operation = match (operation.as_deref().and_then(OsStr::to_str), id) {
        (Some("status"), None) => Operation::Status,
        (Some("list"), None) => Operation::List,
        (Some("restore"), Some(id)) => {
            Operation::Restore(id.into_string().map_err(|_| Status::Failed)?)
        }
        _ => return Err(Status::Failed),
    };
    if supplied_build.as_os_str() != OsStr::new(build) {
        return Err(Status::Mismatch);
    }
    if os == HostOs::Windows {
        return Err(Status::Unsupported);
    }
    if let Operation::Restore(id) = &operation {
        daily::parse_restore_id(id)?;
    }
    Ok(operation)
}

fn remaining(deadline: Instant) -> Result<Duration, Status> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or(Status::Failed)
}

fn pending(paths: &dyn Paths, deadline: Instant) -> Result<Option<Reply>, Status> {
    remaining(deadline)?;
    let choice = desktop_pending_daily(paths)?;
    remaining(deadline)?;
    Ok(choice.map(|choice| Reply {
        status: Status::Pending,
        choices: vec![choice.into()],
    }))
}

fn discover(paths: &dyn Paths, list: bool, deadline: Instant) -> Result<Reply, Status> {
    if let Some(pending) = pending(paths, deadline)? {
        return Ok(pending);
    }
    if !list {
        return Ok(Reply::empty(Status::Ready));
    }
    let inventory = daily::desktop_inventory(paths, remaining(deadline)?);
    // A restore does not hold the directory lock while publishing its journal.
    if let Some(pending) = pending(paths, deadline)? {
        return Ok(pending);
    }
    Ok(Reply {
        status: Status::Ready,
        choices: inventory?.into_iter().map(Choice::from).collect(),
    })
}

fn execute(
    paths: &dyn Paths,
    lifetime: &dyn CoreLifetime,
    operation: Operation,
    deadline: Instant,
) -> Result<Reply, Status> {
    match operation {
        Operation::Status => discover(paths, false, deadline),
        Operation::List => discover(paths, true, deadline),
        Operation::Restore(id) => {
            let offered = discover(paths, true, deadline)?;
            if !offered.choices.iter().any(|choice| choice.id == id) {
                return Err(Status::Failed);
            }
            // Discovery has released the daily lock. Restore resolves the ID
            // again while it holds the exclusive instance guard.
            restore_daily(paths, lifetime, &id, remaining(deadline)?)?;
            Ok(Reply::empty(Status::Restored))
        }
    }
}

fn run(
    args: impl Iterator<Item = OsString>,
    os: HostOs,
    build: &str,
    prepare: impl FnOnce() -> Result<Platform, Status>,
) -> Result<Reply, Status> {
    let deadline = Instant::now() + BUDGET;
    let operation = select(args, build, os)?;
    let platform = prepare()?;
    execute(
        platform.paths.as_ref(),
        platform.lifetime.as_ref(),
        operation,
        deadline,
    )
}

fn write_reply(out: &mut impl Write, result: Result<Reply, Status>) -> ExitCode {
    let reply = result.unwrap_or_else(Reply::empty);
    let success = matches!(
        reply.status,
        Status::Ready | Status::Pending | Status::Restored
    );
    if let Ok(mut bytes) = serde_json::to_vec(&reply)
        && bytes.len() < MAX_OUTPUT
    {
        bytes.push(b'\n');
        return match out.write_all(&bytes).and_then(|()| out.flush()) {
            Ok(()) if success => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    let _ = out
        .write_all(b"{\"status\":\"failed\",\"choices\":[]}\n")
        .and_then(|()| out.flush());
    ExitCode::FAILURE
}

/// Invoked only by the dedicated top-level sibling flag.
pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let result = run(
        args,
        ade_platform::host_os(),
        ade_platform::build_id(),
        || {
            if cfg!(feature = "test-loopback") {
                return Err(Status::Unavailable);
            }
            ade_platform::native(PlatformConfig::default()).map_err(|_| Status::Unavailable)
        },
    );
    write_reply(&mut io::stdout().lock(), result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_platform::fake::{self, FakeConfig, FakeHandle, PathsFaults};
    use ade_platform::{
        Autostart, BoxFuture, CoreStatus, IfCoreRunning, Installed, InstanceGuard, InstanceRecord,
        StartWait, Started, StopCause, Stopped,
    };
    use chrono::{TimeZone, Utc};
    use rusqlite::Connection;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::store::{Store, pending_daily_restore, restore};

    const BUILD: &str = "matching-build";

    struct CountedLifetime {
        fake: Arc<dyn CoreLifetime>,
        attempts: AtomicUsize,
        replace_after_stop: Mutex<Option<(PathBuf, PathBuf)>>,
    }

    impl CoreLifetime for CountedLifetime {
        fn stop_and_hold(&self, budget: Duration) -> Result<InstanceGuard, PlatformError> {
            self.attempts.fetch_add(1, Ordering::Relaxed);
            let guard = self.fake.stop_and_hold(budget)?;
            if let Some((from, to)) = self.replace_after_stop.lock().unwrap().take() {
                fs::copy(from, to).expect("replace synthetic daily backup");
            }
            Ok(guard)
        }

        fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
            panic!("helper acquired an instance outside restore")
        }
        fn notify_ready(&self) -> Result<(), PlatformError> {
            panic!("helper notified readiness")
        }
        fn notify_stopping(&self) -> Result<(), PlatformError> {
            panic!("helper notified shutdown")
        }
        fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
            panic!("helper registered for shutdown")
        }
        fn install(&self, _: &Path) -> Result<Installed, PlatformError> {
            panic!("helper installed the service")
        }
        fn uninstall(&self) -> Result<(), PlatformError> {
            panic!("helper uninstalled the service")
        }
        fn start(&self, _: StartWait) -> Result<Started, PlatformError> {
            panic!("helper started the service")
        }
        fn running(&self) -> Result<Option<InstanceRecord>, PlatformError> {
            panic!("helper queried the service")
        }
        fn stop(&self, _: Duration) -> Result<Stopped, PlatformError> {
            panic!("helper stopped the service without holding the guard")
        }
        fn status(&self) -> Result<CoreStatus, PlatformError> {
            panic!("helper queried service status")
        }
        fn autostart(&self) -> Result<Autostart, PlatformError> {
            panic!("helper queried autostart")
        }
        fn set_autostart(&self, _: bool, _: IfCoreRunning) -> Result<Autostart, PlatformError> {
            panic!("helper changed autostart")
        }
    }

    struct Fixture {
        _root: tempfile::TempDir,
        platform: Platform,
        faults: FakeHandle,
        lifetime: CountedLifetime,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let (platform, faults) = fake::platform(FakeConfig::new(root.path())).unwrap();
            let lifetime = CountedLifetime {
                fake: Arc::clone(&platform.lifetime),
                attempts: AtomicUsize::new(0),
                replace_after_stop: Mutex::new(None),
            };
            Self {
                _root: root,
                platform,
                faults,
                lifetime,
            }
        }

        fn paths(&self) -> &dyn Paths {
            self.platform.paths.as_ref()
        }

        fn state(&self) -> &Path {
            &self.paths().dirs().state
        }

        fn directory(&self) -> PathBuf {
            self.state().join("daily-backups")
        }

        fn live(&self) -> PathBuf {
            self.state().join("ade.sqlite3")
        }

        fn marker(&self) -> PathBuf {
            self.state().join(".restore-pending")
        }

        fn snapshot(&self, day: u32, value: &str) -> PathBuf {
            let guard = self.platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(self.paths(), &guard).unwrap();
            let writer = Connection::open(self.live()).unwrap();
            writer
                .execute_batch("CREATE TABLE IF NOT EXISTS demo (value TEXT); DELETE FROM demo;")
                .unwrap();
            writer
                .execute("INSERT INTO demo VALUES (?1)", [value])
                .unwrap();
            let result = store
                .daily_backup()
                .run(
                    self.paths(),
                    &guard,
                    Utc.with_ymd_and_hms(2026, 1, day, 23, 45, 0).unwrap(),
                    BUDGET,
                )
                .unwrap();
            let daily::Outcome::Published(candidate) = result else {
                panic!("expected newly published daily backup");
            };
            self.directory().join(candidate.id)
        }

        fn call(&self, args: &[&str]) -> (ExitCode, Value) {
            let request = select(
                std::iter::once(BUILD)
                    .chain(args.iter().copied())
                    .map(OsString::from),
                BUILD,
                HostOs::Linux,
            );
            json_reply(request.and_then(|operation| {
                execute(
                    self.paths(),
                    &self.lifetime,
                    operation,
                    Instant::now() + BUDGET,
                )
            }))
        }

        fn stop_attempts(&self) -> usize {
            self.lifetime.attempts.load(Ordering::Relaxed)
        }

        fn interrupt_at_marker(&self) {
            self.faults
                .set_faults(|faults| faults.paths.not_durable_onto.push(self.marker()));
        }
    }

    fn json_reply(result: Result<Reply, Status>) -> (ExitCode, Value) {
        let mut output = Vec::new();
        let exit = write_reply(&mut output, result);
        assert!(output.len() <= MAX_OUTPUT);
        (exit, serde_json::from_slice(&output).unwrap())
    }

    fn assert_empty(reply: (ExitCode, Value), exit: ExitCode, status: &str) {
        assert_eq!(reply, (exit, json!({"status": status, "choices": []})));
    }

    fn id(choice: &Value) -> &str {
        choice["id"].as_str().unwrap()
    }

    #[test]
    fn arguments_fail_before_platform_preparation() {
        let valid_id = "ade-v1-daily-20260101-0.sqlite3@".to_owned() + &"a".repeat(64);
        for (os, args, status) in [
            (HostOs::Linux, vec![], "failed"),
            (HostOs::Linux, vec![BUILD, "restore"], "failed"),
            (
                HostOs::Linux,
                vec![BUILD, "restore", "../private"],
                "failed",
            ),
            (
                HostOs::Linux,
                vec![BUILD, "status", "--test-root"],
                "failed",
            ),
            (
                HostOs::Linux,
                vec![BUILD, "list", "/private/state"],
                "failed",
            ),
            (
                HostOs::Linux,
                vec![BUILD, "restore", &valid_id, "/private/state"],
                "failed",
            ),
            (HostOs::Linux, vec![BUILD, "--service"], "failed"),
            (
                HostOs::Linux,
                vec!["wrong-build", "restore", &valid_id],
                "mismatch",
            ),
            (HostOs::Windows, vec![BUILD, "status"], "unsupported"),
            (HostOs::Windows, vec![BUILD, "list"], "unsupported"),
            (
                HostOs::Windows,
                vec![BUILD, "restore", &valid_id],
                "unsupported",
            ),
        ] {
            let reply = run(args.into_iter().map(OsString::from), os, BUILD, || {
                panic!("invalid request prepared the platform")
            });
            assert_empty(json_reply(reply), ExitCode::FAILURE, status);
        }
        let unavailable = run(
            [BUILD, "status"].into_iter().map(OsString::from),
            HostOs::Macos,
            BUILD,
            || Err(Status::Unavailable),
        );
        assert_empty(json_reply(unavailable), ExitCode::FAILURE, "unavailable");
    }

    #[test]
    fn reads_while_the_core_owns_the_guard_and_reports_content_and_utc_date() {
        let fixture = Fixture::new();
        assert_empty(fixture.call(&["status"]), ExitCode::SUCCESS, "ready");
        assert_empty(fixture.call(&["list"]), ExitCode::SUCCESS, "ready");
        assert!(!fixture.directory().exists());
        let first = fixture.snapshot(1, "private data");
        let second = fixture.snapshot(2, "newer data");
        let guard = fixture.platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(fixture.paths(), &guard).unwrap();
        let first_name = first.file_name().unwrap().to_str().unwrap();
        let selected = daily::restore_id(fixture.paths(), &guard, first_name, BUDGET)
            .unwrap()
            .unwrap();
        let (exit, list) = fixture.call(&["list"]);
        assert_eq!(exit, ExitCode::SUCCESS);
        assert_eq!(list["status"], "ready");
        assert_eq!(list["choices"].as_array().unwrap().len(), 2);
        assert_eq!(list["choices"][0]["date"], "2026-01-02");
        assert!(id(&list["choices"][0]).starts_with(second.file_name().unwrap().to_str().unwrap()));
        assert_eq!(
            list["choices"][1],
            json!({
                "id": selected, "date": "2026-01-01", "schema": store.status().unwrap().schema_version.unwrap()
            })
        );
        let output = list.to_string();
        assert!(!output.contains("private data"));
        assert!(!output.contains(fixture.state().to_str().unwrap()));
        assert_empty(fixture.call(&["status"]), ExitCode::SUCCESS, "ready");
        assert_eq!(
            fixture
                .platform
                .lifetime
                .running()
                .unwrap()
                .unwrap()
                .process,
            guard.record().process
        );
        assert_eq!(fixture.stop_attempts(), 0);
        drop(store);
        drop(guard);
        fs::write(fixture.live(), b"unreadable as SQLite").unwrap();
        assert_eq!(fixture.call(&["list"]), (exit, list));
    }

    #[test]
    fn preflight_rejects_replaced_and_expired_choices_before_a_single_matching_stop() {
        let fixture = Fixture::new();
        let original = fixture.snapshot(1, "original");
        let newer = fixture.snapshot(2, "newer");
        let (_, before) = fixture.call(&["list"]);
        let selected = id(&before["choices"][1]);
        let guard = fixture.platform.lifetime.acquire_instance().unwrap();
        fs::copy(newer, &original).unwrap();
        assert_empty(
            fixture.call(&["restore", selected]),
            ExitCode::FAILURE,
            "failed",
        );
        fs::remove_file(original).unwrap();
        assert_empty(
            fixture.call(&["restore", selected]),
            ExitCode::FAILURE,
            "failed",
        );
        assert_eq!(fixture.stop_attempts(), 0);
        assert!(!fixture.marker().exists());
        assert_eq!(
            fixture
                .platform
                .lifetime
                .running()
                .unwrap()
                .unwrap()
                .process,
            guard.record().process
        );
        drop(guard);
        fixture.snapshot(3, "live data");
        let (_, list) = fixture.call(&["list"]);
        let matched = id(&list["choices"][1]);
        assert_empty(
            fixture.call(&["restore", matched]),
            ExitCode::SUCCESS,
            "restored",
        );
        assert_eq!(fixture.stop_attempts(), 1);
        assert_eq!(value(&fixture.live()), "newer");
        assert!(fixture.platform.lifetime.running().unwrap().is_none());
    }

    fn value(path: &Path) -> String {
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
            .query_row("SELECT value FROM demo", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn restore_rechecks_an_intervening_replacement_under_the_guard() {
        let fixture = Fixture::new();
        let original = fixture.snapshot(1, "confirmed");
        let other = fixture.snapshot(2, "current data");
        let (_, list) = fixture.call(&["list"]);
        *fixture.lifetime.replace_after_stop.lock().unwrap() = Some((other, original));
        assert_empty(
            fixture.call(&["restore", id(&list["choices"][1])]),
            ExitCode::FAILURE,
            "failed",
        );
        assert_eq!(fixture.stop_attempts(), 1);
        assert!(!fixture.marker().exists());
        assert_eq!(value(&fixture.live()), "current data");
    }

    #[test]
    fn pending_id_survives_moved_source_and_only_it_can_retry() {
        let fixture = Fixture::new();
        let selected_path = fixture.snapshot(1, "recovered");
        fixture.snapshot(2, "other choice");
        let (_, list) = fixture.call(&["list"]);
        let selected = &list["choices"][1];
        fixture.interrupt_at_marker();
        assert_empty(
            fixture.call(&["restore", id(selected)]),
            ExitCode::FAILURE,
            "failed",
        );
        assert_eq!(fixture.stop_attempts(), 1);
        assert_eq!(value(&fixture.live()), "other choice");
        fs::rename(selected_path, fixture.state().join("moved.sqlite3")).unwrap();
        for op in ["status", "list"] {
            assert_eq!(
                fixture.call(&[op]),
                (
                    ExitCode::SUCCESS,
                    json!({
                        "status": "pending", "choices": [selected]
                    })
                )
            );
        }
        assert_empty(
            fixture.call(&["restore", id(&list["choices"][0])]),
            ExitCode::FAILURE,
            "failed",
        );
        assert_eq!(fixture.stop_attempts(), 1);
        fixture
            .faults
            .set_faults(|faults| faults.paths = PathsFaults::default());
        assert_empty(
            fixture.call(&["restore", id(selected)]),
            ExitCode::SUCCESS,
            "restored",
        );
        assert_eq!(fixture.stop_attempts(), 2);
        assert_eq!(value(&fixture.live()), "recovered");
        assert_empty(fixture.call(&["status"]), ExitCode::SUCCESS, "ready");
    }

    #[test]
    fn legacy_and_malformed_markers_do_not_become_ready_or_stop_the_core() {
        let fixture = Fixture::new();
        let selected_path = fixture.snapshot(1, "legacy");
        let (_, list) = fixture.call(&["list"]);
        let selected = id(&list["choices"][0]);
        let legacy_restore = || {
            restore(
                fixture.paths(),
                fixture.platform.lifetime.as_ref(),
                &selected_path,
                BUDGET,
            )
        };
        fixture.interrupt_at_marker();
        assert!(matches!(
            legacy_restore(),
            Err(StoreError::Platform(PlatformError::NotDurable { .. }))
        ));
        assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
        for op in ["status", "list"] {
            assert_empty(fixture.call(&[op]), ExitCode::FAILURE, "failed");
        }
        assert_empty(
            fixture.call(&["restore", selected]),
            ExitCode::FAILURE,
            "failed",
        );
        assert_eq!(fixture.stop_attempts(), 0);
        fixture
            .faults
            .set_faults(|faults| faults.paths = PathsFaults::default());
        legacy_restore().unwrap();
        for bytes in [
            b"{\"archive\":\"../private\",\"source\":\"/private\",\"version\":1}".to_vec(),
            b"broken private journal".to_vec(),
            vec![b' '; MAX_OUTPUT + 1],
        ] {
            fs::write(fixture.marker(), bytes).unwrap();
            assert_empty(fixture.call(&["status"]), ExitCode::FAILURE, "failed");
            assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "failed");
            assert_empty(
                fixture.call(&["restore", selected]),
                ExitCode::FAILURE,
                "failed",
            );
        }
        assert_eq!(fixture.stop_attempts(), 0);
    }

    #[test]
    fn inventory_bounds_and_contention_are_never_partial_success() {
        let fixture = Fixture::new();
        let first = fixture.snapshot(1, "synthetic backup");
        let first_name = first.file_name().unwrap().to_str().unwrap();
        for day in 2..=8 {
            fs::copy(
                &first,
                fixture
                    .directory()
                    .join(first_name.replace("20260101", &format!("202601{day:02}"))),
            )
            .unwrap();
        }
        let (exit, list) = fixture.call(&["list"]);
        assert_eq!(exit, ExitCode::SUCCESS);
        let choices = list["choices"].as_array().unwrap();
        assert_eq!(choices.len(), 7);
        for (choice, day) in choices.iter().zip((2..=8).rev()) {
            assert_eq!(choice["date"], format!("2026-01-{day:02}"));
        }
        let guard = fixture.platform.lifetime.acquire_instance().unwrap();
        let outside = daily::restore_id(fixture.paths(), &guard, first_name, BUDGET)
            .unwrap()
            .unwrap();
        assert_empty(
            fixture.call(&["restore", &outside]),
            ExitCode::FAILURE,
            "failed",
        );

        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(fixture.directory().join(".lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "busy");
        assert_empty(
            fixture.call(&["restore", id(&choices[0])]),
            ExitCode::FAILURE,
            "busy",
        );
        assert_empty(fixture.call(&["status"]), ExitCode::SUCCESS, "ready");
        drop(lock);
        let newest = id(&choices[0]).split_once('@').unwrap().0;
        let sidecar = fixture.directory().join(format!("{newest}-wal"));
        fs::write(&sidecar, b"unexpected sidecar").unwrap();
        assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "failed");
        fs::remove_file(sidecar).unwrap();

        let exhausted = execute(
            fixture.paths(),
            &fixture.lifetime,
            Operation::List,
            Instant::now(),
        );
        assert_empty(json_reply(exhausted), ExitCode::FAILURE, "failed");
        for index in 0..256 {
            fs::write(
                fixture.directory().join(format!("unrecognized-{index}")),
                [],
            )
            .unwrap();
        }
        assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "failed");
        assert_empty(
            fixture.call(&["restore", id(&choices[0])]),
            ExitCode::FAILURE,
            "failed",
        );
        assert_eq!(fixture.stop_attempts(), 0);
    }

    #[test]
    fn output_overflow_is_a_single_fixed_failure_object() {
        let result = Ok(Reply {
            status: Status::Ready,
            choices: vec![Choice {
                id: "private".repeat(MAX_OUTPUT),
                date: String::new(),
                schema: 1,
            }],
        });
        assert_empty(json_reply(result), ExitCode::FAILURE, "failed");
    }

    #[test]
    fn lists_seven_verified_choices_with_a_corrupt_same_day_predecessor() {
        let fixture = Fixture::new();
        fixture.snapshot(1, "first day");
        fixture.snapshot(2, "second day");
        let corrupt = fixture.snapshot(3, "before replacement");
        let damaged = b"corrupt";
        fs::write(&corrupt, damaged).unwrap();
        let replacement = fixture.snapshot(3, "verified replacement");
        assert_ne!(corrupt, replacement);
        let replacement_name = replacement.file_name().unwrap().to_str().unwrap();
        for day in 4..=7 {
            fs::copy(
                &replacement,
                fixture
                    .directory()
                    .join(replacement_name.replace("20260103", &format!("202601{day:02}"))),
            )
            .unwrap();
        }
        let guard = fixture.platform.lifetime.acquire_instance().unwrap();
        let (exit, list) = fixture.call(&["list"]);
        assert_eq!(exit, ExitCode::SUCCESS);
        assert_eq!(list["status"], "ready");
        let choices = list["choices"].as_array().unwrap();
        assert_eq!(choices.len(), 7);
        for (choice, day) in choices.iter().zip((1..=7).rev()) {
            assert_eq!(choice["date"], format!("2026-01-{day:02}"));
        }
        let good_digest = hex::encode(Sha256::digest(fs::read(&replacement).unwrap()));
        let correct_id = format!("{replacement_name}@{good_digest}");
        assert_eq!(id(&choices[4]), correct_id);
        let corrupt_name = corrupt.file_name().unwrap().to_str().unwrap();
        let bad_digest = hex::encode(Sha256::digest(damaged));
        for rejected in [
            format!("{corrupt_name}@{bad_digest}"),
            format!("{replacement_name}@{bad_digest}"),
        ] {
            assert_empty(
                fixture.call(&["restore", &rejected]),
                ExitCode::FAILURE,
                "failed",
            );
        }
        assert_eq!(fixture.stop_attempts(), 0);
        assert_eq!(fs::read(&corrupt).unwrap(), damaged);
        drop(guard);

        let writer = Connection::open(fixture.live()).unwrap();
        writer
            .execute("UPDATE demo SET value = 'current data'", [])
            .unwrap();
        drop(writer);
        assert_empty(
            fixture.call(&["restore", &correct_id]),
            ExitCode::SUCCESS,
            "restored",
        );
        assert_eq!(fixture.stop_attempts(), 1);
        assert_eq!(value(&fixture.live()), "verified replacement");
        assert_eq!(fs::read(corrupt).unwrap(), damaged);
    }

    #[test]
    fn damaged_entries_do_not_hide_wal_sidecars_links_or_an_all_invalid_inventory() {
        let fixture = Fixture::new();
        let first = fixture.snapshot(1, "damaged later");
        let second = fixture.snapshot(2, "valid");
        let (_, list) = fixture.call(&["list"]);
        let good_id = id(&list["choices"][0]);
        fs::write(&first, b"corrupt").unwrap();
        let (exit, list) = fixture.call(&["list"]);
        assert_eq!(exit, ExitCode::SUCCESS);
        assert_eq!(list["choices"].as_array().unwrap().len(), 1);
        assert_eq!(id(&list["choices"][0]), good_id);

        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = fixture.directory().join(format!(
                "{}{suffix}",
                first.file_name().unwrap().to_str().unwrap()
            ));
            fs::write(&sidecar, b"unexpected sidecar").unwrap();
            assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "failed");
            assert_empty(
                fixture.call(&["restore", good_id]),
                ExitCode::FAILURE,
                "failed",
            );
            fs::remove_file(sidecar).unwrap();
        }

        let mut wal = fs::read(&second).unwrap();
        wal[18..20].copy_from_slice(&[2, 2]);
        fs::write(&first, wal).unwrap();
        assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "failed");
        assert_empty(
            fixture.call(&["restore", good_id]),
            ExitCode::FAILURE,
            "failed",
        );

        fs::remove_file(&first).unwrap();
        ade_platform::fixture_fs::link_file(&second, &first).unwrap();
        assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "failed");
        assert_empty(
            fixture.call(&["restore", good_id]),
            ExitCode::FAILURE,
            "failed",
        );
        fs::remove_file(&first).unwrap();

        fs::write(&second, b"corrupt").unwrap();
        assert_empty(fixture.call(&["list"]), ExitCode::FAILURE, "failed");
        assert_empty(
            fixture.call(&["restore", good_id]),
            ExitCode::FAILURE,
            "failed",
        );
        assert_eq!(fixture.stop_attempts(), 0);
        assert!(!fixture.marker().exists());
    }
}
