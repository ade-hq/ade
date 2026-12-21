use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ade_core::store::{Store, StoreError, daily, pending_daily_restore, restore, restore_daily};
use ade_platform::fake::{self, Durability, FakeConfig, FakeHandle, PathsFaults};
use ade_platform::fixture_fs::link_file;
use ade_platform::{InstanceGuard, Paths, Platform, PlatformError};
use chrono::{TimeZone, Utc};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const BUDGET: Duration = Duration::from_secs(20);
const DATABASE: &str = "ade.sqlite3";
const FILES: [&str; 3] = [DATABASE, "ade.sqlite3-wal", "ade.sqlite3-shm"];
const PENDING: &str = ".restore-pending";

struct Fixture {
    platform: Platform,
    faults: FakeHandle,
    root: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, faults) = fake::platform(FakeConfig::new(root.path())).unwrap();
        Self {
            platform,
            faults,
            root,
        }
    }

    fn paths(&self) -> &dyn Paths {
        self.platform.paths.as_ref()
    }

    fn state(&self) -> &Path {
        &self.paths().dirs().state
    }

    fn live(&self) -> PathBuf {
        self.state().join(DATABASE)
    }

    fn directory(&self) -> PathBuf {
        self.state().join("daily-backups")
    }

    fn open(&self) -> (InstanceGuard, Store) {
        let guard = self.platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(self.paths(), &guard).unwrap();
        (guard, store)
    }

    fn snapshot(&self, day: u32, value: &str) -> (daily::Candidate, String) {
        let (guard, store) = self.open();
        let writer = Connection::open(self.live()).unwrap();
        writer
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS example(value TEXT NOT NULL); DELETE FROM example;",
            )
            .unwrap();
        writer
            .execute("INSERT INTO example VALUES (?1)", [value])
            .unwrap();
        let outcome = store
            .daily_backup()
            .run(
                self.paths(),
                &guard,
                Utc.with_ymd_and_hms(2026, 1, day, 0, 0, 0).unwrap(),
                BUDGET,
            )
            .unwrap();
        let daily::Outcome::Published(candidate) = outcome else {
            panic!("expected a newly published copy, got {outcome:?}");
        };
        let id = daily::restore_id(self.paths(), &guard, &candidate.id, BUDGET)
            .unwrap()
            .unwrap();
        (candidate, id)
    }

    fn restore(&self, id: &str) -> Result<(), StoreError> {
        restore_daily(self.paths(), self.platform.lifetime.as_ref(), id, BUDGET)
    }

    fn assert_startup_fenced(&self) {
        let guard = self.platform.lifetime.acquire_instance().unwrap();
        assert!(matches!(
            Store::open(self.paths(), &guard),
            Err(StoreError::Open { cause, .. })
                if matches!(*cause, StoreError::InvalidData(
                    "an offline restore must finish before opening the store"
                ))
        ));
    }

    fn archives(&self) -> Vec<PathBuf> {
        fs::read_dir(self.state())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("restore-")
            })
            .collect()
    }
}

