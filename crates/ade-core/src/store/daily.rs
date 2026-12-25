//! Daily snapshots of a ready store for Settings and guarded offline restore.
//! The scheduler and offline restore hold an instance guard. Desktop inventory
//! only reads published copies, under the same directory lock as the scheduler.

use std::collections::HashSet;
use std::ffi::{OsString, c_int, c_void};
use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ade_platform::backup::{
    TEMP_INFIX, publish_verified_backup, sync_backup_directory, sync_backup_file,
};
use ade_platform::{
    InstanceGuard, Paths, PlatformError, Verdict, is_link, open_regular_nofollow, publish_backup,
    sqlite_nofollow_path,
};
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{OpenFlags, ffi};
use sha2::{Digest, Sha256};

use super::database::{
    DATABASE, SCHEMA_VERSION, connect, file_exists, remove_if_exists, verify_backup,
};
use super::{Store, StoreError};

const DIRECTORY: &str = "daily-backups";
const DAY_FORMAT: &str = "%Y%m%d";
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const KEEP: usize = 7;
const NAME_ATTEMPTS: u8 = 8;
const MAX_ENTRIES: usize = 256;
const RETRY_DELAY: Duration = Duration::from_secs(300);
const MAX_RUNS: u8 = 3;
/// How long a held directory lock is asked for again before the operation is refused, and never
/// past that operation's budget. A program that is just being started holds a copy of every open
/// file until it runs, so a lock that was let go can stay held for some milliseconds.
const LOCK_WAIT: Duration = Duration::from_millis(250);
const LOCK_LOOK: Duration = Duration::from_millis(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Stable basename. Use this value to resolve a candidate again before restore.
    pub id: String,
    pub date: NaiveDate,
    pub schema_version: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Published(Candidate),
    AlreadyPublished(Candidate),
    /// A backwards clock put this day outside the retained set.
    OutsideRetention,
}

/// Captured from a ready store. The scheduler can move this handle to a blocking
/// worker and release the store mutex before any backup I/O.
#[derive(Clone)]
pub struct DailyBackup {
    source: PathBuf,
}

impl Store {
    pub fn daily_backup(&self) -> DailyBackup {
        DailyBackup {
            source: self.path.clone(),
        }
    }
}

impl DailyBackup {
    /// Makes one attempt for the UTC date of `now`. Contention returns an error
    /// after a short wait for the lock. The budget bounds that wait, SQLite
    /// snapshot work and admission of further steps. An in-flight integrity check
    /// or filesystem call can overrun it.
    pub fn run(
        &self,
        paths: &dyn Paths,
        guard: &InstanceGuard,
        now: DateTime<Utc>,
        budget: Duration,
    ) -> Result<Outcome, StoreError> {
        self.run_until_stopped(paths, guard, now, budget, &AtomicBool::new(false))
    }

    pub(crate) fn run_until_stopped(
        &self,
        paths: &dyn Paths,
        _guard: &InstanceGuard,
        now: DateTime<Utc>,
        budget: Duration,
        stopping: &AtomicBool,
    ) -> Result<Outcome, StoreError> {
        let work = Work::new(budget, stopping)?;
        work.check()?;
        let state = &paths.dirs().state;
        if self.source != state.join(DATABASE) {
            return Err(StoreError::InvalidData(
                "daily backup store location changed",
            ));
        }
        let date = now.date_naive();
        let directory = state.join(DIRECTORY);
        paths.ensure_private_dir(&directory)?;
        let _lock = lock(paths, &directory, &work)?;
        let before = scan(&directory, &work)?;
        if before
            .iter()
            .filter(|candidate| candidate.date > date)
            .count()
            >= KEEP
        {
            return Ok(Outcome::OutsideRetention);
        }
        if let Some(candidate) = before.iter().find(|candidate| candidate.date == date) {
            confirm(paths, &directory, &before, &work)?;
            rotate(paths, &directory, &before, &work)?;
            return Ok(Outcome::AlreadyPublished(candidate.clone()));
        }

        let candidate = if let Some(recovered) = recover_today(paths, &directory, date, &work)? {
            recovered
        } else {
            let days = before.iter().map(|candidate| candidate.date).collect();
            publish_today(paths, &self.source, &directory, date, days, &work)?
        };
        let after = scan(&directory, &work)?;
        if !after.contains(&candidate) {
            return Err(StoreError::InvalidData(
                "published daily backup failed verification",
            ));
        }
        confirm(paths, &directory, &after, &work)?;
        rotate(paths, &directory, &after, &work)?;
        Ok(Outcome::Published(candidate))
    }
}

