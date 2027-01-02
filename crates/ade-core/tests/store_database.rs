use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ade_core::store::{Change, Store, StoreError, restore};
use ade_core::wire::common::StoreState;
use ade_core::wire::projects::ProjectOrigin;
use ade_platform::fake::{self, Durability, FakeConfig, FakeHandle, PathsFaults};
use ade_platform::{InstanceGuard, Platform, PlatformError};
use rusqlite::{Connection, OpenFlags};
use tempfile::TempDir;

const FILES: [&str; 3] = ["ade.sqlite3", "ade.sqlite3-wal", "ade.sqlite3-shm"];
const TABLES: [&str; 6] = [
    "projects",
    "operations",
    "worktrees",
    "terminals",
    "generations",
    "backups",
];
const SCHEMA: &str = include_str!("../src/store/schema.sql");
const EXPECTED_SCHEMA_VERSION: u64 = 54;
const LAST_BACKUP_VERSION: i64 = EXPECTED_SCHEMA_VERSION as i64 - 1;

struct Fixture {
    root: TempDir,
    platform: Platform,
    faults: FakeHandle,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, faults) = fake::platform(FakeConfig::new(root.path())).unwrap();
        platform
            .paths
            .ensure_private_dir(&platform.paths.dirs().state)
            .unwrap();
        Self {
            root,
            platform,
            faults,
        }
    }

    fn state(&self) -> &Path {
        &self.platform.paths.dirs().state
    }

    fn db(&self) -> PathBuf {
        self.state().join(FILES[0])
    }

    fn backups(&self) -> PathBuf {
        self.state().join("backups")
    }

    fn open(&self) -> Result<(InstanceGuard, Store), StoreError> {
        let guard = self.platform.lifetime.acquire_instance()?;
        let store = Store::open(self.platform.paths.as_ref(), &guard)?;
        Ok((guard, store))
    }

    fn seed_older_store(&self) {
        let connection = Connection::open(self.db()).unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        connection.execute_batch(
            "PRAGMA application_id = 1094993201;
             INSERT INTO projects VALUES (
                'p', 'example', 'Example', '/project/example', '/project/example', '11:1',
                '/project/example/.git', '11:2', 'main', 'ok', 1, 1, NULL
             );
             INSERT INTO operations (op_id, op, args_hash, scope, principal, state, core_instance, created_at, updated_at)
             VALUES ('018f5bd2-9f81-7000-8000-000000000001', 'worktree.create', '00', '{}', '{}', 'running', 'a', 1, 1);
             INSERT INTO worktrees (
                id, project_id, path, canonical_path, location, origin, state, created_op, created_at, updated_at
             ) VALUES ('w', 'p', '/project/example', '/project/example', 'main', 'discovered', 'ready',
                '018f5bd2-9f81-7000-8000-000000000001', 1, 1);
             INSERT INTO terminals (
                id, project_id, worktree_id, cwd, cwd_canonical, shell_program, shell_args, env_names,
                cols, rows, state, generation, position, created_at, updated_at
             ) VALUES ('t', 'p', 'w', '/project/example', '/project/example', '/bin/sh', '[]', '[]',
                100, 30, 'starting', 1, 0, 1, 1);
             INSERT INTO generations (
                terminal_id, n, state, boot, unit_kind, cwd_canonical, core_instance, started_at
             ) VALUES ('t', 1, 'spawning', 'unknown', 'unknown', '/project/example', 'a', 1);
             PRAGMA user_version = 1;",
        ).unwrap();
    }

    fn backup_files(&self) -> Vec<PathBuf> {
        fs::read_dir(self.backups())
            .unwrap()
            .map(|file| file.unwrap().path())
            .collect()
    }

    fn restore(&self, backup: &Path) -> Result<PathBuf, StoreError> {
        restore(
            self.platform.paths.as_ref(),
            self.platform.lifetime.as_ref(),
            backup,
            Duration::from_millis(50),
        )
    }
}