fn value(path: &Path) -> String {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row("SELECT value FROM example", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn restores_the_selected_date_and_archives_reopenable_committed_wal_data() {
    let fixture = Fixture::new();
    let (first, id) = fixture.snapshot(1, "selected");
    let (second, _) = fixture.snapshot(2, "newer daily");
    let old_core = fixture.root.path().join("old-core");
    let recovered = fixture.root.path().join("reopened-archive");
    fs::create_dir(&old_core).unwrap();
    fs::create_dir(&recovered).unwrap();
    let old_db = old_core.join(DATABASE);
    fs::copy(fixture.live(), &old_db).unwrap();
    let writer = Connection::open(&old_db).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             UPDATE example SET value = 'committed only in WAL';",
        )
        .unwrap();
    assert_eq!(value(&old_db), "committed only in WAL");
    let main_only = recovered.join("main-only.sqlite3");
    fs::copy(&old_db, &main_only).unwrap();
    assert_eq!(value(&main_only), "newer daily");
    for name in FILES {
        fs::copy(old_core.join(name), fixture.state().join(name)).unwrap();
    }

    fixture.restore(&id).unwrap();
    let [archive]: [PathBuf; 1] = fixture.archives().try_into().unwrap();
    for name in FILES {
        assert_eq!(
            fs::read(archive.join(name)).unwrap(),
            fs::read(old_core.join(name)).unwrap()
        );
        fs::copy(archive.join(name), recovered.join(name)).unwrap();
    }
    assert_eq!(value(&recovered.join(DATABASE)), "committed only in WAL");
    for sidecar in &FILES[1..] {
        assert!(!fixture.state().join(sidecar).exists());
    }
    assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
    assert_eq!(value(&fixture.directory().join(&first.id)), "selected");
    assert_eq!(value(&fixture.directory().join(&second.id)), "newer daily");
    let (_guard, store) = fixture.open();
    assert_eq!(
        store.status().unwrap().schema_version,
        Some(first.schema_version)
    );
    assert_eq!(value(&fixture.live()), "selected");
}

#[test]
fn refuses_a_valid_same_name_replacement_and_an_expired_selection() {
    let fixture = Fixture::new();
    let (first, id) = fixture.snapshot(1, "selected");
    let (second, _) = fixture.snapshot(2, "different valid database");
    let selected = fixture.directory().join(&first.id);
    fs::copy(fixture.directory().join(&second.id), &selected).unwrap();
    let (guard, store) = fixture.open();
    let substituted = daily::restore_id(fixture.paths(), &guard, &first.id, BUDGET)
        .unwrap()
        .unwrap();
    assert_ne!(id, substituted);
    drop(store);
    drop(guard);
    assert!(matches!(
        fixture.restore(&id),
        Err(StoreError::InvalidData(
            "selected daily backup contents changed"
        ))
    ));
    assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
    assert_eq!(value(&fixture.live()), "different valid database");
    fs::remove_file(selected).unwrap();
    assert!(matches!(
        fixture.restore(&id),
        Err(StoreError::InvalidData(
            "selected daily backup is no longer available"
        ))
    ));
    let (_guard, _store) = fixture.open();
    assert_eq!(value(&fixture.live()), "different valid database");
}

#[test]
fn malformed_ids_do_not_stop_the_core_and_daily_lock_conflicts_do_not_install() {
    let fixture = Fixture::new();
    let (candidate, id) = fixture.snapshot(1, "selected");
    let (guard, store) = fixture.open();
    let before = fixture.platform.lifetime.running().unwrap().unwrap();
    let (_, digest) = id.split_once('@').unwrap();
    for invalid in [
        candidate.id,
        format!("../{id}"),
        id.to_uppercase(),
        format!(
            "ade-v{}-daily-20260101-0.sqlite3@{digest}",
            store.status().unwrap().schema_version.unwrap() + 1
        ),
    ] {
        assert!(matches!(
            fixture.restore(&invalid),
            Err(StoreError::InvalidData("invalid daily restore ID"))
        ));
        assert_eq!(
            fixture
                .platform
                .lifetime
                .running()
                .unwrap()
                .unwrap()
                .process,
            before.process
        );
    }
    drop(store);
    drop(guard);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fixture.directory().join(".lock"))
        .unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        fixture.restore(&id),
        Err(StoreError::Platform(PlatformError::Conflict {
            what: "daily backup",
            ..
        }))
    ));
    assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
    drop(lock);
    fixture.restore(&id).unwrap();
}

#[test]
fn staged_sqlite_verification_rejects_bad_contents_and_sidecars() {
    let fixture = Fixture::new();
    let (candidate, id) = fixture.snapshot(1, "selected");
    let source = fixture.directory().join(&candidate.id);
    let original = fs::read(&source).unwrap();
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = fixture
            .directory()
            .join(format!("{}{suffix}", candidate.id));
        fs::write(&sidecar, b"unexpected SQLite sidecar").unwrap();
        assert!(matches!(
            fixture.restore(&id),
            Err(StoreError::InvalidData("daily backup has SQLite sidecars"))
        ));
        fs::remove_file(sidecar).unwrap();
    }
    for pragma in [
        "PRAGMA application_id = 0".to_owned(),
        format!("PRAGMA user_version = {}", candidate.schema_version + 1),
    ] {
        fs::write(&source, &original).unwrap();
        Connection::open(&source)
            .unwrap()
            .execute_batch(&pragma)
            .unwrap();
        // A matching digest proves identity, while SQLite must still reject
        // a different application or on-disk schema.
        let digest = Sha256::digest(fs::read(&source).unwrap());
        let invalid = format!("{}@{}", candidate.id, hex::encode(digest));
        assert!(matches!(
            fixture.restore(&invalid),
            Err(StoreError::InvalidData(
                "staged daily backup failed verification"
            ))
        ));
    }
    let corrupt = b"not a database";
    fs::write(&source, corrupt).unwrap();
    let invalid = format!("{}@{}", candidate.id, hex::encode(Sha256::digest(corrupt)));
    assert!(matches!(
        fixture.restore(&invalid),
        Err(StoreError::InvalidData(
            "staged daily backup failed verification"
        ))
    ));
    assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
    let (_guard, _store) = fixture.open();
    assert_eq!(value(&fixture.live()), "selected");
}

