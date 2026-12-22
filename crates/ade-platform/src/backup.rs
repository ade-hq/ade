//! Store backup publication (contract 4.9, decision 17). The SQLite steps are the caller's, passed
//! in as callbacks; the file-system steps and their order are the platform's.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::api::paths::{Paths, open_regular_nofollow};
use crate::error::PlatformError;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Verdict {
    Valid,
    Invalid { reason: String },
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Published {
    /// Leftovers this call published under their own final names: earlier versions' backups.
    pub recovered: Vec<PathBuf>,
    /// Leftovers left as they are, because their check or publication was inconclusive.
    pub retained: Vec<PathBuf>,
    /// Leftovers this call renamed to their own final names whose directory entry is not confirmed
    /// durable even after the repeated flush (4.8's `NotDurable` twice): complete, verified earlier
    /// backups at these paths, not confirmed on stable storage. Never this call's own backup.
    pub unconfirmed: Vec<PathBuf>,
}

/// The infix of a temporary backup name: `<final name>.tmp-<16 hex digits>`.
pub const TEMP_INFIX: &str = ".tmp-";

/// Blocking. Ok only when a backup written by this call has been flushed, verified and durably
/// published at `final_path`; only then may the migration start. `write` must create the database at
/// the given path (ADE-9b: `VACUUM INTO`). `verify` opens a file read-only and checks it against the
/// version its own final name records, never the store's current one: Ok(Valid); Ok(Invalid) when
/// it is provably not a usable backup; Err when the check could not finish, which counts as
/// inconclusive. A failed `write`, or a `verify` of the new backup that is not Ok(Valid), comes back
/// as `Backup { step, detail }`.
///
/// The caller gives every call a final name no earlier call used (ADE-9b: the version and the UTC
/// time, `ade-v<v>-<time>.sqlite3`). Step 1 still checks every leftover: one whose name is this
/// call's own final name is flushed and verified like the others and deleted when Invalid, but a
/// valid one is retained, never renamed onto `final_path`, so no leftover can stand in for this
/// call's backup.
pub fn publish_backup(
    paths: &dyn Paths,
    final_path: &Path,
    write: &mut dyn FnMut(&Path) -> Result<(), String>,
    verify: &mut dyn FnMut(&Path) -> Result<Verdict, String>,
) -> Result<Published, PlatformError> {
    let (dir, final_name) = split_final(final_path)?;
    let mut published = Published::default();

    // Step 1: settle leftovers of earlier runs. None of them counts for this call.
    for (leftover, name) in leftovers(dir)? {
        let target = dir.join(&name);
        if sync_path(paths, &leftover).is_err() {
            published.retained.push(leftover);
            continue;
        }
        match verify(&leftover) {
            Ok(Verdict::Valid) if name == final_name || exists(&target) => {
                published.retained.push(leftover);
            }
            Ok(Verdict::Valid) => match publish_verified_backup(paths, &leftover, &target) {
                Ok(()) => published.recovered.push(target),
                // The rename happened and the repeated flush failed.
                Err(PlatformError::NotDurable { .. }) => published.unconfirmed.push(target),
                // Conflict, Unsupported or an OS failure: nothing was renamed (4.8).
                Err(_) => published.retained.push(leftover),
            },
            Ok(Verdict::Invalid { .. }) => {
                if std::fs::remove_file(&leftover).is_err() {
                    published.retained.push(leftover);
                }
            }
            Err(_) => published.retained.push(leftover),
        }
    }

    // Step 2: a temporary name in the same directory that does not exist.
    if exists(final_path) {
        return Err(PlatformError::Conflict {
            what: "backup",
            reason: format!("{} exists", final_path.display()),
        });
    }
    let temp = (0..8)
        .map(|_| dir.join(format!("{final_name}{TEMP_INFIX}{}", random_hex16())))
        .find(|candidate| !exists(candidate))
        .ok_or_else(|| PlatformError::Conflict {
            what: "backup",
            reason: "no free temporary name".into(),
        })?;

    // Steps 3 to 5: write, flush, verify. Any failure deletes this call's own file.
    let checked = write(&temp)
        .map_err(|detail| PlatformError::Backup {
            step: "write",
            detail,
        })
        .and_then(|()| sync_path(paths, &temp))
        .and_then(|()| match verify(&temp) {
            Ok(Verdict::Valid) => Ok(()),
            Ok(Verdict::Invalid { reason }) => Err(PlatformError::Backup {
                step: "verify",
                detail: reason,
            }),
            Err(detail) => Err(PlatformError::Backup {
                step: "verify",
                detail,
            }),
        });
    if let Err(error) = checked {
        remove_quietly(&temp);
        return Err(error);
    }

    // Step 6: publish.
    match publish_verified_backup(paths, &temp, final_path) {
        Ok(()) => Ok(published),
        Err(error @ PlatformError::NotDurable { .. }) => Err(error),
        Err(error) => {
            // Conflict, Unsupported or an OS failure: nothing was renamed, so the file is ours.
            remove_quietly(&temp);
            Err(error)
        }
    }
}

/// Publishes a flushed, verified backup from a staging name in the same
/// directory. A failed post-rename flush is retried once under contract 4.9.
pub fn publish_verified_backup(
    paths: &dyn Paths,
    staged_path: &Path,
    final_path: &Path,
) -> Result<(), PlatformError> {
    let Some(dir) = final_path
        .parent()
        .filter(|dir| dir.is_absolute() && staged_path.parent() == Some(*dir))
    else {
        return Err(PlatformError::InvalidInput {
            what: "backup publication",
            reason: "staging and publication must share an absolute directory".into(),
        });
    };
    match paths.durable_rename(staged_path, final_path) {
        Err(PlatformError::NotDurable { .. }) => {
            repeat_durability(paths, dir, final_path).map_err(|error| PlatformError::NotDurable {
                path: final_path.to_path_buf(),
                detail: error.to_string(),
            })
        }
        result => result,
    }
}

fn split_final(final_path: &Path) -> Result<(&Path, String), PlatformError> {
    let invalid = |reason: &str| PlatformError::InvalidInput {
        what: "backup path",
        reason: reason.to_owned(),
    };
    if !final_path.is_absolute() {
        return Err(invalid("the backup path must be absolute"));
    }
    let dir = final_path
        .parent()
        .ok_or_else(|| invalid("the backup path has no directory"))?;
    let name = final_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("the backup file name must be UTF-8"))?;
    if name.contains(TEMP_INFIX) {
        return Err(invalid("the backup file name contains the temporary infix"));
    }
    Ok((dir, name.to_owned()))
}

