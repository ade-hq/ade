//! Opening, migration, and backup retention (core IPC §6).

use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use ade_platform::{
    InstanceGuard, Paths, PlatformError, Verdict, publish_backup, sqlite_nofollow_path,
};
use chrono::{NaiveDateTime, Utc};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::wire::common::{StoreInfo, StoreState};

use super::{Store, StoreError, restoration};

pub(super) const APPLICATION_ID: i64 = 1_094_993_201;
// The consent step follows the other assigned migrations when joined.
const BEFORE_CLAUDE_COPY_CONSENT: u64 = 42;
const BEFORE_PERSON_STOP: u64 = BEFORE_CLAUDE_COPY_CONSENT + 1;
const BEFORE_REFUSED_STARTS: u64 = BEFORE_PERSON_STOP + 1;
const BEFORE_CODEX_RESET_ATTEMPTS: u64 = BEFORE_REFUSED_STARTS + 1;
const BEFORE_LIMIT_POLICY: u64 = BEFORE_CODEX_RESET_ATTEMPTS + 1;
const BEFORE_GATE_CONTINUATIONS: u64 = BEFORE_LIMIT_POLICY + 1;
const BEFORE_PROJECT_MEMORY: u64 = BEFORE_GATE_CONTINUATIONS + 1;
const BEFORE_CODEX_TASK_STARTS: u64 = BEFORE_PROJECT_MEMORY + 1;
const BEFORE_REVIEW_PARTS: u64 = BEFORE_CODEX_TASK_STARTS + 1;
const BEFORE_ACCOUNT_KEYS: u64 = BEFORE_REVIEW_PARTS + 1;
const BEFORE_KEY_SPENDING: u64 = BEFORE_ACCOUNT_KEYS + 1;
const BEFORE_SESSION_END_PROOF: u64 = BEFORE_KEY_SPENDING + 1;
pub(super) const SCHEMA_VERSION: u64 = BEFORE_SESSION_END_PROOF + 1;
const SCHEMA_V1: &str = include_str!("schema.sql");
pub(super) const DATABASE: &str = "ade.sqlite3";
pub(super) const DATABASE_FILES: [&str; 3] = [DATABASE, "ade.sqlite3-wal", "ade.sqlite3-shm"];
const BACKUPS: &str = "backups";
const BACKUPS_TO_KEEP: usize = 5;
/// The latest update may have needed a second start to finish, and its first copy then belongs to
/// the start before.
const UPDATES_TO_KEEP: usize = 2;
const BACKUP_BYTES_TO_KEEP: u64 = 1 << 30;
const BACKUP_TIME: &str = "%Y%m%dT%H%M%S%.9fZ";

impl Store {
    /// Inspect, initialize or migrate, then open the platform's state store
    /// under the instance guard (§1.7, §6.1, §6.2, §6.4).
    pub fn open(paths: &dyn Paths, _guard: &InstanceGuard) -> Result<Self, StoreError> {
        let state_dir = &paths.dirs().state;
        let path = state_dir.join(DATABASE);
        let mut status = StoreInfo {
            state: StoreState::Unavailable,
            schema_version: None,
            path: path.to_string_lossy().into_owned(),
            last_backup: None,
            last_backup_missing: false,
        };
        let mut unconfirmed_backups = Vec::new();
        let slow = super::slow::Clock::default();
        let (connection, installation_id, lock_wait) = open(
            paths,
            state_dir,
            &path,
            &mut status,
            &mut unconfirmed_backups,
        )
        .and_then(|mut connection| {
            let installation_id = read_installation_id(&connection)?;
            connection.execute_batch(super::tasks::MAIL_WATCH)?;
            super::owner_pages::clean_media(paths, &connection)?;
            super::control::prune_expired_sessions(&connection, crate::supervisor::now())?;
            // The store is open and ready: from here a writer of the core waits.
            let lock_wait = wait_for_locks(&mut connection, WRITE_LOCK_WAIT)?;
            slow.watch(&mut connection)?;
            Ok((connection, installation_id, lock_wait))
        })
        .map_err(|cause| StoreError::Open {
            status: Box::new(status),
            cause: Box::new(cause),
            unconfirmed_backups: unconfirmed_backups.clone(),
        })?;
        #[cfg(not(test))]
        let _ = lock_wait;
        #[cfg(feature = "write-census")]
        let connection = super::census::install(connection);
        Ok(Self {
            connection,
            slow,
            installation_id,
            path,
            unconfirmed_backups,
            fence: None,
            pending_cursors: Default::default(),
            profile_paths: None,
            usage_sink: None,
            account_reading_fresh_ms: crate::accounts::extra_usage::DEFAULT_FRESH_MS,
            codex_payers: Default::default(),
            #[cfg(test)]
            lock_wait,
            _instance: None,
        })
    }

    /// Stable identity of this store across core instances and schema upgrades.
    pub fn installation_id(&self) -> Uuid {
        self.installation_id
    }

    /// Current schema version and newest recorded backup status (§6.4).
    pub fn status(&self) -> Result<StoreInfo, StoreError> {
        let backups = self.path.with_file_name(BACKUPS);
        let last_backup = latest_backup(&self.connection, &backups)?;
        let last_backup_missing = match &last_backup {
            Some(path) => !file_exists(path)?,
            None => false,
        };
        Ok(StoreInfo {
            state: StoreState::Ok,
            schema_version: Some(SCHEMA_VERSION),
            path: self.path.to_string_lossy().into_owned(),
            last_backup: last_backup.map(|path| path.to_string_lossy().into_owned()),
            last_backup_missing,
        })
    }

    /// Older backups whose publication was recovered but whose directory
    /// entry could not be confirmed durable during this open (§6.4).
    pub fn unconfirmed_backups(&self) -> Result<&[PathBuf], StoreError> {
        Ok(&self.unconfirmed_backups)
    }

    /// For cases: how long the handler that the open installed waits for a lock. SQLite itself
    /// knows only its own timeout.
    #[cfg(test)]
    pub(crate) fn busy_timeout_ms(&self) -> i64 {
        i64::try_from(self.lock_wait.as_millis()).expect("the busy timeout")
    }

    /// For cases, in the place of the timeout: when SQLite asks whether a statement of the calling
    /// thread waits for a lock, `held` is closed, which ends its write, and the statement is tried
    /// again. The channel says that SQLite asked.
    #[cfg(test)]
    pub(crate) fn let_go_when_asked(&mut self, held: Connection) -> std::sync::mpsc::Receiver<()> {
        let (asked, told) = std::sync::mpsc::channel();
        let caller = std::thread::current().id();
        let mut held = Some(held);
        self.connection
            .busy_handler(Some(move |_| {
                if std::thread::current().id() != caller {
                    return false;
                }
                let _ = asked.send(());
                held.take().map(drop).is_some()
            }))
            .expect("a busy handler");
        told
    }
}

fn open(
    paths: &dyn Paths,
    state_dir: &Path,
    path: &Path,
    status: &mut StoreInfo,
    unconfirmed: &mut Vec<PathBuf>,
) -> Result<Connection, StoreError> {
    paths.ensure_private_dir(state_dir)?;
    restoration::repair_state_modes(paths, state_dir)?;
    if restoration::restore_pending(state_dir)? {
        return Err(StoreError::InvalidData(
            "an offline restore must finish before opening the store",
        ));
    }

    let version = match inspect(path) {
        Ok(None) => {
            // An orphaned WAL may contain committed data. Leave all files in
            // place if the main file was removed independently.
            for name in &DATABASE_FILES[1..] {
                if file_exists(&state_dir.join(name))? {
                    return Err(StoreError::InvalidData(
                        "SQLite sidecar exists without the store file",
                    ));
                }
            }
            None
        }
        Ok(Some((0, 0, false))) => {
            // The read-only inspection saw no committed schema or version.
            // Remove the main file last, so cleanup can be retried safely.
            for name in DATABASE_FILES
                .iter()
                .cycle()
                .skip(1)
                .take(DATABASE_FILES.len())
            {
                remove_if_exists(&state_dir.join(name))?;
            }
            None
        }
        Ok(Some((APPLICATION_ID, version, _))) if version > SCHEMA_VERSION => {
            status.state = StoreState::StoreTooNew;
            status.schema_version = Some(version);
            return Err(StoreError::InvalidData(
                "the store schema requires a newer adehq core",
            ));
        }
        Ok(Some((APPLICATION_ID, version, _))) => Some(version),
        Ok(Some(_))
        | Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: ErrorCode::NotADatabase,
                ..
            },
            _,
        ))) => {
            status.state = StoreState::Foreign;
            return Err(StoreError::InvalidData(
                "the database does not belong to ADE",
            ));
        }
        Err(error) => return Err(held(status, error)),
    };
    status.schema_version = version;

    let backups = state_dir.join(BACKUPS);
    paths.ensure_private_dir(&backups)?;
    for entry in fs::read_dir(&backups)? {
        let path = entry?.path();
        if backup_version(&path).is_some() {
            restoration::repair_file_mode(paths, &path);
        }
    }
    let mut kept = Vec::new();
    let mut connection = match version {
        None => initialize(paths, path)?,
        Some(SCHEMA_VERSION) => {
            let (connection, recorded) = open_free(path)
                .and_then(|connection| {
                    enable_wal(&connection)?;
                    let recorded = recorded_backups(&connection, &backups)?;
                    Ok((connection, recorded))
                })
                .map_err(|error| held(status, error))?;
            // The core starts again on the version of the last update, so older updates let go.
            kept = update_starts(&recorded)?;
            connection
        }
        Some(version) => {
            let mut connection = open_free(path).map_err(|error| held(status, error))?;
            // From the first copy on a lock ends this open. Repeated, it would find the version of a
            // finished update and let go of copies that stay until the core starts again.
            let steps = version..SCHEMA_VERSION;
            let updated = update(paths, &mut connection, &backups, steps, status, unconfirmed);
            // Until the core starts on the new version, every copy a finished step recorded stays.
            let recorded = recorded_backups(&connection, &backups);
            if let Err(error) = updated {
                // Keep the migration error if pruning also fails.
                if let Ok(recorded) = recorded {
                    kept.extend(recorded.into_iter().map(|(_, path)| path));
                    kept.extend(status.last_backup.as_ref().map(PathBuf::from));
                    kept.extend_from_slice(unconfirmed);
                    let _ = prune_backups(&backups, &kept, BACKUP_BYTES_TO_KEEP);
                }
                return Err(error);
            }
            kept.extend(recorded?.into_iter().map(|(_, path)| path));
            connection
        }
    };
    status.state = StoreState::Unavailable;
    let restored = state_dir.join(restoration::SPENDING_RESTORED);
    if file_exists(&restored)? {
        let at = restoration::spending_restored_at(&restored)?;
        super::spending::disable_after_restore(&mut connection, at)
            .map_err(|error| held(status, error))?;
        fs::remove_file(restored)?;
        paths.sync_dir(state_dir)?;
    }
    let last_backup = latest_backup(&connection, &backups).map_err(|error| match version {
        // A retry can safely finish opening a store already marked restored.
        Some(SCHEMA_VERSION) => held(status, error),
        _ => error,
    })?;
    kept.extend(last_backup.clone());
    kept.extend_from_slice(unconfirmed);
    prune_backups(&backups, &kept, BACKUP_BYTES_TO_KEEP)?;
    if let Some(last_backup) = last_backup {
        status.last_backup_missing = !file_exists(&last_backup)?;
        status.last_backup = Some(last_backup.to_string_lossy().into_owned());
    }
    Ok(connection)
}

/// Marks a store that another connection holds. Only for steps before this open's first change of
/// the store and its backups: the supervisor repeats the whole open on this state (§6.2).
fn held(status: &mut StoreInfo, error: StoreError) -> StoreError {
    if error.busy() {
        status.state = StoreState::Locked;
    }
    error
}

/// Opens an existing store for writing once no other connection writes to it.
fn open_free(path: &Path) -> Result<Connection, StoreError> {
    let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    configure_connection(&connection)?;
    try_write_lock(&connection)?;
    Ok(connection)
}

/// Take the write lock and let it go, so that another writer is found before a backup, a
/// migration or any other write of this open. Every other refusal is left to the step it stops.
fn try_write_lock(connection: &Connection) -> Result<(), StoreError> {
    match connection
        .execute_batch("BEGIN IMMEDIATE; ROLLBACK;")
        .map_err(StoreError::from)
    {
        Err(error) if error.busy() => Err(error),
        _ => Ok(()),
    }
}

/// Takes the store through `steps`, each with its own copy and transaction. The rows of one run
/// share its start time in `created_at`, which tells a later start where the update began (§6.4).
fn update(
    paths: &dyn Paths,
    connection: &mut Connection,
    backups: &Path,
    steps: Range<u64>,
    status: &mut StoreInfo,
    unconfirmed: &mut Vec<PathBuf>,
) -> Result<(), StoreError> {
    let started_at = Utc::now().timestamp_millis();
    for version in steps {
        status.state = StoreState::MigrationFailed;
        migrate(
            paths,
            connection,
            backups,
            (version, started_at),
            status,
            unconfirmed,
        )?;
        status.schema_version = Some(version + 1);
    }
    Ok(())
}

fn inspect(path: &Path) -> Result<Option<(i64, u64, bool)>, StoreError> {
    if !file_exists(path)? {
        return Ok(None);
    }
    let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let application_id = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let has_schema =
        connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |row| {
            row.get(0)
        })?;
    let version =
        u64::try_from(version).map_err(|_| StoreError::InvalidData("negative schema version"))?;
    Ok(Some((application_id, version, has_schema)))
}

/// How long the open store waits for another connection's write lock, on Linux, macOS and Windows.
/// Without a wait, a program that holds the lock for a moment costs an agent's hook report, which
/// nobody sends again. The wait stays short because the core holds its store mutex through it.
/// SQLite does not wait in a transaction that has read before it writes.
const WRITE_LOCK_WAIT: Duration = Duration::from_millis(250);

/// The sleeps between two tries for a lock, those of SQLite's own busy timeout: a lock that is held
/// for a moment costs little more than that moment.
const LOCK_SLEEPS_MS: [u64; 11] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50];

/// From here on a statement that meets another connection's lock waits for it, `limit` at the most.
/// SQLite's own timeout adds up the sleeps it asks for: where each of them ends late, as on a busy
/// Mac, its 250 ms took up to 1.6 s. Returns the limit it has installed.
fn wait_for_locks(connection: &mut Connection, limit: Duration) -> Result<Duration, StoreError> {
    connection.busy_handler(Some(lock_waiter(limit, Instant::now, thread::sleep)))?;
    Ok(limit)
}

/// Answers SQLite's question whether a statement tries for the lock again. The count is 0 at the
/// first question of each wait, also after a statement that ended while it waited.
fn lock_waiter(
    limit: Duration,
    mut now: impl FnMut() -> Instant + Send + 'static,
    mut sleep: impl FnMut(Duration) + Send + 'static,
) -> impl FnMut(i32) -> bool + Send + 'static {
    let mut since = now();
    move |count| {
        if count == 0 {
            since = now();
        }
        let left = limit.saturating_sub(now().saturating_duration_since(since));
        if left.is_zero() {
            return false;
        }
        let step = usize::try_from(count)
            .ok()
            .and_then(|count| LOCK_SLEEPS_MS.get(count));
        sleep(step.map_or(left, |step| Duration::from_millis(*step).min(left)));
        true
    }
}

/// A connection that does not wait for a lock: the supervisor repeats a whole open itself.
pub(super) fn connect(path: &Path, mode: OpenFlags) -> Result<Connection, StoreError> {
    let path = sqlite_nofollow_path(path)?;
    let connection = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    connection.busy_timeout(Duration::ZERO)?;
    Ok(connection)
}

fn configure_connection(connection: &Connection) -> Result<(), StoreError> {
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    Ok(())
}

fn enable_wal(connection: &Connection) -> Result<(), StoreError> {
    let mode: String =
        connection.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    if mode != "wal" {
        return Err(StoreError::InvalidData("SQLite did not enable WAL"));
    }
    Ok(())
}

fn initialize(paths: &dyn Paths, path: &Path) -> Result<Connection, StoreError> {
    // SQLite's Unix VFS uses the database mode to create WAL and SHM.
    paths.create_private_file(path)?;
    let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    configure_connection(&connection)?;
    enable_wal(&connection)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.execute_batch(SCHEMA_V1)?;
    install_v2(&transaction)?;
    install_v3(&transaction)?;
    install_v4(&transaction)?;
    install_v5(&transaction)?;
    install_v6(&transaction)?;
    install_v7(&transaction)?;
    install_v8(&transaction)?;
    install_v9(&transaction)?;
    install_v10(&transaction)?;
    install_v11(&transaction)?;
    install_v12(&transaction)?;
    install_v13(&transaction)?;
    install_v14(&transaction)?;
    install_v15(&transaction)?;
    install_v16(&transaction)?;
    install_v17(&transaction)?;
    install_v18(&transaction)?;
    install_v19(&transaction)?;
    install_v20(&transaction)?;
    install_v21(&transaction)?;
    install_v22(&transaction)?;
    install_v23(&transaction)?;
    install_v24(&transaction)?;
    install_v25(&transaction)?;
    install_v26(&transaction)?;
    install_v27(&transaction)?;
    install_v28(&transaction)?;
    install_v29(&transaction)?;
    install_v30(&transaction)?;
    install_v31(&transaction)?;
    install_v32(&transaction)?;
    install_v33(&transaction)?;
    install_v34(&transaction)?;
    install_v35(&transaction)?;
    install_v36(&transaction)?;
    install_v37(&transaction)?;
    install_v38(&transaction)?;
    install_v39(&transaction)?;
    install_v41(&transaction)?;
    install_v42(&transaction)?;
    install_claude_copy_consent(&transaction)?;
    install_person_stop(&transaction)?;
    install_refused_starts(&transaction)?;
    install_codex_reset_attempts(&transaction)?;
    install_limit_policy(&transaction)?;
    install_gate_continuations(&transaction)?;
    install_project_memory(&transaction)?;
    install_codex_task_starts(&transaction)?;
    install_review_parts(&transaction)?;
    install_account_keys(&transaction)?;
    super::spending::install_key_spending(&transaction)?;
    install_session_end_proof(&transaction)?;
    check_foreign_keys(&transaction)?;
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION as i64)?;
    transaction.commit()?;
    Ok(connection)
}

fn migrate(
    paths: &dyn Paths,
    connection: &mut Connection,
    backups: &Path,
    (version, started_at): (u64, i64),
    status: &mut StoreInfo,
    unconfirmed: &mut Vec<PathBuf>,
) -> Result<(), StoreError> {
    let now = Utc::now();
    let final_path = (0..8)
        .map(|offset| {
            let time = (now + chrono::TimeDelta::nanoseconds(offset)).format(BACKUP_TIME);
            backups.join(format!("ade-v{version}-{time}.sqlite3"))
        })
        .find_map(|path| match file_exists(&path) {
            Ok(false) => Some(Ok(path)),
            Ok(true) => None,
            Err(error) => Some(Err(error)),
        })
        .ok_or(StoreError::InvalidData("no free migration backup name"))??;
    let published = publish_backup(
        paths,
        &final_path,
        &mut |temp| {
            paths
                .create_private_file(temp)
                .map_err(|error| error.to_string())?;
            // VACUUM INTO inherits the connection's no-follow flag.
            let temp = sqlite_nofollow_path(temp).map_err(|error| error.to_string())?;
            let temp = temp.to_str().ok_or("the backup path is not UTF-8")?;
            connection
                .execute("VACUUM INTO ?1", [temp])
                .map_err(|error| error.to_string())?;
            Ok(())
        },
        &mut |candidate| {
            verify_backup(candidate, backup_version(candidate)).map_err(|error| error.to_string())
        },
    );
    match published {
        Ok(published) => unconfirmed.extend(published.unconfirmed),
        Err(error) => {
            if let PlatformError::NotDurable { path, .. } = &error {
                status.last_backup = Some(path.to_string_lossy().into_owned());
            }
            return Err(error.into());
        }
    }

    status.last_backup = Some(final_path.to_string_lossy().into_owned());
    enable_wal(connection)?;
    let rebuild = matches!(version, 3 | 17);
    if rebuild {
        connection.pragma_update(None, "foreign_keys", false)?;
    }
    let result = migrate_transaction(connection, version, &final_path, started_at);
    if rebuild {
        connection.pragma_update(None, "foreign_keys", true)?;
    }
    result
}

