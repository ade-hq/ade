//! macOS application directories, file identity and publication (contract 2.1 and 4).

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::portable::names::{LOCK_FILE, PRODUCT_NAME, SOCKET_FILE};
use crate::portable::paths::{self as portable, PathStyle};
use crate::unix::lock::TempFile;
use crate::{
    AdeDirs, CanonicalPath, CaseSensitivity, EndpointAddress, FileId, LongPathSupport, NameProblem,
    NativeContext, PathRefusal, Paths, PlatformError, Rendezvous,
};

pub(crate) fn paths(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    // The contract harness supplies a scratch HOME when it overrides directory roots.
    let home = match &ctx.root_override {
        Some(_) => std::env::home_dir()
            .filter(|path| path.is_absolute())
            .map_or_else(user_home, Ok)?,
        None => user_home()?,
    };
    let dirs = match &ctx.root_override {
        Some(root) => portable::override_dirs(root),
        None => user_dirs(&home),
    };
    Ok(Arc::new(MacPaths { home, dirs }))
}

/// The longest socket path `sun_path` takes: 104 bytes with the terminating NUL (contract 2.1).
const SOCKET_PATH_MAX: usize = 103;

fn user_dirs(home: &Path) -> AdeDirs {
    let support = home.join("Library/Application Support").join(PRODUCT_NAME);
    AdeDirs {
        config: support.join("config"),
        state: support.join("state"),
        data: support.join("data"),
        cache: home.join("Library/Caches").join(PRODUCT_NAME),
        logs: home.join("Library/Logs").join(PRODUCT_NAME),
        runtime: runtime_dir(&support),
    }
}

/// `run` in Application Support, or in the user's cache directory when the socket would not fit
/// there (contract 2.1). It depends on the user record alone, so every party picks the same one.
/// Without a cache directory the long path stays, and `rendezvous` refuses it.
fn runtime_dir(support: &Path) -> PathBuf {
    let runtime = support.join("run");
    if runtime.join(SOCKET_FILE).as_os_str().len() < SOCKET_PATH_MAX {
        return runtime;
    }
    user_cache_dir().map_or(runtime, |cache| cache.join(PRODUCT_NAME).join("runtime"))
}

/// `/var/folders/<…>/C/`: macOS makes it for this user with mode 0700, takes no part of it from
/// the environment and does not clean it, unlike the temporary items directory beside it.
fn user_cache_dir() -> Option<PathBuf> {
    let mut buffer = [0_u8; libc::MAXPATHLEN as usize];
    // SAFETY: confstr writes at most the given length, with the terminating NUL, to the buffer.
    let needed = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_CACHE_DIR,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    // Zero is a failure, and more than the buffer is a truncated path.
    if needed == 0 || needed > buffer.len() {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&buffer).ok()?;
    let path = PathBuf::from(OsStr::from_bytes(path.to_bytes()));
    path.is_absolute().then_some(path)
}

struct MacPaths {
    home: PathBuf,
    dirs: AdeDirs,
}

pub(super) fn user_home() -> Result<PathBuf, PlatformError> {
    let mut size = 4096;
    loop {
        let mut buffer = vec![0; size];
        let mut user = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        // SAFETY: all output pointers are writable for the duration of the call.
        let status = unsafe {
            libc::getpwuid_r(
                uid(),
                user.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut result,
            )
        };
        if status == libc::ERANGE && size < 1024 * 1024 {
            size *= 2;
            continue;
        }
        if status != 0 {
            return Err(PlatformError::io(
                "read the user's home directory",
                io::Error::from_raw_os_error(status),
            ));
        }
        if !result.is_null() {
            // SAFETY: a non-null result on success points at the filled passwd record.
            // Its pw_dir is NUL-terminated and lives in buffer.
            let home = unsafe { CStr::from_ptr((*result).pw_dir) };
            let home = PathBuf::from(OsStr::from_bytes(home.to_bytes()));
            if home.is_absolute() {
                return Ok(home);
            }
        }
        return Err(PlatformError::NotFound {
            what: "home directory",
            detail: "no absolute home in the user record".into(),
        });
    }
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

fn open_dir(dir: &Path, flags: i32) -> io::Result<File> {
    // Strip trailing separators so O_NOFOLLOW applies to the final component.
    let path: PathBuf = dir.components().collect();
    let path = if path.as_os_str().is_empty() && !dir.as_os_str().is_empty() {
        dir
    } else {
        &path
    };
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | flags)
        .open(path)
}

fn stored_path(path: &Path) -> io::Result<PathBuf> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EVTONLY | libc::O_NONBLOCK)
        .open(path)?;
    path_for_file(&file)
}

