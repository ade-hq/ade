//! The only door to a client home. Everything the engine reads of a home, a scratch tree or a
//! source checkout goes through [`HomeFs`], so a test can record every open and prove that a
//! refused entry was never opened (S11-a acceptance).

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::Paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    /// A symbolic link of any kind. Never followed.
    Link,
    /// A socket, a device, a pipe.
    Other,
}

/// A directory entry: its name and kind, nothing of its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: OsString,
    pub kind: EntryKind,
}

impl Entry {
    pub fn text(&self) -> String {
        self.name.to_string_lossy().into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub kind: EntryKind,
    /// Permission bits on Unix, 0 elsewhere.
    pub mode: u32,
}

pub trait HomeFs: Send + Sync {
    /// Name and kind of the entry itself; a link is reported as a link.
    fn metadata(&self, path: &Path) -> io::Result<Meta>;
    /// Names and kinds, sorted by name.
    fn read_dir(&self, path: &Path) -> io::Result<Vec<Entry>>;
    /// Opens the file and reads it. Fails with `InvalidData` when it is larger than `limit`.
    fn read(&self, path: &Path, limit: u64) -> io::Result<Vec<u8>>;
    /// `Paths::canonicalize` (platform.md 4.3): links resolved in the part that exists.
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
}

/// The real file system, canonicalizing through the platform's `Paths`.
pub struct StdFs {
    paths: Arc<dyn Paths>,
}

impl StdFs {
    pub fn new(paths: Arc<dyn Paths>) -> Self {
        StdFs { paths }
    }
}

fn kind_of(file_type: fs::FileType) -> EntryKind {
    if file_type.is_symlink() {
        EntryKind::Link
    } else if file_type.is_file() {
        EntryKind::File
    } else if file_type.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::Other
    }
}

impl HomeFs for StdFs {
    fn metadata(&self, path: &Path) -> io::Result<Meta> {
        let metadata = fs::symlink_metadata(path)?;
        let mode = ade_platform::permission_bits(&metadata);
        Ok(Meta {
            kind: kind_of(metadata.file_type()),
            mode,
        })
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<Entry>> {
        let mut entries = fs::read_dir(path)?
            .map(|entry| {
                let entry = entry?;
                Ok(Entry {
                    name: entry.file_name(),
                    kind: kind_of(entry.file_type()?),
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    fn read(&self, path: &Path, limit: u64) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the file is larger than the limit",
            ));
        }
        Ok(bytes)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        self.paths
            .canonicalize(path)
            .map(|canonical| canonical.as_path().to_owned())
            .map_err(io::Error::other)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Metadata,
    ReadDir,
    /// The content of the file was opened.
    Open,
    Canonicalize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub op: Op,
    pub path: PathBuf,
}

/// Records every call it forwards: the file-access trace of the acceptance.
pub struct RecordingFs<F: HomeFs> {
    inner: F,
    log: Mutex<Vec<Access>>,
}

impl<F: HomeFs> RecordingFs<F> {
    pub fn new(inner: F) -> Self {
        RecordingFs {
            inner,
            log: Mutex::new(Vec::new()),
        }
    }

    fn record(&self, op: Op, path: &Path) {
        self.log
            .lock()
            .expect("the access log is never poisoned")
            .push(Access {
                op,
                path: path.to_owned(),
            });
    }

    pub fn accesses(&self) -> Vec<Access> {
        self.log
            .lock()
            .expect("the access log is never poisoned")
            .clone()
    }

    /// The paths whose content was opened.
    pub fn opened(&self) -> Vec<PathBuf> {
        self.accesses()
            .into_iter()
            .filter(|access| access.op == Op::Open)
            .map(|access| access.path)
            .collect()
    }
}

impl<F: HomeFs> HomeFs for RecordingFs<F> {
    fn metadata(&self, path: &Path) -> io::Result<Meta> {
        self.record(Op::Metadata, path);
        self.inner.metadata(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<Entry>> {
        self.record(Op::ReadDir, path);
        self.inner.read_dir(path)
    }

    fn read(&self, path: &Path, limit: u64) -> io::Result<Vec<u8>> {
        self.record(Op::Open, path);
        self.inner.read(path, limit)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        self.record(Op::Canonicalize, path);
        self.inner.canonicalize(path)
    }
}
