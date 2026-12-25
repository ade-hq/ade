pub mod service_helpers;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ade_core::store::{
    Store, StoreError,
    daily::{self, Candidate, DailyBackup, Outcome},
};
use ade_platform::fake::{self, Durability, FakeConfig, FakeHandle};
use ade_platform::{
    InstanceGuard, Platform, PlatformConfig, PlatformError, Stage, TraceEvent, TraceSink, native,
};
use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{Connection, OpenFlags};
use service_helpers::Core;
use tempfile::TempDir;

const BUDGET: Duration = Duration::from_secs(20);

struct Fixture {
    platform: Platform,
    faults: FakeHandle,
    _root: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let config = FakeConfig::new(root.path());
        Self::from_config(root, config)
    }

    fn from_config(root: TempDir, config: FakeConfig) -> Self {
        let (platform, faults) = fake::platform(config).unwrap();
        Self {
            platform,
            faults,
            _root: root,
        }
    }

    fn open(&self) -> (InstanceGuard, Store) {
        open(&self.platform)
    }

    fn live(&self) -> PathBuf {
        self.platform.paths.dirs().state.join("ade.sqlite3")
    }

    fn directory(&self) -> PathBuf {
        self.platform.paths.dirs().state.join("daily-backups")
    }

    fn run(
        &self,
        backup: &DailyBackup,
        guard: &InstanceGuard,
        day: u32,
    ) -> Result<Outcome, StoreError> {
        backup.run(self.platform.paths.as_ref(), guard, at(day), BUDGET)
    }

    fn candidates(&self, guard: &InstanceGuard) -> Vec<Candidate> {
        daily::candidates(self.platform.paths.as_ref(), guard, BUDGET).unwrap()
    }
}

fn open(platform: &Platform) -> (InstanceGuard, Store) {
    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    (guard, store)
}

fn at(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, day, 0, 0, 0).unwrap()
}

fn published(outcome: Outcome) -> Candidate {
    let Outcome::Published(candidate) = outcome else {
        panic!("expected a newly published backup, got {outcome:?}");
    };
    candidate
}

