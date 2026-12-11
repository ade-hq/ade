//! Linux XDG directories and file identity (contract 2.1 and 4).

use std::ffi::CString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::portable::names::{LOCK_FILE, PRODUCT_DIR_LOWER, SOCKET_FILE};
use crate::portable::paths::{self as portable, PathStyle};
use crate::unix::lock::TempFile;
use crate::{
    AdeDirs, CanonicalPath, CaseSensitivity, EndpointAddress, FileId, LongPathSupport, NameProblem,
    NativeContext, PathRefusal, Paths, PlatformError, Rendezvous,
};

pub(super) fn paths(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    let home = std::env::home_dir()
        .filter(|home| home.is_absolute())
        .ok_or_else(|| PlatformError::NotFound {
            what: "home directory",
            detail: "no absolute home".into(),
        })?;
    let runtime_base = absolute_env("XDG_RUNTIME_DIR");
    let dirs = if let Some(root) = &ctx.root_override {
        portable::override_dirs(root)
    } else {
        let xdg = |var, fallback| {
            absolute_env(var)
                .unwrap_or_else(|| home.join(fallback))
                .join(PRODUCT_DIR_LOWER)
        };
        let state = xdg("XDG_STATE_HOME", ".local/state");
        AdeDirs {
            config: xdg("XDG_CONFIG_HOME", ".config"),
            data: xdg("XDG_DATA_HOME", ".local/share"),
            cache: xdg("XDG_CACHE_HOME", ".cache"),
            logs: state.join("logs"),
            state,
            runtime: runtime_base
                .as_ref()
                .map(|base| base.join(PRODUCT_DIR_LOWER))
                .unwrap_or_default(),
        }
    };
    Ok(Arc::new(LinuxPaths {
        home,
        dirs,
        runtime_base,
        overridden: ctx.root_override.is_some(),
    }))
}

pub(super) fn absolute_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

struct LinuxPaths {
    home: PathBuf,
    dirs: AdeDirs,
    runtime_base: Option<PathBuf>,
    overridden: bool,
}

fn runtime_error(reason: impl Into<String>) -> PlatformError {
    PlatformError::RuntimeDirUnavailable {
        reason: reason.into(),
    }
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

fn open_dir(dir: &Path, flags: i32) -> io::Result<File> {
    // The lexical component collection removes a trailing slash, so O_NOFOLLOW still
    // applies to the last named component when the caller supplied one.
    let path: PathBuf = dir.components().collect();
    OpenOptions::new()
        .read(true)
        .custom_flags(flags | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

/// `renameat2(RENAME_EXCHANGE)` of two entries of one directory, opened without following a link.
pub(crate) fn exchange_entries(first: &Path, second: &Path) -> io::Result<()> {
    let (Some(parent), Some(other)) = (first.parent(), second.parent()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an exchange without a parent directory",
        ));
    };
    if parent != other {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an exchange across directories",
        ));
    }
    let dir = open_dir(parent, 0)?;
    let name = |path: &Path| {
        path.file_name()
            .and_then(|name| CString::new(name.as_bytes()).ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected a file name"))
    };
    let (first_name, second_name) = (name(first)?, name(second)?);
    // SAFETY: the names are NUL-terminated and dir pins their common parent.
    let status = unsafe {
        libc::renameat2(
            dir.as_raw_fd(),
            first_name.as_ptr(),
            dir.as_raw_fd(),
            second_name.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if status < 0 {
        return Err(io::Error::last_os_error());
    }
    dir.sync_all()
}

pub(crate) fn repair_private_file(path: &Path) -> Result<(), PlatformError> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(PlatformError::io("open state file for mode repair", error)),
    };
    let meta = file
        .metadata()
        .map_err(|error| PlatformError::io("inspect state file for mode repair", error))?;
    if meta.is_file() && meta.uid() == uid() && meta.mode() & 0o7777 != 0o600 {
        // O_PATH accepts mode 000; the procfs entry pins the inode across renames.
        fs::set_permissions(
            format!("/proc/self/fd/{}", file.as_raw_fd()),
            fs::Permissions::from_mode(0o600),
        )
        .map_err(|error| PlatformError::io("repair state file permissions", error))?;
    }
    Ok(())
}

fn utf8(path: &Path) -> Result<&str, PlatformError> {
    path.to_str().ok_or(PlatformError::UnsupportedPath {
        reason: PathRefusal::NotUtf8,
    })
}