fn migrate_transaction(
    connection: &mut Connection,
    version: u64,
    backup: &Path,
    at: i64,
) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match version {
        0 => install_v1(&transaction)?,
        1 => install_v2(&transaction)?,
        2 => install_v3(&transaction)?,
        3 => install_v4(&transaction)?,
        4 => install_v5(&transaction)?,
        5 => install_v6(&transaction)?,
        6 => install_v7(&transaction)?,
        7 => install_v8(&transaction)?,
        8 => install_v9(&transaction)?,
        9 => install_v10(&transaction)?,
        10 => install_v11(&transaction)?,
        11 => install_v12(&transaction)?,
        12 => install_v13(&transaction)?,
        13 => install_v14(&transaction)?,
        14 => install_v15(&transaction)?,
        15 => install_v16(&transaction)?,
        16 => install_v17(&transaction)?,
        17 => install_v18(&transaction)?,
        18 => install_v19(&transaction)?,
        19 => install_v20(&transaction)?,
        20 => install_v21(&transaction)?,
        21 => install_v22(&transaction)?,
        22 => install_v23(&transaction)?,
        23 => install_v24(&transaction)?,
        24 => install_v25(&transaction)?,
        25 => install_v26(&transaction)?,
        26 => install_v27(&transaction)?,
        27 => install_v28(&transaction)?,
        28 => install_v29(&transaction)?,
        29 => install_v30(&transaction)?,
        30 => install_v31(&transaction)?,
        31 => install_v32(&transaction)?,
        32 => install_v33(&transaction)?,
        33 => install_v34(&transaction)?,
        34 => install_v35(&transaction)?,
        35 => install_v36(&transaction)?,
        36 => install_v37(&transaction)?,
        37 => install_v38(&transaction)?,
        38 => install_v39(&transaction)?,
        39 => install_v40(&transaction)?,
        40 => install_v41(&transaction)?,
        41 => install_v42(&transaction)?,
        BEFORE_CLAUDE_COPY_CONSENT => install_claude_copy_consent(&transaction)?,
        BEFORE_PERSON_STOP => install_person_stop(&transaction)?,
        BEFORE_REFUSED_STARTS => install_refused_starts(&transaction)?,
        BEFORE_CODEX_RESET_ATTEMPTS => install_codex_reset_attempts(&transaction)?,
        BEFORE_LIMIT_POLICY => install_limit_policy(&transaction)?,
        BEFORE_GATE_CONTINUATIONS => install_gate_continuations(&transaction)?,
        BEFORE_PROJECT_MEMORY => install_project_memory(&transaction)?,
        BEFORE_CODEX_TASK_STARTS => install_codex_task_starts(&transaction)?,
        BEFORE_REVIEW_PARTS => install_review_parts(&transaction)?,
        BEFORE_ACCOUNT_KEYS => install_account_keys(&transaction)?,
        BEFORE_KEY_SPENDING => super::spending::install_key_spending(&transaction)?,
        BEFORE_SESSION_END_PROOF => install_session_end_proof(&transaction)?,
        _ => {
            return Err(StoreError::InvalidData(
                "no migration for the stored version",
            ));
        }
    }
    transaction.execute(
        "INSERT INTO backups (path, from_version, to_version, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            filename(backup)?,
            i64::try_from(version)
                .map_err(|_| StoreError::InvalidData("invalid stored schema version"))?,
            (version + 1) as i64,
            at
        ],
    )?;
    check_foreign_keys(&transaction)?;
    transaction.pragma_update(None, "user_version", (version + 1) as i64)?;
    transaction.commit()?;
    Ok(())
}

fn check_foreign_keys(connection: &Connection) -> Result<(), StoreError> {
    let mut check = connection.prepare("PRAGMA foreign_key_check")?;
    if check.query([])?.next()?.is_some() {
        return Err(StoreError::InvalidData(
            "migration failed the foreign key check",
        ));
    }
    Ok(())
}

fn install_v1(connection: &Connection) -> Result<(), StoreError> {
    // Version 0 has no released schema. Accept an ADE-marked empty database
    // or a subset of the v1 definitions and preserve the existing rows.
    let additive = SCHEMA_V1
        .replace("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ")
        .replace("CREATE UNIQUE INDEX ", "CREATE UNIQUE INDEX IF NOT EXISTS ")
        .replace("CREATE INDEX ", "CREATE INDEX IF NOT EXISTS ");
    connection.execute_batch(&additive)?;
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(SCHEMA_V1)?;
    let definitions = |connection: &Connection| -> Result<Vec<(String, String)>, StoreError> {
        let mut statement = connection.prepare(
            "SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL
             AND name NOT GLOB 'sqlite_*' ORDER BY name",
        )?;
        Ok(statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    };
    if definitions(connection)? != definitions(&expected)? {
        return Err(StoreError::InvalidData("unsupported version 0 schema"));
    }
    Ok(())
}

fn install_v2(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v2.sql"))?;
    connection.execute(
        "INSERT INTO installation (singleton, id) VALUES (1, ?1)",
        [Uuid::now_v7().to_string()],
    )?;
    Ok(())
}

fn install_v3(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v3.sql"))?;
    Ok(())
}

fn install_v4(connection: &Connection) -> Result<(), StoreError> {
    let populated: bool =
        connection.query_row("SELECT EXISTS (SELECT 1 FROM role_accounts)", [], |row| {
            row.get(0)
        })?;
    if populated {
        return Err(StoreError::InvalidData(
            "schema v3 role_accounts must be empty",
        ));
    }
    connection.execute_batch(include_str!("schema-v4.sql"))?;
    Ok(())
}

fn install_v5(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v5.sql"))?;
    Ok(())
}

fn install_v6(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v6.sql"))?;
    Ok(())
}

fn install_v7(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v7.sql"))?;
    Ok(())
}

fn install_v8(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v8.sql"))?;
    Ok(())
}

fn install_v9(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v9.sql"))?;
    Ok(())
}

fn install_v10(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v10.sql"))?;
    Ok(())
}

fn install_v11(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v11.sql"))?;
    Ok(())
}

fn install_v12(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v12.sql"))?;
    Ok(())
}

fn install_v13(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v13.sql"))?;
    Ok(())
}

fn install_v14(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v14.sql"))?;
    Ok(())
}

fn install_v15(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v15.sql"))?;
    Ok(())
}

fn install_v16(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v16.sql"))?;
    Ok(())
}

fn install_v17(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v17.sql"))?;
    Ok(())
}

fn install_v18(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v18.sql"))?;
    Ok(())
}

fn install_v19(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v19.sql"))?;
    Ok(())
}

fn install_v20(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v20.sql"))?;
    Ok(())
}

fn install_v21(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v21.sql"))?;
    Ok(())
}

fn install_v22(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v22.sql"))?;
    Ok(())
}

fn install_v23(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v23.sql"))?;
    Ok(())
}

fn install_v24(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v24.sql"))?;
    Ok(())
}

fn install_v25(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v25.sql"))?;
    Ok(())
}

fn install_v26(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v26.sql"))?;
    Ok(())
}

fn install_v27(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v27.sql"))?;
    Ok(())
}

fn install_v28(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v28.sql"))?;
    Ok(())
}

fn install_v29(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(
        "ALTER TABLE roles ADD COLUMN sandbox TEXT NOT NULL DEFAULT 'off' CHECK (sandbox IN ('off', 'worktree'));
         ALTER TABLE roles ADD COLUMN sandbox_by TEXT;",
    )?;
    Ok(())
}

fn install_v30(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v30.sql"))?;
    Ok(())
}

/// The introduction of a project's one agent (projects.md 1.2).
fn install_v31(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch("ALTER TABLE roles ADD COLUMN introduction TEXT;")?;
    Ok(())
}

fn install_v32(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v32.sql"))?;
    Ok(())
}

fn install_v33(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v33.sql"))?;
    Ok(())
}

fn install_v34(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v34.sql"))?;
    Ok(())
}

/// What the returns of a task left out (strictness.md 6).
fn install_v35(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch("ALTER TABLE tasks ADD COLUMN not_done TEXT;")?;
    Ok(())
}

fn install_v36(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v36.sql"))?;
    Ok(())
}

fn install_v37(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v37.sql"))?;
    Ok(())
}

fn install_v38(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v38.sql"))?;
    Ok(())
}

fn install_v39(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v39.sql"))?;
    Ok(())
}

fn install_v40(connection: &Connection) -> Result<(), StoreError> {
    crate::role_titles::assign_legacy_titles(connection)?;
    Ok(())
}

fn install_v41(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v41.sql"))?;
    Ok(())
}

fn install_v42(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v42.sql"))?;
    Ok(())
}

fn install_claude_copy_consent(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v43.sql"))?;
    Ok(())
}

fn install_person_stop(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v44.sql"))?;
    Ok(())
}

fn install_refused_starts(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v45.sql"))?;
    Ok(())
}

fn install_codex_reset_attempts(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v46.sql"))?;
    Ok(())
}

fn install_limit_policy(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v47.sql"))?;
    Ok(())
}

fn install_gate_continuations(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v48.sql"))?;
    Ok(())
}

fn install_project_memory(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v49.sql"))?;
    Ok(())
}

fn install_codex_task_starts(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v50.sql"))?;
    Ok(())
}

fn install_review_parts(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v51.sql"))?;
    Ok(())
}

fn install_account_keys(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v52.sql"))?;
    Ok(())
}

fn install_session_end_proof(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-v54.sql"))?;
    Ok(())
}

fn read_installation_id(connection: &Connection) -> Result<Uuid, StoreError> {
    let id: String = connection.query_row(
        "SELECT id FROM installation WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    Uuid::parse_str(&id)
        .ok()
        .filter(|id| id.get_version_num() == 7)
        .ok_or(StoreError::InvalidData("installation id must be a UUIDv7"))
}

pub(super) fn backup_version(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    let name = name
        .split_once(ade_platform::backup::TEMP_INFIX)
        .map_or(name, |(name, _)| name);
    let (version, _) = name
        .strip_prefix("ade-v")?
        .strip_suffix(".sqlite3")?
        .split_once('-')?;
    version.parse().ok()
}

pub(super) fn verify_backup(path: &Path, version: Option<u64>) -> Result<Verdict, StoreError> {
    let Some(version) = version else {
        return Ok(Verdict::Invalid {
            reason: "backup filename has no schema version".into(),
        });
    };
    match check_backup(path, version) {
        Ok(true) => Ok(Verdict::Valid),
        Ok(false)
        | Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt,
                ..
            },
            _,
        ))) => Ok(Verdict::Invalid {
            reason: "backup integrity, application id or schema version differs".into(),
        }),
        Err(error) => Err(error),
    }
}

fn check_backup(path: &Path, version: u64) -> Result<bool, StoreError> {
    let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let id: i64 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let actual_version: i64 =
        connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let mut statement = connection.prepare("PRAGMA integrity_check")?;
    let mut results = statement.query([])?;
    let ok = results
        .next()?
        .is_some_and(|row| row.get_ref(0).is_ok_and(|value| value.as_str() == Ok("ok")));
    Ok(id == APPLICATION_ID
        && u64::try_from(actual_version) == Ok(version)
        && ok
        && results.next()?.is_none())
}

fn latest_backup(connection: &Connection, backups: &Path) -> Result<Option<PathBuf>, StoreError> {
    let name: Option<String> = connection
        .query_row(
            "SELECT path FROM backups ORDER BY created_at DESC, from_version DESC, path DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    name.map(|name| {
        let child = Path::new(&name);
        if filename(child)? != name || backup_version(child).is_none() {
            return Err(StoreError::InvalidData("invalid recorded backup name"));
        }
        Ok(backups.join(child))
    })
    .transpose()
}

/// The recorded copies in the order of their steps, each with the start time of its update.
fn recorded_backups(
    connection: &Connection,
    backups: &Path,
) -> Result<Vec<(i64, PathBuf)>, StoreError> {
    let mut statement =
        connection.prepare("SELECT created_at, path FROM backups ORDER BY from_version")?;
    let recorded = statement.query_map([], |row| {
        Ok((row.get(0)?, backups.join(row.get::<_, String>(1)?)))
    })?;
    Ok(recorded.collect::<rusqlite::Result<_>>()?)
}

/// The copies the latest updates began with. Where that file is gone, the oldest one left of the
/// same update stands in for it.
fn update_starts(recorded: &[(i64, PathBuf)]) -> Result<Vec<PathBuf>, StoreError> {
    let mut starts = Vec::new();
    for update in recorded
        .chunk_by(|(left, _), (right, _)| left == right)
        .rev()
        .take(UPDATES_TO_KEEP)
    {
        for (_, path) in update {
            if file_exists(path)? {
                starts.push(path.clone());
                break;
            }
        }
    }
    Ok(starts)
}

/// Removes the oldest copies beyond the five newest or beyond `byte_limit`. The copies in `kept`
/// stay and count towards both.
fn prune_backups(directory: &Path, kept: &[PathBuf], byte_limit: u64) -> Result<(), StoreError> {
    let mut backups = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some((version, timestamp)) = name
            .to_str()
            .and_then(|name| name.strip_prefix("ade-v"))
            .and_then(|name| name.strip_suffix(".sqlite3"))
            .and_then(|name| name.split_once('-'))
        else {
            continue;
        };
        if version.parse::<u64>().is_err() {
            continue;
        }
        if let Ok(time) = NaiveDateTime::parse_from_str(timestamp, BACKUP_TIME) {
            let path = entry.path();
            let stays = kept.contains(&path);
            backups.push((time, path, stays, entry.metadata()?.len()));
        }
    }
    backups.sort_unstable_by(|left, right| right.cmp(left));
    let kept_bytes = backups
        .iter()
        .filter(|backup| backup.2)
        .map(|backup| backup.3);
    let mut room = byte_limit.saturating_sub(kept_bytes.sum());
    for (index, (_, path, stays, bytes)) in backups.into_iter().enumerate() {
        if stays {
            continue;
        }
        if index < BACKUPS_TO_KEEP && bytes <= room {
            room -= bytes;
        } else {
            // What is older than a removed copy goes too.
            room = 0;
            remove_if_exists(&path)?;
        }
    }
    Ok(())
}

pub(super) fn file_exists(path: &Path) -> Result<bool, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn remove_if_exists(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn filename(path: &Path) -> Result<&str, StoreError> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or(StoreError::InvalidData("invalid backup filename"))
}

#[cfg(test)]
#[path = "../../tests/fixtures/task_board_v15.rs"]
mod task_board_v15;
#[cfg(test)]
#[path = "../../tests/fixtures/task_store.rs"]
mod task_store_fixture;

#[cfg(test)]
mod tests {
    mod gate_continuation {
        include!("database/gate_continuation_tests.rs");
    }
    mod extra_usage {
        include!("database/extra_usage_tests.rs");
    }
    mod claude_copy {
        include!("database/claude_copy_tests.rs");
    }

    use ade_platform::{
        HostOs,
        fake::{self, FakeConfig},
        fixture_fs::{command_with_umask_022, file_mode, link_directory, link_file, set_file_mode},
        host_os,
    };

    use super::*;