pub(crate) fn path_for_file(file: &File) -> io::Result<PathBuf> {
    let mut buffer = [0; libc::MAXPATHLEN as usize];
    // SAFETY: F_GETPATH writes a NUL-terminated path to the MAXPATHLEN-byte buffer.
    let status = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) };
    crate::unix::process::cvt(status)?;
    let stored = CStr::from_bytes_until_nul(&buffer)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(PathBuf::from(OsStr::from_bytes(stored.to_bytes())))
}

fn full_sync(file: &File) -> io::Result<()> {
    // SAFETY: the descriptor is live and F_FULLFSYNC takes no extra argument.
    let status = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) };
    crate::unix::process::cvt(status).map(|_| ())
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
                Some(libc::EINVAL | libc::ENOTSUP | libc::EOPNOTSUPP | libc::ENOSYS | libc::ENOTTY)
            ) =>
        {
            Err(PlatformError::unsupported(op))
        }
        result => result.map_err(|e| PlatformError::io(op, e)),
    }
}

impl Paths for MacPaths {
    fn home(&self) -> &Path {
        &self.home
    }

    fn dirs(&self) -> &AdeDirs {
        &self.dirs
    }

    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        let runtime_dir = self.dirs.runtime.clone();
        let socket = runtime_dir.join(SOCKET_FILE);
        let len = utf8(&socket)?.len();
        if len > SOCKET_PATH_MAX {
            return Err(PlatformError::PathTooLong {
                len,
                max: SOCKET_PATH_MAX,
            });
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
        let file = open_dir(&path, libc::O_EVTONLY).map_err(|e| {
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
            file.set_permissions(fs::Permissions::from_mode(0o700))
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
            match stored_path(existing) {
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
        flush(full_sync(file), "flush file contents and metadata")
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
        flush(full_sync(&dir), "flush directory entries")?;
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
            libc::renameatx_np(
                dir.as_raw_fd(),
                source_name.as_ptr(),
                dir.as_raw_fd(),
                dest_name.as_ptr(),
                libc::RENAME_EXCL,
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
        full_sync(&dir).map_err(|e| PlatformError::NotDurable {
            path: to.into(),
            detail: e.to_string(),
        })
    }

    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        let dir =
            open_dir(dir, 0).map_err(|e| PlatformError::io("open the directory to flush", e))?;
        flush(full_sync(&dir), "flush directory entries")
    }

    fn long_paths(&self) -> LongPathSupport {
        LongPathSupport::NotLimited
    }

    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        portable::bundled_exe(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_rendezvous_darwin_limit() {
        let paths_for_socket_len = |len| {
            let root = Path::new("/").join("x".repeat(len - "/run/core.sock".len() - 1));
            MacPaths {
                home: root.join("home"),
                dirs: portable::override_dirs(&root),
            }
        };
        let rendezvous = paths_for_socket_len(103)
            .rendezvous()
            .expect("valid socket");
        assert_eq!(rendezvous.endpoint.raw().len(), 103);
        assert_eq!(rendezvous.lock, rendezvous.runtime_dir.join(LOCK_FILE));
        assert!(matches!(
            paths_for_socket_len(104).rendezvous(),
            Err(PlatformError::PathTooLong { len: 104, max: 103 })
        ));
    }

    /// The paths of a user whose socket in Application Support takes `len` bytes.
    fn paths_for_home(len: usize) -> MacPaths {
        let tail = "/Library/Application Support/ADE/run/core.sock".len();
        let home = Path::new("/").join("x".repeat(len - tail - 1));
        MacPaths {
            dirs: user_dirs(&home),
            home,
        }
    }

    #[test]
    fn a_long_home_puts_the_socket_in_the_private_cache_directory_of_the_user() {
        let cache = user_cache_dir().expect("the user's cache directory");
        let meta = fs::metadata(&cache).expect("inspect the cache directory");
        assert_eq!(meta.uid(), uid());
        assert_eq!(meta.mode() & 0o077, 0, "closed to other users");

        for len in [104, 400] {
            let paths = paths_for_home(len);
            let rendezvous = paths.rendezvous().expect("a socket that fits");
            assert_eq!(rendezvous.runtime_dir, cache.join("ADE/run"));
            assert_eq!(rendezvous.runtime_dir, paths.dirs().runtime);
            assert_eq!(rendezvous.lock, rendezvous.runtime_dir.join(LOCK_FILE));
            assert!(rendezvous.endpoint.raw().len() <= SOCKET_PATH_MAX);
            assert!(paths.dirs().state.starts_with(paths.home()));
        }
    }

    #[test]
    fn a_home_whose_socket_fits_keeps_it_in_application_support() {
        let paths = paths_for_home(103);
        let rendezvous = paths.rendezvous().expect("a socket that fits");
        assert_eq!(rendezvous.endpoint.raw().len(), 103);
        assert_eq!(
            rendezvous.runtime_dir,
            paths.home().join("Library/Application Support/ADE/run")
        );
    }
}