fn read(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

fn version(path: &Path) -> i64 {
    read(path)
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

fn counts(path: &Path) -> [i64; 6] {
    let connection = read(path);
    TABLES.map(|table| {
        connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    })
}

fn open_failure(fixture: &Fixture, expected: StoreState) -> (Option<String>, StoreError) {
    match fixture.open() {
        Err(StoreError::Open { status, cause, .. }) => {
            assert_eq!(status.state, expected);
            (status.last_backup, *cause)
        }
        _ => panic!("store should refuse to open with {expected:?}"),
    }
}

fn copy_sqlite_files(from: &Path, to: &Path) {
    for name in FILES {
        let from = from.join(name);
        if from.exists() {
            fs::copy(from, to.join(name)).unwrap();
        }
    }
}

#[test]
fn opens_a_strict_wal_store_under_platform_state() {
    let fixture = Fixture::new();
    let (_guard, store) = fixture.open().unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.state, StoreState::Ok);
    assert_eq!(status.schema_version, Some(EXPECTED_SCHEMA_VERSION));
    assert_eq!(Path::new(&status.path), fixture.db());
    assert_eq!(status.last_backup, None);
    assert!(!status.last_backup_missing);
    assert!(store.unconfirmed_backups().unwrap().is_empty());
    let connection = read(&fixture.db());
    assert_eq!(
        connection
            .pragma_query_value(None, "application_id", |row| row.get::<_, i64>(0))
            .unwrap(),
        1_094_993_201
    );
    assert_eq!(
        connection
            .pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    let strict: i64 = connection
        .query_row(
            "SELECT count(*) FROM pragma_table_list WHERE schema = 'main' AND strict = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        strict,
        TABLES.len() as i64
            + 1
            + 9
            + 4
            + 1
            + 1
            + 1
            + 2
            + 15
            + 2
            + 2
            + 2
            + 5
            + 2
            + 3
            + 2
            + 4
            + 7
            + 1
            + 1
            + 1 // Project Claude copy approvals
            + 1 // Person stop holds
            + 1 // Refused agent starts
            + 1 // Codex reset attempts
            + 3 // Default and project limit policies, threshold stops
            + 1 // Automatic gate continuations
            + 1 // Codex task starts
            + 3 // Account spending terms, holds and charges
    );
    assert_eq!(store.installation_id().get_version_num(), 7);
    assert_eq!(counts(&fixture.db()), [0; 6]);
}

#[test]
fn interrupted_first_transaction_is_reinitialized() {
    let fixture = Fixture::new();
    let image = fixture.root.path().join("uncommitted");
    fs::create_dir(&image).unwrap();
    // Exit without closing SQLite, as if the writer process was cut off.
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "write_interrupted_first_transaction_image",
        ])
        .env("ADE_TEST_UNCOMMITTED_DB", &image)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    copy_sqlite_files(&image, fixture.state());
    // The WAL length also proves that the exact child test ran and wrote the image.
    assert!(fixture.state().join(FILES[1]).metadata().unwrap().len() > 32);
    {
        let (_guard, store) = fixture.open().unwrap();
        assert_eq!(
            store.status().unwrap().schema_version,
            Some(EXPECTED_SCHEMA_VERSION)
        );
        assert_eq!(counts(&fixture.db()), [0; 6]);
        let has_interrupted: bool = read(&fixture.db())
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'interrupted')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!has_interrupted);
    }
}

#[test]
#[ignore = "run by the interrupted first transaction case"]
fn write_interrupted_first_transaction_image() {
    let image = PathBuf::from(
        std::env::var_os("ADE_TEST_UNCOMMITTED_DB").expect("interrupted database directory"),
    );
    let writer = Connection::open(image.join(FILES[0])).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL;
         PRAGMA cache_size = 5;
         BEGIN IMMEDIATE;
         PRAGMA application_id = 1094993201;
         CREATE TABLE interrupted (bytes BLOB) STRICT;
         INSERT INTO interrupted VALUES (zeroblob(100000));
         PRAGMA user_version = 1;",
        )
        .unwrap();
    std::process::exit(0);
}

#[test]
fn foreign_newer_and_orphaned_files_are_preserved() {
    for (id, expected) in [
        (9, StoreState::Foreign),
        (1_094_993_201, StoreState::StoreTooNew),
    ] {
        let fixture = Fixture::new();
        let connection = Connection::open(fixture.db()).unwrap();
        connection
            .pragma_update(None, "application_id", id)
            .unwrap();
        connection
            .pragma_update(None, "user_version", EXPECTED_SCHEMA_VERSION as i64 + 1)
            .unwrap();
        connection
            .execute_batch(
                "CREATE TABLE retained (value TEXT); INSERT INTO retained VALUES ('kept');",
            )
            .unwrap();
        drop(connection);
        let before = fs::read(fixture.db()).unwrap();
        open_failure(&fixture, expected);
        assert_eq!(fs::read(fixture.db()).unwrap(), before);
        assert!(!fixture.backups().exists());
    }

    let fixture = Fixture::new();
    let orphan = fixture.state().join(FILES[1]);
    fs::write(&orphan, b"orphaned WAL").unwrap();
    open_failure(&fixture, StoreState::Unavailable);
    assert_eq!(fs::read(orphan).unwrap(), b"orphaned WAL");
    assert!(!fixture.db().exists());
}