fn pragma<T: rusqlite::types::FromSql>(connection: &Connection, name: &str) -> T {
    connection
        .pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

fn read(file: &Path) -> Connection {
    Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

#[test]
fn snapshots_committed_wal_data_once_per_utc_day_across_restart() {
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    let writer = Connection::open(fixture.live()).unwrap();
    writer
        .execute_batch(
            "PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE example(value TEXT);
         INSERT INTO example VALUES ('committed');
         BEGIN IMMEDIATE;
         INSERT INTO example VALUES ('uncommitted');",
        )
        .unwrap();
    let previous_day = at(2) - chrono::TimeDelta::milliseconds(1);
    let first = published(
        store
            .daily_backup()
            .run(
                fixture.platform.paths.as_ref(),
                &guard,
                previous_day,
                BUDGET,
            )
            .unwrap(),
    );
    assert_eq!(first.date, at(1).date_naive());
    let first_path = fixture.directory().join(&first.id);
    let copy = read(&first_path);
    assert_eq!(
        u64::try_from(pragma::<i64>(&copy, "user_version")).unwrap(),
        store.status().unwrap().schema_version.unwrap()
    );
    assert_eq!(pragma::<i64>(&copy, "application_id"), 1_094_993_201);
    assert_eq!(pragma::<String>(&copy, "integrity_check"), "ok");
    assert_eq!(pragma::<String>(&copy, "journal_mode"), "delete");
    assert_eq!(
        copy.query_row("SELECT value FROM example", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "committed"
    );
    assert_eq!(
        copy.query_row("SELECT count(*) FROM example", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
    drop(copy);

    writer.execute_batch("COMMIT;").unwrap();
    let bytes = fs::read(first_path).unwrap();
    assert_eq!(
        fixture.run(&store.daily_backup(), &guard, 1).unwrap(),
        Outcome::AlreadyPublished(first.clone())
    );
    let second = published(fixture.run(&store.daily_backup(), &guard, 2).unwrap());
    let copy = read(&fixture.directory().join(&second.id));
    assert_eq!(
        copy.query_row("SELECT count(*) FROM example", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    drop(copy);
    drop(writer);
    drop(store);
    drop(guard);

    let (guard, store) = fixture.open();
    assert_eq!(
        fixture.run(&store.daily_backup(), &guard, 2).unwrap(),
        Outcome::AlreadyPublished(second.clone())
    );
    assert_eq!(fixture.candidates(&guard), vec![second, first.clone()]);
    assert_eq!(
        fs::read(fixture.directory().join(&first.id)).unwrap(),
        bytes
    );
}

#[test]
fn rejects_wrong_identity_version_and_corrupt_files_without_overwriting() {
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    let backup = store.daily_backup();
    let paths = fixture.platform.paths.as_ref();
    let first = published(fixture.run(&backup, &guard, 1).unwrap());
    let first_file = fixture.directory().join(&first.id);
    let second = published(fixture.run(&backup, &guard, 2).unwrap());
    let second_file = fixture.directory().join(&second.id);
    let third = published(fixture.run(&backup, &guard, 3).unwrap());
    let third_file = fixture.directory().join(&third.id);

    Connection::open(&first_file)
        .unwrap()
        .pragma_update(None, "application_id", 0)
        .unwrap();
    Connection::open(&second_file)
        .unwrap()
        .pragma_update(None, "user_version", 1)
        .unwrap();
    fs::write(&third_file, b"corrupt").unwrap();
    for candidate in [&first, &second, &third] {
        assert_eq!(
            daily::resolve(paths, &guard, &candidate.id, BUDGET).unwrap(),
            None
        );
    }
    assert!(daily::resolve(paths, &guard, &format!("../{}", third.id), BUDGET).is_err());
    let replacement = published(fixture.run(&backup, &guard, 3).unwrap());
    assert_ne!(third.id, replacement.id);
    assert_eq!(fs::read(third_file).unwrap(), b"corrupt");
    assert_eq!(
        daily::resolve(paths, &guard, &replacement.id, BUDGET).unwrap(),
        Some(fixture.directory().join(&replacement.id))
    );
    assert_eq!(fixture.candidates(&guard), vec![replacement]);
}

#[test]
fn recovers_a_verified_staged_copy_left_by_an_interrupted_attempt() {
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    let backup = store.daily_backup();
    let first = published(fixture.run(&backup, &guard, 1).unwrap());
    let second = published(fixture.run(&backup, &guard, 2).unwrap());
    let final_path = fixture.directory().join(&second.id);
    let staged = fixture
        .directory()
        .join(format!("{}.tmp-0000000000000001", second.id));
    let bytes = fs::read(&final_path).unwrap();
    fs::rename(&final_path, &staged).unwrap();
    assert_eq!(fixture.candidates(&guard), vec![first.clone()]);
    fixture
        .faults
        .set_faults(|faults| faults.paths.sync_file = Durability::Fails);
    assert!(fixture.run(&backup, &guard, 2).is_err());
    assert_eq!(fs::read(&staged).unwrap(), bytes);
    assert!(!final_path.exists());
    fixture.faults.set_faults(|faults| {
        faults.paths.sync_file = Durability::Works;
        faults.paths.not_durable_onto.push(final_path.clone());
    });
    assert_eq!(
        fixture.run(&backup, &guard, 2).unwrap(),
        Outcome::Published(second.clone())
    );
    assert_eq!(fs::read(&final_path).unwrap(), bytes);
    assert!(!staged.exists());
    assert_eq!(fixture.candidates(&guard), vec![second.clone(), first]);

    fs::rename(&final_path, &staged).unwrap();
    fixture
        .faults
        .set_faults(|faults| faults.paths.sync_dir = Durability::Fails);
    assert!(matches!(
        fixture.run(&backup, &guard, 2),
        Err(StoreError::Platform(PlatformError::NotDurable { path, .. })) if path == final_path
    ));
    assert_eq!(fs::read(&final_path).unwrap(), bytes);
    assert!(!staged.exists());
    fixture
        .faults
        .set_faults(|faults| faults.paths.sync_dir = Durability::Works);
    assert_eq!(
        fixture.run(&backup, &guard, 2).unwrap(),
        Outcome::AlreadyPublished(second)
    );
}

#[test]
fn publication_cleans_only_provably_corrupt_staging_for_a_covered_day() {
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    let backup = store.daily_backup();
    let first = published(fixture.run(&backup, &guard, 1).unwrap());
    let directory = fixture.directory();
    let corrupt = directory.join(format!("{}.tmp-0000000000000001", first.id));
    let valid = directory.join(format!("{}.tmp-0000000000000002", first.id));
    let inconclusive_name = format!("{}.tmp-0000000000000003", first.id);
    let inconclusive = directory.join(&inconclusive_name);
    let sidecar = directory.join(format!("{inconclusive_name}-wal"));
    fs::write(&corrupt, b"invalid").unwrap();
    fs::copy(directory.join(&first.id), &valid).unwrap();
    fs::write(&inconclusive, b"partial").unwrap();
    fs::write(&sidecar, b"leftover").unwrap();

    let second = published(fixture.run(&backup, &guard, 2).unwrap());
    assert_eq!(fixture.candidates(&guard), vec![second, first]);
    assert!(!corrupt.exists());
    assert!(valid.is_file());
    assert!(inconclusive.is_file());
    assert!(sidecar.is_file());
}

#[test]
fn failed_publication_keeps_migration_backups_and_every_prior_daily_copy() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.live().parent().unwrap()).unwrap();
    let older_store = Connection::open(fixture.live()).unwrap();
    older_store
        .execute_batch(include_str!("../src/store/schema.sql"))
        .unwrap();
    older_store
        .execute_batch("PRAGMA application_id = 1094993201; PRAGMA user_version = 1;")
        .unwrap();
    drop(older_store);

    let (guard, store) = fixture.open();
    let backup = store.daily_backup();
    let migration = PathBuf::from(store.status().unwrap().last_backup.unwrap());
    let migration_bytes = fs::read(&migration).unwrap();
    let first = published(fixture.run(&backup, &guard, 1).unwrap());
    for day in 2..=7 {
        published(fixture.run(&backup, &guard, day).unwrap());
    }
    let unrelated = fixture.directory().join("recovery.sqlite3");
    fs::write(&unrelated, b"recovery").unwrap();
    let before = fixture.candidates(&guard);

    fixture
        .faults
        .set_faults(|faults| faults.paths.rename = Durability::Unsupported);
    assert!(matches!(
        fixture.run(&backup, &guard, 8),
        Err(StoreError::Platform(PlatformError::Unsupported { .. }))
    ));
    assert_eq!(fixture.candidates(&guard), before);
    assert!(fixture.directory().join(&first.id).exists());

    fixture
        .faults
        .set_faults(|faults| faults.paths.rename = Durability::Works);
    let eighth = published(fixture.run(&backup, &guard, 8).unwrap());
    let mut expected = vec![eighth];
    expected.extend_from_slice(&before[..6]);
    assert_eq!(fixture.candidates(&guard), expected);
    assert!(!fixture.directory().join(&first.id).exists());
    assert_eq!(fs::read(migration).unwrap(), migration_bytes);
    assert_eq!(fs::read(unrelated).unwrap(), b"recovery");
    assert_eq!(
        fixture.run(&backup, &guard, 1).unwrap(),
        Outcome::OutsideRetention
    );
}

#[test]
fn uses_the_platform_durability_retry_and_reports_unconfirmed_publication() {
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    let backup = store.daily_backup();
    fixture
        .faults
        .set_faults(|faults| faults.paths.rename = Durability::Fails);
    let first = published(fixture.run(&backup, &guard, 1).unwrap());

    fixture
        .faults
        .set_faults(|faults| faults.paths.sync_dir = Durability::Fails);
    let Err(StoreError::Platform(PlatformError::NotDurable { path, .. })) =
        fixture.run(&backup, &guard, 2)
    else {
        panic!("a failed durability retry must be reported");
    };
    let original_bytes = fs::read(&path).unwrap();
    assert!(fixture.directory().join(&first.id).exists());
    assert!(daily::candidates(fixture.platform.paths.as_ref(), &guard, BUDGET).is_err());
    fixture.faults.set_faults(|faults| {
        faults.paths.sync_dir = Durability::Works;
        faults.paths.sync_file = Durability::Fails;
    });
    assert!(daily::candidates(fixture.platform.paths.as_ref(), &guard, BUDGET).is_err());
    fixture.faults.set_faults(|faults| {
        faults.paths.rename = Durability::Works;
        faults.paths.sync_file = Durability::Works;
    });
    assert!(matches!(
        fixture.run(&backup, &guard, 2).unwrap(),
        Outcome::AlreadyPublished(_)
    ));
    assert_eq!(fs::read(path).unwrap(), original_bytes);
    assert_eq!(fixture.candidates(&guard).len(), 2);
}

#[test]
fn competing_attempt_fails_fast_and_the_lock_is_reusable() {
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    let backup = store.daily_backup();
    published(fixture.run(&backup, &guard, 1).unwrap());

    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fixture.directory().join(".lock"))
        .unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        fixture.run(&backup, &guard, 2),
        Err(StoreError::Platform(PlatformError::Conflict { .. }))
    ));
    drop(lock);
    published(fixture.run(&backup, &guard, 2).unwrap());
}

/// Event: a program that is just being started holds a copy of the open lock file until it runs, so
/// the lock stays held for a moment after its holder has let go.
#[test]
fn a_lock_that_is_let_go_a_moment_later_is_waited_for() {
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    let backup = store.daily_backup();
    published(fixture.run(&backup, &guard, 1).unwrap());

    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fixture.directory().join(".lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let copy = lock.try_clone().unwrap();
    drop(lock);
    let held = thread::spawn(move || {
        thread::sleep(Duration::from_millis(40));
        drop(copy);
    });
    let outcome = fixture.run(&backup, &guard, 2);
    held.join().unwrap();
    published(outcome.unwrap());
}

/// Event: the core starts agents all day, and the person opens the daily copies meanwhile. One use
/// of the lock follows another, as a restore follows the list it was chosen from.
#[test]
fn a_lock_changes_hands_while_programs_are_started() {
    // Windows has no `true`, and hands a program that it starts no copy of the lock file.
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let fixture = Fixture::new();
    let (guard, store) = fixture.open();
    published(fixture.run(&store.daily_backup(), &guard, 1).unwrap());

    let done = std::sync::atomic::AtomicBool::new(false);
    let refused = thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let started = std::process::Command::new("true").status();
                    assert!(started.unwrap().success());
                }
            });
        }
        let refused = (0..200)
            .filter_map(|_| {
                daily::candidates(fixture.platform.paths.as_ref(), &guard, BUDGET).err()
            })
            .collect::<Vec<_>>();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        refused
    });
    assert!(
        refused.is_empty(),
        "{} of 200 refused: {:?}",
        refused.len(),
        refused.first()
    );
}