/// Every `<name>.tmp-<16 hex>` regular file in `dir`, with its `<name>`.
fn leftovers(dir: &Path) -> Result<Vec<(PathBuf, String)>, PlatformError> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| PlatformError::io("read_dir", e))?;
    for entry in entries {
        let entry = entry.map_err(|e| PlatformError::io("read_dir", e))?;
        let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some((name, suffix)) = file_name.rsplit_once(TEMP_INFIX) else {
            continue;
        };
        let hex = suffix.len() == 16
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if hex && !name.is_empty() && is_file {
            found.push((entry.path(), name.to_owned()));
        }
    }
    found.sort();
    Ok(found)
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn remove_quietly(path: &Path) {
    let _ = std::fs::remove_file(path);
}

fn sync_path(paths: &dyn Paths, path: &Path) -> Result<(), PlatformError> {
    // Write access: Windows' FlushFileBuffers needs it (4.8).
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| PlatformError::io("open", e))?;
    paths.sync_file(&file)
}

/// Flushes a staged or published backup without following links. Windows opens it with
/// write access and write-through, as when repeating a failed publication flush.
pub fn sync_backup_file(paths: &dyn Paths, path: &Path) -> Result<(), PlatformError> {
    let file = open_write_through(path).unwrap_or_else(|| {
        open_regular_nofollow(path).map_err(|e| PlatformError::io("open a backup file", e))
    })?;
    paths.sync_file(&file)
}

/// Flushes a backup directory or its parent after the published file has been
/// flushed. Windows can rely on that file flush when directory flush is unsupported.
pub fn sync_backup_directory(paths: &dyn Paths, dir: &Path) -> Result<(), PlatformError> {
    directory_flush(paths.sync_dir(dir), cfg!(windows))
}

fn directory_flush(
    result: Result<(), PlatformError>,
    allow_unsupported: bool,
) -> Result<(), PlatformError> {
    match result {
        Err(PlatformError::Unsupported { .. }) if allow_unsupported => Ok(()),
        result => result,
    }
}

/// 4.9, NotDurable in step 6: repeat the durability step once. Linux and macOS flush the directory.
/// Windows flushes the directory too and always flushes the renamed file again through a new
/// write-through handle (4.8): Microsoft documents `FlushFileBuffers` for files and volumes, not
/// directories, so a directory flush that works does not stand in for the file's own flush.
fn repeat_durability(
    paths: &dyn Paths,
    dir: &Path,
    final_path: &Path,
) -> Result<(), PlatformError> {
    repeat_flushes(paths, dir, final_path, open_write_through)
}