#[test]
fn migration_records_a_verified_snapshot_before_upgrading() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    let original = counts(&fixture.db());
    let (guard, mut store) = fixture.open().unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.schema_version, Some(EXPECTED_SCHEMA_VERSION));
    assert!(!status.last_backup_missing);
    let backup = PathBuf::from(status.last_backup.unwrap());
    assert_eq!(backup.parent(), Some(fixture.backups().as_path()));
    assert_eq!(version(&backup), LAST_BACKUP_VERSION);
    let first_backup = fixture
        .backup_files()
        .into_iter()
        .find(|path| version(path) == 1)
        .unwrap();
    assert_eq!(counts(&first_backup), original);
    assert_eq!(counts(&fixture.db()), [1, 1, 1, 1, 1, LAST_BACKUP_VERSION]);
    let backup_row: (String, i64, i64) = read(&fixture.db())
        .query_row(
            "SELECT path, from_version, to_version FROM backups WHERE from_version = ?1",
            [LAST_BACKUP_VERSION],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        backup_row,
        (
            backup.file_name().unwrap().to_str().unwrap().to_owned(),
            LAST_BACKUP_VERSION,
            EXPECTED_SCHEMA_VERSION as i64
        )
    );
    let migrated = store.project("p").unwrap().unwrap();
    assert_eq!(migrated.name, "Example");
    assert_eq!(migrated.origin, ProjectOrigin::Local);
    // A project from before the upgrade keeps the history it had (core-ipc 24.2),
    // and a value saved after it survives a reopen.
    assert_eq!(store.terminal_history("p").unwrap(), Some(1_000));
    store
        .apply(&[Change::SetTerminalHistory {
            project: "p",
            lines: 2_500,
        }])
        .unwrap();
    let id = store.installation_id();
    assert_eq!(id.get_version_num(), 7);
    fs::remove_file(&backup).unwrap();
    assert!(store.status().unwrap().last_backup_missing);
    drop(store);
    drop(guard);
    let (_guard, reopened) = fixture.open().unwrap();
    assert_eq!(reopened.installation_id(), id);
    assert_eq!(reopened.project("p").unwrap(), Some(migrated));
    assert_eq!(reopened.terminal_history("p").unwrap(), Some(2_500));
}

#[test]
fn migration_installs_missing_tables_without_replacing_existing_rows() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    Connection::open(fixture.db())
        .unwrap()
        .execute_batch(
            "DROP TABLE generations; DROP TABLE terminals; DROP TABLE worktrees;
         DROP TABLE operations; DROP TABLE backups; PRAGMA user_version = 0;",
        )
        .unwrap();
    let (_guard, store) = fixture.open().unwrap();
    assert_eq!(store.project("p").unwrap().unwrap().name, "Example");
    assert_eq!(
        counts(&fixture.db()),
        [1, 0, 0, 0, 0, EXPECTED_SCHEMA_VERSION as i64]
    );
    let backup = fixture
        .backup_files()
        .into_iter()
        .find(|path| version(path) == 0)
        .unwrap();
    let existing_tables: i64 = read(&backup)
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(existing_tables, 1);
}