#[test]
fn native_platform_publishes_a_private_standalone_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let platform = native(PlatformConfig {
        root_override: Some(root.path().to_owned()),
        instance_suffix: Some(format!("daily{:x}", std::process::id())),
        ..PlatformConfig::default()
    })
    .unwrap();
    let (guard, store) = open(&platform);
    let backup = store.daily_backup();
    let candidate = published(
        backup
            .run(platform.paths.as_ref(), &guard, at(1), BUDGET)
            .unwrap(),
    );
    let path = daily::resolve(platform.paths.as_ref(), &guard, &candidate.id, BUDGET)
        .unwrap()
        .unwrap();
    assert_eq!(pragma::<String>(&read(&path), "integrity_check"), "ok");
    assert_eq!(
        backup
            .run(platform.paths.as_ref(), &guard, at(1), BUDGET)
            .unwrap(),
        Outcome::AlreadyPublished(candidate)
    );
    let directory = path.parent().unwrap();
    assert!(fs::symlink_metadata(&path).unwrap().is_file());
    assert!(fs::symlink_metadata(directory).unwrap().is_dir());
    if let Some(mode) = fake::unix_mode(&path) {
        assert_eq!(mode & 0o777, 0o600);
    }
    if let Some(mode) = fake::unix_mode(directory) {
        assert_eq!(mode & 0o777, 0o700);
    }
}