/// `reopen` gives the published file's write-through handle where the file is flushed again
/// (Windows) and None where the directory flush alone repeats the step. With a handle, the repeat
/// holds only when the file flush works and the directory flush works or is `Unsupported`; the
/// file flush runs whatever the directory flush returned.
fn repeat_flushes(
    paths: &dyn Paths,
    dir: &Path,
    final_path: &Path,
    reopen: fn(&Path) -> Option<Result<std::fs::File, PlatformError>>,
) -> Result<(), PlatformError> {
    let directory = paths.sync_dir(dir);
    let Some(file) = reopen(final_path) else {
        return directory;
    };
    let file = file.and_then(|file| paths.sync_file(&file));
    directory_flush(directory, true).and(file)
}

#[cfg(windows)]
fn open_write_through(path: &Path) -> Option<Result<std::fs::File, PlatformError>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH,
    };

    Some(
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_WRITE_THROUGH | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .and_then(|file| {
                let metadata = file.metadata()?;
                if !metadata.is_file() || crate::api::paths::is_link(&metadata) {
                    return Err(std::io::Error::other("expected a regular file"));
                }
                Ok(file)
            })
            .map_err(|e| PlatformError::io("open a backup file for write-through", e)),
    )
}

#[cfg(not(windows))]
fn open_write_through(_path: &Path) -> Option<Result<std::fs::File, PlatformError>> {
    None
}

/// 16 lowercase hex digits, unique enough for a temporary name in a directory only the instance
/// holder writes.
fn random_hex16() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    if let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        hasher.write_u128(now.as_nanos());
    }
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_names_are_sixteen_hex_digits() {
        let a = random_hex16();
        let b = random_hex16();
        assert_eq!(a.len(), 16);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_ne!(a, b);
    }

    fn reopen(path: &Path) -> Option<Result<std::fs::File, PlatformError>> {
        Some(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|e| PlatformError::io("open", e)),
        )
    }

    fn no_reopen(_path: &Path) -> Option<Result<std::fs::File, PlatformError>> {
        None
    }

    #[test]
    fn repeat_flushes_the_published_file_where_it_reopens() {
        use crate::fake::Durability::{self, Fails, Unsupported, Works};
        use crate::fake::{self, FakeConfig};
        type Reopen = fn(&Path) -> Option<Result<std::fs::File, PlatformError>>;

        let root = std::env::temp_dir().join(format!("ade-backup-repeat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (platform, handle) = fake::platform(FakeConfig::new(&root)).expect("fake platform");
        let dir = root.join("backups");
        std::fs::create_dir_all(&dir).expect("backups");
        let published = dir.join("store-v1.db");
        std::fs::write(&published, b"backup").expect("published");

        // (directory flush, file flush, reopen, whether the repeat holds)
        let cases: [(Durability, Durability, Reopen, bool); 8] = [
            // Windows: a directory flush that works does not hide a failed file flush.
            (Works, Fails, reopen, false),
            (Works, Works, reopen, true),
            (Unsupported, Works, reopen, true),
            (Unsupported, Fails, reopen, false),
            (Fails, Works, reopen, false),
            // Linux and macOS: the directory flush alone repeats the step.
            (Works, Fails, no_reopen, true),
            (Fails, Works, no_reopen, false),
            (Unsupported, Works, no_reopen, false),
        ];
        for (n, (directory, file, reopen, holds)) in cases.into_iter().enumerate() {
            handle.set_faults(|f| {
                f.paths.sync_dir = directory;
                f.paths.sync_file = file;
            });
            let result = repeat_flushes(platform.paths.as_ref(), &dir, &published, reopen);
            assert_eq!(result.is_ok(), holds, "case {n}: {result:?}");
        }

        let paths = platform.paths.as_ref();
        handle.set_faults(|f| {
            f.paths.sync_dir = Unsupported;
            f.paths.sync_file = Works;
        });
        sync_backup_file(paths, &published).expect("flush published file");
        for directory in [&dir, &root] {
            assert_eq!(
                sync_backup_directory(paths, directory).is_ok(),
                cfg!(windows)
            );
        }
        handle.set_faults(|f| {
            f.paths.sync_dir = Fails;
            f.paths.sync_file = Fails;
        });
        assert!(sync_backup_file(paths, &published).is_err());
        for directory in [&dir, &root] {
            assert!(sync_backup_directory(paths, directory).is_err());
        }
        drop(platform);
        let _ = std::fs::remove_dir_all(&root);
    }
}
