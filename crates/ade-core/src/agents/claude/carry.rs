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
    time::SystemTime,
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
    /// The session's file, or the one that the target already had, is not as it was copied.
    Changed,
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
    /// The file that the target already had, as it was before it was compared.
    held: Option<Seen>,
}

/// A file as it stood at one look. A client only appends to its transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    bytes: u64,
    modified: SystemTime,
}

impl Seen {
    fn at(path: &Path) -> io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(file) => Ok(Some(Self {
                bytes: file.len(),
                modified: file.modified()?,
            })),
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(cause) => Err(cause),
        }
    }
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
    let held = Seen::at(&target)?;
    match Transcript::find(target_home, id) {
        Ok(None) => {}
        Ok(Some(found)) if found.path == target => {
            if !is_prefix(&target, &source)? {
                return Err(CarryError::Conflict);
            }
        }
        Ok(Some(_)) | Err(_) => return Err(CarryError::Conflict),
    }
    Ok(Route {
        source,
        target,
        held,
    })
}

/// Whether the target's exact resume file already contains every source byte.
pub(crate) fn already_present(
    source_home: &Path,
    target_home: &Path,
    id: &str,
) -> io::Result<bool> {
    let Some(source) = Transcript::find(source_home, id)? else {
        return Ok(false);
    };
    let source_projects = source_home.join("projects");
    let Ok(relative) = source.path.strip_prefix(&source_projects) else {
        return Ok(false);
    };
    let Some(target) = Transcript::find(target_home, id)? else {
        return Ok(false);
    };
    if target.path != target_home.join("projects").join(relative) {
        return Ok(false);
    }
    is_prefix(&source.path, &target.path)
}

/// Copy the transcript and report what the target now holds. A target that
/// already holds the same bytes, or a prefix of them, is replaced atomically.
pub fn carry(route: &Route) -> Result<Carried, CarryError> {
    stage(route)?.place()
}

/// A whole copy that lies beside its target under a name that no client reads. It goes when it is
/// dropped before it is put in place. The folder of the project stays, also where it was made for this
/// copy: another start may be about to write into it.
pub struct Staged {
    route: Route,
    staging: PathBuf,
    /// The source before the copy began.
    copied: Option<Seen>,
    bytes: u64,
    sha256: String,
    placed: bool,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.placed {
            let _ = fs::remove_file(&self.staging);
        }
    }
}

impl Staged {
    /// Whether the disk gives back what was copied. It reads the whole copy.
    pub fn verified(&self) -> io::Result<bool> {
        Ok(digest(&self.staging)? == (self.bytes, self.sha256.clone()))
    }

    /// Whether both files are still as they were copied and compared: two looks at the disk, which
    /// read no file.
    pub fn check(&self) -> Result<(), CarryError> {
        let source = Seen::at(&self.route.source)?;
        if source != self.copied
            || source.is_none_or(|source| source.bytes != self.bytes)
            || Seen::at(&self.route.target)? != self.route.held
        {
            return Err(CarryError::Changed);
        }
        Ok(())
    }

    /// The copy becomes the target's file.
    pub fn place(mut self) -> Result<Carried, CarryError> {
        fs::rename(&self.staging, &self.route.target)?;
        self.placed = true;
        Ok(Carried {
            path: self.route.target.canonicalize()?,
            bytes: self.bytes,
            sha256: std::mem::take(&mut self.sha256),
        })
    }
}

/// Copy the transcript to the disk beside its target. Two starts of one session can do so at once,
/// so each copy has a name of its own.
pub fn stage(route: &Route) -> Result<Staged, CarryError> {
    stage_after(route, || ())
}