#[test]
fn failed_install_keeps_startup_fenced_until_same_selection_resumes() {
    let fixture = Fixture::new();
    let (first, id) = fixture.snapshot(1, "selected");
    let (second, other) = fixture.snapshot(2, "prior store");
    let prior = fs::read(fixture.live()).unwrap();
    fixture.faults.set_faults(|faults| {
        faults
            .paths
            .not_durable_onto
            .push(fixture.state().join(PENDING));
    });
    assert!(matches!(
        fixture.restore(&id),
        Err(StoreError::Platform(PlatformError::NotDurable { .. }))
    ));
    assert_eq!(
        pending_daily_restore(fixture.paths()).unwrap(),
        Some(id.clone())
    );
    assert_eq!(fs::read(fixture.live()).unwrap(), prior);
    fixture.assert_startup_fenced();
    let [archive]: [PathBuf; 1] = fixture.archives().try_into().unwrap();
    let source = fixture.directory().join(first.id);
    fs::rename(&source, fixture.root.path().join("moved.sqlite3")).unwrap();

    fixture
        .faults
        .set_faults(|faults| faults.paths.sync_file = Durability::Fails);
    assert!(matches!(
        fixture.restore(&id),
        Err(StoreError::Platform(PlatformError::Io {
            op: "sync a file",
            ..
        }))
    ));
    assert_eq!(
        pending_daily_restore(fixture.paths()).unwrap(),
        Some(id.clone())
    );
    fixture.assert_startup_fenced();
    fixture
        .faults
        .set_faults(|faults| faults.paths = PathsFaults::default());
    assert!(fixture.restore(&other).is_err());
    assert!(
        restore(
            fixture.paths(),
            fixture.platform.lifetime.as_ref(),
            &fixture.directory().join(second.id),
            BUDGET,
        )
        .is_err()
    );
    fixture.assert_startup_fenced();

    let archived_db = archive.join(DATABASE);
    assert_eq!(fs::read(&archived_db).unwrap(), prior);
    fs::write(&archived_db, b"damaged archive").unwrap();
    assert!(matches!(
        fixture.restore(&id),
        Err(StoreError::InvalidData(
            "prior store archive failed verification"
        ))
    ));
    fixture.assert_startup_fenced();
    fs::write(&archived_db, &prior).unwrap();
    fixture.restore(&id).unwrap();
    assert_eq!(fixture.archives(), [archive]);
    assert_eq!(value(&archived_db), "prior store");
    assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
    let (_guard, _store) = fixture.open();
    assert_eq!(value(&fixture.live()), "selected");
}

#[test]
fn refuses_linked_daily_sources_and_pending_markers() {
    let fixture = Fixture::new();
    let (candidate, id) = fixture.snapshot(1, "selected");
    let source = fixture.directory().join(candidate.id);
    let outside = fixture.root.path().join("outside.sqlite3");
    fs::rename(&source, &outside).unwrap();
    link_file(&outside, &source).unwrap();
    assert!(fixture.restore(&id).is_err());
    assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
    assert_eq!(value(&outside), "selected");

    fs::remove_file(&source).unwrap();
    fs::rename(&outside, source).unwrap();
    fixture.faults.set_faults(|faults| {
        faults
            .paths
            .not_durable_onto
            .push(fixture.state().join(PENDING));
    });
    assert!(matches!(
        fixture.restore(&id),
        Err(StoreError::Platform(PlatformError::NotDurable { .. }))
    ));
    let marker = fixture.state().join(PENDING);
    let moved = fixture.root.path().join("moved-marker");
    fs::rename(&marker, &moved).unwrap();
    link_file(&moved, &marker).unwrap();
    assert!(pending_daily_restore(fixture.paths()).is_err());
    assert!(fixture.restore(&id).is_err());
    fixture.assert_startup_fenced();
    fs::remove_file(&marker).unwrap();
    fs::rename(&moved, marker).unwrap();
    fixture
        .faults
        .set_faults(|faults| faults.paths = PathsFaults::default());
    fixture.restore(&id).unwrap();
}

#[test]
fn legacy_pending_journal_still_resumes_via_its_original_path() {
    let fixture = Fixture::new();
    let (candidate, id) = fixture.snapshot(1, "selected");
    let backup = fixture.directory().join(candidate.id);
    let original_restore = || {
        restore(
            fixture.paths(),
            fixture.platform.lifetime.as_ref(),
            &backup,
            BUDGET,
        )
    };
    fixture.faults.set_faults(|faults| {
        faults
            .paths
            .not_durable_onto
            .push(fixture.state().join(PENDING));
    });
    assert!(matches!(
        original_restore(),
        Err(StoreError::Platform(PlatformError::NotDurable { .. }))
    ));
    let journal: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.state().join(PENDING)).unwrap()).unwrap();
    assert!(journal["source"].is_string());
    assert_eq!(pending_daily_restore(fixture.paths()).unwrap(), None);
    assert!(fixture.restore(&id).is_err());
    fixture.assert_startup_fenced();
    fs::remove_file(&backup).unwrap();
    fixture
        .faults
        .set_faults(|faults| faults.paths = PathsFaults::default());
    assert!(original_restore().is_ok());
    let (_guard, _store) = fixture.open();
    assert_eq!(value(&fixture.live()), "selected");
}