#[test]
fn upgrading_account_settings_preserves_existing_metered_preferences() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    let connection = Connection::open(fixture.db()).unwrap();
    for schema in [
        include_str!("../src/store/schema-v2.sql"),
        include_str!("../src/store/schema-v3.sql"),
        include_str!("../src/store/schema-v4.sql"),
        include_str!("../src/store/schema-v5.sql"),
    ] {
        connection.execute_batch(schema).unwrap();
    }
    connection
        .execute_batch(
            "INSERT INTO installation VALUES (1, '018f5bd2-9f81-7000-8000-000000000001');
         INSERT INTO accounts (id, client, label, kind, home_path, home_canonical, home_file_id,
          home_location, home_origin, projection, sign_in, created_at, updated_at)
         VALUES ('a', 'codex', 'Metered', 'api_key', '/account', '/account', '1:9',
                 'ade', 'created', 'none', '{}', 1, 1);
         INSERT INTO project_account_settings VALUES ('p', 0);
         INSERT INTO project_accounts VALUES ('p', 'a', 0,
           '{\"amount_minor\":1250,\"currency\":\"USD\",\"period\":\"month\"}');
         INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
         VALUES ('r', 'p', 'worker', 'Worker', 'codex', 'never_started', 1, 1);
         INSERT INTO role_accounts VALUES ('r', 'codex', 'a');
         PRAGMA user_version = 5;",
        )
        .unwrap();
    drop(connection);

    let (_guard, store) = fixture.open().unwrap();
    assert_eq!(
        store.status().unwrap().schema_version,
        Some(EXPECTED_SCHEMA_VERSION)
    );
    let connection = read(&fixture.db());
    let saved: (String, Option<i64>, Option<i64>, i64) = connection
        .query_row(
            "SELECT a.kind, a.limit_ceiling_percent, s.limit_share_percent,
                json_extract(p.spend_cap, '$.amount_minor')
         FROM project_accounts p JOIN project_account_settings s USING (project_id)
         JOIN accounts a ON a.id = p.account_id WHERE p.project_id = 'p'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(saved, ("api_key".to_owned(), None, None, 1250));
    let saved_account_id: String = connection
        .query_row(
            "SELECT account_id FROM role_accounts WHERE role_id = 'r' AND client = 'codex'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved_account_id, "a");
}

#[test]
fn failed_publication_never_changes_the_old_database() {
    let fault_cases = [
        PathsFaults {
            sync_file: Durability::Fails,
            ..PathsFaults::default()
        },
        PathsFaults {
            sync_file: Durability::Unsupported,
            ..PathsFaults::default()
        },
        PathsFaults {
            rename: Durability::Unsupported,
            ..PathsFaults::default()
        },
        PathsFaults {
            rename: Durability::Fails,
            sync_dir: Durability::Fails,
            ..PathsFaults::default()
        },
    ];
    for (case, faults) in fault_cases.into_iter().enumerate() {
        let fixture = Fixture::new();
        fixture.seed_older_store();
        let before = fs::read(fixture.db()).unwrap();
        fixture
            .faults
            .set_faults(|settings| settings.paths = faults);
        let (last_backup, cause) = open_failure(&fixture, StoreState::MigrationFailed);
        assert_eq!(fs::read(fixture.db()).unwrap(), before, "case {case}");
        let files = fixture.backup_files();
        if case == 3 {
            assert!(matches!(
                cause,
                StoreError::Platform(PlatformError::NotDurable { .. })
            ));
            assert_eq!(files, vec![PathBuf::from(last_backup.unwrap())]);
            assert_eq!(version(&files[0]), 1);
        } else {
            assert!(last_backup.is_none());
            assert!(files.is_empty(), "case {case}");
        }
        fixture
            .faults
            .set_faults(|settings| settings.paths = PathsFaults::default());
        let (_guard, store) = fixture.open().unwrap();
        let status = store.status().unwrap();
        assert_eq!(status.schema_version, Some(EXPECTED_SCHEMA_VERSION));
        assert!(!files.contains(&PathBuf::from(status.last_backup.unwrap())));
    }
}

#[test]
fn recovered_unconfirmed_backup_is_reported_and_does_not_stand_in_for_new_backup() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    fs::create_dir(fixture.backups()).unwrap();
    let old = fixture
        .backups()
        .join("ade-v1-20200101T000000.000000000Z.sqlite3");
    let temporary =
        old.with_file_name("ade-v1-20200101T000000.000000000Z.sqlite3.tmp-aabbccddeeff0000");
    fs::copy(fixture.db(), &temporary).unwrap();
    Connection::open(&temporary)
        .unwrap()
        .pragma_update(None, "user_version", 1)
        .unwrap();
    fixture.faults.set_faults(|settings| {
        settings.paths.not_durable_onto.push(old.clone());
        settings.paths.sync_dir = Durability::Fails;
    });

    let (_guard, store) = fixture.open().unwrap();
    assert_eq!(
        store.unconfirmed_backups().unwrap(),
        std::slice::from_ref(&old)
    );
    let actual = PathBuf::from(store.status().unwrap().last_backup.unwrap());
    assert_ne!(actual, old);
    assert_eq!(version(&old), 1);
    assert_eq!(version(&actual), LAST_BACKUP_VERSION);
}