struct CoreMarkers(mpsc::Sender<&'static str>);

impl TraceSink for CoreMarkers {
    fn event(&self, event: &TraceEvent) {
        if let Stage::Core(marker) = event.stage {
            let _ = self.0.send(marker);
        }
    }
}

fn traced_fixture() -> (Fixture, mpsc::Receiver<&'static str>) {
    let root = tempfile::tempdir().unwrap();
    let (send, receive) = mpsc::channel();
    let mut config = FakeConfig::new(root.path());
    config.trace_sinks.push(Arc::new(CoreMarkers(send)));
    (Fixture::from_config(root, config), receive)
}

fn await_markers(markers: &mpsc::Receiver<&'static str>, expected: &[&str]) {
    let deadline = Instant::now() + BUDGET;
    for &wanted in expected {
        loop {
            let seen = markers
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("supervisor reached the expected trace stage");
            if seen == wanted {
                break;
            }
            assert!(
                !expected.contains(&seen),
                "unexpected early core marker {seen}"
            );
        }
    }
}

#[test]
fn ready_supervisor_publishes_its_snapshot_and_closes_in_order() {
    let (fixture, markers) = traced_fixture();
    let directory = fixture.directory();
    let client = fixture.faults.another_instance();
    let mut core = Core::start(fixture.platform, fixture.faults.another_instance());
    let mut stream = core.connect();
    core.greet(&mut *stream);
    assert_eq!(
        core.wait_initialized(&mut *stream)["result"]["core"]["state"],
        "ready"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let published = match fs::read_dir(&directory) {
            Ok(entries) => entries
                .map(|entry| entry.unwrap())
                .any(|entry| entry.path().extension().is_some_and(|ext| ext == "sqlite3")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => panic!("could not enumerate daily backups: {error}"),
        };
        if published {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Ready core never published a daily snapshot"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(core.stop(&mut *stream)["code"], "shutting_down");
    let observed: Vec<_> = markers
        .try_iter()
        .filter(|marker| {
            matches!(
                *marker,
                "core.ready" | "store.daily_backup_failed" | "core.stopping" | "store.closed"
            )
        })
        .collect();
    assert_eq!(observed, ["core.ready", "core.stopping", "store.closed"]);

    let guard = client.lifetime.acquire_instance().unwrap();
    let copies = daily::candidates(client.paths.as_ref(), &guard, BUDGET).unwrap();
    assert_eq!(copies.len(), 1);
    let file = daily::resolve(client.paths.as_ref(), &guard, &copies[0].id, BUDGET)
        .unwrap()
        .unwrap();
    assert_eq!(pragma::<String>(&read(&file), "integrity_check"), "ok");
}

#[test]
fn supervisor_skips_a_foreign_store_and_traces_a_ready_backup_failure() {
    for ready in [false, true] {
        let (fixture, markers) = traced_fixture();
        let directory = fixture.directory();
        if ready {
            fs::create_dir_all(directory.join(".lock")).unwrap();
        } else {
            let live = fixture.live();
            fs::create_dir_all(live.parent().unwrap()).unwrap();
            Connection::open(live)
                .unwrap()
                .execute_batch("CREATE TABLE foreign_store(value TEXT);")
                .unwrap();
        }

        let mut core = Core::start(fixture.platform, fixture.faults.another_instance());
        let mut stream = core.connect();
        core.greet(&mut *stream);
        assert_eq!(
            core.wait_initialized(&mut *stream)["result"]["core"]["state"],
            if ready { "ready" } else { "degraded" }
        );
        if ready {
            await_markers(&markers, &["core.ready", "store.daily_backup_failed"]);
        }
        assert_eq!(core.stop(&mut *stream)["code"], "shutting_down");
        let observed: Vec<_> = markers.try_iter().collect();
        assert!(observed.contains(&"store.closed"));
        assert!(!observed.contains(&"store.daily_backup_failed"));
        if ready {
            assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
        } else {
            assert!(observed.contains(&"core.degraded"));
            assert!(!directory.exists());
        }
    }
}