fn publish_today(
    paths: &dyn Paths,
    source: &Path,
    directory: &Path,
    date: NaiveDate,
    mut days: HashSet<NaiveDate>,
    work: &Work<'_>,
) -> Result<Candidate, StoreError> {
    let candidate = free_name(directory, date, work)?;
    let published = publish_backup(
        paths,
        &directory.join(&candidate.id),
        &mut |temp| {
            ensure_publication_room(directory, work)
                .and_then(|()| write_snapshot(paths, source, temp, work))
                .map_err(|e| e.to_string())
        },
        &mut |temp| {
            let backup = staged_candidate(temp).ok_or("unrecognized daily backup filename")?;
            if has_sidecars(temp).map_err(|e| e.to_string())? {
                return Err("interrupted daily backup has a SQLite sidecar".into());
            }
            let verdict = verify(temp, &backup, work).map_err(|e| e.to_string())?;
            if verdict != Verdict::Valid {
                return Ok(verdict);
            }
            if has_sidecars(&directory.join(&backup.id)).map_err(|e| e.to_string())? {
                return Err("daily backup destination has a SQLite sidecar".into());
            }
            // Recover at most one valid interrupted attempt per earlier day.
            if backup.id != candidate.id && (backup.date >= date || !days.insert(backup.date)) {
                return Err("daily backup already covered or pending".into());
            }
            Ok(verdict)
        },
    )?;
    if let Some(path) = published.unconfirmed.into_iter().next() {
        return Err(PlatformError::NotDurable {
            path,
            detail: "interrupted daily backup publication is unconfirmed".into(),
        }
        .into());
    }

    Ok(candidate)
}

