//! Offline restoration keeps the old SQLite files together (core IPC §6.5).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use ade_platform::{CoreLifetime, Paths, Verdict, open_regular_nofollow};
use chrono::{NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use super::StoreError;
use super::daily::{self, Work, require_directory};
use super::database::{
    DATABASE, DATABASE_FILES, SCHEMA_VERSION, backup_version, file_exists, remove_if_exists,
    verify_backup,
};

const PENDING: &str = ".restore-pending";
pub(super) const SPENDING_RESTORED: &str = ".spending-restored";
const REPLACEMENT: &str = "replacement.sqlite3";
const ARCHIVE_TIME: &str = "%Y%m%dT%H%M%S%.9fZ";
const MAX_DESKTOP_JOURNAL_BYTES: u64 = 4096;

#[derive(Serialize, Deserialize)]
struct PendingRestore {
    archive: String,
    source: RestoreSource,
    version: u64,
}

type ArchivedFiles = [Option<[u8; 32]>; DATABASE_FILES.len()];

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum RestoreSource {
    Path(PathBuf),
    Daily { id: String, prior: ArchivedFiles },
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
        if !matches!(&journal.source, RestoreSource::Path(path) if source == *path) {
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
        prepare_path_restore(paths, state, &marker, backup)?
    };
    install(
        paths,
        state,
        &marker,
        File::open(archive.join(REPLACEMENT))?,
        || Ok(()),
    )?;
    Ok(archive)
}

/// Restores the exact daily copy identified by `daily::restore_id`.
/// A pending daily restore can only be retried with the same ID.
pub fn restore_daily(
    paths: &dyn Paths,
    lifetime: &dyn CoreLifetime,
    id: &str,
    budget: Duration,
) -> Result<(), StoreError> {
    let (candidate, digest) = daily::parse_restore_id(id)?;
    let stopping = AtomicBool::new(false);
    let work = Work::new(budget, &stopping)?;
    work.check()?;
    let _guard = lifetime.stop_and_hold(budget)?;
    work.check()?;
    let state = &paths.dirs().state;
    require_directory(state)?;
    paths.ensure_private_dir(state)?;
    let marker = state.join(PENDING);
    check_live_files(state)?;

    let archive = if file_exists(&marker)? {
        let journal = read_journal(&marker)?;
        let RestoreSource::Daily { id: pending, prior } = journal.source else {
            return Err(StoreError::InvalidData(
                "an offline restore is already pending",
            ));
        };
        if pending != id || journal.version != candidate.schema_version {
            return Err(StoreError::InvalidData(
                "retry with the pending daily restore ID",
            ));
        }
        let archive = state.join(journal.archive);
        require_directory(&archive)?;
        paths.ensure_private_dir(&archive)?;
        verify_daily_replacement(&archive, &candidate, digest, &work)?;
        verify_archive(&archive, prior, &work)?;
        archive
    } else {
        let archive = daily::with_restore_source(paths, &candidate, &work, |file| {
            let archive = create_archive(paths, state)?;
            let mut destination = paths.create_private_file(&archive.join(REPLACEMENT))?;
            if daily::hash_copy(file, &mut destination, &work)? != digest {
                return Err(StoreError::InvalidData(
                    "selected daily backup contents changed",
                ));
            }
            paths.sync_file(&destination)?;
            Ok(archive)
        })?;
        verify_daily_replacement(&archive, &candidate, digest, &work)?;
        let mut prior = [None; DATABASE_FILES.len()];
        for (name, digest) in DATABASE_FILES.into_iter().zip(&mut prior) {
            let from = state.join(name);
            if file_exists(&from)? {
                let source = open_regular_nofollow(&from)?;
                let mut destination = paths.create_private_file(&archive.join(name))?;
                *digest = Some(daily::hash_copy(source, &mut destination, &work)?);
                paths.sync_file(&destination)?;
            }
        }
        verify_archive(&archive, prior, &work)?;
        work.check()?;
        publish_marker(
            paths,
            &archive,
            &marker,
            RestoreSource::Daily {
                id: id.to_owned(),
                prior,
            },
            candidate.schema_version,
        )?;
        archive
    };
    work.check()?;
    check_live_files(state)?;
    install(
        paths,
        state,
        &marker,
        open_regular_nofollow(&archive.join(REPLACEMENT))?,
        || {
            let installed = open_regular_nofollow(&state.join(DATABASE))?;
            if daily::hash_copy(installed, io::sink(), &work)? != digest {
                return Err(StoreError::InvalidData(
                    "installed daily backup contents changed",
                ));
            }
            Ok(())
        },
    )
}

/// Reads the pending daily ID without opening SQLite or stopping the core.
/// A legacy path-based journal yields None. A malformed journal is an error.
pub fn pending_daily_restore(paths: &dyn Paths) -> Result<Option<String>, StoreError> {
    Ok(pending_journal(paths, read_journal)?
        .map(daily_selection)
        .transpose()?
        .flatten()
        .map(|(_, id)| id))
}

pub(crate) fn desktop_pending_daily(
    paths: &dyn Paths,
) -> Result<Option<(daily::Candidate, String)>, StoreError> {
    let Some(journal) = pending_journal(paths, |marker| {
        let mut bytes = Vec::new();
        open_regular_nofollow(marker)?
            .take(MAX_DESKTOP_JOURNAL_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_DESKTOP_JOURNAL_BYTES {
            return Err(StoreError::InvalidData("restore journal limit exceeded"));
        }
        validate_journal(serde_json::from_slice(&bytes)?)
    })?
    else {
        return Ok(None);
    };
    daily_selection(journal)?
        .map(Some)
        .ok_or(StoreError::InvalidData("a path-based restore is pending"))
}

fn pending_journal(
    paths: &dyn Paths,
    read: impl FnOnce(&Path) -> Result<PendingRestore, StoreError>,
) -> Result<Option<PendingRestore>, StoreError> {
    let state = &paths.dirs().state;
    if !file_exists(state)? {
        return Ok(None);
    }
    require_directory(state)?;
    let marker = state.join(PENDING);
    if !file_exists(&marker)? {
        return Ok(None);
    }
    read(&marker).map(Some)
}

fn daily_selection(
    journal: PendingRestore,
) -> Result<Option<(daily::Candidate, String)>, StoreError> {
    let RestoreSource::Daily { id, .. } = journal.source else {
        return Ok(None);
    };
    let (candidate, _) = daily::parse_restore_id(&id)?;
    if candidate.schema_version != journal.version {
        return Err(StoreError::InvalidData(
            "invalid pending daily restore version",
        ));
    }
    Ok(Some((candidate, id)))
}

fn verify_daily_replacement(
    archive: &Path,
    candidate: &daily::Candidate,
    digest: [u8; 32],
    work: &Work<'_>,
) -> Result<(), StoreError> {
    let replacement = archive.join(REPLACEMENT);
    if daily::verify(&replacement, candidate, work)? != Verdict::Valid
        || daily::hash_copy(open_regular_nofollow(&replacement)?, io::sink(), work)? != digest
    {
        return Err(StoreError::InvalidData(
            "staged daily backup failed verification",
        ));
    }
    Ok(())
}

fn verify_archive(archive: &Path, prior: ArchivedFiles, work: &Work<'_>) -> Result<(), StoreError> {
    for (name, expected) in DATABASE_FILES.into_iter().zip(prior) {
        let file = archive.join(name);
        let actual = if file_exists(&file)? {
            Some(daily::hash_copy(
                open_regular_nofollow(&file)?,
                io::sink(),
                work,
            )?)
        } else {
            None
        };
        if actual != expected {
            return Err(StoreError::InvalidData(
                "prior store archive failed verification",
            ));
        }
    }
    Ok(())
}

fn check_live_files(state: &Path) -> Result<(), StoreError> {
    for name in DATABASE_FILES {
        let path = state.join(name);
        if file_exists(&path)? {
            open_regular_nofollow(&path)?;
        }
    }
    if file_exists(&state.join("ade.sqlite3-journal"))? {
        return Err(StoreError::InvalidData(
            "prior store has a rollback journal",
        ));
    }
    Ok(())
}

fn install(
    paths: &dyn Paths,
    state: &Path,
    marker: &Path,
    source: File,
    verify_installed: impl FnOnce() -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    // The marker has to survive an interruption before we remove any of
    // the live files. If anything fails from here, opening is fenced and
    // the complete archive can be used to retry the copy.
    paths.sync_dir(state)?;
    for name in &DATABASE_FILES[1..] {
        remove_if_exists(&state.join(name))?;
    }
    remove_if_exists(&state.join(DATABASE))?;
    copy_and_sync(paths, source, &state.join(DATABASE))?;
    verify_installed()?;
    // Publish the spending reset before removing the offline fence. The next
    // open applies it after migration, before any client can use the store.
    let spending = state.join(SPENDING_RESTORED);
    remove_if_exists(&spending)?;
    let mut mark = paths.create_private_file(&spending)?;
    writeln!(mark, "{}", crate::supervisor::now())?;
    paths.sync_file(&mark)?;
    drop(mark);
    paths.sync_dir(state)?;
    fs::remove_file(marker)?;
    paths.sync_dir(state)?;
    Ok(())
}

pub(super) fn restore_pending(state: &Path) -> Result<bool, StoreError> {
    file_exists(&state.join(PENDING))
}

pub(super) fn spending_restored_at(marker: &Path) -> Result<i64, StoreError> {
    let mut stamp = String::new();
    open_regular_nofollow(marker)?
        .take(64)
        .read_to_string(&mut stamp)?;
    stamp
        .strip_suffix('\n')
        .and_then(|text| text.parse().ok())
        .ok_or(StoreError::InvalidData("invalid spending restore mark"))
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
    for name in DATABASE_FILES
        .into_iter()
        .chain([PENDING, SPENDING_RESTORED])
    {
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

fn prepare_path_restore(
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

    let archive = create_archive(paths, state)?;
    let replacement = archive.join(REPLACEMENT);
    copy_and_sync(paths, File::open(original)?, &replacement)?;
    if verify_backup(&replacement, Some(version))? != Verdict::Valid {
        return Err(StoreError::InvalidData(
            "restore backup failed verification",
        ));
    }

    for name in DATABASE_FILES {
        let from = state.join(name);
        if file_exists(&from)? {
            copy_and_sync(paths, File::open(from)?, &archive.join(name))?;
        }
    }
    publish_marker(
        paths,
        &archive,
        marker,
        RestoreSource::Path(source),
        version,
    )?;
    Ok(archive)
}

fn create_archive(paths: &dyn Paths, state: &Path) -> Result<PathBuf, StoreError> {
    let now = Utc::now().format(ARCHIVE_TIME);
    let archive = state.join(format!("restore-{now}"));
    fs::create_dir(&archive)?;
    paths.ensure_private_dir(&archive)?;
    Ok(archive)
}

fn publish_marker(
    paths: &dyn Paths,
    archive: &Path,
    marker: &Path,
    source: RestoreSource,
    version: u64,
) -> Result<(), StoreError> {
    paths.sync_dir(archive)?;
    let archive_name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(StoreError::InvalidData("invalid restore archive name"))?;
    let journal = PendingRestore {
        archive: archive_name.to_owned(),
        source,
        version,
    };
    let temp_marker = marker.with_file_name(format!(".{archive_name}.pending"));
    let mut file = paths.create_private_file(&temp_marker)?;
    serde_json::to_writer(&mut file, &journal)?;
    file.flush()?;
    paths.sync_file(&file)?;
    drop(file);
    paths.durable_rename(&temp_marker, marker)?;
    Ok(())
}

fn read_journal(marker: &Path) -> Result<PendingRestore, StoreError> {
    validate_journal(serde_json::from_reader(open_regular_nofollow(marker)?)?)
}

fn validate_journal(journal: PendingRestore) -> Result<PendingRestore, StoreError> {
    let path = Path::new(&journal.archive);
    if !journal.archive.starts_with("restore-") || path.file_name() != Some(path.as_os_str()) {
        return Err(StoreError::InvalidData("invalid restore archive name"));
    }
    if matches!(&journal.source, RestoreSource::Daily { .. })
        && journal
            .archive
            .strip_prefix("restore-")
            .and_then(|time| NaiveDateTime::parse_from_str(time, ARCHIVE_TIME).ok())
            .is_none()
    {
        return Err(StoreError::InvalidData(
            "invalid daily restore archive name",
        ));
    }
    Ok(journal)
}

fn copy_and_sync(
    paths: &dyn Paths,
    mut source: File,
    destination: &Path,
) -> Result<(), StoreError> {
    let mut destination = paths.create_private_file(destination)?;
    std::io::copy(&mut source, &mut destination)?;
    paths.sync_file(&destination)?;
    Ok(())
}
