//! Offline restoration keeps the old SQLite files together (core IPC §6.5).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ade_platform::{CoreLifetime, Paths, Verdict};
use chrono::{NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use super::StoreError;
use super::database::{
    DATABASE, DATABASE_FILES, SCHEMA_VERSION, backup_version, file_exists, remove_if_exists,
    verify_backup,
};

const PENDING: &str = ".restore-pending";
const REPLACEMENT: &str = "replacement.sqlite3";
const ARCHIVE_TIME: &str = "%Y%m%dT%H%M%S%.9fZ";

#[derive(Serialize, Deserialize)]
struct PendingRestore {
    archive: String,
    source: PathBuf,
    version: u64,
}

/// The offline restore procedure (§6.5). Acquires the platform instance
/// guard, archives the old database and sidecars together, and installs the
/// verified backup. Returns the archive directory.
pub fn restore(
    paths: &dyn Paths,
    lifetime: &dyn CoreLifetime,
    backup: &Path,
    budget: Duration,
) -> Result<PathBuf, StoreError> {
    let _guard = lifetime.stop_and_hold(budget)?;
    let state = &paths.dirs().state;
    paths.ensure_private_dir(state)?;
    repair_state_modes(paths, state)?;
    let marker = state.join(PENDING);
    let archive = if file_exists(&marker)? {
        let journal = read_journal(&marker)?;
        // A retry can finish even if the caller has moved the source since
        // the verified copy was staged. The same path is still required.
        let source = std::path::absolute(backup)?;
        if source != journal.source {
            return Err(StoreError::InvalidData(
                "retry the pending restore with its original backup path",
            ));
        }
        let archive = state.join(journal.archive);
        paths.ensure_private_dir(&archive)?;
        if verify_backup(&archive.join(REPLACEMENT), Some(journal.version))? != Verdict::Valid {
            return Err(StoreError::InvalidData(
                "staged restore backup failed verification",
            ));
        }
        archive
    } else {
        prepare_restore(paths, state, &marker, backup)?
    };

    // The marker has to survive an interruption before we remove any of
    // the live files. If anything fails from here, opening is fenced and
    // the complete archive can be used to retry the copy.
    paths.sync_dir(state)?;
    for name in &DATABASE_FILES[1..] {
        remove_if_exists(&state.join(name))?;
    }
    remove_if_exists(&state.join(DATABASE))?;
    copy_and_sync(paths, &archive.join(REPLACEMENT), &state.join(DATABASE))?;
    paths.sync_dir(state)?;
    fs::remove_file(marker)?;
    paths.sync_dir(state)?;
    Ok(archive)
}

pub(super) fn restore_pending(state: &Path) -> Result<bool, StoreError> {
    file_exists(&state.join(PENDING))
}

pub(super) fn repair_file_mode(paths: &dyn Paths, path: &Path) {
    if let Err(error) = paths.repair_private_file(path) {
        eprintln!(
            "Warning: could not repair store file permissions for {}: {error}",
            path.display()
        );
    }
}

pub(super) fn repair_state_modes(paths: &dyn Paths, state: &Path) -> Result<(), StoreError> {
    for name in DATABASE_FILES.into_iter().chain([PENDING]) {
        repair_file_mode(paths, &state.join(name));
    }
    for entry in fs::read_dir(state)? {
        let entry = entry?;
        let name = entry.file_name();
        let time = name.to_str().and_then(|name| name.strip_prefix("restore-"));
        if time.is_some_and(|time| NaiveDateTime::parse_from_str(time, ARCHIVE_TIME).is_ok())
            && entry.file_type()?.is_dir()
        {
            for name in DATABASE_FILES.into_iter().chain([REPLACEMENT]) {
                repair_file_mode(paths, &entry.path().join(name));
            }
        }
    }
    Ok(())
}

fn prepare_restore(
    paths: &dyn Paths,
    state: &Path,
    marker: &Path,
    backup: &Path,
) -> Result<PathBuf, StoreError> {
    let source = std::path::absolute(backup)?;
    let original = fs::canonicalize(&source)?;
    let version = backup_version(&source)
        .filter(|version| *version <= SCHEMA_VERSION)
        .ok_or(StoreError::InvalidData(
            "unsupported restore backup version",
        ))?;
    let name = original
        .file_name()
        .ok_or(StoreError::InvalidData("invalid backup filename"))?;
    let mut wal = name.to_os_string();
    wal.push("-wal");
    if file_exists(&original.with_file_name(wal))? {
        return Err(StoreError::InvalidData(
            "restore requires a standalone backup without a WAL",
        ));
    }

    let now = Utc::now().format(ARCHIVE_TIME);
    let archive = state.join(format!("restore-{now}"));
    fs::create_dir(&archive)?;
    paths.ensure_private_dir(&archive)?;
    let replacement = archive.join(REPLACEMENT);
    copy_and_sync(paths, &original, &replacement)?;
    if verify_backup(&replacement, Some(version))? != Verdict::Valid {
        return Err(StoreError::InvalidData(
            "restore backup failed verification",
        ));
    }

    for name in DATABASE_FILES {
        let from = state.join(name);
        if file_exists(&from)? {
            copy_and_sync(paths, &from, &archive.join(name))?;
        }
    }
    paths.sync_dir(&archive)?;

    let archive_name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(StoreError::InvalidData("invalid restore archive name"))?;
    let journal = PendingRestore {
        archive: archive_name.to_owned(),
        source,
        version,
    };
    let temp_marker = state.join(format!(".{archive_name}.pending"));
    let mut file = paths.create_private_file(&temp_marker)?;
    serde_json::to_writer(&mut file, &journal)?;
    file.flush()?;
    paths.sync_file(&file)?;
    drop(file);
    paths.durable_rename(&temp_marker, marker)?;
    Ok(archive)
}

fn read_journal(marker: &Path) -> Result<PendingRestore, StoreError> {
    if !fs::symlink_metadata(marker)?.is_file() {
        return Err(StoreError::InvalidData("invalid offline restore marker"));
    }
    let journal: PendingRestore = serde_json::from_reader(File::open(marker)?)?;
    let path = Path::new(&journal.archive);
    if !journal.archive.starts_with("restore-") || path.file_name() != Some(path.as_os_str()) {
        return Err(StoreError::InvalidData("invalid restore archive name"));
    }
    Ok(journal)
}

fn copy_and_sync(paths: &dyn Paths, source: &Path, destination: &Path) -> Result<(), StoreError> {
    let mut source = File::open(source)?;
    let mut destination = paths.create_private_file(destination)?;
    std::io::copy(&mut source, &mut destination)?;
    paths.sync_file(&destination)?;
    Ok(())
}