fn flush(result: io::Result<()>, op: &'static str) -> Result<(), PlatformError> {
    match result {
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::EOPNOTSUPP | libc::ENOSYS)
            ) =>
        {
            Err(PlatformError::unsupported(op))
        }
        result => result.map_err(|e| PlatformError::io(op, e)),
    }
}

impl Paths for LinuxPaths {
    fn home(&self) -> &Path {
        &self.home
    }

    fn dirs(&self) -> &AdeDirs {
        &self.dirs
    }

    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        if !self.overridden {
            let base = self
                .runtime_base
                .as_ref()
                .ok_or_else(|| runtime_error("XDG_RUNTIME_DIR must name an absolute directory"))?;
            let meta = open_dir(base, libc::O_PATH)
                .and_then(|dir| dir.metadata())
                .map_err(|e| runtime_error(format!("cannot open XDG_RUNTIME_DIR: {e}")))?;
            if meta.uid() != uid() || meta.mode() & 0o7777 != 0o700 {
                return Err(runtime_error(
                    "XDG_RUNTIME_DIR must be owned by this user and have mode 0700",
                ));
            }
        }
        let runtime_dir = self.dirs.runtime.clone();
        let socket = runtime_dir.join(SOCKET_FILE);
        const LIMIT: usize = 107;
        let len = utf8(&socket)?.len();
        if len > LIMIT {
            return Err(PlatformError::PathTooLong { len, max: LIMIT });
        }
        Ok(Rendezvous {
            lock: runtime_dir.join(LOCK_FILE),
            endpoint: EndpointAddress::UnixSocket(socket),
            runtime_dir,
        })
    }

    fn projects_root_default(&self) -> PathBuf {
        self.home.join("project")
    }

    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        let path: PathBuf = dir.components().collect();
        let mut builder = DirBuilder::new();
        builder.mode(0o700).recursive(true);
        builder
            .create(&path)
            .map_err(|e| PlatformError::io("create the private directory", e))?;
        let file = open_dir(&path, libc::O_PATH).map_err(|e| {
            PlatformError::io("open the private directory without following a link", e)
        })?;
        let meta = file
            .metadata()
            .map_err(|e| PlatformError::io("inspect the private directory", e))?;
        if meta.uid() != uid() {
            return Err(PlatformError::PermissionDenied {
                what: "private directory",
                detail: "the directory is owned by another user".into(),
            });
        }
        if meta.mode() & 0o7777 != 0o700 {
            // O_PATH also opens a directory with no read permission. The procfs link
            // targets this descriptor, even if the original path is renamed.
            fs::set_permissions(
                format!("/proc/self/fd/{}", file.as_raw_fd()),
                fs::Permissions::from_mode(0o700),
            )
            .map_err(|e| PlatformError::io("set private directory permissions", e))?;
        }
        Ok(())
    }

    fn ensure_private_file(&self, file: &File) -> Result<(), PlatformError> {
        let meta = file
            .metadata()
            .map_err(|e| PlatformError::io("inspect the private file", e))?;
        if !meta.is_file() {
            return Err(PlatformError::Conflict {
                what: "private file",
                reason: "not a regular file".into(),
            });
        }
        if meta.uid() != uid() {
            return Err(PlatformError::PermissionDenied {
                what: "private file",
                detail: "the file is owned by another user".into(),
            });
        }
        if meta.mode() & 0o7777 != 0o600 {
            // fchmod on the open file: the descriptor names the file even if its path changed.
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| PlatformError::io("set private file permissions", e))?;
        }
        Ok(())
    }

    fn empty_dir(&self) -> Result<PathBuf, PlatformError> {
        self.ensure_private_dir(&self.dirs.data)?;
        let dir = self.dirs.data.join("empty");
        self.ensure_private_dir(&dir)?;
        let mut entries =
            fs::read_dir(&dir).map_err(|e| PlatformError::io("read the hooks directory", e))?;
        if entries
            .next()
            .transpose()
            .map_err(|e| PlatformError::io("read the hooks directory", e))?
            .is_some()
        {
            return Err(PlatformError::Conflict {
                what: "empty hooks directory",
                reason: "the directory contains entries".into(),
            });
        }
        Ok(dir)
    }

    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError> {
        let input = utf8(path)?;
        if input.starts_with(r"\\.\") {
            return Err(PlatformError::UnsupportedPath {
                reason: PathRefusal::Device,
            });
        }
        if input.starts_with(r"\\") {
            return Err(PlatformError::UnsupportedPath {
                reason: PathRefusal::Unc,
            });
        }
        portable::check_input(input, PathStyle::Unix)
            .map_err(|reason| PlatformError::UnsupportedPath { reason })?;
        let mut prefix = input.trim_end_matches('/');
        let mut tail = Vec::new();
        loop {
            let existing = Path::new(if prefix.is_empty() { "/" } else { prefix });
            match fs::canonicalize(existing) {
                Ok(mut canonical) => {
                    portable::check_new_tail(tail.iter().copied())
                        .map_err(|reason| PlatformError::UnsupportedPath { reason })?;
                    canonical.extend(tail.iter().rev());
                    return Ok(CanonicalPath::new(utf8(&canonical)?.into()));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    // An existing dangling symlink cannot be appended as a missing name.
                    match fs::symlink_metadata(existing) {
                        Err(missing) if missing.kind() == io::ErrorKind::NotFound => {}
                        _ => return Err(PlatformError::io("canonicalize path", e)),
                    }
                    let Some((parent, name)) = prefix.rsplit_once('/') else {
                        return Err(PlatformError::io("canonicalize path", e));
                    };
                    tail.push(name);
                    prefix = parent.trim_end_matches('/');
                }
                Err(e) => return Err(PlatformError::io("canonicalize path", e)),
            }
        }
    }

    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool {
        portable::is_within(root.as_str(), path.as_str(), PathStyle::Unix)
    }

    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError> {
        let meta = fs::metadata(path).map_err(|e| PlatformError::io("stat path identity", e))?;
        Ok(FileId::new(format!("{}:{}", meta.dev(), meta.ino())))
    }

    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError> {
        let Ok((file, temp)) = TempFile::create(dir, "case") else {
            return Ok(CaseSensitivity::Unknown);
        };
        let alternate = temp
            .0
            .file_name()
            .expect("temporary filename")
            .to_ascii_uppercase();
        match fs::metadata(dir.join(alternate)) {
            Ok(meta) => {
                let original = file
                    .metadata()
                    .map_err(|e| PlatformError::io("stat case probe", e))?;
                if (meta.dev(), meta.ino()) == (original.dev(), original.ino()) {
                    Ok(CaseSensitivity::Insensitive)
                } else {
                    Ok(CaseSensitivity::Sensitive)
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(CaseSensitivity::Sensitive),
            Err(_) => Ok(CaseSensitivity::Unknown),
        }
    }

    fn check_slug(&self, name: &str) -> Result<(), NameProblem> {
        crate::portable::names::check_slug(name)
    }

    fn sync_file(&self, file: &File) -> Result<(), PlatformError> {
        flush(file.sync_all(), "flush file contents and metadata")
    }

    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        let (Some(parent), Some(destination)) = (from.parent(), to.parent()) else {
            return Err(PlatformError::unsupported(
                "durable rename without a parent directory",
            ));
        };
        if parent != destination {
            return Err(PlatformError::unsupported(
                "durable rename across directories",
            ));
        }
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let dir =
            open_dir(parent, 0).map_err(|e| PlatformError::io("open the rename directory", e))?;
        flush(dir.sync_all(), "flush directory entries")?;
        let filename = |path: &Path| {
            path.file_name()
                .and_then(|name| CString::new(name.as_bytes()).ok())
                .ok_or_else(|| PlatformError::InvalidInput {
                    what: "rename path",
                    reason: "expected a file name".into(),
                })
        };
        let source_name = filename(from)?;
        let dest_name = filename(to)?;
        // SAFETY: the names are NUL-terminated and dir pins their common parent.
        let status = unsafe {
            libc::renameat2(
                dir.as_raw_fd(),
                source_name.as_ptr(),
                dir.as_raw_fd(),
                dest_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if status < 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::AlreadyExists => Err(PlatformError::Conflict {
                    what: "durable rename",
                    reason: "destination already exists".into(),
                }),
                _ => flush(Err(error), "rename without replacement"),
            };
        }
        dir.sync_all().map_err(|e| PlatformError::NotDurable {
            path: to.into(),
            detail: e.to_string(),
        })
    }

    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        let dir =
            open_dir(dir, 0).map_err(|e| PlatformError::io("open the directory to flush", e))?;
        flush(dir.sync_all(), "flush directory entries")
    }

    fn long_paths(&self) -> LongPathSupport {
        LongPathSupport::NotLimited
    }

    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        portable::bundled_exe(name)
    }
}