fn recover_today(
    paths: &dyn Paths,
    directory: &Path,
    date: NaiveDate,
    work: &Work<'_>,
) -> Result<Option<Candidate>, StoreError> {
    let mut staged = Vec::new();
    for (index, entry) in fs::read_dir(directory)?.enumerate() {
        work.check()?;
        if index >= MAX_ENTRIES {
            return Err(StoreError::InvalidData(
                "daily backup directory entry limit exceeded",
            ));
        }
        let path = entry?.path();
        if let Some(candidate) = staged_candidate(&path).filter(|candidate| candidate.date == date)
        {
            staged.push((path, candidate));
        }
    }
    staged.sort_unstable_by(|(a, _), (b, _)| b.cmp(a));
    for (temp, candidate) in staged {
        work.check()?;
        let target = directory.join(&candidate.id);
        let metadata = fs::symlink_metadata(&temp)?;
        if !metadata.is_file()
            || is_link(&metadata)
            || has_sidecars(&temp)?
            || file_exists(&target)?
            || has_sidecars(&target)?
        {
            continue;
        }
        sync_backup_file(paths, &temp)?;
        if verify(&temp, &candidate, work)? == Verdict::Valid {
            publish_verified_backup(paths, &temp, &target)?;
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn ensure_publication_room(directory: &Path, work: &Work<'_>) -> Result<(), StoreError> {
    for (index, entry) in fs::read_dir(directory)?.enumerate() {
        work.check()?;
        entry?;
        if index + 1 >= MAX_ENTRIES {
            return Err(StoreError::InvalidData("no room in daily backup directory"));
        }
    }
    Ok(())
}

/// Verified and confirmed daily candidates, newest first. Suitable for local
/// Settings and for offline enumeration with the same instance guard.
pub fn candidates(
    paths: &dyn Paths,
    _guard: &InstanceGuard,
    budget: Duration,
) -> Result<Vec<Candidate>, StoreError> {
    let stopping = AtomicBool::new(false);
    let work = Work::new(budget, &stopping)?;
    work.check()?;
    let Some(directory) = existing_directory(paths)? else {
        return Ok(Vec::new());
    };
    let _lock = lock(paths, &directory, &work)?;
    let candidates = scan(&directory, &work)?;
    confirm(paths, &directory, &candidates, &work)?;
    Ok(candidates)
}

/// Resolves just one basename and checks the file again. Offline restore must
/// hold its exclusive guard from resolution through staging the verified copy.
pub fn resolve(
    paths: &dyn Paths,
    _guard: &InstanceGuard,
    id: &str,
    budget: Duration,
) -> Result<Option<PathBuf>, StoreError> {
    let stopping = AtomicBool::new(false);
    let work = Work::new(budget, &stopping)?;
    work.check()?;
    let candidate = parse(id).ok_or(StoreError::InvalidData("invalid daily backup ID"))?;
    let Some(directory) = existing_directory(paths)? else {
        return Ok(None);
    };
    let _lock = lock(paths, &directory, &work)?;
    let path = directory.join(id);
    if !file_exists(&path)? || verify(&path, &candidate, &work)? != Verdict::Valid {
        return Ok(None);
    }
    confirm(paths, &directory, &[candidate], &work)?;
    Ok(Some(path))
}

/// Captures the exact verified bytes to show for confirmation. Pass the returned
/// opaque ID to `store::restore_daily`. A missing or invalid copy returns None.
pub fn restore_id(
    paths: &dyn Paths,
    _guard: &InstanceGuard,
    basename: &str,
    budget: Duration,
) -> Result<Option<String>, StoreError> {
    let stopping = AtomicBool::new(false);
    let work = Work::new(budget, &stopping)?;
    let candidate =
        parse(basename).ok_or(StoreError::InvalidData("invalid daily backup basename"))?;
    require_directory(&paths.dirs().state)?;
    let Some(directory) = existing_directory(paths)? else {
        return Ok(None);
    };
    let _lock = lock(paths, &directory, &work)?;
    let path = directory.join(basename);
    if !file_exists(&path)? {
        return Ok(None);
    }
    let digest = hash_copy(open_regular_nofollow(&path)?, io::sink(), &work)?;
    if verify(&path, &candidate, &work)? != Verdict::Valid {
        return Ok(None);
    }
    confirm(paths, &directory, &[candidate], &work)?;
    if hash_copy(open_regular_nofollow(&path)?, io::sink(), &work)? != digest
        || has_sidecars(&path)?
    {
        return Err(StoreError::InvalidData(
            "daily backup changed during confirmation",
        ));
    }
    Ok(Some(format!("{basename}@{}", hex::encode(digest))))
}

/// Inventory holds one directory lock across enumeration and verification. An
/// existing directory without its scheduler lock is not a settled inventory.
pub(crate) fn desktop_inventory(
    paths: &dyn Paths,
    budget: Duration,
) -> Result<Vec<(Candidate, String)>, StoreError> {
    let stopping = AtomicBool::new(false);
    let work = Work::new(budget, &stopping)?;
    work.check()?;
    let Some(directory) = existing_directory(paths)? else {
        work.check()?;
        return Ok(Vec::new());
    };
    let lock_path = directory.join(".lock");
    let directory_id = paths.file_id(&directory)?;
    let lock_id = paths.file_id(&lock_path)?;
    let _lock = try_lock(open_regular_nofollow(&lock_path)?, &work)?;
    let entries = inventory_entries(&directory, &work)?;
    let mut candidates: Vec<_> = entries
        .iter()
        .filter_map(|entry| entry.to_str().and_then(parse))
        .collect();
    sort_candidates(&mut candidates);
    let mut inspected = Vec::with_capacity(candidates.len());
    for candidate in &candidates {
        let path = directory.join(&candidate.id);
        let file = open_regular_nofollow(&path)?;
        let file_id = paths.file_id(&path)?;
        let digest = hash_copy(file, io::sink(), &work)?;
        let verified = verify_inventory_candidate(&path, candidate, &work)?;
        inspected.push((candidate, file_id, digest, verified));
    }
    let changed = || StoreError::InvalidData("daily backup inventory changed");
    let mut choices = Vec::new();
    for (candidate, file_id, digest, verified) in inspected {
        let path = directory.join(&candidate.id);
        if hash_copy(open_regular_nofollow(&path)?, io::sink(), &work)? != digest
            || has_sidecars(&path)?
            || paths.file_id(&path)? != file_id
        {
            return Err(changed());
        }
        if verified && choices.len() < KEEP {
            let id = format!("{}@{}", candidate.id, hex::encode(digest));
            choices.push((candidate.clone(), id));
        }
    }
    require_directory(&directory)?;
    open_regular_nofollow(&lock_path)?;
    if entries != inventory_entries(&directory, &work)?
        || paths.file_id(&directory)? != directory_id
        || paths.file_id(&lock_path)? != lock_id
    {
        return Err(changed());
    }
    work.check()?;
    if choices.is_empty() && !candidates.is_empty() {
        return Err(StoreError::InvalidData(
            "no daily backups passed verification",
        ));
    }
    Ok(choices)
}

fn inventory_entries(directory: &Path, work: &Work<'_>) -> Result<Vec<OsString>, StoreError> {
    let mut entries = Vec::new();
    for (index, entry) in fs::read_dir(directory)?.enumerate() {
        work.check()?;
        if index >= MAX_ENTRIES {
            return Err(StoreError::InvalidData(
                "daily backup directory entry limit exceeded",
            ));
        }
        entries.push(entry?.file_name());
    }
    entries.sort_unstable();
    Ok(entries)
}

fn verify_inventory_candidate(
    path: &Path,
    candidate: &Candidate,
    work: &Work<'_>,
) -> Result<bool, StoreError> {
    work.check()?;
    if has_sidecars(path)? {
        return Err(StoreError::InvalidData("daily backup has SQLite sidecars"));
    }
    let mut file = open_regular_nofollow(path)?;
    let mut magic = [0; SQLITE_MAGIC.len()];
    // A short non-database file can be left under a final name by the scheduler.
    match file.read_exact(&mut magic) {
        Ok(()) if magic == *SQLITE_MAGIC => {}
        Ok(()) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    let mut format = [0; 4];
    file.read_exact(&mut format)?;
    // A recognizable SQLite file must declare the standalone rollback format.
    if format[2..] != [1, 1] {
        return Err(StoreError::InvalidData(
            "daily backup is not standalone SQLite",
        ));
    }
    let verdict = verify_backup(path, Some(candidate.schema_version))?;
    work.check()?;
    Ok(verdict == Verdict::Valid)
}

pub(crate) fn parse_restore_id(id: &str) -> Result<(Candidate, [u8; 32]), StoreError> {
    let invalid = || StoreError::InvalidData("invalid daily restore ID");
    let (basename, digest) = id.split_once('@').ok_or_else(invalid)?;
    let candidate = parse(basename).ok_or_else(invalid)?;
    let mut bytes = [0; 32];
    if digest.bytes().any(|byte| byte.is_ascii_uppercase())
        || hex::decode_to_slice(digest, &mut bytes).is_err()
    {
        return Err(invalid());
    }
    Ok((candidate, bytes))
}

pub(super) fn require_directory(path: &Path) -> Result<(), StoreError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(StoreError::InvalidData("invalid offline restore directory"));
    }
    Ok(())
}

/// Hold the daily lock while staging the chosen source. The caller also holds
/// the exclusive instance guard, fencing the scheduler.
pub(super) fn with_restore_source<T>(
    paths: &dyn Paths,
    candidate: &Candidate,
    work: &Work<'_>,
    stage: impl FnOnce(File) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let missing = || StoreError::InvalidData("selected daily backup is no longer available");
    let directory = existing_directory(paths)?.ok_or_else(missing)?;
    let _lock = lock(paths, &directory, work)?;
    let path = directory.join(&candidate.id);
    if !file_exists(&path)? {
        return Err(missing());
    }
    let file = open_regular_nofollow(&path)?;
    if has_sidecars(&path)? {
        return Err(StoreError::InvalidData("daily backup has SQLite sidecars"));
    }
    let staged = stage(file)?;
    if has_sidecars(&path)? {
        return Err(StoreError::InvalidData("daily backup has SQLite sidecars"));
    }
    Ok(staged)
}

pub(super) fn hash_copy(
    mut source: File,
    mut destination: impl Write,
    work: &Work<'_>,
) -> Result<[u8; 32], StoreError> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    loop {
        work.check()?;
        let count = source.read(&mut buffer)?;
        if count == 0 {
            return Ok(hash.finalize().into());
        }
        destination.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
    }
}

fn existing_directory(paths: &dyn Paths) -> Result<Option<PathBuf>, StoreError> {
    let directory = paths.dirs().state.join(DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Ok(meta) if meta.is_dir() && !is_link(&meta) => Ok(Some(directory)),
        Ok(_) => Err(StoreError::InvalidData("invalid daily backup directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn lock(paths: &dyn Paths, directory: &Path, work: &Work<'_>) -> Result<File, StoreError> {
    let path = directory.join(".lock");
    let file = match open_regular_nofollow(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // Another caller may have created it since we checked.
            match paths.create_private_file(&path) {
                Ok(file) => file,
                Err(create_error) => match open_regular_nofollow(&path) {
                    Ok(file) => file,
                    Err(_) => return Err(create_error.into()),
                },
            }
        }
        Err(error) => return Err(error.into()),
    };
    try_lock(file, work)
}

fn try_lock(file: File, work: &Work<'_>) -> Result<File, StoreError> {
    let until = (Instant::now() + LOCK_WAIT * 0).min(work.deadline);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if !work.stopped() && Instant::now() < until => {
                std::thread::sleep(LOCK_LOOK);
            }
            Err(TryLockError::WouldBlock) => {
                return Err(StoreError::Platform(PlatformError::Conflict {
                    what: "daily backup",
                    reason: "another daily backup operation is in progress".into(),
                }));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

fn name(version: u64, date: NaiveDate, attempt: u8) -> String {
    format!(
        "ade-v{version}-daily-{}-{attempt}.sqlite3",
        date.format(DAY_FORMAT)
    )
}

fn parse(id: &str) -> Option<Candidate> {
    let (version, rest) = id.strip_prefix("ade-v")?.split_once("-daily-")?;
    let (date, attempt) = rest.strip_suffix(".sqlite3")?.split_once('-')?;
    if date.len() != 8 || !date.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let schema_version = version.parse::<u64>().ok()?;
    let date = NaiveDate::parse_from_str(date, DAY_FORMAT).ok()?;
    let attempt = attempt.parse::<u8>().ok()?;
    ((1..=SCHEMA_VERSION).contains(&schema_version)
        && attempt < NAME_ATTEMPTS
        && name(schema_version, date, attempt) == id)
        .then(|| Candidate {
            id: id.to_owned(),
            date,
            schema_version,
        })
}

fn free_name(directory: &Path, date: NaiveDate, work: &Work<'_>) -> Result<Candidate, StoreError> {
    for attempt in 0..NAME_ATTEMPTS {
        work.check()?;
        let id = name(SCHEMA_VERSION, date, attempt);
        let target = directory.join(&id);
        if !file_exists(&target)? && !has_sidecars(&target)? {
            return parse(&id).ok_or(StoreError::InvalidData("invalid UTC date for daily backup"));
        }
    }
    Err(StoreError::InvalidData("no free daily backup name"))
}

fn staged_candidate(path: &Path) -> Option<Candidate> {
    let (id, suffix) = path.file_name()?.to_str()?.rsplit_once(TEMP_INFIX)?;
    (suffix.len() == 16
        && suffix
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then(|| parse(id))
    .flatten()
}

fn scan(directory: &Path, work: &Work<'_>) -> Result<Vec<Candidate>, StoreError> {
    let mut candidates = Vec::new();
    for (index, entry) in fs::read_dir(directory)?.enumerate() {
        work.check()?;
        if index >= MAX_ENTRIES {
            return Err(StoreError::InvalidData(
                "daily backup directory entry limit exceeded",
            ));
        }
        let entry = entry?;
        let Some(candidate) = entry.file_name().to_str().and_then(parse) else {
            continue;
        };
        if verify(&entry.path(), &candidate, work)? == Verdict::Valid {
            candidates.push(candidate);
        }
    }
    sort_candidates(&mut candidates);
    Ok(candidates)
}

fn sort_candidates(candidates: &mut [Candidate]) {
    candidates.sort_unstable_by(|a, b| {
        (b.date, b.schema_version, &b.id).cmp(&(a.date, a.schema_version, &a.id))
    });
}

pub(super) fn verify(
    path: &Path,
    backup: &Candidate,
    work: &Work<'_>,
) -> Result<Verdict, StoreError> {
    work.check()?;
    let meta = fs::symlink_metadata(path)?;
    let invalid = || Verdict::Invalid {
        reason: "daily backup must be a standalone SQLite file".into(),
    };
    if is_link(&meta) || !meta.is_file() {
        return Ok(invalid());
    }
    let mut header = [0; 20];
    if let Err(error) = open_regular_nofollow(path)?.read_exact(&mut header) {
        // An empty or short database is a definite verification failure.
        return if error.kind() == io::ErrorKind::UnexpectedEof {
            Ok(invalid())
        } else {
            Err(error.into())
        };
    }
    // File format read/write versions must both use rollback journaling. Opening
    // a WAL-mode file for verification could touch sidecars in the daily directory.
    if header[..16] != *SQLITE_MAGIC || header[18..20] != [1, 1] {
        return Ok(invalid());
    }
    if has_sidecars(path)? {
        return Ok(invalid());
    }
    let verdict = verify_backup(path, Some(backup.schema_version))?;
    work.check()?;
    Ok(verdict)
}

fn has_sidecars(path: &Path) -> Result<bool, StoreError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        if file_exists(Path::new(&sidecar))? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn write_snapshot(
    paths: &dyn Paths,
    source: &Path,
    temp: &Path,
    work: &Work<'_>,
) -> Result<(), StoreError> {
    work.check()?;
    paths.create_private_file(temp)?;
    let temp = sqlite_nofollow_path(temp)?;
    let temp = temp
        .to_str()
        .ok_or(StoreError::InvalidData("daily backup path is not UTF-8"))?;
    let connection = connect(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // SAFETY: the work budget outlives the local connection. The progress callback
    // only reads it and runs on this connection's SQLite thread.
    unsafe {
        ffi::sqlite3_progress_handler(
            connection.handle(),
            10_000,
            Some(snapshot_progress),
            std::ptr::from_ref(work).cast_mut().cast(),
        );
    }
    connection.execute("VACUUM INTO ?1", [temp])?;
    work.check()
}

unsafe extern "C" fn snapshot_progress(context: *mut c_void) -> c_int {
    // SAFETY: write_snapshot registered a live shared budget for this call.
    let work = unsafe { &*context.cast::<Work<'_>>() };
    c_int::from(work.stopped() || Instant::now() >= work.deadline)
}

fn confirm(
    paths: &dyn Paths,
    directory: &Path,
    candidates: &[Candidate],
    work: &Work<'_>,
) -> Result<(), StoreError> {
    if candidates.is_empty() {
        return Ok(());
    }
    // A final basename may survive an interrupted publication. Reconfirm it
    // before use, including the directory entry that first created the folder.
    for candidate in candidates {
        work.check()?;
        sync_backup_file(paths, &directory.join(&candidate.id))?;
    }
    sync_backup_directory(paths, directory)?;
    sync_backup_directory(paths, &paths.dirs().state)?;
    work.check()
}

fn rotate(
    paths: &dyn Paths,
    directory: &Path,
    candidates: &[Candidate],
    work: &Work<'_>,
) -> Result<(), StoreError> {
    prune(candidates, |candidate| {
        work.check()?;
        remove_if_exists(&directory.join(&candidate.id))
    })?;
    if candidates.len() > KEEP {
        sync_backup_directory(paths, directory)?;
    }
    work.check()
}

fn prune(
    candidates: &[Candidate],
    mut remove: impl FnMut(&Candidate) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    for candidate in candidates.iter().skip(KEEP).rev() {
        remove(candidate)?;
    }
    Ok(())
}

pub(super) struct Work<'a> {
    deadline: Instant,
    stopping: &'a AtomicBool,
}

impl<'a> Work<'a> {
    pub(super) fn new(budget: Duration, stopping: &'a AtomicBool) -> Result<Self, StoreError> {
        let deadline = Instant::now()
            .checked_add(budget)
            .ok_or(StoreError::InvalidData("invalid daily backup time budget"))?;
        Ok(Self { deadline, stopping })
    }

    fn stopped(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    pub(super) fn check(&self) -> Result<(), StoreError> {
        if self.stopped() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "daily backup stopped").into());
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "daily backup time budget exhausted",
            )
            .into());
        }
        Ok(())
    }
}

/// The supervisor owns one schedule and runs at most one attempt at a time.
#[derive(Default)]
pub(crate) struct Schedule {
    date: Option<NaiveDate>,
    attempts: u8,
    last_attempt: Option<Instant>,
}

impl Schedule {
    pub(crate) fn start(&mut self, date: NaiveDate, now: Instant) -> bool {
        if self.date != Some(date) {
            *self = Self {
                date: Some(date),
                ..Self::default()
            };
        }
        if self.attempts >= MAX_RUNS
            || self
                .last_attempt
                .is_some_and(|last| now.duration_since(last) < RETRY_DELAY)
        {
            return false;
        }
        self.attempts += 1;
        self.last_attempt = Some(now);
        true
    }

    pub(crate) fn complete(&mut self) {
        self.attempts = MAX_RUNS;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 1, day).unwrap()
    }

    #[test]
    fn rotation_stops_on_delete_failure_and_keeps_the_newest_seven() {
        let candidates: Vec<_> = (1..=10)
            .rev()
            .map(|day| Candidate {
                id: name(SCHEMA_VERSION, date(day), 0),
                date: date(day),
                schema_version: SCHEMA_VERSION,
            })
            .collect();
        let mut removed = Vec::new();
        let result = prune(&candidates, |candidate| {
            if candidate.date == date(2) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
            }
            removed.push(candidate.date);
            Ok(())
        });
        assert!(
            matches!(result, Err(StoreError::Io(ref error)) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        assert_eq!(removed, [date(1)]);
        prune(&candidates[..9], |candidate| {
            removed.push(candidate.date);
            Ok(())
        })
        .unwrap();
        assert_eq!(removed, [date(1), date(2), date(3)]);
    }

    #[test]
    fn schedule_limits_retries_and_runs_again_on_rollover() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        assert!(schedule.start(date(1), now));
        assert!(!schedule.start(date(1), now + RETRY_DELAY / 2));
        assert!(schedule.start(date(1), now + RETRY_DELAY));
        assert!(schedule.start(date(1), now + 2 * RETRY_DELAY));
        assert!(!schedule.start(date(1), now + 3 * RETRY_DELAY));
        assert!(schedule.start(date(2), now + 3 * RETRY_DELAY));
        schedule.complete();
        assert!(!schedule.start(date(2), now + 4 * RETRY_DELAY));
        assert!(schedule.start(date(3), now + 4 * RETRY_DELAY));
    }

    #[test]
    fn cancellation_stops_work_admission_and_the_sqlite_progress_callback() {
        let stopping = AtomicBool::new(false);
        let work = Work::new(Duration::from_secs(20), &stopping).unwrap();
        assert!(work.check().is_ok());
        stopping.store(true, Ordering::Relaxed);
        assert!(
            matches!(work.check(), Err(StoreError::Io(ref error)) if error.kind() == io::ErrorKind::Interrupted)
        );
        // SAFETY: the same live Work pointer used by write_snapshot.
        assert_eq!(
            unsafe { snapshot_progress(std::ptr::from_ref(&work).cast_mut().cast()) },
            1
        );
    }

    #[test]
    fn the_wait_for_a_held_lock_stays_inside_the_budget() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let holder = file.reopen().unwrap();
        holder.try_lock().unwrap();
        let stopping = AtomicBool::new(false);
        let work = Work::new(Duration::from_millis(20), &stopping).unwrap();
        let asked = Instant::now();
        let refused = try_lock(file.reopen().unwrap(), &work);
        assert!(
            matches!(
                refused,
                Err(StoreError::Platform(PlatformError::Conflict { .. }))
            ),
            "{refused:?}"
        );
        assert!(asked.elapsed() < LOCK_WAIT, "{:?}", asked.elapsed());
    }
}