/// `folder_stands` runs once the folder of the project is there, before anything is written into it.
fn stage_after(route: &Route, folder_stands: impl FnOnce()) -> Result<Staged, CarryError> {
    let parent = route.target.parent().ok_or(CarryError::Missing)?;
    fs::create_dir_all(parent)?;
    folder_stands();
    let mut name = route
        .target
        .file_name()
        .ok_or(CarryError::Missing)?
        .to_owned();
    name.push(format!(".{}.ade-carry", uuid::Uuid::now_v7()));
    let copied = Seen::at(&route.source)?;
    let mut source = File::open(&route.source)?;
    let mut staged = Staged {
        route: route.clone(),
        staging: parent.join(name),
        copied,
        bytes: 0,
        sha256: String::new(),
        placed: false,
    };
    let mut copy = File::create_new(&staged.staging)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        copy.write_all(&buffer[..read])?;
        staged.bytes += read as u64;
    }
    copy.sync_all()?;
    // The target keeps the source's mode, as a copy of a transcript should.
    drop(copy);
    fs::set_permissions(&staged.staging, source.metadata()?.permissions())?;
    staged.sha256 = hex(&hasher.finalize());
    Ok(staged)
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

    /// Every file under the home.
    fn files(home: &Path) -> Vec<PathBuf> {
        let folders = fs::read_dir(home.join("projects")).unwrap();
        folders
            .flat_map(|folder| fs::read_dir(folder.unwrap().path()).unwrap())
            .map(|file| file.unwrap().path())
            .collect()
    }

    #[test]
    fn a_staged_copy_shows_only_once_it_is_placed_and_leaves_nothing_when_it_is_dropped() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (home(root.path(), "from"), root.path().join("to"));
        fs::create_dir_all(to.join("projects")).unwrap();
        put(&from, b"one\ntwo\n");
        let route = route(&from, &to, ID).unwrap();
        let (first, second) = (stage(&route).unwrap(), stage(&route).unwrap());
        assert!(Transcript::find(&to, ID).unwrap().is_none());
        assert_eq!(files(&to).len(), 2);
        assert!(first.verified().unwrap() && second.verified().unwrap());
        first.check().unwrap();
        first.place().unwrap();
        assert!(matches!(second.check(), Err(CarryError::Changed)));
        drop(second);
        assert_eq!(files(&to), std::slice::from_ref(&route.target));
        assert_eq!(fs::read(&route.target).unwrap(), b"one\ntwo\n");

        fs::remove_dir_all(to.join("projects/work")).unwrap();
        let route = super::route(&from, &to, ID).unwrap();
        drop(stage(&route).unwrap());
        assert_eq!(files(&to), [] as [PathBuf; 0]);
    }

    /// Event: two conversations of one project start on an account that has nothing of the project,
    /// and the first is refused just before the second is written there.
    #[test]
    fn a_copy_that_goes_leaves_the_folder_to_the_one_that_is_about_to_come() {
        const OTHER: &str = "018f0000-0000-7000-8000-000000000002";
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (home(root.path(), "from"), root.path().join("to"));
        fs::create_dir_all(to.join("projects")).unwrap();
        put(&from, b"one\n");
        fs::write(from.join(format!("projects/work/{OTHER}.jsonl")), b"two\n").unwrap();
        let first = stage(&route(&from, &to, ID).unwrap()).unwrap();
        let second = route(&from, &to, OTHER).unwrap();
        let staged = stage_after(&second, || drop(first));
        assert!(staged.is_ok(), "the second copy fails: {:?}", staged.err());
        staged.unwrap().place().unwrap();
        assert_eq!(files(&to), std::slice::from_ref(&second.target));
    }

    #[test]
    fn a_copy_is_refused_where_either_file_has_changed_since() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (home(root.path(), "from"), home(root.path(), "to"));
        let source = put(&from, b"one\ntwo\n");
        let earlier = put(&to, b"one\n");
        let staged = || stage(&route(&from, &to, ID).unwrap()).unwrap();
        let changed = |staged: &Staged| matches!(staged.check(), Err(CarryError::Changed));

        let copy = staged();
        assert!(!changed(&copy));
        fs::write(&source, b"one\ntwo\nthree\n").unwrap();
        assert!(changed(&copy));
        drop(copy);

        let copy = staged();
        fs::write(&earlier, b"one\ntwo\n").unwrap();
        assert!(changed(&copy));
        drop(copy);

        // The same length at another time.
        let copy = staged();
        let file = File::options().write(true).open(&source).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        assert!(changed(&copy));
        drop(copy);

        let copy = staged();
        fs::remove_file(&source).unwrap();
        assert!(changed(&copy));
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