#[test]
fn corrupt_source_page_prevents_backup_publication() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    let connection = read(&fixture.db());
    let page: u64 = connection
        .query_row(
            "SELECT rootpage FROM sqlite_schema WHERE name = 'generations'",
            [],
            |row| row.get::<_, u32>(0),
        )
        .unwrap()
        .into();
    let page_size: u64 = connection
        .pragma_query_value(None, "page_size", |row| row.get::<_, u32>(0))
        .unwrap()
        .into();
    drop(connection);
    assert!(page > 1);
    // Leave the schema catalog readable and invalidate a data page that
    // VACUUM INTO must copy.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(fixture.db())
        .unwrap();
    file.seek(SeekFrom::Start((page - 1) * page_size)).unwrap();
    file.write_all(&[0]).unwrap();
    drop(file);

    let (last, cause) = open_failure(&fixture, StoreState::MigrationFailed);
    assert!(
        matches!(
            cause,
            StoreError::Platform(PlatformError::Backup { step: "write", .. })
        ),
        "{cause:?}"
    );
    assert!(last.is_none());
    assert!(fixture.backup_files().is_empty());
    assert_eq!(version(&fixture.db()), 1);
}

#[test]
fn migration_foreign_key_failure_keeps_the_backup_and_old_schema() {
    let broken = Fixture::new();
    broken.seed_older_store();
    Connection::open(broken.db())
        .unwrap()
        .execute_batch("PRAGMA foreign_keys = OFF; UPDATE worktrees SET project_id = 'absent';")
        .unwrap();
    let (last, cause) = open_failure(&broken, StoreState::MigrationFailed);
    assert!(matches!(
        cause,
        StoreError::InvalidData("migration failed the foreign key check")
    ));
    assert_eq!(version(Path::new(&last.unwrap())), 1);
    assert_eq!(version(&broken.db()), 1);
    assert_eq!(counts(&broken.db()), [1, 1, 1, 1, 1, 0]);
}

/// The backup a run made before leaving `version_before`: a file of that version that is not one
/// of the snapshots the test planted. The planted ones are told apart by path, never by a piece
/// of their name: a real name ends in nanoseconds, and any digits can appear there (ADE-130).
fn backup_made_this_run(
    files: &[PathBuf],
    planted: &[PathBuf],
    version_before: i64,
) -> Option<PathBuf> {
    let prefix = format!("ade-v{version_before}-");
    files
        .iter()
        .find(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            name.starts_with(&prefix) && !planted.contains(path)
        })
        .cloned()
}

#[test]
fn a_backup_made_this_run_is_found_whatever_digits_its_nanoseconds_hold() {
    // ADE-130: the lookup used to skip any name that contained "9999", meant for the planted
    // year 9999, so a run whose clock read like ...T204235.299991234Z found no backup of its own.
    let directory = PathBuf::from("backups");
    let planted = (1..=6)
        .map(|day| directory.join(format!("ade-v1-999901{day:02}T000000.000000000Z.sqlite3")))
        .collect::<Vec<_>>();
    let made = directory.join("ade-v1-20261211T204235.299991234Z.sqlite3");
    let mut files = planted.clone();
    files.push(made.clone());
    assert_eq!(backup_made_this_run(&files, &planted, 1), Some(made));
    // The planted snapshots alone are never taken for a backup of the run.
    assert_eq!(backup_made_this_run(&planted, &planted, 1), None);
    // A longer version number is not a prefix match: v10 is not v1.
    let other = directory.join("ade-v10-20261211T204235.000000000Z.sqlite3");
    assert_eq!(backup_made_this_run(&[other], &planted, 1), None);
}

#[test]
fn retention_keeps_the_five_newest_and_all_backups_made_this_run() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    fs::create_dir(fixture.backups()).unwrap();
    // Future-dated snapshots emulate a clock correction without a clock hook.
    let snapshots = (1..=6)
        .map(|day| {
            let path = fixture
                .backups()
                .join(format!("ade-v1-999901{day:02}T000000.000000000Z.sqlite3"));
            fs::copy(fixture.db(), &path).unwrap();
            path
        })
        .collect::<Vec<_>>();
    let unrelated = fixture.backups().join("other.sqlite3");
    fs::write(&unrelated, b"keep").unwrap();
    let mut expected = snapshots[1..].to_vec();
    let (_guard, _store) = fixture.open().unwrap();
    for version_before in 1..=LAST_BACKUP_VERSION {
        let backup = backup_made_this_run(&fixture.backup_files(), &snapshots, version_before)
            .unwrap_or_else(|| panic!("no backup made this run from version {version_before}"));
        assert_eq!(version(&backup), version_before);
        expected.push(backup);
    }
    expected.push(unrelated);
    expected.sort();
    let mut actual = fixture.backup_files();
    actual.sort();
    assert_eq!(actual, expected);
}

