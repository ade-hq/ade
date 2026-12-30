//! Paths (contract section 4).

use std::borrow::Cow;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::api::ipc::Rendezvous;
use crate::error::PlatformError;

/// Whether the metadata represents a path that may redirect an open.
pub fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and other reparse points can redirect a path as well.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

/// The owner UID from file metadata on platforms that expose Unix ownership.
pub fn metadata_uid(metadata: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(metadata.uid())
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

/// Open a regular file without following its final component. Callers that
/// confine paths to a root also check the intermediate directories.
pub fn open_regular_nofollow(path: &Path) -> std::io::Result<File> {
    let metadata = std::fs::symlink_metadata(path)?;
    if is_link(&metadata) || !metadata.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if is_link(&metadata) || !metadata.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    Ok(file)
}

/// Open a canonical path and verify that the handle still names that file.
pub fn open_regular_canonical(path: &CanonicalPath) -> io::Result<File> {
    let file = open_regular_nofollow(path.as_path())?;
    verify_open_regular(&file, path)?;
    Ok(file)
}

/// Check the location of a handle before writing to an exclusively created file.
pub fn verify_open_regular(file: &File, path: &CanonicalPath) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let actual = {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?
    };
    #[cfg(target_os = "macos")]
    let actual = crate::macos::path_for_file(file)?;
    #[cfg(windows)]
    let actual = opened_windows_path(file)?;
    if actual != path.as_path() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    Ok(())
}

#[cfg(windows)]
fn opened_windows_path(file: &File) -> io::Result<PathBuf> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

    let mut buffer = vec![0; 260];
    loop {
        // SAFETY: The file handle is live and the buffer holds the given number of UTF-16 units.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            let raw = String::from_utf16(&buffer[..length]).map_err(io::Error::other)?;
            let path = crate::portable::paths::strip_final_path(&raw)
                .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
            return Ok(PathBuf::from(path));
        }
        buffer.resize(length + 1, 0);
    }
}

/// Prepares a path for SQLite's no-follow open. SQLite's Unix VFS also
/// rejects directory symlinks. Resolve the parent and leave the final
/// component for SQLite to check.
pub fn sqlite_nofollow_path(path: &Path) -> io::Result<Cow<'_, Path>> {
    if !cfg!(unix) {
        return Ok(Cow::Borrowed(path));
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SQLite file path",
        ));
    };
    Ok(Cow::Owned(parent.canonicalize()?.join(name)))
}

pub trait Paths: Send + Sync {
    fn home(&self) -> &Path;
    fn dirs(&self) -> &AdeDirs;
    /// Lock, endpoint and runtime directory (2.1). The only resolver for them.
    fn rendezvous(&self) -> Result<Rendezvous, PlatformError>;
    /// ~/project on every OS (the owner's layout); worktrees go to <root>/.worktrees/<project>/<task>.
    fn projects_root_default(&self) -> PathBuf;
    /// Creates `dir` if missing and makes it owner-only (4.6); refuses a link or another owner.
    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError>;
    /// Makes an open regular file owner-only (4.6), through its handle; refuses another owner. Call
    /// it before writing a secret into a new file.
    fn ensure_private_file(&self, file: &std::fs::File) -> Result<(), PlatformError>;
    /// Exclusively creates a new owner-only file before any data is written.
    fn create_private_file(&self, path: &Path) -> Result<File, PlatformError> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(path)
            .map_err(|error| PlatformError::io("create a private file", error))?;
        self.ensure_private_file(&file)?;
        Ok(file)
    }
    /// Repairs an existing Linux state file. Missing paths, links, other
    /// non-regular files and files owned by another user are left alone.
    fn repair_private_file(&self, path: &Path) -> Result<(), PlatformError> {
        #[cfg(target_os = "linux")]
        return crate::linux::repair_private_file(path);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            Ok(())
        }
    }
    /// Makes `link` a symbolic link to the directory `target` (platform contract 4.6). `link` must
    /// not exist. On Windows a directory symbolic link needs the privilege or Developer Mode.
    fn link_directory(&self, target: &Path, link: &Path) -> Result<(), PlatformError> {
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(target, link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(target, link);
        made.map_err(|error| PlatformError::io("link a directory", error))
    }
    /// An ADE-owned, private, empty directory, for `git -c core.hooksPath=<it>` (4.7).
    fn empty_dir(&self) -> Result<PathBuf, PlatformError>;
    /// 4.3. `path` must be absolute. Resolves links in the part that exists; the rest must be plain
    /// names and is appended as given.
    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError>;
    /// Component-wise: `path` equals `root` or lies below it. Both canonical.
    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool;
    /// The identity of an existing file or directory on its volume (4.3).
    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError>;
    /// Probes the directory itself.
    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError>;
    /// The task-folder slug rule (4.4).
    fn check_slug(&self, name: &str) -> Result<(), NameProblem>;
    /// Blocking. Flushes the file's data and metadata to stable storage by this OS's strongest
    /// documented call (4.8). Unsupported when the file system refuses that call; nothing weaker is
    /// tried.
    fn sync_file(&self, file: &std::fs::File) -> Result<(), PlatformError>;
    /// Blocking. Renames `from` to `to` in the same directory, refuses to replace an existing `to`, and
    /// returns once the new directory entry is durable as far as this OS documents (4.8). The caller has
    /// called `sync_file` on the file. Errors: Conflict (`to` exists; nothing changed), Unsupported
    /// (nothing changed), NotDurable (renamed, but the directory flush failed).
    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError>;
    /// Blocking. Flushes `dir`'s entries as `durable_rename` does; used to finish a publication that
    /// ended in NotDurable (4.9).
    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError>;
    fn long_paths(&self) -> LongPathSupport;
    /// The executable `name` (`.exe` added on Windows) beside the running executable, where the app
    /// bundle places the core and, in the smoke package, the fixture (9.4). NotFound if missing.
    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AdeDirs {
    pub config: PathBuf,
    pub state: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub logs: PathBuf,
    pub runtime: PathBuf,
}

/// UTF-8, absolute, no `.` or `..`, links resolved in the existing part. Compared as bytes.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct CanonicalPath(String);

impl CanonicalPath {
    /// Only `Paths::canonicalize` implementations make one.
    pub(crate) fn new(path: String) -> Self {
        CanonicalPath(path)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }
}

impl fmt::Display for CanonicalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Text form: Unix "<st_dev>:<st_ino>" in decimal; Windows "<volume serial>:<128-bit file id>" in hex.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct FileId(String);

impl FileId {
    /// Only `Paths::file_id` implementations make one.
    pub(crate) fn new(id: String) -> Self {
        FileId(id)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether both name the same object when the disk itself may have another number: an ordinary
    /// restart gives a disk another device number, and the object keeps its own. This is no proof
    /// across two disks, so a caller also compares the path.
    pub fn same_object(&self, other: &FileId) -> bool {
        let object = |id: &FileId| {
            let (_, object) = id.0.split_once(':')?;
            (!object.is_empty()).then(|| object.to_owned())
        };
        self == other || object(self).is_some_and(|own| object(other) == Some(own))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaseSensitivity {
    Sensitive,
    Insensitive,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameProblem {
    Empty,
    TooLong { max: usize },
    BadChar(char),
    EdgeHyphen,
    ReservedName,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LongPathSupport {
    NotLimited,
    Enabled,
    Disabled { limit: usize },
}
