//! Opening, migration, and backup retention (core IPC §6).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ade_platform::{
    InstanceGuard, Paths, PlatformError, Verdict, publish_backup, sqlite_nofollow_path,
};
use chrono::{NaiveDateTime, Utc};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::wire::common::{StoreInfo, StoreState};

use super::{Store, StoreError, restoration};

pub(super) const APPLICATION_ID: i64 = 1_094_993_201;
// Provisional on the profile-history branch. Renumber after the other migrations land.
pub(super) const SCHEMA_VERSION: u64 = 28;
const SCHEMA_V1: &str = include_str!("schema.sql");
pub(super) const DATABASE: &str = "ade.sqlite3";
pub(super) const DATABASE_FILES: [&str; 3] = [DATABASE, "ade.sqlite3-wal", "ade.sqlite3-shm"];
const BACKUPS: &str = "backups";
const BACKUPS_TO_KEEP: usize = 5;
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
        let (connection, installation_id) = open(
            paths,
            state_dir,
            &path,
            &mut status,
            &mut unconfirmed_backups,
        )
        .and_then(|connection| {
            let installation_id = read_installation_id(&connection)?;
            connection.execute_batch(super::tasks::MAIL_WATCH)?;
            super::owner_pages::clean_media(paths, &connection)?;
            super::control::prune_expired_sessions(&connection, crate::supervisor::now())?;
            Ok((connection, installation_id))
        })
        .map_err(|cause| StoreError::Open {
            status: Box::new(status),
            cause: Box::new(cause),
            unconfirmed_backups: unconfirmed_backups.clone(),
        })?;
        #[cfg(feature = "write-census")]
        let connection = super::census::install(connection);
        Ok(Self {
            connection,
            installation_id,
            path,
            unconfirmed_backups,
            fence: None,
            pending_cursors: Default::default(),
            profile_paths: None,
            usage_sink: None,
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
        Err(error) => return Err(error),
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
    let mut made_this_run = Vec::new();
    let connection = match version {
        None => initialize(paths, path)?,
        Some(version) => {
            let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            configure_connection(&connection)?;
            if version == SCHEMA_VERSION {
                enable_wal(&connection)?;
            } else {
                for from_version in version..SCHEMA_VERSION {
                    status.state = StoreState::MigrationFailed;
                    match migrate(
                        paths,
                        &mut connection,
                        &backups,
                        from_version,
                        status,
                        unconfirmed,
                    ) {
                        Ok(backup) => made_this_run.push(backup),
                        Err(error) => {
                            if let Some(current) = &status.last_backup {
                                made_this_run.push(PathBuf::from(current));
                            }
                            // Keep the migration error if pruning also fails.
                            let _ = prune_backups(&backups, &made_this_run, unconfirmed);
                            return Err(error);
                        }
                    }
                    status.schema_version = Some(from_version + 1);
                }
            }
            connection
        }
    };
    status.state = StoreState::Unavailable;
    let last_backup = latest_backup(&connection, &backups)?;
    prune_backups(&backups, &made_this_run, unconfirmed)?;
    if let Some(last_backup) = last_backup {
        status.last_backup_missing = !file_exists(&last_backup)?;
        status.last_backup = Some(last_backup.to_string_lossy().into_owned());
    }
    Ok(connection)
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

pub(super) fn connect(path: &Path, mode: OpenFlags) -> Result<Connection, StoreError> {
    let path = sqlite_nofollow_path(path)?;
    let connection = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    // A second writer is an error in ADE. Do not occupy the core's store
    // mutex while SQLite retries a write lock for its default five seconds.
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
    install_profile_history(&transaction)?;
    check_foreign_keys(&transaction)?;
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION as i64)?;
    transaction.commit()?;
    Ok(connection)
}

fn migrate(
    paths: &dyn Paths,
    connection: &mut Connection,
    backups: &Path,
    version: u64,
    status: &mut StoreInfo,
    unconfirmed: &mut Vec<PathBuf>,
) -> Result<PathBuf, StoreError> {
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
    let result = migrate_transaction(connection, version, &final_path, now.timestamp_millis());
    if rebuild {
        connection.pragma_update(None, "foreign_keys", true)?;
    }
    result?;
    Ok(final_path)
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
        27 => install_profile_history(&transaction)?,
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

fn install_profile_history(connection: &Connection) -> Result<(), StoreError> {
    connection.execute_batch(include_str!("schema-profile-history.sql"))?;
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

fn prune_backups(
    directory: &Path,
    made_this_run: &[PathBuf],
    unconfirmed: &[PathBuf],
) -> Result<(), StoreError> {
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
            backups.push((time, entry.path()));
        }
    }
    backups.sort_unstable_by(|left, right| right.cmp(left));
    for (_, path) in backups.into_iter().skip(BACKUPS_TO_KEEP) {
        if !made_this_run.contains(&path) && !unconfirmed.contains(&path) {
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
    use ade_platform::{
        HostOs,
        fake::{self, FakeConfig},
        fixture_fs::{command_with_umask_022, file_mode, link_directory, link_file, set_file_mode},
        host_os,
    };

    use super::*;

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

    fn profile_rows(connection: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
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

    #[test]
    fn fresh_store_installs_profile_history_constraints() {
        use rusqlite::{ffi, types::Value};

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        assert_eq!(store.status().unwrap().schema_version, Some(28));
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
        let error = connection
            .execute(
                INSERT_PROFILE_ACCOUNT,
                params!["replacement", PROFILE_HOME, "11:2", false, None::<i64>],
            )
            .unwrap_err();
        assert_eq!(
            error.sqlite_error().unwrap().extended_code,
            ffi::SQLITE_CONSTRAINT_UNIQUE
        );
        check_foreign_keys(connection).unwrap();
    }

    #[test]
    fn profile_history_preserves_v27_bindings_and_restores_the_verified_backup() {
        use rusqlite::{ffi, types::Value};

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let state = &paths.dirs().state;
        let db = state.join(DATABASE);
        paths.ensure_private_dir(state).unwrap();
        paths.create_private_file(&db).unwrap();
        let legacy = connect(&db, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        super::task_store_fixture::legacy_schema(&legacy, 16);
        for install in [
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
        ] {
            install(&legacy).unwrap();
        }
        legacy.pragma_update(None, "user_version", 27).unwrap();
        configure_connection(&legacy).unwrap();
        legacy
            .execute(
                INSERT_PROFILE_ACCOUNT,
                params!["original", PROFILE_HOME, "11:1", true, None::<i64>],
            )
            .unwrap();
        legacy
            .execute(
                INSERT_PROFILE_ACCOUNT,
                params!["removed", PROFILE_HOME, "11:0", false, Some(7_i64)],
            )
            .unwrap();
        legacy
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
                 INSERT INTO role_accounts VALUES ('r','codex','original');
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
        check_foreign_keys(&legacy).unwrap();
        let snapshots = [
            "SELECT id,client,label,kind,overage,home_path,home_canonical,home_file_id,
                    home_location,home_origin,is_default,projection,sole_writer_confirmed_at,
                    sign_in,created_at,updated_at,removed_at,limit_ceiling_percent,adapter_version
             FROM accounts WHERE id IN ('original','removed') ORDER BY id",
            "SELECT * FROM projects",
            "SELECT * FROM roles",
            "SELECT * FROM terminals",
            "SELECT * FROM generations",
            "SELECT * FROM role_accounts",
            "SELECT * FROM terminal_accounts",
            "SELECT * FROM project_accounts ORDER BY account_id",
            "SELECT * FROM account_readings ORDER BY account_id",
            "SELECT * FROM control_overage",
            "SELECT * FROM control_sessions",
            "SELECT * FROM usage_buckets",
        ]
        .map(|sql| (sql, profile_rows(&legacy, sql)));
        let assert_preserved = |connection: &Connection| {
            for (sql, rows) in &snapshots {
                assert_eq!(&profile_rows(connection, sql), rows, "{sql}");
            }
            check_foreign_keys(connection).unwrap();
        };
        let installation = read_installation_id(&legacy).unwrap();
        drop(legacy);

        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        let status = store.status().unwrap();
        assert_eq!(status.schema_version, Some(28));
        assert!(!status.last_backup_missing);
        assert_eq!(store.installation_id(), installation);
        let backup_path = PathBuf::from(status.last_backup.unwrap());
        assert_eq!(backup_version(&backup_path), Some(27));
        assert_eq!(
            verify_backup(&backup_path, Some(27)).unwrap(),
            Verdict::Valid
        );
        assert_eq!(
            profile_rows(
                &store.connection,
                "SELECT from_version, to_version FROM backups"
            ),
            vec![vec![Value::Integer(27), Value::Integer(28)]]
        );
        let backup = connect(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_preserved(&backup);
        assert!(
            backup
                .prepare("SELECT profile_retired FROM accounts")
                .is_err()
        );
        drop(backup);

        let retirement = "SELECT id, profile_retired FROM accounts ORDER BY id";
        let before = vec![
            vec![Value::Text("original".into()), Value::Integer(0)],
            vec![Value::Text("removed".into()), Value::Integer(0)],
        ];
        assert_preserved(&store.connection);
        assert_eq!(profile_rows(&store.connection, retirement), before);
        let insert = |connection: &Connection, id: &str| {
            connection.execute(
                INSERT_PROFILE_ACCOUNT,
                params![id, PROFILE_HOME, "11:2", false, None::<i64>],
            )
        };
        let assert_duplicate = |connection: &Connection| {
            let error = insert(connection, "duplicate").unwrap_err();
            assert_eq!(
                error.sqlite_error().unwrap().extended_code,
                ffi::SQLITE_CONSTRAINT_UNIQUE
            );
        };
        assert_duplicate(&store.connection);

        let retire_original = |connection: &Connection| {
            assert_eq!(
                connection
                    .execute(
                        "UPDATE accounts SET profile_retired = 1 WHERE id = 'original'",
                        []
                    )
                    .unwrap(),
                1
            );
        };
        {
            let transaction = store
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            retire_original(&transaction);
            insert(&transaction, "replacement").unwrap();
            assert_duplicate(&transaction);
            transaction.rollback().unwrap();
        }
        assert_eq!(profile_rows(&store.connection, retirement), before);
        assert_preserved(&store.connection);
        let transaction = store
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        retire_original(&transaction);
        insert(&transaction, "replacement").unwrap();
        transaction.commit().unwrap();
        drop(store);

        let reopened = Store::open(paths, &guard).unwrap();
        assert_eq!(reopened.status().unwrap().schema_version, Some(28));
        let after = vec![
            vec![Value::Text("original".into()), Value::Integer(1)],
            vec![Value::Text("removed".into()), Value::Integer(0)],
            vec![Value::Text("replacement".into()), Value::Integer(0)],
        ];
        assert_eq!(profile_rows(&reopened.connection, retirement), after);
        assert_eq!(
            profile_rows(
                &reopened.connection,
                "SELECT id FROM accounts WHERE is_default = 1"
            ),
            vec![vec![Value::Text("original".into())]]
        );
        assert_preserved(&reopened.connection);
        assert_duplicate(&reopened.connection);
        drop(reopened);
        drop(guard);

        let archive = restoration::restore(
            paths,
            platform.lifetime.as_ref(),
            &backup_path,
            Duration::from_secs(1),
        )
        .unwrap();
        let archived = connect(&archive.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_preserved(&archived);
        assert_eq!(profile_rows(&archived, retirement), after);
        drop(archived);
        let restored = connect(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            profile_rows(&restored, "PRAGMA user_version"),
            vec![vec![Value::Integer(27)]]
        );
        assert!(
            restored
                .prepare("SELECT profile_retired FROM accounts")
                .is_err()
        );
        assert_eq!(read_installation_id(&restored).unwrap(), installation);
        assert_preserved(&restored);
        assert_eq!(
            profile_rows(&restored, "SELECT id FROM accounts ORDER BY id"),
            vec![
                vec![Value::Text("original".into())],
                vec![Value::Text("removed".into())]
            ]
        );
        drop(restored);
        let guard = platform.lifetime.acquire_instance().unwrap();
        let migrated = Store::open(paths, &guard).unwrap();
        assert_eq!(migrated.status().unwrap().schema_version, Some(28));
        assert_eq!(profile_rows(&migrated.connection, retirement), before);
        assert_preserved(&migrated.connection);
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
                    row.push(Value::Integer(0));
                }
            }
            if table == "roles" {
                for row in &mut rows {
                    row.extend([Value::Integer(0), Value::Null, Value::Null]);
                }
            }
            if table == "project_accounts" {
                for row in &mut rows {
                    row.extend([Value::Null, Value::Null]);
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
            install(&legacy).unwrap();
        }
        legacy.pragma_update(None, "user_version", 24).unwrap();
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
        assert_eq!(store.status().unwrap().schema_version, Some(28));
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
        assert_eq!(store.project_account_plan("q").unwrap().plan, template);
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
        assert_eq!(store.project_account_plan("q").unwrap().plan, template);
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
}