#[test]
fn restore_archives_the_committed_wal_and_migrates_the_restored_snapshot() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    let original_counts = counts(&fixture.db());
    let backup = {
        let (_guard, _store) = fixture.open().unwrap();
        fixture
            .backup_files()
            .into_iter()
            .find(|path| version(path) == 1)
            .unwrap()
    };
    let image = fixture.root.path().join("old-core");
    fs::create_dir(&image).unwrap();
    fs::copy(fixture.db(), image.join(FILES[0])).unwrap();
    let writer = Connection::open(image.join(FILES[0])).unwrap();
    writer.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; UPDATE projects SET name = 'WAL only';",
    ).unwrap();
    copy_sqlite_files(&image, fixture.state());
    let archive = fixture.restore(&backup).unwrap();
    for name in FILES {
        assert_eq!(
            fs::read(archive.join(name)).unwrap(),
            fs::read(image.join(name)).unwrap()
        );
    }
    assert!(!fixture.state().join(FILES[1]).exists());
    assert!(!fixture.state().join(FILES[2]).exists());
    assert_eq!(version(&fixture.db()), 1);
    assert_eq!(counts(&fixture.db()), original_counts);

    let (_guard, store) = fixture.open().unwrap();
    assert_eq!(
        store.status().unwrap().schema_version,
        Some(EXPECTED_SCHEMA_VERSION)
    );
    let mut migrated_counts = original_counts;
    migrated_counts[5] += LAST_BACKUP_VERSION;
    assert_eq!(counts(&fixture.db()), migrated_counts);
    assert_eq!(store.project("p").unwrap().unwrap().name, "Example");
    let archived_name: String = read(&archive.join(FILES[0]))
        .query_row("SELECT name FROM projects WHERE id = 'p'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(archived_name, "WAL only");
}

#[test]
fn interrupted_restore_fences_startup_and_can_resume() {
    let fixture = Fixture::new();
    fixture.seed_older_store();
    let backup = {
        let (_guard, _store) = fixture.open().unwrap();
        fixture
            .backup_files()
            .into_iter()
            .find(|path| version(path) == 1)
            .unwrap()
    };
    let old = fs::read(fixture.db()).unwrap();
    fixture.faults.set_faults(|settings| {
        settings
            .paths
            .not_durable_onto
            .push(fixture.state().join(".restore-pending"));
    });
    assert!(matches!(
        fixture.restore(&backup),
        Err(StoreError::Platform(PlatformError::NotDurable { .. }))
    ));
    assert_eq!(fs::read(fixture.db()).unwrap(), old);
    open_failure(&fixture, StoreState::Unavailable);
    let journal: serde_json::Value =
        serde_json::from_reader(fs::File::open(fixture.state().join(".restore-pending")).unwrap())
            .unwrap();
    let staged = fixture
        .state()
        .join(journal["archive"].as_str().unwrap())
        .join("replacement.sqlite3");
    fs::write(&staged, b"corrupt staging copy").unwrap();
    assert!(matches!(
        fixture.restore(&backup),
        Err(StoreError::InvalidData(
            "staged restore backup failed verification"
        ))
    ));
    assert_eq!(fs::read(fixture.db()).unwrap(), old);
    fs::copy(&backup, &staged).unwrap();
    fixture
        .faults
        .set_faults(|settings| settings.paths.sync_file = Durability::Fails);
    assert!(matches!(
        fixture.restore(&backup),
        Err(StoreError::Platform(PlatformError::Io { .. }))
    ));
    open_failure(&fixture, StoreState::Unavailable);

    fixture
        .faults
        .set_faults(|settings| settings.paths = PathsFaults::default());
    let archive = fixture.restore(&backup).unwrap();
    assert_eq!(fs::read(archive.join(FILES[0])).unwrap(), old);
    assert_eq!(version(&fixture.db()), 1);
    assert_eq!(
        fixture.open().unwrap().1.status().unwrap().schema_version,
        Some(EXPECTED_SCHEMA_VERSION)
    );
}