    fn insert_migration_rows(connection: &Connection) {
        connection
            .execute_batch(
                "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,
                   common_dir_file_id,default_branch,state,added_at,updated_at,agent_mode,task_next)
                 VALUES ('p','fixture','Fixture','fixture/project','fixture/project','11:1',
                   'fixture/project/.git','11:2','trunk','ok',101,102,'team',7);
                 INSERT INTO roles (id,project_id,key,title,client,model,effort,state,state_since,
                   created_at,updated_at,first_prompt,seat,idle_compaction,restart_path)
                 VALUES ('r','p','worker','Fixture Worker','codex','fixture-model','high',
                   'never_started',201,202,203,'Fixture prompt','worker',1,'fixture/restart.md');",
            )
            .unwrap();
    }

    fn seed_migration_store(
        paths: &dyn Paths,
        history: Option<u32>,
    ) -> [Vec<rusqlite::types::Value>; 2] {
        let state = &paths.dirs().state;
        paths.ensure_private_dir(state).unwrap();
        let db = state.join(DATABASE);
        paths.create_private_file(&db).unwrap();
        let connection = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        super::task_store_fixture::legacy_schema(&connection, 16);
        let transaction = connection.unchecked_transaction().unwrap();
        install_v17(&transaction).unwrap();
        install_v18(&transaction).unwrap();
        install_v19(&transaction).unwrap();
        install_v20(&transaction).unwrap();
        install_v21(&transaction).unwrap();
        install_v22(&transaction).unwrap();
        install_v23(&transaction).unwrap();
        install_v24(&transaction).unwrap();
        install_v25(&transaction).unwrap();
        install_v26(&transaction).unwrap();
        install_v27(&transaction).unwrap();
        transaction.commit().unwrap();
        configure_connection(&connection).unwrap();
        insert_migration_rows(&connection);
        let version: u64 = if let Some(history) = history {
            install_v28(&connection).unwrap();
            connection
                .execute("UPDATE projects SET terminal_history_lines = ?1", [history])
                .unwrap();
            28
        } else {
            27
        };
        connection
            .pragma_update(None, "user_version", i64::try_from(version).unwrap())
            .unwrap();
        assert_migration_schema(&connection, version);
        migration_rows(&connection)
    }

    fn migration_rows(connection: &Connection) -> [Vec<rusqlite::types::Value>; 2] {
        ["projects", "roles"].map(|table| {
            let mut statement = connection
                .prepare(&format!("SELECT * FROM {table}"))
                .unwrap();
            let columns = statement.column_count();
            let mut rows = statement.query([]).unwrap();
            let row = rows.next().unwrap().unwrap();
            let values = (0..columns)
                .map(|column| row.get(column).unwrap())
                .collect();
            assert!(rows.next().unwrap().is_none(), "extra row in {table}");
            values
        })
    }

    fn assert_migration_schema(connection: &Connection, version: u64) {
        let actual: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let actual = u64::try_from(actual).unwrap();
        assert_eq!(actual, version);
        let columns: (bool, bool, bool, bool, bool, bool, bool) = connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM pragma_table_info('projects') WHERE name = 'terminal_history_lines'),
                        EXISTS (SELECT 1 FROM pragma_table_info('roles') WHERE name = 'sandbox'),
                        EXISTS (SELECT 1 FROM pragma_table_info('roles') WHERE name = 'sandbox_by'),
                        EXISTS (SELECT 1 FROM pragma_table_info('accounts') WHERE name = 'profile_retired'),
                        EXISTS (SELECT 1 FROM pragma_table_info('roles') WHERE name = 'introduction'),
                        EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'role_profiles'),
                        EXISTS (SELECT 1 FROM pragma_table_info('role_accounts') WHERE name = 'chosen_by')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
            )
            .unwrap();
        assert_eq!(
            columns,
            (
                version >= 28,
                version >= 29,
                version >= 29,
                version >= 30,
                version >= 31,
                version >= 32,
                version >= 33
            )
        );
        let review_slot: bool = connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('task_assignments') WHERE name = 'review_slot')",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(review_slot, version >= 51);
        check_foreign_keys(connection).unwrap();
    }

    fn assert_migration_snapshot(
        path: &Path,
        version: u64,
        expected: &[Vec<rusqlite::types::Value>; 2],
    ) {
        let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_migration_schema(&connection, version);
        assert_eq!(&migration_rows(&connection), expected);
    }

    fn assert_sandbox_migration_defaults(store: &Store, history: u32) {
        assert_eq!(store.status().unwrap().schema_version, Some(54));
        assert_migration_schema(&store.connection, 54);
        let foreign_keys: bool = store
            .connection
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .unwrap();
        assert!(foreign_keys);
        assert_eq!(store.terminal_history("p").unwrap(), Some(history));
        let sandbox: (String, Option<String>) = store
            .connection
            .query_row(
                "SELECT sandbox, sandbox_by FROM roles WHERE id = 'r'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(sandbox, ("off".into(), None));
    }

    fn assert_migration_backups(store: &Store, expected: &[(u64, u64)]) -> Vec<PathBuf> {
        assert_migration_backups_with_gone(store, expected, &[])
    }

    /// `gone`: the versions whose copies the keeping rule has removed (core-ipc.md 6.4). Their
    /// records stay, and their files must not be there.
    fn assert_migration_backups_with_gone(
        store: &Store,
        expected: &[(u64, u64)],
        gone: &[u64],
    ) -> Vec<PathBuf> {
        let records: Vec<_> = store
            .connection
            .prepare("SELECT path, from_version, to_version FROM backups ORDER BY rowid")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .unwrap()
            .map(|record| {
                let (name, from, to) = record.unwrap();
                (
                    name,
                    u64::try_from(from).unwrap(),
                    u64::try_from(to).unwrap(),
                )
            })
            .collect();
        let pairs: Vec<_> = records.iter().map(|(_, from, to)| (*from, *to)).collect();
        assert_eq!(pairs, expected);
        let directory = store.path.with_file_name(BACKUPS);
        let paths: Vec<_> = records
            .iter()
            .map(|(name, from, _)| {
                let path = directory.join(name);
                assert_eq!(path.parent(), Some(directory.as_path()));
                assert_eq!(backup_version(&path), Some(*from));
                if gone.contains(from) {
                    assert!(!file_exists(&path).unwrap());
                } else {
                    assert_eq!(verify_backup(&path, Some(*from)).unwrap(), Verdict::Valid);
                }
                path
            })
            .collect();
        let mut actual: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        actual.sort();
        let mut recorded: Vec<_> = records
            .iter()
            .zip(&paths)
            .filter(|((_, from, _), _)| !gone.contains(from))
            .map(|(_, path)| path.clone())
            .collect();
        recorded.sort();
        assert_eq!(actual, recorded);
        let status = store.status().unwrap();
        assert!(!status.last_backup_missing);
        assert_eq!(status.last_backup.map(PathBuf::from).as_ref(), paths.last());
        paths
    }

    #[test]
    fn fresh_v29_store_defaults_terminal_history_and_role_sandbox() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        insert_migration_rows(&store.connection);
        assert_sandbox_migration_defaults(&store, 1_000);
        let error = store
            .connection
            .execute("UPDATE roles SET project_id = 'missing' WHERE id = 'r'", [])
            .unwrap_err();
        assert_eq!(
            error.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
        );
        assert_migration_backups(&store, &[]);
    }

    #[test]
    fn populated_v27_upgrades_through_v28_and_restores_the_v27_backup() {
        use rusqlite::types::Value;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let v27_rows = seed_migration_store(paths, None);
        let mut v28_rows = v27_rows.clone();
        v28_rows[0].push(Value::Integer(1_000));
        let mut v29_rows = v28_rows.clone();
        v29_rows[1].extend([Value::Text("off".into()), Value::Null]);
        let mut v31_rows = v29_rows.clone();
        v31_rows[1].push(Value::Null);
        v31_rows[1].push(Value::Null);
        v31_rows[1].push(Value::Null);
        v31_rows[0].push(Value::Null);
        v31_rows[0].push(Value::Null);

        let backup = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(paths, &guard).unwrap();
            assert_sandbox_migration_defaults(&store, 1_000);
            assert_eq!(migration_rows(&store.connection), v31_rows);
            let backups = assert_migration_backups(
                &store,
                &[
                    (27, 28),
                    (28, 29),
                    (29, 30),
                    (30, 31),
                    (31, 32),
                    (32, 33),
                    (33, 34),
                    (34, 35),
                    (35, 36),
                    (36, 37),
                    (37, 38),
                    (38, 39),
                    (39, 40),
                    (40, 41),
                    (41, 42),
                    (42, 43),
                    (43, 44),
                    (44, 45),
                    (45, 46),
                    (46, 47),
                    (47, 48),
                    (48, 49),
                    (49, 50),
                    (50, 51),
                    (51, 52),
                    (52, 53),
                    (53, 54),
                ],
            );
            assert_migration_snapshot(&backups[0], 27, &v27_rows);
            assert_migration_snapshot(&backups[1], 28, &v28_rows);
            assert_migration_snapshot(&backups[2], 29, &v29_rows);
            assert_migration_snapshot(&backups[3], 30, &v29_rows);
            store
                .connection
                .execute("UPDATE roles SET title = 'Changed after upgrade'", [])
                .unwrap();
            backups[0].clone()
        };

        let archive = crate::store::restore(
            paths,
            platform.lifetime.as_ref(),
            &backup,
            Duration::from_millis(50),
        )
        .unwrap();
        assert_migration_snapshot(&paths.dirs().state.join(DATABASE), 27, &v27_rows);
        assert_eq!(verify_backup(&backup, Some(27)).unwrap(), Verdict::Valid);
        assert_migration_snapshot(&backup, 27, &v27_rows);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_sandbox_migration_defaults(&store, 1_000);
        assert_eq!(migration_rows(&store.connection), v31_rows);
        // Ten files are more than the five kept, so the oldest ones go. Its rows stay in this
        // run's own v27 backup and in the archive of the restore.
        assert!(!file_exists(&backup).unwrap());
        let again: String = store
            .connection
            .query_row(
                "SELECT path FROM backups WHERE from_version = 27",
                [],
                |row| row.get(0),
            )
            .unwrap();
        for copy in [
            backup.with_file_name(again),
            archive.join("replacement.sqlite3"),
        ] {
            assert_eq!(verify_backup(&copy, Some(27)).unwrap(), Verdict::Valid);
            assert_migration_snapshot(&copy, 27, &v27_rows);
        }
    }

    #[test]
    fn populated_v28_keeps_custom_history_and_restores_the_pre_sandbox_backup() {
        use rusqlite::types::Value;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let history = 2_500;
        let v28_rows = seed_migration_store(paths, Some(history));
        let mut v29_rows = v28_rows.clone();
        v29_rows[1].extend([Value::Text("off".into()), Value::Null]);
        let mut v31_rows = v29_rows.clone();
        v31_rows[1].push(Value::Null);
        v31_rows[1].push(Value::Null);
        v31_rows[1].push(Value::Null);
        v31_rows[0].push(Value::Null);
        v31_rows[0].push(Value::Null);

        let backups = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(paths, &guard).unwrap();
            assert_sandbox_migration_defaults(&store, history);
            assert_eq!(migration_rows(&store.connection), v31_rows);
            let backups = assert_migration_backups(
                &store,
                &[
                    (28, 29),
                    (29, 30),
                    (30, 31),
                    (31, 32),
                    (32, 33),
                    (33, 34),
                    (34, 35),
                    (35, 36),
                    (36, 37),
                    (37, 38),
                    (38, 39),
                    (39, 40),
                    (40, 41),
                    (41, 42),
                    (42, 43),
                    (43, 44),
                    (44, 45),
                    (45, 46),
                    (46, 47),
                    (47, 48),
                    (48, 49),
                    (49, 50),
                    (50, 51),
                    (51, 52),
                    (52, 53),
                    (53, 54),
                ],
            );
            assert_migration_snapshot(&backups[0], 28, &v28_rows);
            assert_migration_snapshot(&backups[1], 29, &v29_rows);
            assert_migration_snapshot(&backups[2], 30, &v29_rows);
            backups
        };
        {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(paths, &guard).unwrap();
            assert_sandbox_migration_defaults(&store, history);
            assert_eq!(migration_rows(&store.connection), v31_rows);
            // The very first copy is always among those kept, and it can be read.
            assert_migration_snapshot(&backups[0], 28, &v28_rows);
            for (index, (backup, version)) in backups.iter().zip(28..).enumerate() {
                // This open kept the first backup and the five newest (core-ipc.md 6.4).
                if index > 0 && backups.len() - index > BACKUPS_TO_KEEP {
                    assert!(!file_exists(backup).unwrap());
                    continue;
                }
                assert_eq!(
                    verify_backup(backup, Some(version)).unwrap(),
                    Verdict::Valid
                );
            }
            store
                .connection
                .execute("UPDATE projects SET terminal_history_lines = 4000", [])
                .unwrap();
        }

        crate::store::restore(
            paths,
            platform.lifetime.as_ref(),
            &backups[0],
            Duration::from_millis(50),
        )
        .unwrap();
        assert_migration_snapshot(&paths.dirs().state.join(DATABASE), 28, &v28_rows);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_sandbox_migration_defaults(&store, history);
        assert_eq!(migration_rows(&store.connection), v31_rows);
    }

    const INSERT_PROFILE_ACCOUNT: &str = "
        INSERT INTO accounts (
            id, client, label, kind, overage, home_path, home_canonical, home_file_id,
            home_location, home_origin, is_default, projection, sole_writer_confirmed_at,
            sign_in, created_at, updated_at, removed_at, limit_ceiling_percent, adapter_version
        ) VALUES (
            ?1, 'codex', ?1, 'subscription', 'possible', '/fixture/display', ?2, ?3,
            'elsewhere', 'adopted', ?4, 'external', 4, '{\"state\":\"unknown\",\"source\":\"none\"}',
            5, 6, ?5, 83, 2
        )";
    const PROFILE_HOME: &str = "/fixture/profile";
    const RETIREMENT: &str = "SELECT id, profile_retired FROM accounts ORDER BY id";

    type ProfileRows = Vec<Vec<rusqlite::types::Value>>;
    type TableRows = Vec<(String, ProfileRows)>;

    fn profile_rows(connection: &Connection, sql: &str) -> ProfileRows {
        let mut statement = connection.prepare(sql).unwrap();
        let columns = statement.column_count();
        statement
            .query_map([], |row| {
                (0..columns).map(|column| row.get(column)).collect()
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn sorted_rows(connection: &Connection, sql: &str) -> ProfileRows {
        let mut rows = profile_rows(connection, sql);
        rows.sort_by_cached_key(|row| format!("{row:?}"));
        rows
    }

    /// Every table with the columns it has now, so a later version answers the same queries.
    /// Each migration step adds to `backups`, and a test adds the account `replacement`.
    fn table_rows(connection: &Connection) -> TableRows {
        use rusqlite::types::Value;

        profile_rows(
            connection,
            "SELECT t.name, group_concat('\"' || c.name || '\"')
             FROM sqlite_schema t, pragma_table_info(t.name) c
             WHERE t.type = 'table' AND t.name NOT GLOB 'sqlite_*' AND t.name <> 'backups'
             GROUP BY t.name ORDER BY t.name",
        )
        .into_iter()
        .map(|row| {
            let [Value::Text(table), Value::Text(columns)] = row.as_slice() else {
                panic!("a table has a name and columns");
            };
            let mut sql = format!("SELECT {columns} FROM \"{table}\"");
            if table == "accounts" {
                sql.push_str(" WHERE id <> 'replacement'");
            }
            let rows = sorted_rows(connection, &sql);
            (sql, rows)
        })
        .collect()
    }

    fn assert_table_rows(connection: &Connection, version: u64, expected: &TableRows) {
        assert_migration_schema(connection, version);
        for (sql, rows) in expected {
            assert_eq!(&sorted_rows(connection, sql), rows, "{sql}");
        }
    }

    fn assert_stored_rows(path: &Path, version: u64, expected: &TableRows) {
        let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_table_rows(&connection, version, expected);
    }

    fn empty_profile_store(paths: &dyn Paths, version: u64) -> Connection {
        let state = &paths.dirs().state;
        paths.ensure_private_dir(state).unwrap();
        let db = state.join(DATABASE);
        paths.create_private_file(&db).unwrap();
        let connection = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        super::task_store_fixture::legacy_schema(&connection, 16);
        let later = [
            install_v17,
            install_v18,
            install_v19,
            install_v20,
            install_v21,
            install_v22,
            install_v23,
            install_v24,
            install_v25,
            install_v26,
            install_v27,
            install_v28,
            install_v29,
            install_v30,
            install_v31,
            install_v32,
            install_v33,
            install_v34,
            install_v35,
            install_v36,
            install_v37,
            install_v38,
            install_v39,
            install_v40,
            install_v41,
            install_v42,
            install_claude_copy_consent,
            install_person_stop,
            install_refused_starts,
            install_codex_reset_attempts,
            install_limit_policy,
            install_gate_continuations,
            install_project_memory,
            install_codex_task_starts,
            install_review_parts,
            install_account_keys,
            crate::store::spending::install_key_spending,
        ];
        let transaction = connection.unchecked_transaction().unwrap();
        for install in &later[..usize::try_from(version - 16).unwrap()] {
            install(&transaction).unwrap();
        }
        transaction
            .pragma_update(None, "user_version", i64::try_from(version).unwrap())
            .unwrap();
        transaction.commit().unwrap();
        configure_connection(&connection).unwrap();
        connection
    }

    /// One account in use by a role, a terminal and a project, and a removed one on its home.
    fn populated_profile_store(paths: &dyn Paths, version: u64) -> Connection {
        let connection = empty_profile_store(paths, version);
        for (id, file_id, default, removed_at) in [
            ("original", "11:1", true, None),
            ("removed", "11:0", false, Some(7_i64)),
        ] {
            connection
                .execute(
                    INSERT_PROFILE_ACCOUNT,
                    params![id, PROFILE_HOME, file_id, default, removed_at],
                )
                .unwrap();
        }
        connection
            .execute_batch(
                "INSERT INTO projects (
                     id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,
                     state,added_at,updated_at)
                 VALUES ('p','project','Project','/fixture/project','/fixture/project',
                     '12:1','/fixture/project/.git','12:2','ok',1,1);
                 INSERT INTO roles (id,project_id,key,title,client,session,state,created_at,updated_at)
                 VALUES ('r','p','worker','Worker','codex','{}','running',1,1);
                 INSERT INTO terminals (
                     id,project_id,role_id,cwd,cwd_canonical,shell_program,shell_args,env_names,
                     cols,rows,state,generation,position,created_at,updated_at)
                 VALUES ('t','p','r','/fixture/project','/fixture/project','sh','[]','[]',
                     80,24,'running',1,0,1,1);
                 INSERT INTO generations (
                     terminal_id,n,state,boot,unit_kind,cwd_canonical,core_instance,started_at,launch)
                 VALUES ('t',1,'running','fixture-boot','session','/fixture/project','fixture',1,
                     '{\"account_id\":\"original\"}');
                 INSERT INTO role_accounts (role_id,client,account_id) VALUES ('r','codex','original');
                 INSERT INTO terminal_accounts VALUES ('t','codex','original','role');
                 INSERT INTO project_accounts (project_id,account_id,position,spend_cap)
                 VALUES ('p','original',0,'{\"amount_minor\":1250,\"currency\":\"USD\",\"period\":\"month\"}'),
                        ('p','removed',1,NULL);
                 INSERT INTO account_readings VALUES
                     ('original','{\"source\":\"codex_app_server\",\"read_at\":\"2026-01-01T00:00:00Z\",
                         \"verdict\":\"room\",\"windows\":[]}',1767225600000),
                     ('removed','{\"source\":\"codex_app_server\",\"read_at\":\"2026-01-02T00:00:00Z\",
                         \"verdict\":\"unknown\",\"windows\":[]}',1767312000000);
                 INSERT INTO control_overage VALUES ('p','original','possible',10);
                 INSERT INTO control_sessions VALUES ('fixture','p','lead',zeroblob(32),10,4102444800000);
                 INSERT INTO usage_buckets (
                     terminal_id,generation,session_id,model,hour,project_id,role_id,client,
                     account_id,input_tokens,cache_read_tokens,cache_write_tokens,output_tokens,
                     cost_usd_estimate,source)
                 VALUES ('t',1,'fixture-session','fixture-model',0,'p','r','codex','original',
                     10,2,0,5,0.25,'session_file');",
            )
            .unwrap();
        if version >= 28 {
            connection
                .execute("UPDATE projects SET terminal_history_lines = 2500", [])
                .unwrap();
        }
        if version >= 29 {
            connection
                .execute(
                    "UPDATE roles SET sandbox = 'worktree', sandbox_by = '{\"kind\":\"owner\"}'",
                    [],
                )
                .unwrap();
        }
        connection
    }

    fn insert_profile(connection: &Connection, id: &str) -> rusqlite::Result<usize> {
        connection.execute(
            INSERT_PROFILE_ACCOUNT,
            params![id, PROFILE_HOME, "11:2", false, None::<i64>],
        )
    }

    fn assert_second_live_account_refused(connection: &Connection) {
        let error = insert_profile(connection, "duplicate").unwrap_err();
        assert_eq!(
            error.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
        );
    }

    /// Retires `original` and adds the given accounts on its home in one transaction.
    fn replace_profile(connection: &mut Connection, added: &[&str]) -> rusqlite::Result<()> {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let retired = transaction.execute(
            "UPDATE accounts SET profile_retired = 1 WHERE id = 'original'",
            [],
        )?;
        assert_eq!(retired, 1);
        for id in added {
            insert_profile(&transaction, id)?;
        }
        transaction.commit()
    }

    fn retirement(rows: &[(&str, i64)]) -> ProfileRows {
        use rusqlite::types::Value;

        rows.iter()
            .map(|(id, retired)| vec![Value::Text((*id).into()), Value::Integer(*retired)])
            .collect()
    }

    fn check_profile_history_upgrade(from: u64) {
        use rusqlite::types::Value;

        let steps: Vec<_> = (from..54).map(|version| (version, version + 1)).collect();
        let before = retirement(&[("original", 0), ("removed", 0)]);
        let after = retirement(&[("original", 1), ("removed", 0), ("replacement", 0)]);
        // Every backup the next open leaves is restored once, each in a store of its own.
        for chosen in 0..steps.len() {
            let root = tempfile::tempdir().unwrap();
            let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
            let paths = platform.paths.as_ref();
            let db = paths.dirs().state.join(DATABASE);
            let (expected, installation) = {
                let old = populated_profile_store(paths, from);
                (table_rows(&old), read_installation_id(&old).unwrap())
            };
            assert_stored_rows(&db, from, &expected);
            let assert_upgraded = |store: &Store, retired: &ProfileRows| {
                assert_eq!(store.status().unwrap().schema_version, Some(54));
                assert_eq!(store.installation_id(), installation);
                assert_table_rows(&store.connection, 54, &expected);
                assert_eq!(&profile_rows(&store.connection, RETIREMENT), retired);
                assert_eq!(
                    profile_rows(
                        &store.connection,
                        "SELECT id FROM accounts WHERE is_default = 1"
                    ),
                    vec![vec![Value::Text("original".into())]]
                );
                let history = if from >= 28 { 2_500 } else { 1_000 };
                assert_eq!(store.terminal_history("p").unwrap(), Some(history));
                let sandbox = if from >= 29 {
                    vec![
                        Value::Text("worktree".into()),
                        Value::Text("{\"kind\":\"owner\"}".into()),
                    ]
                } else {
                    vec![Value::Text("off".into()), Value::Null]
                };
                assert_eq!(
                    profile_rows(&store.connection, "SELECT sandbox, sandbox_by FROM roles"),
                    vec![sandbox]
                );
            };

            let guard = platform.lifetime.acquire_instance().unwrap();
            let mut store = Store::open(paths, &guard).unwrap();
            assert_upgraded(&store, &before);
            let backups = assert_migration_backups(&store, &steps);
            for ((version, _), backup) in steps.iter().zip(&backups) {
                assert_stored_rows(backup, *version, &expected);
            }
            assert_second_live_account_refused(&store.connection);

            // The second insert conflicts, which takes the retirement and the first insert back.
            let error =
                replace_profile(&mut store.connection, &["replacement", "duplicate"]).unwrap_err();
            assert_eq!(
                error.sqlite_error().unwrap().extended_code,
                rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
            );
            assert_upgraded(&store, &before);
            replace_profile(&mut store.connection, &["replacement"]).unwrap();
            drop(store);

            let reopened = Store::open(paths, &guard).unwrap();
            assert_upgraded(&reopened, &after);
            assert_second_live_account_refused(&reopened.connection);
            drop(reopened);
            drop(guard);
            // The next open keeps the first backup and the five newest (core-ipc.md 6.4).
            if chosen > 0 && steps.len() - chosen > BACKUPS_TO_KEEP {
                assert!(!file_exists(&backups[chosen]).unwrap());
                continue;
            }

            let archive = restoration::restore(
                paths,
                platform.lifetime.as_ref(),
                &backups[chosen],
                Duration::from_secs(1),
            )
            .unwrap();
            let archived =
                connect(&archive.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_table_rows(&archived, 54, &expected);
            assert_eq!(profile_rows(&archived, RETIREMENT), after);
            drop(archived);
            assert_stored_rows(&db, steps[chosen].0, &expected);
            {
                let restored = connect(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
                assert_eq!(read_installation_id(&restored).unwrap(), installation);
                assert_eq!(
                    profile_rows(&restored, "SELECT id FROM accounts ORDER BY id"),
                    vec![
                        vec![Value::Text("original".into())],
                        vec![Value::Text("removed".into())]
                    ]
                );
            }

            let guard = platform.lifetime.acquire_instance().unwrap();
            let upgraded = Store::open(paths, &guard).unwrap();
            assert_upgraded(&upgraded, &before);
            assert_second_live_account_refused(&upgraded.connection);
        }
    }

    /// Copies in the backups folder, oldest first by the version they hold.
    fn kept_backups(paths: &dyn Paths) -> Vec<(u64, PathBuf)> {
        let mut kept: Vec<_> = fs::read_dir(paths.dirs().state.join(BACKUPS))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| (backup_version(&path).unwrap(), path))
            .collect();
        kept.sort();
        kept
    }

    fn kept_versions(paths: &dyn Paths) -> Vec<u64> {
        let kept = kept_backups(paths);
        kept.into_iter().map(|(version, _)| version).collect()
    }

    /// What a build that knows no schema after `to` does with the store it finds.
    fn update_to(paths: &dyn Paths, to: u64) -> Connection {
        let state = &paths.dirs().state;
        let backups = state.join(BACKUPS);
        paths.ensure_private_dir(&backups).unwrap();
        let path = state.join(DATABASE);
        let from = inspect(&path).unwrap().unwrap().1;
        let mut connection = connect(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        configure_connection(&connection).unwrap();
        let mut status = StoreInfo {
            state: StoreState::Unavailable,
            schema_version: Some(from),
            path: path.to_string_lossy().into_owned(),
            last_backup: None,
            last_backup_missing: false,
        };
        update(
            paths,
            &mut connection,
            &backups,
            from..to,
            &mut status,
            &mut Vec::new(),
        )
        .unwrap();
        connection
    }

    fn restore_first_backup(platform: &ade_platform::Platform, version: u64) {
        let paths = platform.paths.as_ref();
        let (_, first) = kept_backups(paths)
            .into_iter()
            .find(|(kept, _)| *kept == version)
            .unwrap();
        restoration::restore(
            paths,
            platform.lifetime.as_ref(),
            &first,
            Duration::from_secs(1),
        )
        .unwrap();
    }

    #[test]
    fn the_session_end_migration_leaves_existing_generation_proof_absent() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let prior = populated_profile_store(paths, 53);
        prior
            .execute_batch(
                "UPDATE terminals SET state = 'exited' WHERE id = 't';
                 UPDATE generations SET state = 'ended', ended_at = 2, end_reason = 'closed',
                   survivors = 'possible' WHERE terminal_id = 't' AND n = 1;",
            )
            .unwrap();
        let old = table_rows(&prior);
        drop(prior);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
        let (proof, survivors): (Option<String>, String) = store
            .connection
            .query_row(
                "SELECT session_end_proof, survivors FROM generations WHERE terminal_id = 't' AND n = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(proof, None);
        assert_eq!(survivors, "possible");
        let copies = assert_migration_backups(&store, &[(53, 54)]);
        assert_stored_rows(&copies[0], 53, &old);
    }

    #[test]
    fn a_restored_v52_backup_marks_paid_accounts_on_open() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let legacy = populated_profile_store(paths, 52);
        legacy
            .execute(
                "UPDATE accounts SET kind = 'prepaid', limit_ceiling_percent = NULL
                 WHERE id = 'original'",
                [],
            )
            .unwrap();
        drop(legacy);
        {
            let guard = platform.lifetime.acquire_instance().unwrap();
            drop(Store::open(paths, &guard).unwrap());
        }

        restore_first_backup(&platform, 52);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_migration_schema(&store.connection, 54);
        let restored: (bool, bool, Option<i64>) = store
            .connection
            .query_row(
                "SELECT enabled, restored, limit_minor FROM account_spending
                 WHERE account_id = 'original'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(restored, (false, true, None));
    }

    #[test]
    fn a_restore_counts_old_live_holds_from_install_and_an_interrupted_open_does_not_mark_twice() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        drop(populated_profile_store(paths, 52));
        let backup = root
            .path()
            .join("ade-v54-20261228T000000.000000000Z.sqlite3");
        {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(paths, &guard).unwrap();
            store
                .connection
                .execute_batch(
                    "UPDATE accounts SET kind = 'api_key', limit_ceiling_percent = NULL
                         WHERE id = 'original';
                     INSERT INTO account_spending
                         (account_id, revision, enabled, limit_minor, period,
                          consent_actor, consent_at, consent_revision)
                         VALUES ('original', 3, 1, 2000, 'month', 'owner', 1, 3);
                     INSERT INTO spending_holds
                         (terminal_id, generation, line_id, account_id, model, amount_minor, created_at)
                         VALUES ('t', 1, 'main', 'original', 'model', 164, 1);",
                )
                .unwrap();
            paths.create_private_file(&backup).unwrap();
            let target = sqlite_nofollow_path(&backup).unwrap();
            store
                .connection
                .execute("VACUUM INTO ?1", [target.to_str().unwrap()])
                .unwrap();
        }
        let before = crate::supervisor::now();
        restoration::restore(
            paths,
            platform.lifetime.as_ref(),
            &backup,
            Duration::from_secs(1),
        )
        .unwrap();
        let after = crate::supervisor::now();
        let marker = paths.dirs().state.join(restoration::SPENDING_RESTORED);
        let offline_at = restoration::spending_restored_at(&marker).unwrap();
        assert!((before..=after).contains(&offline_at));
        let guard = platform.lifetime.acquire_instance().unwrap();
        {
            let mut connection = open_free(&paths.dirs().state.join(DATABASE)).unwrap();
            // Commit the startup write, then drop the writer before consuming the marker.
            crate::store::spending::disable_after_restore(&mut connection, offline_at).unwrap();
        }
        assert!(file_exists(&marker).unwrap());
        let store = Store::open(paths, &guard).unwrap();
        assert!(!file_exists(&marker).unwrap());
        let restored: (i64, bool, bool, i64) = store
            .connection
            .query_row(
                "SELECT revision, enabled, restored, limit_minor FROM account_spending
                 WHERE account_id = 'original'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(restored, (4, false, true, 2000));
        let unresolved: Option<i64> = store
            .connection
            .query_row("SELECT unresolved_at FROM spending_holds", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(
            unresolved,
            Some(offline_at),
            "the restored hold is unresolved from the offline install"
        );
    }

    #[test]
    fn the_copy_an_update_began_with_outlives_later_starts_and_restores() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = table_rows(&populated_profile_store(paths, 27));
        let guard = platform.lifetime.acquire_instance().unwrap();
        drop(Store::open(paths, &guard).unwrap());
        assert_eq!(kept_versions(paths), (27..54).collect::<Vec<_>>());
        for _ in 0..2 {
            let store = Store::open(paths, &guard).unwrap();
            assert!(!store.status().unwrap().last_backup_missing);
            assert_eq!(kept_versions(paths), [27, 49, 50, 51, 52, 53]);
        }
        drop(guard);

        restore_first_backup(&platform, 27);
        assert_stored_rows(&paths.dirs().state.join(DATABASE), 27, &old);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
    }

    /// The store on disk after the second update is also what a power loss between two steps
    /// leaves: finished steps with their rows, and nothing that says the update was not done.
    #[test]
    fn an_older_update_lets_go_of_its_copy_once_the_core_starts_on_the_next() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        drop(empty_profile_store(paths, 20));
        drop(update_to(paths, 22));
        drop(update_to(paths, 27));
        let guard = platform.lifetime.acquire_instance().unwrap();
        drop(Store::open(paths, &guard).unwrap());
        assert_eq!(kept_versions(paths), (20..54).collect::<Vec<_>>());
        for _ in 0..2 {
            drop(Store::open(paths, &guard).unwrap());
            assert_eq!(kept_versions(paths), [22, 27, 49, 50, 51, 52, 53]);
        }
        drop(guard);
        restore_first_backup(&platform, 27);
        assert_eq!(
            inspect(&paths.dirs().state.join(DATABASE)).unwrap(),
            Some((APPLICATION_ID, 27, true))
        );
    }

    fn refused_open(paths: &dyn Paths, guard: &InstanceGuard) -> StoreInfo {
        match Store::open(paths, guard) {
            Err(StoreError::Open { status, .. }) => *status,
            Err(error) => panic!("the refusal carries no status: {error}"),
            Ok(_) => panic!("another connection holds the store"),
        }
    }

    /// Event: the core of an update, and later the same core again, starts while another
    /// connection still closes or writes. The core repeats such an open, so none of them may
    /// change the store or its copies, and together with the one that succeeds they are one start.
    #[test]
    fn a_held_store_and_its_copies_stay_as_they_are_until_it_is_free() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let db = paths.dirs().state.join(DATABASE);
        drop(empty_profile_store(paths, 20));
        drop(update_to(paths, 22));
        drop(update_to(paths, 27));
        let guard = platform.lifetime.acquire_instance().unwrap();
        for (version, left) in [
            (27, (20..54).collect::<Vec<_>>()),
            (54, vec![22, 27, 49, 50, 51, 52, 53]),
        ] {
            let before = kept_backups(paths);
            for lock in [
                "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;",
                "BEGIN IMMEDIATE;",
            ] {
                let holder = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
                holder.execute_batch(lock).unwrap();
                for _ in 0..2 {
                    assert_eq!(refused_open(paths, &guard).state, StoreState::Locked);
                    assert_eq!(kept_backups(paths), before);
                }
                drop(holder);
                assert_eq!(inspect(&db).unwrap().unwrap().1, version);
            }
            drop(Store::open(paths, &guard).unwrap());
            assert_eq!(kept_versions(paths), left);
        }
    }

    /// Event: another program reads a store that is not in WAL mode, as a restored copy is, while
    /// the core starts. A reader leaves the write lock free and stops only the change to WAL: in an
    /// update after its first copy, and on the current version before any change.
    #[test]
    fn a_lock_met_after_the_first_copy_ends_the_update() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let db = paths.dirs().state.join(DATABASE);
        let read = || {
            let reader = connect(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            reader
                .execute_batch("BEGIN; SELECT count(*) FROM projects;")
                .unwrap();
            reader
        };
        drop(empty_profile_store(paths, 52));
        let guard = platform.lifetime.acquire_instance().unwrap();
        let reader = read();
        assert_eq!(
            refused_open(paths, &guard).state,
            StoreState::MigrationFailed
        );
        assert_eq!(kept_versions(paths), [52]);
        drop(reader);
        drop(Store::open(paths, &guard).unwrap());
        assert_eq!(kept_versions(paths), [52, 52, 53]);

        connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .unwrap()
            .execute_batch("PRAGMA journal_mode = DELETE;")
            .unwrap();
        let reader = read();
        assert_eq!(refused_open(paths, &guard).state, StoreState::Locked);
        drop(reader);
        drop(Store::open(paths, &guard).unwrap());
        assert_eq!(kept_versions(paths), [52, 52, 53]);
    }

    #[test]
    fn a_failed_step_keeps_the_copy_the_update_began_with() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let db = paths.dirs().state.join(DATABASE);
        let old = {
            let connection = populated_profile_store(paths, 28);
            // The fourth step creates this table.
            connection
                .execute_batch("CREATE TABLE role_profiles (role_id TEXT) STRICT;")
                .unwrap();
            table_rows(&connection)
        };
        let guard = platform.lifetime.acquire_instance().unwrap();
        for start in 1..=7_usize {
            let Err(StoreError::Open { status, .. }) = Store::open(paths, &guard) else {
                panic!("step 32 must refuse this store");
            };
            assert_eq!(status.state, StoreState::MigrationFailed);
            assert_eq!(status.schema_version, Some(31));
            let failed = PathBuf::from(status.last_backup.unwrap());
            assert_eq!(verify_backup(&failed, Some(31)).unwrap(), Verdict::Valid);
            let mut expected = vec![28, 29, 30];
            expected.resize(3 + start.min(BACKUPS_TO_KEEP), 31);
            assert_eq!(kept_versions(paths), expected);
        }
        connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .unwrap()
            .execute_batch("DROP TABLE role_profiles;")
            .unwrap();
        drop(Store::open(paths, &guard).unwrap());
        for _ in 0..2 {
            drop(Store::open(paths, &guard).unwrap());
            assert_eq!(kept_versions(paths), [28, 31, 49, 50, 51, 52, 53]);
        }
        drop(guard);
        restore_first_backup(&platform, 28);
        let restored = connect(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        for (sql, rows) in &old {
            assert_eq!(&sorted_rows(&restored, sql), rows, "{sql}");
        }
    }

    #[test]
    fn an_update_of_one_step_keeps_its_copy_behind_five_newer_files() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = table_rows(&empty_profile_store(paths, 53));
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        let copy = assert_migration_backups(&store, &[(53, 54)]).remove(0);
        drop(store);
        for day in 1..=6 {
            let name = format!("ade-v53-999901{day:02}T000000.000000000Z.sqlite3");
            fs::copy(&copy, copy.with_file_name(name)).unwrap();
        }
        for _ in 0..2 {
            drop(Store::open(paths, &guard).unwrap());
            assert_eq!(kept_versions(paths), [53; 6]);
            assert_stored_rows(&copy, 53, &old);
        }
    }

    #[test]
    fn a_store_without_its_first_copy_keeps_the_oldest_one_left() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        drop(empty_profile_store(paths, 27));
        let guard = platform.lifetime.acquire_instance().unwrap();
        drop(Store::open(paths, &guard).unwrap());
        fs::remove_file(&kept_backups(paths)[0].1).unwrap();
        for _ in 0..2 {
            let store = Store::open(paths, &guard).unwrap();
            assert!(!store.status().unwrap().last_backup_missing);
            assert_eq!(kept_versions(paths), [28, 49, 50, 51, 52, 53]);
        }
        drop(guard);

        // Earlier builds gave every step its own time and may have removed the first copies.
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        drop(empty_profile_store(paths, 20));
        update_to(paths, 27)
            .execute(
                "UPDATE backups SET created_at = created_at - 100 + from_version",
                [],
            )
            .unwrap();
        for (_, path) in &kept_backups(paths)[..2] {
            fs::remove_file(path).unwrap();
        }
        let guard = platform.lifetime.acquire_instance().unwrap();
        drop(Store::open(paths, &guard).unwrap());
        assert_eq!(kept_versions(paths), (22..54).collect::<Vec<_>>());
        drop(Store::open(paths, &guard).unwrap());
        assert_eq!(kept_versions(paths), [26, 27, 49, 50, 51, 52, 53]);
    }

    #[test]
    fn copies_beyond_the_disk_limit_go_oldest_first() {
        let root = tempfile::tempdir().unwrap();
        let copies: Vec<_> = (1..=5)
            .map(|day| {
                let name = format!("ade-v{day}-202601{day:02}T000000.000000000Z.sqlite3");
                let path = root.path().join(name);
                fs::write(&path, [0_u8; 10]).unwrap();
                path
            })
            .collect();
        let by_hand = root.path().join("before-the-move.sqlite3");
        fs::write(&by_hand, [0_u8; 100]).unwrap();
        let left = || -> Vec<bool> { copies.iter().map(|path| path.exists()).collect() };
        prune_backups(root.path(), &copies[..1], 50).unwrap();
        assert_eq!(left(), [true; 5]);
        prune_backups(root.path(), &copies[..1], 39).unwrap();
        assert_eq!(left(), [true, false, false, true, true]);
        prune_backups(root.path(), &copies[..1], 5).unwrap();
        assert_eq!(left(), [true, false, false, false, false]);
        assert!(by_hand.exists());
    }

    #[test]
    fn fresh_store_installs_profile_history_constraints() {
        use rusqlite::{ffi, types::Value};

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_eq!(store.status().unwrap().schema_version, Some(54));
        assert!(store.status().unwrap().last_backup.is_none());
        let connection = &store.connection;
        connection
            .execute(
                INSERT_PROFILE_ACCOUNT,
                params!["original", PROFILE_HOME, "11:1", true, None::<i64>],
            )
            .unwrap();
        for (value, code) in [
            (Value::Null, ffi::SQLITE_CONSTRAINT_NOTNULL),
            (Value::Integer(-1), ffi::SQLITE_CONSTRAINT_CHECK),
            (Value::Integer(2), ffi::SQLITE_CONSTRAINT_CHECK),
        ] {
            let error = connection
                .execute("UPDATE accounts SET profile_retired = ?1", [value])
                .unwrap_err();
            assert_eq!(error.sqlite_error().unwrap().extended_code, code);
        }
        assert_eq!(
            profile_rows(connection, "SELECT profile_retired FROM accounts"),
            vec![vec![Value::Integer(0)]]
        );
        assert_second_live_account_refused(connection);
        check_foreign_keys(connection).unwrap();
    }

    #[test]
    fn empty_stores_from_v27_on_upgrade_to_the_schema_of_a_fresh_store() {
        const OBJECTS: &str = "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY name";
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let fresh = Store::open(platform.paths.as_ref(), &guard).unwrap();
        for from in 27..54 {
            let root = tempfile::tempdir().unwrap();
            let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
            let paths = platform.paths.as_ref();
            drop(empty_profile_store(paths, from));
            let guard = platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(paths, &guard).unwrap();
            assert_migration_schema(&store.connection, 54);
            assert_eq!(
                profile_rows(&store.connection, OBJECTS),
                profile_rows(&fresh.connection, OBJECTS),
                "from version {from}"
            );
            let steps: Vec<_> = (from..54).map(|version| (version, version + 1)).collect();
            assert_migration_backups(&store, &steps);
        }
    }

    #[test]
    fn step_45_preserves_a_populated_v44_store_and_matches_the_fresh_schema() {
        let fresh_root = tempfile::tempdir().unwrap();
        let (fresh_platform, _) = fake::platform(FakeConfig::new(fresh_root.path())).unwrap();
        let fresh_guard = fresh_platform.lifetime.acquire_instance().unwrap();
        let fresh = Store::open(fresh_platform.paths.as_ref(), &fresh_guard).unwrap();
        assert_migration_schema(&fresh.connection, 54);
        assert!(fresh.status().unwrap().last_backup.is_none());

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 44);
        before
            .execute(
                "INSERT INTO role_person_stops (role_id, operation_id, stopped_at, actor)
                 VALUES ('r', 'step-44-stop', 25, 'owner')",
                [],
            )
            .unwrap();
        let old_schema = profile_rows(&before, MIGRATION_OBJECTS);
        let old_rows = table_rows(&before);
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let upgraded = Store::open(paths, &guard).unwrap();
        assert_table_rows(&upgraded.connection, 54, &old_rows);
        assert_eq!(
            profile_rows(&upgraded.connection, MIGRATION_OBJECTS),
            profile_rows(&fresh.connection, MIGRATION_OBJECTS)
        );
        assert!(fresh.refusals(None).unwrap().is_empty());
        assert!(upgraded.refusals(None).unwrap().is_empty());

        let backup = assert_migration_backups(
            &upgraded,
            &[
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        )
        .remove(0);
        let backup = connect(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_table_rows(&backup, 44, &old_rows);
        assert_eq!(profile_rows(&backup, MIGRATION_OBJECTS), old_schema);
    }

    #[test]
    fn step_46_preserves_a_populated_v45_store_and_matches_the_fresh_schema() {
        let fresh_root = tempfile::tempdir().unwrap();
        let (fresh_platform, _) = fake::platform(FakeConfig::new(fresh_root.path())).unwrap();
        let fresh_guard = fresh_platform.lifetime.acquire_instance().unwrap();
        let fresh = Store::open(fresh_platform.paths.as_ref(), &fresh_guard).unwrap();
        assert_migration_schema(&fresh.connection, 54);
        assert!(fresh.status().unwrap().last_backup.is_none());

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 45);
        before
            .execute_batch(
                "INSERT INTO role_person_stops (role_id, operation_id, stopped_at, actor)
             VALUES ('r', 'step-44-stop', 25, 'owner');
             INSERT INTO role_start_refusals (
                project_id, role_key, role_id, anchor_role_id, generation, refusal_id,
                asker_role_id, asker_title, action, reason, account_id, account_label, refused_at
             )
             SELECT project_id, key, id, id, 1, 'step-45-refusal',
                    id, title, 'relaunch', 'vendor_limit_reached', 'original', 'Original', 26
             FROM roles WHERE id = 'r';",
            )
            .unwrap();
        assert_eq!(
            profile_rows(&before, "SELECT refusal_id FROM role_start_refusals").len(),
            1
        );
        let old_schema = profile_rows(&before, MIGRATION_OBJECTS);
        let old_rows = table_rows(&before);
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let upgraded = Store::open(paths, &guard).unwrap();
        assert_table_rows(&upgraded.connection, 54, &old_rows);
        assert_eq!(
            profile_rows(&upgraded.connection, MIGRATION_OBJECTS),
            profile_rows(&fresh.connection, MIGRATION_OBJECTS)
        );
        const ATTEMPTS: &str = "SELECT operation_id FROM codex_reset_attempts";
        assert!(profile_rows(&fresh.connection, ATTEMPTS).is_empty());
        assert!(profile_rows(&upgraded.connection, ATTEMPTS).is_empty());

        let backup = assert_migration_backups(
            &upgraded,
            &[
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        )
        .remove(0);
        let backup = connect(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_table_rows(&backup, 45, &old_rows);
        assert_eq!(profile_rows(&backup, MIGRATION_OBJECTS), old_schema);
    }

    #[test]
    fn step_47_preserves_a_populated_v46_store_and_only_overrides_saved_false() {
        use rusqlite::types::Value;

        const DEFAULT: &str =
            "SELECT singleton, revision, used_percent, auto_move FROM default_limit_policy";
        const OWN: &str =
            "SELECT project_id, revision, used_percent, auto_move FROM project_limit_policy";
        const STOPS: &str = "SELECT project_id, account_id FROM project_threshold_stops";

        let fresh_root = tempfile::tempdir().unwrap();
        let (fresh_platform, _) = fake::platform(FakeConfig::new(fresh_root.path())).unwrap();
        let fresh_guard = fresh_platform.lifetime.acquire_instance().unwrap();
        let fresh = Store::open(fresh_platform.paths.as_ref(), &fresh_guard).unwrap();
        assert_migration_schema(&fresh.connection, 54);
        assert_migration_backups(&fresh, &[]);
        let fresh_default = profile_rows(&fresh.connection, DEFAULT);
        assert_eq!(
            fresh_default,
            vec![vec![
                Value::Integer(1),
                Value::Integer(0),
                Value::Integer(99),
                Value::Integer(1),
            ]]
        );
        assert!(profile_rows(&fresh.connection, OWN).is_empty());
        assert!(profile_rows(&fresh.connection, STOPS).is_empty());

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 46);
        before
            .execute_batch(
                "INSERT INTO projects (
                     id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,
                     state,added_at,updated_at)
                 VALUES ('saved-stop','saved-stop','Saved stop','/fixture/stop','/fixture/stop',
                     '13:1','/fixture/stop/.git','13:2','ok',1,1),
                        ('absent','absent','Absent','/fixture/absent','/fixture/absent',
                     '14:1','/fixture/absent/.git','14:2','ok',1,1);
                 INSERT INTO project_account_settings
                     (project_id, auto_move, limit_share_percent, plan_mode, revision)
                 VALUES ('p', 1, 75, 'managed', 4), ('saved-stop', 0, 50, 'legacy', 2);
                 INSERT INTO project_accounts (project_id, account_id, position, limit_share_percent)
                 VALUES ('saved-stop', 'original', 0, 40);
                 INSERT INTO codex_reset_attempts
                     (operation_id, account_id, usage_account_id, credit_id, idempotency_key, outcome)
                 VALUES ('reset-op', 'original', 'usage-account', 'credit', 'reset-key', 'reset');",
            )
            .unwrap();
        assert_migration_schema(&before, 46);
        let old_schema = profile_rows(&before, MIGRATION_OBJECTS);
        let old_rows = table_rows(&before);
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let upgraded = Store::open(paths, &guard).unwrap();
        assert_table_rows(&upgraded.connection, 54, &old_rows);
        assert_eq!(
            profile_rows(&upgraded.connection, MIGRATION_OBJECTS),
            profile_rows(&fresh.connection, MIGRATION_OBJECTS)
        );
        assert_eq!(profile_rows(&upgraded.connection, DEFAULT), fresh_default);
        // Only the saved false row has an override. Saved true and absent both inherit.
        assert_eq!(
            profile_rows(&upgraded.connection, OWN),
            vec![vec![
                Value::Text("saved-stop".into()),
                Value::Integer(1),
                Value::Integer(99),
                Value::Integer(0),
            ]]
        );
        assert!(profile_rows(&upgraded.connection, STOPS).is_empty());

        let copies = assert_migration_backups(
            &upgraded,
            &[
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        let backup = connect(&copies[0], OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_table_rows(&backup, 46, &old_rows);
        assert_eq!(profile_rows(&backup, MIGRATION_OBJECTS), old_schema);
        drop(backup);

        let upgraded_rows = table_rows(&upgraded.connection);
        drop(upgraded);
        let reopened = Store::open(paths, &guard).unwrap();
        assert_table_rows(&reopened.connection, 54, &upgraded_rows);
        // Eight copies are more than the first and the five newest, so this open removed
        // copies 47 and 48.
        assert_eq!(
            assert_migration_backups_with_gone(
                &reopened,
                &[
                    (46, 47),
                    (47, 48),
                    (48, 49),
                    (49, 50),
                    (50, 51),
                    (51, 52),
                    (52, 53),
                    (53, 54),
                ],
                &[47, 48],
            ),
            copies
        );
    }

    #[test]
    fn step_49_keeps_manual_memory_and_creates_no_discovered_sources() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 48);
        before.execute_batch(
            r#"INSERT INTO project_compaction_settings VALUES ('p', '["docs/RULE.md"]', NULL, NULL);
             UPDATE roles SET idle_compaction = 1,
                 restart_path = 'docs/STATE.md', corrections_path = 'docs/CORRECTIONS.md'
             WHERE id = 'r';"#,
        ).unwrap();
        let old_schema = profile_rows(&before, MIGRATION_OBJECTS);
        let old = table_rows(&before);
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
        assert!(store.memory_sources("p", None).unwrap().is_empty());
        assert!(store.memory_sources("p", Some("r")).unwrap().is_empty());
        let backup = assert_migration_backups(
            &store,
            &[(48, 49), (49, 50), (50, 51), (51, 52), (52, 53), (53, 54)],
        )
        .remove(0);
        assert_stored_rows(&backup, 48, &old);

        let fresh_root = tempfile::tempdir().unwrap();
        let (fresh_platform, _) = fake::platform(FakeConfig::new(fresh_root.path())).unwrap();
        let fresh_guard = fresh_platform.lifetime.acquire_instance().unwrap();
        let fresh = Store::open(fresh_platform.paths.as_ref(), &fresh_guard).unwrap();
        assert_migration_schema(&fresh.connection, 54);
        let fresh_schema = profile_rows(&fresh.connection, MIGRATION_OBJECTS);
        assert_eq!(
            profile_rows(&store.connection, MIGRATION_OBJECTS),
            fresh_schema
        );
        drop(store);
        drop(guard);

        restoration::restore(
            paths,
            platform.lifetime.as_ref(),
            &backup,
            Duration::from_secs(1),
        )
        .unwrap();
        let restored = connect(
            &paths.dirs().state.join(DATABASE),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_table_rows(&restored, 48, &old);
        assert_eq!(profile_rows(&restored, MIGRATION_OBJECTS), old_schema);
        drop(restored);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let reopened = Store::open(paths, &guard).unwrap();
        assert_table_rows(&reopened.connection, 54, &old);
        assert_eq!(
            profile_rows(&reopened.connection, MIGRATION_OBJECTS),
            fresh_schema
        );
        assert!(reopened.memory_sources("p", None).unwrap().is_empty());
        assert!(reopened.memory_sources("p", Some("r")).unwrap().is_empty());
    }

    #[test]
    fn step_50_keeps_populated_v42_and_v49_stores_and_matches_the_fresh_schema() {
        let fresh_root = tempfile::tempdir().unwrap();
        let (fresh_platform, _) = fake::platform(FakeConfig::new(fresh_root.path())).unwrap();
        let fresh_guard = fresh_platform.lifetime.acquire_instance().unwrap();
        let fresh = Store::open(fresh_platform.paths.as_ref(), &fresh_guard).unwrap();
        assert_migration_schema(&fresh.connection, 54);
        assert_migration_backups(&fresh, &[]);

        for (from, steps) in [
            (
                42,
                &[
                    (42, 43),
                    (43, 44),
                    (44, 45),
                    (45, 46),
                    (46, 47),
                    (47, 48),
                    (48, 49),
                    (49, 50),
                    (50, 51),
                    (51, 52),
                    (52, 53),
                    (53, 54),
                ][..],
            ),
            (49, &[(49, 50), (50, 51), (51, 52), (52, 53), (53, 54)][..]),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
            let paths = platform.paths.as_ref();
            let before = populated_profile_store(paths, from);
            if from == 49 {
                before
                    .execute_batch(
                        "INSERT INTO project_claude_copy_accounts VALUES ('p', 'original');
                         INSERT INTO role_person_stops (role_id, operation_id, stopped_at, actor)
                         VALUES ('r', 'person-stop', 10, 'owner');
                         INSERT INTO codex_reset_attempts
                             (operation_id, account_id, usage_account_id, credit_id, idempotency_key, outcome)
                         VALUES ('reset-op', 'original', 'usage-account', 'credit', 'reset-key', 'reset');
                         UPDATE default_limit_policy SET revision = 2, used_percent = 93;
                         INSERT INTO project_limit_policy VALUES ('p', 1, 85, 0);
                         UPDATE generations SET state = 'ended', ended_at = 2, end_reason = 'closed';
                         INSERT INTO gate_continuations VALUES ('t', 1, 'pending');
                         INSERT INTO project_memory_sources
                         VALUES ('p', 'r', 'docs/STATE.md', 0);",
                    )
                    .unwrap();
            }
            assert_migration_schema(&before, from);
            let old_schema = profile_rows(&before, MIGRATION_OBJECTS);
            let old_rows = table_rows(&before);
            drop(before);

            let guard = platform.lifetime.acquire_instance().unwrap();
            let upgraded = Store::open(paths, &guard).unwrap();
            assert_table_rows(&upgraded.connection, 54, &old_rows);
            assert_eq!(
                profile_rows(&upgraded.connection, MIGRATION_OBJECTS),
                profile_rows(&fresh.connection, MIGRATION_OBJECTS)
            );
            let strict: bool = upgraded
                .connection
                .query_row(
                    "SELECT strict FROM pragma_table_list WHERE name = 'codex_task_starts'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(strict);
            assert!(upgraded.codex_task_starts().unwrap().is_empty());

            let copies = assert_migration_backups(&upgraded, steps);
            let backup = connect(&copies[0], OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_table_rows(&backup, from, &old_rows);
            assert_eq!(profile_rows(&backup, MIGRATION_OBJECTS), old_schema);
            drop(backup);

            let upgraded_rows = table_rows(&upgraded.connection);
            drop(upgraded);
            let reopened = Store::open(paths, &guard).unwrap();
            assert_table_rows(&reopened.connection, 54, &upgraded_rows);
            if from == 49 {
                assert_eq!(assert_migration_backups(&reopened, steps), copies);
            } else {
                assert_eq!(kept_versions(paths), [42, 49, 50, 51, 52, 53]);
            }
        }
    }

    #[test]
    fn a_failed_step_50_preserves_and_can_reopen_the_v49_store() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let database = paths.dirs().state.join(DATABASE);
        let before = populated_profile_store(paths, 49);
        before
            .execute("CREATE INDEX codex_task_starts_home ON projects(name)", [])
            .unwrap();
        let old_schema = profile_rows(&before, MIGRATION_OBJECTS);
        let old_rows = table_rows(&before);
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let status = refused_open(paths, &guard);
        assert_eq!(status.state, StoreState::MigrationFailed);
        assert_eq!(status.schema_version, Some(49));
        let backup = PathBuf::from(status.last_backup.unwrap());
        assert_eq!(verify_backup(&backup, Some(49)).unwrap(), Verdict::Valid);
        assert_stored_rows(&backup, 49, &old_rows);
        let failed = connect(&database, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        assert_table_rows(&failed, 49, &old_rows);
        assert_eq!(profile_rows(&failed, MIGRATION_OBJECTS), old_schema);
        failed
            .execute("DROP INDEX codex_task_starts_home", [])
            .unwrap();
        drop(failed);

        let upgraded = Store::open(paths, &guard).unwrap();
        assert_table_rows(&upgraded.connection, 54, &old_rows);
        assert!(upgraded.codex_task_starts().unwrap().is_empty());
        assert!(!backup.exists());
        assert_eq!(kept_versions(paths), [49, 50, 51, 52, 53]);
        let (_, retained_v49) = &kept_backups(paths)[0];
        assert_stored_rows(retained_v49, 49, &old_rows);
        let successful = PathBuf::from(upgraded.status().unwrap().last_backup.unwrap());
        assert_stored_rows(&successful, 53, &old_rows);
        assert_ne!(successful, backup);
    }

    #[test]
    fn a_failed_step_51_preserves_and_can_reopen_the_v50_store() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let database = paths.dirs().state.join(DATABASE);
        let before = populated_profile_store(paths, 50);
        let old_rows = table_rows(&before);
        // A column of the step's own name stops the step. The rows are read before it, and the
        // stopped store is compared by hand: the schema helper expects that column from 51 only.
        before
            .execute(
                "ALTER TABLE task_assignments ADD COLUMN review_slot TEXT",
                [],
            )
            .unwrap();
        let old_schema = profile_rows(&before, MIGRATION_OBJECTS);
        drop(before);
        let unchanged = |connection: &Connection| {
            let version: i64 = connection
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(version, 50);
            for (sql, rows) in &old_rows {
                assert_eq!(&sorted_rows(connection, sql), rows, "{sql}");
            }
            assert_eq!(profile_rows(connection, MIGRATION_OBJECTS), old_schema);
        };

        let guard = platform.lifetime.acquire_instance().unwrap();
        let status = refused_open(paths, &guard);
        assert_eq!(status.state, StoreState::MigrationFailed);
        assert_eq!(status.schema_version, Some(50));
        let backup = PathBuf::from(status.last_backup.unwrap());
        assert_eq!(verify_backup(&backup, Some(50)).unwrap(), Verdict::Valid);
        unchanged(&connect(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap());
        let failed = connect(&database, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        unchanged(&failed);
        failed
            .execute("ALTER TABLE task_assignments DROP COLUMN review_slot", [])
            .unwrap();
        drop(failed);

        let upgraded = Store::open(paths, &guard).unwrap();
        assert_table_rows(&upgraded.connection, 54, &old_rows);
        assert!(backup.exists());
        assert_eq!(kept_versions(paths), [50, 50, 51, 52, 53]);
        let successful = PathBuf::from(upgraded.status().unwrap().last_backup.unwrap());
        assert_stored_rows(&successful, 53, &old_rows);
        assert_ne!(successful, backup);
    }

    #[test]
    fn a_v37_role_keeps_its_account_and_has_no_local_destination() {
        use rusqlite::types::Value;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = table_rows(&populated_profile_store(paths, 37));
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
        assert_eq!(
            profile_rows(&store.connection, "SELECT local FROM roles"),
            vec![vec![Value::Null]]
        );
        let backups = assert_migration_backups(
            &store,
            &[
                (37, 38),
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        assert_stored_rows(&backups[0], 37, &old);
    }

    fn assert_reopened_v38_backups(paths: &dyn Paths, store: &Store, original: &[PathBuf]) {
        assert_eq!(kept_versions(paths), [38, 49, 50, 51, 52, 53]);
        let kept = kept_backups(paths);
        assert_eq!(
            kept.iter().map(|(_, path)| path).collect::<Vec<_>>(),
            original[..1]
                .iter()
                .chain(&original[11..])
                .collect::<Vec<_>>()
        );
        for (version, path) in kept {
            assert_eq!(verify_backup(&path, Some(version)).unwrap(), Verdict::Valid);
        }
        assert!(!store.status().unwrap().last_backup_missing);
    }

    #[test]
    fn version_40_reserves_distinct_labels_and_keeps_saved_role_names() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 38);
        before
            .execute_batch(
                "UPDATE roles SET title = 'ПМ', seat = 'pm', session = NULL WHERE id = 'r';
             UPDATE terminals SET title_user = 'ПМ' WHERE id = 't';",
            )
            .unwrap();
        let row = "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
                   VALUES (?1,'p',?1,?2,'codex','waiting_input',?3,?3)";
        for (key, title, time) in [
            ("reserved", "Lead", 1),
            ("legacy-first", "Лид", 2),
            ("legacy-second", "Лид", 2),
            ("custom", "Лид проекта", 3),
        ] {
            before.execute(row, params![key, title, time]).unwrap();
        }
        drop(before);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        store
            .connection
            .execute(row, params!["typed", "Лид", 4])
            .unwrap();
        let rows_after_upgrade = table_rows(&store.connection);
        let backups_after_upgrade = assert_migration_backups(
            &store,
            &[
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        drop(store);
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &rows_after_upgrade);
        assert_reopened_v38_backups(paths, &store, &backups_after_upgrade);
        let titles = store
            .connection
            .prepare("SELECT id, key, title, legacy_title FROM roles WHERE id <> 'r' ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            titles
                .iter()
                .map(|(id, key, title, label)| {
                    (id.as_str(), key.as_str(), title.as_str(), label.as_deref())
                })
                .collect::<Vec<_>>(),
            [
                ("custom", "custom", "Лид проекта", None),
                ("legacy-first", "legacy-first", "Лид", Some("Lead 2")),
                ("legacy-second", "legacy-second", "Лид", Some("Lead 3")),
                ("reserved", "reserved", "Lead", None),
                ("typed", "typed", "Лид", None),
            ],
        );

        let projects = platform.paths.canonicalize(root.path()).unwrap();
        let service = crate::supervisor::Service::new(
            platform,
            guard,
            projects,
            crate::ipc::default_limits(),
            crate::pty::Manager::new(4096, 10, std::time::Duration::from_secs(1)),
        )
        .unwrap();
        let persisted = serde_json::to_value(store.role("r").unwrap().unwrap()).unwrap();
        assert_eq!(persisted["title"], "ПМ");
        assert_eq!(persisted["legacy_title"], "PM");
        let terminal = store.terminal("t").unwrap().unwrap();
        let generations = store.generations(Some("t")).unwrap();
        let shown = service
            .pty
            .view(&service, &store, terminal, &generations)
            .unwrap();
        let wire = serde_json::to_value(shown).unwrap();
        assert_eq!(wire["title"], "PM");
        assert_eq!(wire["title_user"], "ПМ");
    }

    #[test]
    fn version_40_assigns_live_role_titles_before_removed_roles() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 38);
        for (id, title, created_at, removed_at) in [
            ("old-development", "Разработка", 1, Some(2)),
            ("old-lead", "Lead", 1, Some(2)),
            ("development", "Разработка", 3, None),
            ("lead", "Лид", 3, None),
        ] {
            before
                .execute(
                    "INSERT INTO roles (id, project_id, key, title, client, state,
                                        created_at, updated_at, removed_at)
                     VALUES (?1, 'p', ?1, ?2, 'codex', 'waiting_input', ?3, ?3, ?4)",
                    params![id, title, created_at, removed_at],
                )
                .unwrap();
        }
        drop(before);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_eq!(store.status().unwrap().schema_version, Some(54));
        for (id, saved, legacy, removed) in [
            ("development", "Разработка", Some("Development"), false),
            ("lead", "Лид", Some("Lead"), false),
            ("old-development", "Разработка", Some("Development 2"), true),
            ("old-lead", "Lead", None, true),
        ] {
            let role = store.role_record(id, true).unwrap().unwrap();
            assert_eq!(role.title, saved, "{id}");
            assert_eq!(role.legacy_title.as_deref(), legacy, "{id}");
            assert_eq!(role.removed_at.is_some(), removed, "{id}");
        }
    }

    #[test]
    fn step_40_backfills_an_existing_v38_role() {
        check_step_40_role_names(false);
    }

    #[test]
    fn step_40_reserves_titles_for_people_who_used_v39() {
        check_step_40_role_names(true);
    }

    fn check_step_40_role_names(used_v39: bool) {
        use crate::wire::agents::{
            AccountClient, AdapterBoundBy, AdapterSession, AdapterVerification,
        };

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 38);
        let session = AdapterSession {
            client: AccountClient::Codex,
            id: Some("fixture-session".into()),
            bound_by: Some(AdapterBoundBy::Launch),
            verification: AdapterVerification::Verified,
            resumable: true,
            bound_at: Some(Some(crate::supervisor::timestamp(1))),
        };
        before
            .execute(
                "UPDATE roles SET title = 'Разработка', session = ?1 WHERE id = 'r'",
                [serde_json::to_string(&session).unwrap()],
            )
            .unwrap();
        drop(before);
        if used_v39 {
            let released = update_to(paths, 39);
            let label: Option<String> = released
                .query_row("SELECT legacy_title FROM roles WHERE id = 'r'", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(label, None, "the released step 39 leaves the column empty");
            for (id, title) in [
                ("new-development", "Development"),
                ("new-custom", "Разработка инфраструктуры"),
            ] {
                released
                    .execute(
                        "INSERT INTO roles (id, project_id, key, title, client, state,
                                            created_at, updated_at)
                         VALUES (?1, 'p', ?1, ?2, 'codex', 'never_started', 10, 10)",
                        params![id, title],
                    )
                    .unwrap();
            }
        }

        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        let check = |store: &Store| {
            let old = store.role("r").unwrap().unwrap();
            assert_eq!(old.title, "Разработка");
            let assigned = if used_v39 {
                "Development 2"
            } else {
                "Development"
            };
            assert_eq!(old.shown_title(), assigned);
            if used_v39 {
                for (id, title) in [
                    ("new-development", "Development"),
                    ("new-custom", "Разработка инфраструктуры"),
                ] {
                    let role = store.role(id).unwrap().unwrap();
                    assert_eq!(role.title, title);
                    assert_eq!(role.shown_title(), title);
                }
            }
            let roles = store.roles(Some("p"), false).unwrap();
            let names: std::collections::HashSet<_> =
                roles.iter().map(|role| role.shown_title()).collect();
            assert_eq!(names.len(), roles.len());
            assert_eq!(store.status().unwrap().schema_version, Some(54));
        };
        check(&store);
        let backups = assert_migration_backups(
            &store,
            &[
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        let before_step_40 = connect(&backups[1], OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let original: (String, Option<String>) = before_step_40
            .query_row(
                "SELECT title, legacy_title FROM roles WHERE id = 'r'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(original, ("Разработка".into(), None));
        drop(before_step_40);
        drop(store);
        check(&Store::open(paths, &guard).unwrap());
    }

    #[test]
    fn a_v38_dispatch_queue_keeps_all_rows_and_can_hold_an_idle_lead() {
        use rusqlite::types::Value;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let before = populated_profile_store(paths, 38);
        before.execute_batch(
            "INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,
                                created_at,opened_at,updated_at)
             VALUES ('task','p','P-1','Retain the task','routine','open','created','{\"kind\":\"owner\"}',1,1,1);
             INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
             VALUES ('assigned','task','r','work',1,'{\"kind\":\"owner\"}',1);",
        ).unwrap();
        for state in ["queued", "admitted", "refused", "withdrawn", "superseded"] {
            before.execute(
                "INSERT INTO task_dispatch_queue (op_id,task_id,dispatcher,principal,target_role_id,
                         target_generation,purpose,attempt,args,created_at,superseded_at,state,
                         reason,assignment_id,approval_revision,launch_op_id,error)
                 VALUES (?1,'task','{\"kind\":\"owner\"}','{\"kind\":\"owner\"}','r',
                         1,'work',2,'{\"task_id\":\"task\",\"to\":{\"kind\":\"role\",\"role_id\":\"r\"},\"purpose\":\"work\"}',3,?2,?1,
                         ?3,?4,'revision',?5,?6)",
                params![
                    state,
                    (state == "superseded").then_some(4),
                    (state == "queued").then_some("approval_pending"),
                    (state == "admitted").then_some("assigned"),
                    (state == "admitted").then_some("launch"),
                    (state == "refused").then_some(r#"{"code":"not_idle","message":"The agent is busy","retryable":true}"#)
                ],
            ).unwrap();
        }
        let saved = table_rows(&before);
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_eq!(
            store.status().unwrap().schema_version,
            Some(54),
            "the existing v38 dispatch queue must survive the upgrade"
        );
        assert_table_rows(&store.connection, 54, &saved);
        assert_eq!(
            profile_rows(
                &store.connection,
                "SELECT idle_input FROM task_dispatch_queue"
            ),
            vec![vec![Value::Null]; 5]
        );
        let backups = assert_migration_backups(
            &store,
            &[
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        assert_stored_rows(&backups[0], 38, &saved);
        let lead = "INSERT INTO task_dispatch_queue
            (op_id, task_id, dispatcher, principal, target_role_id, target_generation,
             purpose, attempt, args, created_at, state, approval_revision, idle_input)
            VALUES ('lead-dispatch','task','{\"kind\":\"owner\"}','{\"kind\":\"owner\"}','r',2,
                     'lead',1,'{}',5,'queued','lead-revision',42)";
        let error = store.connection.execute(lead, []).unwrap_err();
        assert_eq!(
            error.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE,
            "v39 must keep the unique active dispatch index"
        );
        store
            .connection
            .execute(
                "UPDATE task_dispatch_queue SET state = 'superseded' WHERE state = 'queued'",
                [],
            )
            .unwrap();
        store.connection.execute(lead, []).unwrap();
        assert_eq!(
            profile_rows(
                &store.connection,
                "SELECT idle_input FROM task_dispatch_queue WHERE purpose = 'lead'"
            ),
            vec![vec![Value::Integer(42)]]
        );
        drop(store);
        let reopened = Store::open(paths, &guard).unwrap();
        assert_eq!(reopened.status().unwrap().schema_version, Some(54));
        assert_eq!(
            profile_rows(
                &reopened.connection,
                "SELECT idle_input FROM task_dispatch_queue WHERE purpose = 'lead'"
            ),
            vec![vec![Value::Integer(42)]]
        );
        assert_reopened_v38_backups(paths, &reopened, &backups);
    }

    const DISPATCH_QUEUE_ROWS: &str = "SELECT * FROM task_dispatch_queue ORDER BY op_id";
    const MIGRATION_OBJECTS: &str =
        "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY name";
    const STEP_44_OBJECTS: &str = "SELECT name FROM sqlite_schema WHERE name IN (
        'role_person_stops', 'clear_person_stop_on_role_removal',
        'task_dispatch_queue_v44', 'task_dispatch_queue_target')";

    fn populated_v43_dispatch_queue(paths: &dyn Paths) -> Connection {
        let connection = populated_profile_store(paths, 43);
        connection
            .execute_batch(
                r#"INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,
                                      created_at,opened_at,updated_at)
                   VALUES ('task','p','P-1','Retain the task','routine','open','created',
                           '{"kind":"owner"}',1,1,1);
                   INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
                   VALUES ('assigned','task','r','work',1,'{"kind":"owner"}',2);"#,
            )
            .unwrap();
        for (attempt, state, purpose) in [
            (1, "admitted", "work"),
            (2, "refused", "review"),
            (3, "withdrawn", "work"),
            (4, "superseded", "review"),
            (5, "queued", "lead"),
        ] {
            connection
                .execute(
                    r#"INSERT INTO task_dispatch_queue (
                         op_id,task_id,dispatcher,principal,target_role_id,target_generation,purpose,
                         attempt,args,created_at,superseded_at,state,reason,assignment_id,
                         approval_revision,launch_op_id,error,idle_input)
                       VALUES (?1,'task','{"kind":"role","role_id":"r"}','{"kind":"owner"}',
                               'r',1,?2,?3,?4,?5,?6,?1,?7,?8,?9,?10,?11,?12)"#,
                    params![
                        state,
                        purpose,
                        attempt,
                        format!(r#"{{"note":"dispatch {attempt}"}}"#),
                        10 + attempt,
                        (state == "superseded").then_some(20),
                        (state == "queued").then_some("approval_pending"),
                        (state == "admitted").then_some("assigned"),
                        format!("revision-{attempt}"),
                        (state == "admitted").then_some("launch"),
                        (state == "refused").then_some(
                            r#"{"code":"not_idle","message":"The agent is busy","retryable":true}"#,
                        ),
                        (state == "queued").then_some(42),
                    ],
                )
                .unwrap();
        }
        connection
    }

    #[test]
    fn step_44_preserves_every_v43_queue_field_through_restore_and_reupgrade() {
        use rusqlite::types::Value;

        const HOLDS: &str = "SELECT role_id, operation_id, stopped_at, actor, device_id
                             FROM role_person_stops ORDER BY role_id";
        const HOLD_QUEUE: &str = "UPDATE task_dispatch_queue SET reason = 'stopped_by_person'
                                  WHERE op_id = 'queued'";
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let db = paths.dirs().state.join(DATABASE);
        let before = populated_v43_dispatch_queue(paths);
        let schema = profile_rows(&before, MIGRATION_OBJECTS);
        let queue = profile_rows(&before, DISPATCH_QUEUE_ROWS);
        assert_eq!(queue.len(), 5);
        assert!(queue.iter().all(|row| row.len() == 18));
        for column in 0..18 {
            assert!(queue.iter().any(|row| row[column] != Value::Null));
        }
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_migration_schema(&store.connection, 54);
        assert_eq!(profile_rows(&store.connection, DISPATCH_QUEUE_ROWS), queue);
        assert!(profile_rows(&store.connection, HOLDS).is_empty());
        let backup = assert_migration_backups(
            &store,
            &[
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        )
        .remove(0);
        {
            let backup = connect(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_migration_schema(&backup, 43);
            assert_eq!(profile_rows(&backup, MIGRATION_OBJECTS), schema);
            assert_eq!(profile_rows(&backup, DISPATCH_QUEUE_ROWS), queue);
        }

        // Give the upgraded image a hold and a queue reason that the v43 snapshot cannot store.
        store
            .connection
            .execute_batch(
                "INSERT INTO role_person_stops (role_id, operation_id, stopped_at, actor, device_id)
                 VALUES ('r', 'stop-op', 25, 'phone', 'fixture-phone');",
            )
            .unwrap();
        assert_eq!(store.connection.execute(HOLD_QUEUE, []).unwrap(), 1);
        let held_queue = profile_rows(&store.connection, DISPATCH_QUEUE_ROWS);
        let holds = profile_rows(&store.connection, HOLDS);
        assert_eq!(holds.len(), 1);
        assert_ne!(held_queue, queue);
        drop(store);
        drop(guard);

        let archive = restoration::restore(
            paths,
            platform.lifetime.as_ref(),
            &backup,
            Duration::from_secs(1),
        )
        .unwrap();
        let archived = connect(&archive.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_migration_schema(&archived, 54);
        assert_eq!(profile_rows(&archived, DISPATCH_QUEUE_ROWS), held_queue);
        assert_eq!(profile_rows(&archived, HOLDS), holds);
        drop(archived);

        let restored = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        assert_migration_schema(&restored, 43);
        assert_eq!(profile_rows(&restored, MIGRATION_OBJECTS), schema);
        let rejected = restored.execute(HOLD_QUEUE, []).unwrap_err();
        assert_eq!(
            rejected.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_CONSTRAINT_CHECK,
        );
        assert_eq!(profile_rows(&restored, DISPATCH_QUEUE_ROWS), queue);
        drop(restored);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let reopened = Store::open(paths, &guard).unwrap();
        assert_migration_schema(&reopened.connection, 54);
        assert_eq!(
            profile_rows(&reopened.connection, DISPATCH_QUEUE_ROWS),
            queue
        );
        assert!(profile_rows(&reopened.connection, HOLDS).is_empty());
    }

    #[test]
    fn step_44_failed_queue_rebuild_leaves_v43_intact_and_its_backup_usable() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let db = paths.dirs().state.join(DATABASE);
        let before = populated_v43_dispatch_queue(paths);
        // The fixture's foreign key blocks DROP TABLE after the rebuild has copied the queue.
        before
            .execute_batch(
                "CREATE TABLE queue_rebuild_guard (
                     op_id TEXT NOT NULL REFERENCES task_dispatch_queue(op_id) ON DELETE RESTRICT
                 ) STRICT;
                 INSERT INTO queue_rebuild_guard VALUES ('queued');",
            )
            .unwrap();
        assert_migration_schema(&before, 43);
        let schema = profile_rows(&before, MIGRATION_OBJECTS);
        let rows = table_rows(&before);
        let backups = profile_rows(&before, "SELECT * FROM backups");
        drop(before);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let Err(StoreError::Open { status, cause, .. }) = Store::open(paths, &guard) else {
            panic!("the foreign key must stop the queue rebuild");
        };
        assert_eq!(status.state, StoreState::MigrationFailed);
        assert_eq!(status.schema_version, Some(43));
        let error = match *cause {
            StoreError::Sqlite(error) => error,
            other => panic!("expected the queue rebuild's SQLite constraint failure: {other}"),
        };
        assert_eq!(
            error.sqlite_error_code(),
            Some(ErrorCode::ConstraintViolation),
        );
        assert!(
            error.to_string().contains("FOREIGN KEY constraint failed"),
            "{error}",
        );

        let assert_original = |path: &Path| {
            let original = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert!(profile_rows(&original, STEP_44_OBJECTS).is_empty());
            assert_eq!(profile_rows(&original, MIGRATION_OBJECTS), schema);
            assert_table_rows(&original, 43, &rows);
            assert_eq!(profile_rows(&original, "SELECT * FROM backups"), backups);
        };
        assert_original(&db);
        let backup = PathBuf::from(status.last_backup.unwrap());
        assert_eq!(backup_version(&backup), Some(43));
        assert_eq!(verify_backup(&backup, Some(43)).unwrap(), Verdict::Valid);
        assert_original(&backup);
        drop(guard);

        restoration::restore(
            paths,
            platform.lifetime.as_ref(),
            &backup,
            Duration::from_secs(1),
        )
        .unwrap();
        assert_original(&db);
    }

    /// Every project keeps the accounts it had: none of them starts to work on all by itself, from
    /// whichever version its store comes.
    #[test]
    fn an_older_project_does_not_work_on_all_accounts_after_the_update() {
        for version in [38, 39, 40] {
            let root = tempfile::tempdir().unwrap();
            let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
            let paths = platform.paths.as_ref();
            let older = populated_profile_store(paths, version);
            older
                .execute(
                    "INSERT INTO project_account_settings (project_id, plan_mode)
                     VALUES ('p', 'managed')
                     ON CONFLICT (project_id) DO UPDATE SET plan_mode = 'managed'",
                    [],
                )
                .unwrap();
            let listed = |connection: &Connection| -> Vec<(String, i64)> {
                connection
                    .prepare(
                        "SELECT account_id, position FROM project_accounts
                         WHERE project_id = 'p' ORDER BY position",
                    )
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap()
            };
            let before = listed(&older);
            assert_eq!(before.len(), 2, "version {version}");
            drop(older);
            let guard = platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(paths, &guard).unwrap();
            assert_eq!(store.status().unwrap().schema_version, Some(54));
            let saved = store.project_account_plan("p").unwrap();
            assert_eq!(
                saved.mode,
                crate::store::account_plan::AccountPlanMode::Managed,
                "version {version}"
            );
            assert_eq!(saved.plan.accounts, None, "version {version}");
            assert_eq!(listed(&store.connection), before, "version {version}");
        }
    }

    #[test]
    fn a_populated_v36_store_keeps_usage_with_unknown_execution_location() {
        use rusqlite::types::Value;

        use crate::{
            ipc,
            pty::Manager,
            supervisor::{Service, now},
            wire::usage::{UsageDimension, UsageModelsArgs, UsagePeriod, UsageSpendArgs},
        };

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = {
            let connection = populated_profile_store(paths, 36);
            let hour = now().div_euclid(3_600_000) * 3_600_000 - 3_600_000;
            connection
                .execute("UPDATE usage_buckets SET hour = ?1", [hour])
                .unwrap();
            table_rows(&connection)
        };
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
        assert_eq!(
            profile_rows(&store.connection, "SELECT local_engine FROM usage_buckets"),
            vec![vec![Value::Null]]
        );
        let backups = assert_migration_backups(
            &store,
            &[
                (36, 37),
                (37, 38),
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        assert_stored_rows(&backups[0], 36, &old);

        let projects = paths.canonicalize(root.path()).unwrap();
        let service = Service::new(
            platform,
            guard,
            projects,
            ipc::default_limits(),
            Manager::new(2_097_152, 1000, Duration::from_secs(3)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(std::sync::Arc::new(std::sync::Mutex::new(store)));
        let spend = service
            .usage_spend(&UsageSpendArgs {
                period: UsagePeriod::Day,
                by: UsageDimension::Model,
                filter: None,
                limit: None,
                matrix: None,
                task_kinds: None,
            })
            .unwrap();
        assert!(spend.local.is_empty());
        assert_eq!(spend.total.counted_tokens, 15);
        assert_eq!(spend.total.equivalent.unpriced_tokens, 17);
        let models = service
            .usage_models(
                &UsageModelsArgs {
                    period: UsagePeriod::Day,
                    filter: None,
                },
                false,
            )
            .unwrap();
        assert!(!models.contains_key("local"));
        assert_eq!(models["models"][0]["model"], "fixture-model");
        assert_eq!(models["models"][0]["counted_tokens"], 15);
    }

    #[test]
    fn a_filled_v34_store_keeps_every_row_and_gains_empty_places_for_the_steps() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = {
            // The rows of the fixture fit up to v32.
            let connection = populated_profile_store(paths, 32);
            install_v33(&connection).unwrap();
            install_v34(&connection).unwrap();
            connection.pragma_update(None, "user_version", 34).unwrap();
            connection
                .execute_batch(
                    "UPDATE projects SET task_policy = '{\"prefix\":\"SHOP\"}';
                     INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,
                         created_at,opened_at,updated_at)
                     VALUES ('task','p','SHOP-1','Keep it','critical','open','worker','{}',3,3,4);
                     INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
                     VALUES ('assignment','task','r','work',1,'{}',3);
                     INSERT INTO task_events (task_id,project_id,kind,by_actor,at)
                     VALUES ('task','p','created','{}',3);",
                )
                .unwrap();
            table_rows(&connection)
        };
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, SCHEMA_VERSION, &old);
        for (table, column) in [
            ("projects", "strictness"),
            ("tasks", "not_done"),
            ("tasks", "strictness"),
            ("tasks", "target"),
            ("task_assignments", "strictness"),
        ] {
            assert_eq!(
                profile_rows(&store.connection, &format!("SELECT {column} FROM {table}")),
                [[rusqlite::types::Value::Null]],
                "{table}.{column}"
            );
        }
        assert!(store.strict_branches("p").unwrap().is_empty());
        check_foreign_keys(&store.connection).unwrap();
    }

    #[test]
    fn a_filled_v34_store_gets_only_the_empty_column_for_what_a_return_left_out() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = {
            // The rows of the fixture fit up to v32.
            let connection = populated_profile_store(paths, 32);
            install_v33(&connection).unwrap();
            install_v34(&connection).unwrap();
            connection.pragma_update(None, "user_version", 34).unwrap();
            connection
                .execute_batch(
                    "INSERT INTO tasks (id,project_id,key,title,kind,body,words,state,last_step,
                         created_by,created_at,opened_at,updated_at)
                     VALUES ('k','p','SHOP-1','Search','implementation','Body',
                         '[{\"text\":\"With an export\"}]','open','worker','{\"kind\":\"core\"}',1,1,1);",
                )
                .unwrap();
            table_rows(&connection)
        };
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
        assert_eq!(
            profile_rows(&store.connection, "SELECT not_done FROM tasks"),
            vec![vec![rusqlite::types::Value::Null]]
        );
        let backups = assert_migration_backups(
            &store,
            &[
                (34, 35),
                (35, 36),
                (36, 37),
                (37, 38),
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        assert_stored_rows(&backups[0], 34, &old);
    }

    #[test]
    fn profile_history_preserves_v27_bindings_and_restores_the_verified_backup() {
        check_profile_history_upgrade(27);
    }

    #[test]
    fn profile_history_preserves_v28_bindings_and_restores_the_verified_backup() {
        check_profile_history_upgrade(28);
    }

    #[test]
    fn profile_history_preserves_v29_bindings_and_restores_the_verified_backup() {
        check_profile_history_upgrade(29);
    }

    #[test]
    fn a_failed_profile_history_step_leaves_the_v29_store_as_it_was() {
        const LIVE_HOME_INDEX: &str =
            "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = 'accounts_live_home'";
        // The unique index already refuses a second live account on a home, so the fixture has to
        // replace it to get one.
        let two_live = (
            "DROP INDEX accounts_live_home;
             CREATE INDEX accounts_live_home ON accounts(client, home_canonical);
             UPDATE accounts SET removed_at = NULL WHERE id = 'removed';",
            "UPDATE accounts SET removed_at = 7 WHERE id = 'removed';",
        );
        // Here the statements of the step succeed and the check after them fails.
        let orphan = (
            "PRAGMA foreign_keys = OFF; UPDATE role_accounts SET account_id = 'absent';",
            "UPDATE role_accounts SET account_id = 'original';",
        );
        for (from, (damage, repair), unique) in [
            (27, two_live, true),
            (29, two_live, true),
            (29, orphan, false),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
            let paths = platform.paths.as_ref();
            let db = paths.dirs().state.join(DATABASE);
            let (expected, index) = {
                let old = populated_profile_store(paths, from);
                old.execute_batch(damage).unwrap();
                (table_rows(&old), profile_rows(&old, LIVE_HOME_INDEX))
            };
            assert_eq!(index.len(), 1);
            let assert_kept = |path: &Path, version: u64| {
                let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
                let actual: i64 = connection
                    .pragma_query_value(None, "user_version", |row| row.get(0))
                    .unwrap();
                assert_eq!(u64::try_from(actual).unwrap(), version);
                assert!(
                    connection
                        .prepare("SELECT profile_retired FROM accounts")
                        .is_err()
                );
                assert_eq!(profile_rows(&connection, LIVE_HOME_INDEX), index);
                // The failed step left no entry of its own backup.
                assert!(
                    profile_rows(
                        &connection,
                        "SELECT 1 FROM backups WHERE from_version = 29 AND to_version = 30"
                    )
                    .is_empty()
                );
                for (sql, rows) in &expected {
                    assert_eq!(&sorted_rows(&connection, sql), rows, "{sql}");
                }
            };
            let guard = platform.lifetime.acquire_instance().unwrap();
            // A second start meets the same store and fails the same way.
            for _ in 0..2 {
                let Err(StoreError::Open { status, cause, .. }) = Store::open(paths, &guard) else {
                    panic!("step 30 must refuse this store");
                };
                assert_eq!(status.state, StoreState::MigrationFailed);
                assert_eq!(status.schema_version, Some(29));
                if unique {
                    assert!(matches!(
                        &*cause,
                        StoreError::Sqlite(rusqlite::Error::SqliteFailure(error, _))
                            if error.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                    ));
                } else {
                    assert!(matches!(
                        &*cause,
                        StoreError::InvalidData("migration failed the foreign key check")
                    ));
                }
                assert_kept(&db, 29);
                let backup = PathBuf::from(status.last_backup.unwrap());
                assert_eq!(verify_backup(&backup, Some(29)).unwrap(), Verdict::Valid);
                assert_kept(&backup, 29);
            }
            drop(guard);

            // A build that knows only `from` gets its own version back from the first backup.
            let first = fs::read_dir(paths.dirs().state.join(BACKUPS))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| backup_version(path) == Some(from))
                .unwrap();
            restoration::restore(
                paths,
                platform.lifetime.as_ref(),
                &first,
                Duration::from_secs(1),
            )
            .unwrap();
            assert_kept(&db, from);

            let repaired = {
                let connection = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
                connection.execute_batch(repair).unwrap();
                table_rows(&connection)
            };
            let guard = platform.lifetime.acquire_instance().unwrap();
            let store = Store::open(paths, &guard).unwrap();
            assert_table_rows(&store.connection, 54, &repaired);
            assert_second_live_account_refused(&store.connection);
        }
    }

    #[test]
    fn version_18_rebuild_preserves_accounts_roles_and_account_cleanup() {
        use crate::{
            store::Change,
            wire::accounts::{AccountClient, AccountKind, AccountSignIn},
        };
        use rusqlite::types::Value;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let state = &paths.dirs().state;
        paths.ensure_private_dir(state).unwrap();
        let db = state.join(DATABASE);
        paths.create_private_file(&db).unwrap();
        let rows = |connection: &Connection, table: &str| -> Vec<Vec<Value>> {
            let mut query = connection
                .prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))
                .unwrap();
            let columns = query.column_count();
            query
                .query_map([], |row| {
                    (0..columns).map(|column| row.get(column)).collect()
                })
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let objects = |connection: &Connection| -> Vec<Vec<Value>> {
            let mut query = connection
                .prepare(
                    "SELECT name, type, sql FROM sqlite_schema WHERE name IN
                 ('accounts_live_home','accounts_one_default','roles_live_key',
                  'terminals_role','control_account_changed') ORDER BY name",
                )
                .unwrap();
            query
                .query_map([], |row| Ok(vec![row.get(0)?, row.get(1)?, row.get(2)?]))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let tables = [
            "accounts",
            "roles",
            "terminals",
            "role_accounts",
            "terminal_accounts",
            "project_accounts",
            "control_overage",
        ];
        let legacy = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        super::task_store_fixture::legacy_schema(&legacy, 16);
        install_v17(&legacy).unwrap();
        legacy.pragma_update(None, "user_version", 17).unwrap();
        legacy.execute_batch(
            "INSERT INTO projects (id,key,name,path,canonical_path,common_dir,common_dir_file_id,
               file_id,default_branch,state,added_at,updated_at)
             VALUES ('p','project','Project','/project','/project','/project/.git','11:2',
               '11:1','main','ok',1,1);",
        ).unwrap();
        let sign_in = serde_json::to_string(&AccountSignIn::default()).unwrap();
        for (id, path, default) in [
            ("a", "/accounts/a", true),
            ("b", "/accounts/b", false),
            ("c", "/accounts/c", false),
        ] {
            legacy
                .execute(
                    "INSERT INTO accounts VALUES
                 (?1,'codex',?1,'subscription','possible',?2,?2,'11:3','ade','created',?3,
                  'ade',10,?4,11,12,NULL,83,1)",
                    params![id, path, default, sign_in],
                )
                .unwrap();
        }
        legacy.execute_batch(
            "INSERT INTO roles VALUES ('r','p','worker','Worker','codex','model','high',NULL,
               NULL,'[]','never_started',9,10,11,NULL,'First prompt','{}','worker',
               '{\"kind\":\"owner\"}','{}');
             INSERT INTO terminals
               (id,project_id,cwd,cwd_canonical,shell_program,shell_args,env_names,cols,rows,
                state,generation,position,created_at,updated_at,role_id)
               VALUES ('t','p','/project','/project','/bin/sh','[]','[]',80,24,'starting',1,0,1,1,'r');
             INSERT INTO role_accounts VALUES ('r','codex','a');
             INSERT INTO terminal_accounts VALUES ('t','codex','a','role');
             INSERT INTO project_accounts VALUES ('p','a',1,NULL);
             INSERT INTO control_overage VALUES ('p','a','possible',1),('p','b','possible',1),
                ('p','c','unknown',1);"
        ).unwrap();
        let expected = tables.map(|table| {
            let mut rows = rows(&legacy, table);
            if table == "accounts" {
                for row in &mut rows {
                    row.extend([
                        Value::Integer(0),
                        Value::Null,
                        Value::Integer(0),
                        Value::Null,
                        Value::Null,
                    ]);
                }
            }
            if table == "roles" {
                for row in &mut rows {
                    row.extend([
                        Value::Integer(0),
                        Value::Null,
                        Value::Null,
                        Value::Text("off".into()),
                        Value::Null,
                        Value::Null,
                        Value::Null,
                        Value::Null,
                    ]);
                }
            }
            if table == "project_accounts" {
                for row in &mut rows {
                    row.extend([Value::Null, Value::Null]);
                }
            }
            if table == "role_accounts" {
                for row in &mut rows {
                    row.push(Value::Null);
                }
            }
            rows
        });
        let normalize = |value: &Value| match value {
            Value::Text(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
            other => format!("{other:?}"),
        };
        let mut expected_objects = objects(&legacy);
        let live_home = expected_objects
            .iter_mut()
            .find(|object| matches!(&object[0], Value::Text(name) if name == "accounts_live_home"))
            .expect("the historical live-home index");
        let Value::Text(sql) = &mut live_home[2] else {
            panic!("the historical live-home index must have SQL");
        };
        assert!(sql.ends_with(" WHERE removed_at IS NULL"));
        sql.push_str(" AND profile_retired = 0");
        let schema_before: Vec<_> = expected_objects.iter().flatten().map(normalize).collect();
        drop(legacy);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        assert_eq!(store.status().unwrap().schema_version, Some(SCHEMA_VERSION));
        let backup = PathBuf::from(store.status().unwrap().last_backup.unwrap());
        assert!(matches!(
            verify_backup(&backup, Some(SCHEMA_VERSION - 1)).unwrap(),
            Verdict::Valid
        ));
        let rebuild_backup: String = store
            .connection
            .query_row(
                "SELECT path FROM backups WHERE from_version = 17 AND to_version = 18",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(matches!(
            verify_backup(&backup.with_file_name(rebuild_backup), Some(17)).unwrap(),
            Verdict::Valid
        ));
        assert_eq!(tables.map(|table| rows(&store.connection, table)), expected);
        let roles_sql: String = store
            .connection
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name = 'roles'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(roles_sql.contains(", legacy_title TEXT"), "{roles_sql}");
        assert_eq!(
            schema_before,
            objects(&store.connection)
                .iter()
                .flatten()
                .map(normalize)
                .collect::<Vec<_>>()
        );
        check_foreign_keys(&store.connection).unwrap();
        assert_eq!(
            store
                .connection
                .pragma_query_value(None, "foreign_keys", |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        let mut removed = store.account("a").unwrap().unwrap();
        removed.removed_at = Some(20);
        store.apply(&[Change::PutAccount(&removed)]).unwrap();
        let mut changed = store.account("b").unwrap().unwrap();
        changed.account.kind = AccountKind::ApiKey;
        changed.account.limit_ceiling_percent = None;
        store.apply(&[Change::PutAccount(&changed)]).unwrap();
        assert_eq!(
            rows(&store.connection, "control_overage"),
            vec![vec![
                Value::Text("p".into()),
                Value::Text("c".into()),
                Value::Text("unknown".into()),
                Value::Integer(1)
            ]]
        );
        for sql in [
            "UPDATE accounts SET kind = 'invalid' WHERE id = 'c'",
            "UPDATE accounts SET limit_ceiling_percent = 101 WHERE id = 'c'",
            "UPDATE accounts SET adapter_version = 0 WHERE id = 'c'",
            "UPDATE roles SET seat = 'invalid' WHERE id = 'r'",
        ] {
            assert!(store.connection.execute(sql, []).is_err());
        }
        store
            .connection
            .execute(
                "UPDATE accounts SET client = 'open_code2' WHERE id = 'c'",
                [],
            )
            .unwrap();
        assert_eq!(
            store.account("c").unwrap().unwrap().account.client,
            AccountClient::OpenCode2
        );
        store
            .connection
            .execute(
                "UPDATE accounts SET client = 'unknown_client' WHERE id = 'c'",
                [],
            )
            .unwrap();
        store
            .connection
            .execute(
                "UPDATE roles SET client = 'unknown_client' WHERE id = 'r'",
                [],
            )
            .unwrap();
        assert!(store.account("c").is_err());
        assert!(store.role("r").is_err());
        drop(store);
        let reread = Store::open(paths, &guard).unwrap();
        assert_eq!(
            reread.status().unwrap().last_backup.as_deref(),
            backup.to_str()
        );
        check_foreign_keys(&reread.connection).unwrap();
    }

    #[test]
    fn version_25_preserves_legacy_settings_and_snapshots_managed_plans() {
        use crate::{
            store::{
                Change,
                account_plan::{
                    AccountOverflowEntry, AccountPlan, AccountPlanMode, OverflowMaximum,
                },
            },
            wire::accounts::{AccountClient, AccountSignIn},
        };

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let state = &paths.dirs().state;
        paths.ensure_private_dir(state).unwrap();
        let db = state.join(DATABASE);
        paths.create_private_file(&db).unwrap();
        let legacy = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        super::task_store_fixture::legacy_schema(&legacy, 16);
        let transaction = legacy.unchecked_transaction().unwrap();
        for install in [
            install_v17,
            install_v18,
            install_v19,
            install_v20,
            install_v21,
            install_v22,
            install_v23,
            install_v24,
        ] {
            install(&transaction).unwrap();
        }
        transaction.pragma_update(None, "user_version", 24).unwrap();
        transaction.commit().unwrap();
        for id in ["first", "second", "fallback"] {
            legacy.execute(
                "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical,
                 home_file_id, home_location, home_origin, projection, sign_in, created_at, updated_at)
                 VALUES (?1, 'codex', ?1, 'subscription', ?1, ?1, '11:3', 'ade', 'created', 'none', ?2, 1, 1)",
                params![id, serde_json::to_string(&AccountSignIn::default()).unwrap()],
            ).unwrap();
        }
        legacy.execute_batch(
            "INSERT INTO projects (id,key,name,path,canonical_path,common_dir,common_dir_file_id,file_id,state,added_at,updated_at)
             VALUES ('p','project','Project','/project','/project','/project/.git','11:2','11:1','ok',1,1);
             INSERT INTO project_account_settings (project_id, auto_move, limit_share_percent)
             VALUES ('p',1,30);
             INSERT INTO project_accounts (project_id, account_id, position, spend_cap)
             VALUES ('p','second',0,NULL),('p','first',1,'{\"amount_minor\":1250,\"currency\":\"USD\",\"period\":\"month\"}');
             INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
             VALUES ('r','p','worker','Worker','codex','never_started',1,1);
             INSERT INTO role_accounts (role_id,client,account_id) VALUES ('r','codex','first');"
        ).unwrap();
        drop(legacy);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        assert_eq!(store.status().unwrap().schema_version, Some(54));
        let backup: String = store
            .connection
            .query_row(
                "SELECT path FROM backups WHERE from_version = 24 AND to_version = 25",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let backup = state.join(BACKUPS).join(backup);
        assert!(matches!(
            verify_backup(&backup, Some(24)).unwrap(),
            Verdict::Valid
        ));
        let original = store.project_accounts("p").unwrap();
        assert_eq!(original.limit_share_percent, Some(30));
        assert!(original.auto_move);
        assert_eq!(
            original
                .allowed
                .iter()
                .map(|entry| entry.account_id.as_str())
                .collect::<Vec<_>>(),
            ["second", "first"]
        );
        assert_eq!(
            original.allowed[1].spend_cap.as_ref().unwrap().amount_minor,
            1250
        );
        assert_eq!(
            store
                .role_account("r", AccountClient::Codex)
                .unwrap()
                .as_deref(),
            Some("first")
        );

        let draft = store.project_account_plan("p").unwrap();
        assert_eq!(draft.mode, AccountPlanMode::Legacy);
        assert_eq!(draft.revision, 0);
        assert!(
            draft
                .plan
                .allowed
                .iter()
                .all(|row| row.limit_share_percent.is_none())
        );
        let mut plan = draft.adoption_draft();
        assert!(plan.allowed.iter().all(
            |row| row.limit_share_percent == Some(30) && row.five_hour_share_percent.is_none()
        ));
        plan.allowed[0].limit_share_percent = None;
        plan.allowed[0].five_hour_share_percent = Some(0);
        plan.overflow.push(AccountOverflowEntry {
            account_id: "fallback".into(),
            client: Some(AccountClient::Codex),
            maximum: Some(OverflowMaximum {
                window: "codex.secondary".into(),
                max_percent: 90,
            }),
        });
        let mut phone = Store::open(paths, &guard).unwrap();
        assert_eq!(phone.project_account_plan("p").unwrap(), draft);
        let saved = store
            .replace_account_plan("p", draft.revision, plan.clone())
            .unwrap();
        assert_eq!(saved.mode, AccountPlanMode::Managed);
        assert_eq!(saved.plan, plan);
        assert_eq!(saved.legacy_policy, Some(original.clone()));
        assert!(matches!(
            phone.replace_account_plan("p", draft.revision, AccountPlan::default()),
            Err(StoreError::AccountPlanConflict { revision }) if revision == saved.revision
        ));
        assert!(matches!(
            store.replace_project_accounts(&original),
            Err(StoreError::ManagedAccountPlan)
        ));
        let mut invalid = plan.clone();
        invalid.overflow[0].account_id = "first".into();
        assert!(
            store
                .replace_account_plan("p", saved.revision, invalid)
                .is_err()
        );
        let mut invalid = plan.clone();
        invalid.allowed[0].five_hour_share_percent = Some(101);
        assert!(
            store
                .replace_account_plan("p", saved.revision, invalid)
                .is_err()
        );
        let mut invalid = plan.clone();
        invalid.overflow[0].client = Some(AccountClient::ClaudeCode);
        assert!(
            store
                .replace_account_plan("p", saved.revision, invalid)
                .is_err()
        );
        assert_eq!(store.project_account_plan("p").unwrap(), saved);

        let defaults = store.default_account_plan().unwrap();
        assert!(defaults.plan.is_none());
        let mut template = plan;
        template.auto_move = false;
        template.allowed[1].limit_share_percent = Some(50);
        let defaults = store
            .set_default_account_plan(defaults.revision, Some(template.clone()))
            .unwrap();
        let mut project = store.project("p").unwrap().unwrap();
        project.id = "q".into();
        project.key = "next-project".into();
        project.common_dir = paths.canonicalize(root.path()).unwrap();
        store
            .apply(&[
                Change::PutProject(&project),
                Change::SnapshotAccountPlan("q"),
            ])
            .unwrap();
        assert_eq!(defaults.plan.as_ref(), Some(&template));
        let mut copied = template;
        copied.auto_move = true; // The account template cannot replace the common limit policy.
        assert_eq!(store.project_account_plan("q").unwrap().plan, copied);
        assert_eq!(
            store.project_account_plan("p").unwrap().plan.allowed[1].limit_share_percent,
            Some(30)
        );

        store
            .set_default_account_plan(defaults.revision, None)
            .unwrap();
        let mut removed = store.account("first").unwrap().unwrap();
        let mut replacement = removed.clone();
        replacement.account.id = "replacement".into();
        removed.removed_at = Some(2);
        store
            .apply(&[
                Change::PutAccount(&removed),
                Change::ClearAccountPreferences("first"),
                Change::PutAccount(&replacement),
            ])
            .unwrap();
        assert!(store.account("first").unwrap().is_none());
        assert!(store.account("replacement").unwrap().is_some());
        assert_eq!(store.project_account_plan("q").unwrap().plan, copied);
        assert_eq!(store.project_account_plan("p").unwrap(), saved);

        let empty = store
            .replace_account_plan("p", saved.revision, AccountPlan::default())
            .unwrap();
        assert_eq!(empty.mode, AccountPlanMode::Managed);
        assert_eq!(empty.plan, AccountPlan::default());
        assert_eq!(empty.legacy_policy, Some(original));
        assert_eq!(phone.project_account_plan("p").unwrap(), empty);
    }

    #[test]
    fn migrated_v15_tasks_list_and_journal_decode_through_the_store() {
        use serde_json::{json, to_value};

        use super::task_board_v15::{self as fixture, ASSIGNMENT, CLOSED, OPEN, PROJECT, WORKER};
        use crate::wire::tasks::{
            TaskActor, TaskAssignmentState, TaskBoard, TaskBoardStatus, TaskCurrentHolder,
            TaskEventsArgs, TaskHolder, TaskListArgs, TaskListArgsState, TaskOutcome, TaskPurpose,
            TaskRef, TaskState, TaskStatus, TaskStep,
        };

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        paths.ensure_private_dir(&paths.dirs().state).unwrap();
        let db = paths.dirs().state.join(DATABASE);
        let legacy = Connection::open(&db).unwrap();
        task_store_fixture::legacy_schema(&legacy, 15);
        fixture::populate(&legacy);
        drop(legacy);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        let load = |id: &str| {
            store
                .task(&TaskRef::Id { task_id: id.into() })
                .unwrap()
                .unwrap()
        };
        let open = load(OPEN);
        let closed = load(CLOSED);
        let planner = TaskActor::Cli {
            session: "shop-planner".into(),
        };

        assert_eq!(open.created_by, planner);
        assert_eq!(open.summary.state, TaskState::Open);
        assert_eq!(open.summary.step, TaskStep::Worker);
        assert_eq!(open.summary.status, TaskStatus::Waiting);
        assert_eq!(open.summary.board, Some(TaskBoard::default()));
        assert_eq!(open.close, None);
        let holder = TaskHolder::Role {
            role_id: WORKER.into(),
        };
        assert_eq!(
            open.summary.holder,
            Some(TaskCurrentHolder {
                assignment_id: ASSIGNMENT.into(),
                holder: holder.clone(),
                purpose: TaskPurpose::Work,
            })
        );
        let assignments = store.task_assignments(OPEN).unwrap();
        assert_eq!(assignments.len(), 1);
        assert_eq!(assignments[0].id, ASSIGNMENT);
        assert_eq!(assignments[0].holder, holder);
        assert_eq!(assignments[0].state, TaskAssignmentState::Open);
        assert_eq!(assignments[0].by, planner);

        assert_eq!(closed.created_by, TaskActor::Owner);
        assert_eq!(closed.summary.state, TaskState::Closed);
        assert_eq!(closed.summary.step, TaskStep::Pm);
        assert_eq!(closed.summary.status, TaskStatus::Closed);
        assert_eq!(closed.summary.parent_id.as_deref(), Some(OPEN));
        assert_eq!(closed.summary.outcome, Some(TaskOutcome::Abandoned));
        assert_eq!(closed.summary.holder, None);
        assert_eq!(
            closed.summary.board,
            Some(TaskBoard {
                status: TaskBoardStatus::Done,
                ..TaskBoard::default()
            })
        );
        assert_eq!(to_value(&closed.close).unwrap(), fixture::close());
        assert_eq!(
            to_value(store.task_policy(PROJECT).unwrap()).unwrap(),
            fixture::policy()
        );

        let list = store
            .task_list(&TaskListArgs {
                project_id: PROJECT.into(),
                state: Some(TaskListArgsState::All),
                board: None,
                parent_id: None,
                holder: None,
                not_done: None,
                before: None,
                limit: None,
            })
            .unwrap();
        assert_eq!(list.tasks, [open.summary, closed.summary]);
        assert_eq!(list.next, None);

        let created = "2026-01-01T00:00:01.000Z";
        for (id, by, expected) in [
            (
                OPEN,
                planner,
                [
                    (
                        8,
                        "dispatched",
                        "2026-01-01T00:00:02.000Z",
                        json!({"assignment_id":ASSIGNMENT}),
                    ),
                    (7, "created", created, json!({})),
                ],
            ),
            (
                CLOSED,
                TaskActor::Owner,
                [
                    (
                        11,
                        "closed",
                        "2026-01-01T00:00:03.000Z",
                        json!({"note":"Duplicate request"}),
                    ),
                    (9, "created", created, json!({})),
                ],
            ),
        ] {
            let journal = store
                .task_events(&TaskEventsArgs {
                    task_id: id.into(),
                    before_n: None,
                    limit: None,
                })
                .unwrap();
            assert_eq!(journal.next, None);
            assert_eq!(journal.events.len(), expected.len());
            for (event, (n, kind, at, data)) in journal.events.iter().zip(expected) {
                assert_eq!(
                    to_value(event).unwrap(),
                    json!({
                        "n":n,"task_id":id,"project_id":PROJECT,"kind":kind,"by":by,"at":at,"data":data
                    })
                );
            }
        }
    }

    #[test]
    fn migrated_v16_keeps_legacy_sprint_references_and_task_history() {
        use super::task_board_v15::{self as fixture, ASSIGNMENT, CLOSED, OPEN, PROJECT};
        use crate::{
            ipc::Caller,
            store::Change,
            tasks::{record, sprints},
            wire::{
                sprints::{SprintAction, SprintCreateArgs},
                tasks::{
                    TaskBoardStatus, TaskEventsArgs, TaskListArgs, TaskRef, TaskState,
                    TaskUpdateArgs,
                },
            },
        };
        use serde_json::json;

        const LEGACY: &str = "01a254bc-f780-7000-8000-5eed00000006";
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let state = &paths.dirs().state;
        paths.ensure_private_dir(state).unwrap();
        let db = state.join(DATABASE);
        paths.create_private_file(&db).unwrap();
        let open = TaskRef::Id {
            task_id: OPEN.into(),
        };
        let reference = json!({"status":"in_progress","position":27,"assignees":[],
            "labels":["planned"],"sprint_id":LEGACY,"archived_at":null});
        {
            let before = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
            super::task_store_fixture::legacy_schema(&before, 16);
            fixture::populate(&before);
            before
                .execute(
                    "UPDATE tasks SET board = ?2 WHERE id = ?1",
                    params![OPEN, reference.to_string()],
                )
                .unwrap();
            before
                .execute(
                    "UPDATE task_events SET data = json_object('board', json(?1)) WHERE n = 7",
                    [reference.to_string()],
                )
                .unwrap();
        }

        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        let status = store.status().unwrap();
        assert_eq!(status.schema_version, Some(SCHEMA_VERSION));
        assert!(!status.last_backup_missing);
        let latest_backup = PathBuf::from(status.last_backup.unwrap());
        assert!(matches!(
            verify_backup(&latest_backup, Some(SCHEMA_VERSION - 1)).unwrap(),
            Verdict::Valid
        ));
        let legacy_backup: String = store
            .connection
            .query_row(
                "SELECT path FROM backups WHERE from_version = 16 AND to_version = 17",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let backup_path = latest_backup.with_file_name(legacy_backup);
        assert!(matches!(
            verify_backup(&backup_path, Some(16)).unwrap(),
            Verdict::Valid
        ));
        let backup = connect(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let original_board: String = backup
            .query_row("SELECT board FROM tasks WHERE id = ?1", [OPEN], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&original_board).unwrap(),
            reference
        );
        assert_eq!(
            backup
                .query_row("SELECT count(*) FROM task_events", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            4
        );

        let mut task = store.task(&open).unwrap().unwrap();
        let board = task.summary.board.as_ref().unwrap();
        assert_eq!(board.sprint_id, None);
        assert_eq!(board.legacy_sprint_id.as_deref(), Some(LEGACY));
        assert_eq!(board.position, 27);
        assert_eq!(board.labels, ["planned"]);
        assert_eq!(board.status, TaskBoardStatus::InProgress);
        assert_eq!(task.summary.state, TaskState::Open);
        assert_eq!(
            task.summary.holder.as_ref().unwrap().assignment_id,
            ASSIGNMENT
        );
        let closed = store
            .task(&TaskRef::Id {
                task_id: CLOSED.into(),
            })
            .unwrap()
            .unwrap();
        assert_eq!(closed.summary.state, TaskState::Closed);
        assert_eq!(closed.summary.parent_id.as_deref(), Some(OPEN));
        assert_eq!(closed.summary.board.unwrap().legacy_sprint_id, None);
        let mut history = store
            .task_events(&TaskEventsArgs {
                task_id: OPEN.into(),
                before_n: None,
                limit: None,
            })
            .unwrap()
            .events;
        assert_eq!(
            history.iter().map(|event| event.n).collect::<Vec<_>>(),
            [8, 7]
        );
        assert_eq!(
            serde_json::to_value(history.pop().unwrap().data.board.unwrap()).unwrap(),
            reference
        );
        let filter: TaskListArgs = serde_json::from_value(json!({
            "project_id":PROJECT,"board":{"sprint_id":LEGACY}
        }))
        .unwrap();
        assert_eq!(
            store.task_list(&filter).unwrap().tasks,
            [task.summary.clone()]
        );

        let edit = |store: &mut Store,
                    task: &mut crate::store::tasks::TaskRecord,
                    mut patch: serde_json::Value| {
            patch["task_id"] = json!(OPEN);
            let args: TaskUpdateArgs = serde_json::from_value(patch).unwrap();
            let event =
                record::update(store, &Caller::Owner, task, &args, crate::supervisor::now())
                    .unwrap()
                    .unwrap();
            store.apply(&[Change::UpdateTask(task, &event)]).unwrap();
            store.task(&open).unwrap().unwrap().summary.board.unwrap()
        };
        let title = edit(&mut store, &mut task, json!({"title":"Still editable"}));
        assert_eq!(title.legacy_sprint_id.as_deref(), Some(LEGACY));
        let board = edit(&mut store, &mut task, json!({"board":{"status":"todo"}}));
        assert_eq!(board.status, TaskBoardStatus::Todo);
        assert_eq!(board.legacy_sprint_id.as_deref(), Some(LEGACY));
        assert_eq!(board.sprint_id, None);
        assert_eq!(store.task_list(&filter).unwrap().tasks.len(), 1);

        let sprint_args: SprintCreateArgs = serde_json::from_value(json!({
            "project_id":PROJECT,"name":"Managed sprint","start_date":"2026-12-15",
            "end_date":"2026-12-22","goal":""
        }))
        .unwrap();
        let sprint = sprints::create(&sprint_args).unwrap();
        let event = sprints::event(
            &Caller::Owner,
            &sprint,
            SprintAction::Created,
            crate::supervisor::now(),
        )
        .unwrap();
        store.apply(&[Change::PutSprint(&sprint, &event)]).unwrap();
        let mut legacy_task = task.clone();
        let cleared = edit(
            &mut store,
            &mut legacy_task,
            json!({"board":{"sprint_id":null}}),
        );
        assert_eq!(cleared.legacy_sprint_id, None);
        assert_eq!(cleared.sprint_id, None);
        assert!(store.task_list(&filter).unwrap().tasks.is_empty());

        // Exercise assignment from the same pre-clear legacy record.
        let board = edit(
            &mut store,
            &mut task,
            json!({"board":{"sprint_id":sprint.id}}),
        );
        assert_eq!(board.legacy_sprint_id, None);
        assert_eq!(board.sprint_id.as_deref(), Some(sprint.id.as_str()));
        assert!(store.task_list(&filter).unwrap().tasks.is_empty());
        let managed_filter: TaskListArgs = serde_json::from_value(json!({
            "project_id":PROJECT,"board":{"sprint_id":sprint.id}
        }))
        .unwrap();
        assert_eq!(
            store.task_list(&managed_filter).unwrap().tasks,
            [task.summary]
        );
    }

    #[test]
    fn migrates_v14_client_accounts_and_generation_launches() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let directory = &paths.dirs().state;
        paths.ensure_private_dir(directory).unwrap();
        let db = directory.join(DATABASE);
        paths.create_private_file(&db).unwrap();
        let clients = ["claude_code", "codex", "qwen_code", "antigravity"];
        let legacy_launch = |client: &str| {
            serde_json::json!({
                "client": client,
                "account_id": client,
                "session_id": "saved-session",
                "adapter": {"home": "/fixture/home"},
            })
        };
        {
            let connection = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
            connection
                .pragma_update(None, "application_id", APPLICATION_ID)
                .unwrap();
            connection.execute_batch(SCHEMA_V1).unwrap();
            for install in [
                install_v2,
                install_v3,
                install_v4,
                install_v5,
                install_v6,
                install_v7,
                install_v8,
                install_v9,
                install_v10,
                install_v11,
                install_v12,
                install_v13,
                install_v14,
            ] {
                install(&connection).unwrap();
            }
            connection.pragma_update(None, "user_version", 14).unwrap();
            connection.execute_batch(
                "INSERT INTO terminals (id, cwd, cwd_canonical, shell_program, shell_args, env_names,
                    cols, rows, state, generation, position, created_at, updated_at)
                 VALUES ('t', '/', '/', 'sh', '[]', '[]', 80, 24, 'exited', 5, 0, 0, 0);
                 INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                    core_instance, started_at, ended_at, end_reason)
                 VALUES ('t', 5, 'ended', 'boot', 'session', '/', 'core', 0, 1, 'exited');",
            ).unwrap();
            for (n, client) in (1..).zip(clients) {
                connection.execute(
                    "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical,
                        home_file_id, home_location, home_origin, projection, sign_in, created_at, updated_at)
                     VALUES (?1, ?1, ?1, 'subscription', '/fixture/home', '/fixture/home', '1:1',
                        'client_default', 'adopted', 'none', '{}', 0, 0)",
                    [client],
                ).unwrap();
                connection.execute(
                    "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                        core_instance, started_at, ended_at, end_reason, launch)
                     VALUES ('t', ?1, 'ended', 'boot', 'session', '/', 'core', 0, 1, 'exited', ?2)",
                    params![n, legacy_launch(client).to_string()],
                ).unwrap();
            }
        }

        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        let connection = &store.connection;
        for (n, client) in (1..).zip(clients) {
            let version: i64 = connection
                .query_row(
                    "SELECT adapter_version FROM accounts WHERE client = ?1",
                    [client],
                    |row| row.get(0),
                )
                .expect("v14 account must acquire its adapter version");
            assert_eq!(version, 1);
            let launch: String = connection
                .query_row(
                    "SELECT launch FROM generations WHERE terminal_id = 't' AND n = ?1",
                    [n],
                    |row| row.get(0),
                )
                .unwrap();
            let mut expected = legacy_launch(client);
            expected["adapter_version"] = serde_json::json!(1);
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&launch).unwrap(),
                expected
            );
        }
        let shell: Option<String> = connection
            .query_row(
                "SELECT launch FROM generations WHERE terminal_id = 't' AND n = 5",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(shell, None);
        assert_eq!(store.status().unwrap().schema_version, Some(SCHEMA_VERSION));
    }

    #[test]
    fn opens_store_through_a_linked_ancestor() {
        if !matches!(host_os(), HostOs::Linux | HostOs::Macos) {
            ade_platform::fixture_fs::left_out(
                "the test needs POSIX fixture semantics, a launcher, or file permissions",
            );
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let alias = root.path().join("alias");
        fs::create_dir(&target).unwrap();
        link_directory(&target, &alias).unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(alias.join("instance"))).unwrap();
        let paths = platform.paths.as_ref();
        let guard = platform.lifetime.acquire_instance().unwrap();

        let store = Store::open(paths, &guard).unwrap();
        let id = store.installation_id();
        drop(store);
        assert_eq!(Store::open(paths, &guard).unwrap().installation_id(), id);
    }

    #[test]
    fn sqlite_refuses_a_linked_database_file() {
        if !matches!(host_os(), HostOs::Linux | HostOs::Macos) {
            ade_platform::fixture_fs::left_out(
                "the test needs POSIX fixture semantics, a launcher, or file permissions",
            );
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target.sqlite3");
        let link = root.path().join(DATABASE);
        fs::write(&target, []).unwrap();
        link_file(&target, &link).unwrap();

        assert!(matches!(
            connect(&link, OpenFlags::SQLITE_OPEN_READ_WRITE),
            Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
                if error.extended_code == rusqlite::ffi::SQLITE_CANTOPEN_SYMLINK
        ));
    }

    #[test]
    fn creates_and_repairs_private_state_files_under_umask_022() {
        // umask is process-wide, so apply it only to the isolated test process.
        const CHILD: &str = "ADE_TEST_STORE_UMASK_022";
        if std::env::var_os(CHILD).is_none() {
            let module = module_path!().split_once("::").unwrap().1;
            let Some(mut command) = command_with_umask_022() else {
                ade_platform::fixture_fs::left_out(
                    "the fixture needs the Linux helper that starts a child under umask 022",
                );
                return;
            };
            let output = command
                .arg(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(format!(
                    "{module}::creates_and_repairs_private_state_files_under_umask_022"
                ))
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed; 0 failed"),
                "{stdout}"
            );
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let state = &paths.dirs().state;
        let db = state.join(DATABASE);
        let mode = |path: &Path| file_mode(path).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();

        let store = Store::open(paths, &guard).unwrap();
        for name in DATABASE_FILES {
            assert_eq!(mode(&state.join(name)), 0o600, "{name}");
        }

        drop(store);
        // Build the historical fixture to exercise migration backups under this umask.
        for name in DATABASE_FILES {
            remove_if_exists(&state.join(name)).unwrap();
        }
        paths.create_private_file(&db).unwrap();
        {
            let connection = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
            connection
                .pragma_update(None, "application_id", APPLICATION_ID)
                .unwrap();
            connection.execute_batch(SCHEMA_V1).unwrap();
            install_v2(&connection).unwrap();
            install_v3(&connection).unwrap();
            install_v4(&connection).unwrap();
            install_v5(&connection).unwrap();
            connection.pragma_update(None, "user_version", 5).unwrap();
        }
        let store = Store::open(paths, &guard).unwrap();
        let backup = PathBuf::from(store.status().unwrap().last_backup.unwrap());
        assert_eq!(mode(&backup), 0o600);
        drop(store);
        drop(guard);

        let archive = restoration::restore(
            paths,
            platform.lifetime.as_ref(),
            &backup,
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(mode(&db), 0o600);
        assert_eq!(mode(&archive.join(DATABASE)), 0o600);
        assert_eq!(mode(&archive.join("replacement.sqlite3")), 0o600);

        // Hold a WAL connection to model files left behind by the old core.
        let legacy = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        enable_wal(&legacy).unwrap();
        legacy
            .execute_batch("CREATE TABLE mode_fixture (id INTEGER);")
            .unwrap();
        let existing: Vec<_> = DATABASE_FILES
            .map(|name| state.join(name))
            .into_iter()
            .chain([backup.clone(), archive.join(DATABASE)])
            .collect();
        for path in &existing {
            set_file_mode(path, 0o644).unwrap();
        }
        let outside = root.path().join("unrelated.sqlite3");
        fs::write(&outside, "").unwrap();
        assert_eq!(mode(&outside), 0o644);
        link_file(&outside, &state.join(BACKUPS).join("ade-v5-linked.sqlite3")).unwrap();

        let guard = platform.lifetime.acquire_instance().unwrap();
        let _store = Store::open(paths, &guard).unwrap();
        for path in existing {
            assert_eq!(mode(&path), 0o600, "{}", path.display());
        }
        assert_eq!(mode(&outside), 0o644);
    }

    #[test]
    fn a_populated_v30_store_gains_the_introduction_and_keeps_its_rows() {
        use rusqlite::types::Value;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        seed_migration_store(paths, Some(2_500));
        let old = {
            let connection = connect(
                &paths.dirs().state.join(DATABASE),
                OpenFlags::SQLITE_OPEN_READ_WRITE,
            )
            .unwrap();
            install_v29(&connection).unwrap();
            install_v30(&connection).unwrap();
            connection.pragma_update(None, "user_version", 30).unwrap();
            migration_rows(&connection)
        };
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_eq!(store.status().unwrap().schema_version, Some(54));
        let mut new = old.clone();
        new[1].push(Value::Null);
        new[1].push(Value::Null);
        new[1].push(Value::Null);
        new[0].push(Value::Null);
        new[0].push(Value::Null);
        assert_eq!(migration_rows(&store.connection), new);
        check_foreign_keys(&store.connection).unwrap();
        let backups = assert_migration_backups(
            &store,
            &[
                (30, 31),
                (31, 32),
                (32, 33),
                (33, 34),
                (34, 35),
                (35, 36),
                (36, 37),
                (37, 38),
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        assert_migration_snapshot(&backups[0], 30, &old);
    }

    #[test]
    fn a_populated_v32_store_keeps_its_role_accounts_as_nobodys_choice() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = table_rows(&populated_profile_store(paths, 32));
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
        let backups = assert_migration_backups(
            &store,
            &[
                (32, 33),
                (33, 34),
                (34, 35),
                (35, 36),
                (36, 37),
                (37, 38),
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        assert_stored_rows(&backups[0], 32, &old);

        let rows: Vec<(String, Option<String>)> = store
            .connection
            .prepare("SELECT account_id, chosen_by FROM role_accounts")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows, [("original".to_owned(), None)]);
        assert_eq!(store.role_choice("r").unwrap(), None);

        let error = store
            .connection
            .execute("UPDATE role_accounts SET chosen_by = 'agent'", [])
            .unwrap_err();
        assert_eq!(
            error.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_CONSTRAINT_CHECK
        );
    }

    #[test]
    fn a_populated_v31_store_gains_an_empty_role_profiles_table() {
        use crate::{
            store::Change,
            wire::agents::{AnswerLanguage, RoleProfile},
        };
        use rusqlite::types::Value;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let old = table_rows(&populated_profile_store(paths, 31));
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        assert_table_rows(&store.connection, 54, &old);
        let backups = assert_migration_backups(
            &store,
            &[
                (31, 32),
                (32, 33),
                (33, 34),
                (34, 35),
                (35, 36),
                (36, 37),
                (37, 38),
                (38, 39),
                (39, 40),
                (40, 41),
                (41, 42),
                (42, 43),
                (43, 44),
                (44, 45),
                (45, 46),
                (46, 47),
                (47, 48),
                (48, 49),
                (49, 50),
                (50, 51),
                (51, 52),
                (52, 53),
                (53, 54),
            ],
        );
        assert_stored_rows(&backups[0], 31, &old);

        let rows = |store: &Store| {
            profile_rows(
                &store.connection,
                "SELECT role_id, answer_language, permission FROM role_profiles",
            )
        };
        assert!(rows(&store).is_empty());
        assert_eq!(store.role_profile("r").unwrap(), None);

        let ru = RoleProfile {
            answer_language: Some(AnswerLanguage::Ru),
            ..RoleProfile::default()
        };
        let row = |language: Value, permission: &str| {
            vec![vec![
                Value::Text("r".into()),
                language,
                Value::Text(permission.into()),
            ]]
        };
        store
            .apply(&[Change::SetRoleProfile("r", ru, 400)])
            .unwrap();
        assert_eq!(rows(&store), row(Value::Text("ru".into()), "default"));
        assert_eq!(store.role_profile("r").unwrap(), Some(ru));
        store
            .apply(&[Change::SetRoleProfile("r", RoleProfile::default(), 500)])
            .unwrap();
        assert!(rows(&store).is_empty());

        // A language that is cleared leaves the other value of the row alone.
        let full = RoleProfile {
            answer_language: None,
            permission: crate::wire::agents::RolePermission::Full,
        };
        store
            .connection
            .execute("INSERT INTO role_profiles VALUES ('r', 'ru', 'full')", [])
            .unwrap();
        store
            .apply(&[Change::SetRoleProfile("r", full, 600)])
            .unwrap();
        assert_eq!(rows(&store), row(Value::Null, "full"));

        for bad in ["answer_language = 'de'", "permission = 'none'"] {
            let error = store
                .connection
                .execute(&format!("UPDATE role_profiles SET {bad}"), [])
                .unwrap_err();
            assert_eq!(
                error.sqlite_error().unwrap().extended_code,
                rusqlite::ffi::SQLITE_CONSTRAINT_CHECK
            );
        }
    }

    #[test]
    fn an_introduction_is_read_for_one_agent_and_goes_with_its_role() {
        use crate::{store::Change, wire::agents::AdapterAgentMode};

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        insert_migration_rows(&store.connection);
        let text = "Ты единственный агент \"проекта\".\nВторая строка";
        let column = |store: &Store| -> Option<String> {
            store
                .connection
                .query_row("SELECT introduction FROM roles", [], |row| row.get(0))
                .unwrap()
        };
        for removal in [
            Change::RemoveRole {
                role: "r",
                by: None,
                at: 300,
            },
            Change::RemoveWaitingRole {
                role: "r",
                by: None,
                at: 300,
            },
            Change::RemoveProjectRoles {
                project_id: "p",
                at: 300,
            },
        ] {
            store
                .connection
                .execute("UPDATE roles SET removed_at = NULL", [])
                .unwrap();
            store
                .apply(&[Change::PutRoleIntroduction { role: "r", text }])
                .unwrap();
            // A team keeps the text and gets none of it; back at one agent it is read again.
            for (mode, read) in [
                (AdapterAgentMode::Team, None),
                (AdapterAgentMode::Single, Some(text)),
                (AdapterAgentMode::Team, None),
                (AdapterAgentMode::Single, Some(text)),
            ] {
                store
                    .apply(&[Change::SetAgentMode { project: "p", mode }])
                    .unwrap();
                assert_eq!(store.introduction("r").unwrap().as_deref(), read);
                assert_eq!(column(&store).as_deref(), Some(text));
            }
            store.apply(&[removal]).unwrap();
            assert_eq!(store.introduction("r").unwrap(), None);
            assert_eq!(column(&store), None);
        }
    }

    /// A clock that only the waits of a case move. Each sleep ends `late`, and `during` is called in
    /// it.
    fn sleeps_late(
        store: &mut Store,
        late: Duration,
        mut during: impl FnMut(usize) + Send + 'static,
    ) -> std::sync::mpsc::Receiver<u128> {
        let start = Instant::now();
        let passed = std::sync::Arc::new(std::sync::Mutex::new(Duration::ZERO));
        let clock = passed.clone();
        let (slept, asked) = std::sync::mpsc::channel();
        let mut sleeps = 0;
        store
            .connection
            .busy_handler(Some(lock_waiter(
                WRITE_LOCK_WAIT,
                move || start + *clock.lock().unwrap(),
                move |sleep| {
                    slept.send(sleep.as_millis()).unwrap();
                    *passed.lock().unwrap() += sleep + late;
                    sleeps += 1;
                    during(sleeps);
                },
            )))
            .unwrap();
        asked
    }

    const LOCKED_WRITE: &str = "UPDATE installation SET id = id";

    fn locked_store() -> (tempfile::TempDir, InstanceGuard, Store, Connection) {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let held = connect(&store.path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        held.execute_batch("BEGIN IMMEDIATE").unwrap();
        (root, guard, store, held)
    }

    fn is_busy(result: rusqlite::Result<usize>) -> bool {
        result.is_err_and(|error| error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy))
    }

    /// Event: another program holds the store on a machine that wakes each sleep 70 ms late.
    #[test]
    fn a_wait_for_a_held_store_ends_by_the_clock_and_not_by_the_sleeps_it_asked_for() {
        let (_root, _guard, mut store, _held) = locked_store();
        let asked = sleeps_late(&mut store, Duration::from_millis(70), |_| {});
        // The second statement waits for itself: nothing is left over from the first.
        for _ in 0..2 {
            assert!(is_busy(store.connection.execute(LOCKED_WRITE, [])));
            assert_eq!(asked.try_iter().collect::<Vec<_>>(), [1, 2, 5, 10]);
        }

        // The last sleep is only what is left of the 250 ms.
        let asked = sleeps_late(&mut store, Duration::ZERO, |_| {});
        assert!(is_busy(store.connection.execute(LOCKED_WRITE, [])));
        let asked: Vec<_> = asked.try_iter().collect();
        assert_eq!(asked, [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 22]);
        assert_eq!(asked.iter().sum::<u128>(), WRITE_LOCK_WAIT.as_millis());
    }

    /// Event: another program lets the store go while the core waits, and takes it again later.
    #[test]
    fn a_store_let_go_during_a_wait_is_written_and_the_next_wait_is_a_whole_one() {
        let (_root, _guard, mut store, held) = locked_store();
        let path = store.path.clone();
        let mut held = Some(held);
        let asked = sleeps_late(&mut store, Duration::from_millis(70), move |sleeps| {
            if sleeps == 3 {
                drop(held.take());
            }
        });
        store.connection.execute(LOCKED_WRITE, []).unwrap();
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [1, 2, 5]);

        let held = connect(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        held.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(is_busy(store.connection.execute(LOCKED_WRITE, [])));
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [1, 2, 5, 10]);
    }

    /// Event: the same with the machine's own clock and the handler of the open. How long the wait
    /// really took is printed and not judged, since a machine that does not run the thread at all
    /// proves nothing; the cases above hold the rule.
    #[test]
    fn a_held_store_refuses_a_write_after_its_wait() {
        use std::io::Write as _;

        let (_root, _guard, store, _held) = locked_store();
        let started = Instant::now();
        assert!(is_busy(store.connection.execute(LOCKED_WRITE, [])));
        let waited = started.elapsed();
        // The harness keeps back only what the print macros write.
        let _ = writeln!(std::io::stderr(), "a held store refused after {waited:?}");
        // A little less than 250 ms by a coarse clock.
        assert!(waited >= Duration::from_millis(200), "{waited:?}");
    }
}
