//! Carrying one Claude transcript into another account's home (accounts.md 5.5).
//!
//! A move copies the one session file it resumes to the same relative path
//! under the target home, never the account's whole history. Two different
//! files with one session id make Claude Code's lookup fail, so a file the
//! target already has is kept only when it is a byte prefix of the source.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

use super::Transcript;

const CHUNK: usize = 64 * 1024;

#[derive(Debug)]
pub enum CarryError {
    /// The source home has no transcript for the session.
    Missing,
    /// The target home would hold two different files for the session.
    Conflict,
    Io(io::Error),
}

impl From<io::Error> for CarryError {
    fn from(cause: io::Error) -> Self {
        Self::Io(cause)
    }
}

/// What was copied: where, how long, and its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carried {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
}

/// Where the session's transcript is and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub source: PathBuf,
    pub target: PathBuf,
}

/// The read-only part of a carry: find the source and decide the target, and
/// refuse a target that already holds another file for the session.
pub fn route(source_home: &Path, target_home: &Path, id: &str) -> Result<Route, CarryError> {
    // A source with two files for the id is as ambiguous as a target with two.
    let source = Transcript::find(source_home, id)
        .map_err(|_| CarryError::Conflict)?
        .ok_or(CarryError::Missing)?
        .path;
    let relative = source
        .strip_prefix(source_home.join("projects"))
        .map_err(|_| CarryError::Missing)?
        .to_owned();
    let target = target_home.join("projects").join(relative);
    match Transcript::find(target_home, id) {
        Ok(None) => {}
        Ok(Some(found)) if found.path == target => {
            if !is_prefix(&target, &source)? {
                return Err(CarryError::Conflict);
            }
        }
        Ok(Some(_)) | Err(_) => return Err(CarryError::Conflict),
    }
    Ok(Route { source, target })
}

/// Copy the transcript and report what the target now holds. A target that
/// already holds the same bytes, or a prefix of them, is replaced atomically.
pub fn carry(route: &Route) -> Result<Carried, CarryError> {
    let parent = route.target.parent().ok_or(CarryError::Missing)?;
    fs::create_dir_all(parent)?;
    let mut name = route
        .target
        .file_name()
        .ok_or(CarryError::Missing)?
        .to_owned();
    name.push(".ade-carry");
    let staging = parent.join(name);
    let mut source = File::open(&route.source)?;
    let mut copy = File::create(&staging)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = vec![0; CHUNK];
    let written = (|| -> io::Result<()> {
        loop {
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            copy.write_all(&buffer[..read])?;
            bytes += read as u64;
        }
        copy.sync_all()
    })();
    if let Err(cause) = written {
        let _ = fs::remove_file(&staging);
        return Err(cause.into());
    }
    drop(copy);
    // The target keeps the source's mode, as a copy of a transcript should.
    fs::set_permissions(&staging, source.metadata()?.permissions())?;
    if let Err(cause) = fs::rename(&staging, &route.target) {
        let _ = fs::remove_file(&staging);
        return Err(cause.into());
    }
    let path = route.target.canonicalize()?;
    Ok(Carried {
        path,
        bytes,
        sha256: hex(&hasher.finalize()),
    })
}

/// The length and SHA-256 of the whole file.
pub fn digest(path: &Path) -> io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = vec![0; CHUNK];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok((bytes, hex(&hasher.finalize())));
        }
        hasher.update(&buffer[..read]);
        bytes += read as u64;
    }
}

/// Whether the file at `path` still begins with `bytes` bytes whose SHA-256
/// is `sha256` (accounts.md 5.4, `verifying`).
pub fn begins_with(path: &Path, bytes: u64, sha256: &str) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut left = bytes;
    let mut buffer = vec![0; CHUNK];
    while left > 0 {
        let want = usize::try_from(left).map_or(CHUNK, |left| left.min(CHUNK));
        let read = file.read(&mut buffer[..want])?;
        if read == 0 {
            return Ok(false);
        }
        hasher.update(&buffer[..read]);
        left -= read as u64;
    }
    Ok(hex(&hasher.finalize()) == sha256)
}

/// Whether `candidate` is a byte prefix of `whole` (possibly all of it).
fn is_prefix(candidate: &Path, whole: &Path) -> io::Result<bool> {
    let mut short = File::open(candidate)?;
    let mut long = File::open(whole)?;
    if short.metadata()?.len() > long.metadata()?.len() {
        return Ok(false);
    }
    let mut left = vec![0; CHUNK];
    let mut right = vec![0; CHUNK];
    loop {
        let read = short.read(&mut left)?;
        if read == 0 {
            return Ok(true);
        }
        long.read_exact(&mut right[..read])?;
        if left[..read] != right[..read] {
            return Ok(false);
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "018f0000-0000-7000-8000-000000000001";

    fn home(root: &Path, name: &str) -> PathBuf {
        let home = root.join(name);
        fs::create_dir_all(home.join("projects/work")).unwrap();
        home
    }

    fn put(home: &Path, bytes: &[u8]) -> PathBuf {
        let path = home.join(format!("projects/work/{ID}.jsonl"));
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn copies_the_transcript_to_the_same_relative_path_and_reports_it() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (home(root.path(), "from"), home(root.path(), "to"));
        let source = put(&from, b"one\ntwo\n");
        let route = route(&from, &to, ID).unwrap();
        assert_eq!(route.source, source);
        assert_eq!(route.target, to.join(format!("projects/work/{ID}.jsonl")));
        let carried = carry(&route).unwrap();
        assert_eq!(fs::read(&route.target).unwrap(), b"one\ntwo\n");
        assert_eq!(carried.bytes, 8);
        assert_eq!(carried.path, route.target.canonicalize().unwrap());
        assert!(begins_with(&carried.path, carried.bytes, &carried.sha256).unwrap());
        assert!(!begins_with(&carried.path, carried.bytes, "0").unwrap());
        assert!(!begins_with(&carried.path, carried.bytes + 1, &carried.sha256).unwrap());
    }

    #[test]
    fn replaces_an_earlier_state_of_the_same_session_and_refuses_another_file() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (home(root.path(), "from"), home(root.path(), "to"));
        put(&from, b"one\ntwo\n");
        let earlier = put(&to, b"one\n");
        let route = route(&from, &to, ID).unwrap();
        carry(&route).unwrap();
        assert_eq!(fs::read(&earlier).unwrap(), b"one\ntwo\n");
        fs::write(&earlier, b"other\n").unwrap();
        assert!(matches!(
            super::route(&from, &to, ID),
            Err(CarryError::Conflict)
        ));
        // A longer file in the target is not a prefix either.
        fs::write(&earlier, b"one\ntwo\nthree\n").unwrap();
        assert!(matches!(
            super::route(&from, &to, ID),
            Err(CarryError::Conflict)
        ));
    }

    #[test]
    fn refuses_a_copy_under_another_project_folder_and_a_missing_source() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (home(root.path(), "from"), home(root.path(), "to"));
        assert!(matches!(route(&from, &to, ID), Err(CarryError::Missing)));
        put(&from, b"one\n");
        fs::create_dir_all(to.join("projects/elsewhere")).unwrap();
        fs::write(to.join(format!("projects/elsewhere/{ID}.jsonl")), b"one\n").unwrap();
        assert!(matches!(route(&from, &to, ID), Err(CarryError::Conflict)));
    }
}
