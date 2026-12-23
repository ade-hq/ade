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
    if runtime.join(SOCKET_FILE).as_os_str().len() <= SOCKET_PATH_MAX {
        return runtime;
    }
    user_cache_dir().map_or(runtime, |cache| cache.join(PRODUCT_NAME).join("run"))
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
    use std::collections::HashMap;
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::fake::fixture::{append_marker, read_markers};
    use crate::{InstancePhase, IpcListener, Platform, Stopped, Trace};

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

    /// A home of Cyrillic words: its socket path fits 103 characters but not 103 bytes.
    fn non_ascii_home(parent: &Path) -> PathBuf {
        parent.join("Домашняя папка ".repeat(3).trim_end())
    }

    #[test]
    fn a_long_home_named_in_other_than_ascii_gets_a_socket_path_in_utf8() {
        let cache = user_cache_dir().expect("the user's cache directory");
        let home = non_ascii_home(Path::new("/Users"));
        let support = home.join("Library/Application Support/ADE/run/core.sock");
        let support = support.to_str().expect("a home in UTF-8");
        assert!(support.chars().count() <= SOCKET_PATH_MAX);
        assert!(support.len() > SOCKET_PATH_MAX, "sun_path counts bytes");
        let mut bytes = b"/Users/".to_vec();
        bytes.extend([0xff_u8; 60]);
        let not_utf8 = PathBuf::from(OsStr::from_bytes(&bytes));
        assert!(not_utf8.to_str().is_none());

        for home in [home, not_utf8] {
            let paths = MacPaths {
                dirs: user_dirs(&home),
                home,
            };
            let rendezvous = paths
                .rendezvous()
                .expect("a socket path in UTF-8 that fits");
            assert_eq!(rendezvous.runtime_dir, cache.join("ADE/run"));
            let EndpointAddress::UnixSocket(socket) = &rendezvous.endpoint else {
                panic!("a Unix socket");
            };
            let socket = socket.to_str().expect("a socket path in UTF-8");
            assert!(socket.len() <= SOCKET_PATH_MAX);
            assert!(rendezvous.lock.to_str().is_some());
            assert!(paths.dirs().state.starts_with(paths.home()));
        }

        // Only the length moves the socket: a short home keeps its path and is refused as before.
        let short = PathBuf::from(OsStr::from_bytes(b"/Users/\xff"));
        let paths = MacPaths {
            dirs: user_dirs(&short),
            home: short.clone(),
        };
        assert!(paths.dirs().runtime.starts_with(&short));
        assert!(matches!(
            paths.rendezvous(),
            Err(PlatformError::UnsupportedPath {
                reason: PathRefusal::NotUtf8,
            })
        ));
    }

    #[test]
    fn a_socket_path_of_103_bytes_stays_and_one_of_104_moves() {
        let cache = user_cache_dir().expect("the user's cache directory");
        for (len, moves) in [(103, false), (104, true)] {
            let paths = paths_for_home(len);
            let support = paths.home().join("Library/Application Support/ADE/run");
            assert_eq!(support.join(SOCKET_FILE).as_os_str().len(), len);
            let runtime = if moves {
                cache.join("ADE/run")
            } else {
                support
            };
            assert_eq!(paths.dirs().runtime, runtime);
            let rendezvous = paths.rendezvous().expect("a socket that fits");
            assert_eq!(rendezvous.runtime_dir, runtime);
            assert_eq!(rendezvous.lock, runtime.join(LOCK_FILE));
            assert_eq!(
                rendezvous.endpoint,
                EndpointAddress::UnixSocket(runtime.join(SOCKET_FILE))
            );
        }
    }

    /// The role of a child of the two-process test, which runs this test binary again.
    const ROLE_ENV: &str = "ADE_TEST_LONG_HOME_ROLE";
    /// The long home a child takes as the home of its user record.
    const HOME_ENV: &str = "ADE_TEST_LONG_HOME";
    /// The file a child appends what it resolved and did to.
    const MARKER_ENV: &str = "ADE_TEST_LONG_HOME_MARKER";
    /// The full name of the two-process test, which each child runs alone.
    const PROCESSES_TEST: &str = "macos::paths::tests::processes_with_a_long_home_share_one_core";
    /// How long the parent waits for one step of a child.
    const CHILD_WAIT: Duration = Duration::from_secs(30);
    /// How long a stop request waits for the core to exit.
    const STOP_BUDGET: Duration = Duration::from_secs(10);

    /// The native platform of a process whose user record names `home`: the directories `paths()`
    /// picks for that home with no `root_override`, and every other module as the core builds it.
    /// The suffix keeps launchd out of the test; the rendezvous does not carry it.
    fn platform_for_home(home: &Path) -> Platform {
        let paths = MacPaths {
            dirs: user_dirs(home),
            home: home.to_path_buf(),
        };
        let context = NativeContext {
            root_override: None,
            instance_suffix: Some("longhome".into()),
            paths_override: Some(Arc::new(paths)),
            probe_exe: None,
            trace: Arc::new(Trace::new(Vec::new(), None)),
            shared: Mutex::new(HashMap::new()),
        };
        super::super::native(Arc::new(context)).expect("the native platform")
    }

    /// One line with the runtime directory, lock and socket that a party resolved.
    fn resolved_line(role: &str, rendezvous: &Rendezvous) -> String {
        format!(
            "{role} resolved {} {} {}",
            rendezvous.runtime_dir.display(),
            rendezvous.lock.display(),
            rendezvous.endpoint.raw()
        )
    }

    fn mark(marker: &Path, line: &str) {
        append_marker(marker, line).expect("write a marker line");
    }

    fn child_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("start the runtime")
    }

    /// The owner: takes the instance, binds the socket, echoes what a client sends and ends when it
    /// is asked to stop, as a core does.
    fn serve_as_owner(home: &Path, marker: &Path) {
        let platform = platform_for_home(home);
        let guard = platform
            .lifetime
            .acquire_instance()
            .expect("take the instance");
        let listener = platform.ipc.bind(&guard).expect("bind the socket");
        guard
            .set_phase(InstancePhase::Serving)
            .expect("publish the serving phase");
        let rendezvous = platform.paths.rendezvous().expect("the rendezvous");
        mark(marker, &resolved_line("owner", &rendezvous));
        mark(marker, &format!("owner serving {}", std::process::id()));
        let runtime = child_runtime();
        runtime.spawn(echo(listener));
        runtime.block_on(platform.lifetime.stop_requested());
        guard
            .set_phase(InstancePhase::Stopping)
            .expect("publish the stopping phase");
        drop(runtime);
        drop(guard);
    }

    async fn echo(mut listener: Box<dyn IpcListener>) {
        while let Ok(mut connection) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0_u8; 64];
                loop {
                    match connection.stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if connection.stream.write_all(&buffer[..read]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    }

    /// The client: exchanges bytes with the owner over the socket, then tries to take the instance
    /// as a second core would.
    fn connect_as_client(home: &Path, marker: &Path) {
        let platform = platform_for_home(home);
        let rendezvous = platform.paths.rendezvous().expect("the rendezvous");
        mark(marker, &resolved_line("client", &rendezvous));
        let runtime = child_runtime();
        let peer = runtime.block_on(async {
            let mut connection = platform
                .ipc
                .connect(CHILD_WAIT)
                .await
                .expect("connect to the owner");
            connection
                .stream
                .write_all(b"long home")
                .await
                .expect("send to the owner");
            let mut answer = [0_u8; 9];
            connection
                .stream
                .read_exact(&mut answer)
                .await
                .expect("read the echo");
            assert_eq!(&answer, b"long home");
            connection.peer.pid.expect("the owner's pid")
        });
        mark(marker, &format!("client echoed by {peer}"));
        match platform.lifetime.acquire_instance() {
            Err(PlatformError::AlreadyRunning { pid, endpoint }) => {
                assert_eq!(endpoint, rendezvous.endpoint);
                let pid = pid.expect("the owner's pid");
                mark(marker, &format!("client refused by {pid}"));
            }
            Err(other) => panic!("a second owner: {other}"),
            Ok(_) => panic!("a second owner took the instance"),
        }
    }

    /// A child of the two-process test, killed if the test ends first.
    struct RoleProcess {
        role: &'static str,
        child: Child,
        log: PathBuf,
    }

    impl RoleProcess {
        /// Starts this test binary in `role`, with its own HOME and TMPDIR under `folder`. Neither
        /// names the long home: what the child finds comes from that home and from confstr.
        fn start(role: &'static str, home: &Path, marker: &Path, folder: &Path) -> Self {
            let own_home = folder.join("home");
            let temporary = folder.join("tmp");
            for dir in [&own_home, &temporary] {
                fs::create_dir_all(dir).expect("create the child's folders");
            }
            let log = folder.join("log");
            let output = File::create(&log).expect("create the child's log");
            let child = Command::new(std::env::current_exe().expect("this test binary"))
                .args(["--exact", PROCESSES_TEST, "--nocapture"])
                .env(ROLE_ENV, role)
                .env(HOME_ENV, home)
                .env(MARKER_ENV, marker)
                .env("HOME", &own_home)
                .env("TMPDIR", &temporary)
                .stdin(Stdio::null())
                .stdout(output.try_clone().expect("share the child's log"))
                .stderr(output)
                .spawn()
                .expect("start the child");
            Self { role, child, log }
        }

        fn pid(&self) -> u32 {
            self.child.id()
        }

        fn log(&self) -> String {
            fs::read_to_string(&self.log).unwrap_or_default()
        }

        /// Waits until the marker file holds `line`; fails if the child ends first.
        fn wait_for(&mut self, marker: &Path, line: &str) {
            let deadline = Instant::now() + CHILD_WAIT;
            while !read_markers(marker).iter().any(|written| written == line) {
                if let Ok(Some(status)) = self.child.try_wait() {
                    panic!(
                        "{} ended ({status}) before {line:?}: {}",
                        self.role,
                        self.log()
                    );
                }
                assert!(
                    Instant::now() < deadline,
                    "{} wrote no {line:?}: {}",
                    self.role,
                    self.log()
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// Waits for the child to exit and checks that its test passed.
        fn wait_success(&mut self) {
            let deadline = Instant::now() + CHILD_WAIT;
            let status = loop {
                if let Some(status) = self.child.try_wait().expect("wait for the child") {
                    break status;
                }
                assert!(
                    Instant::now() < deadline,
                    "{} did not exit: {}",
                    self.role,
                    self.log()
                );
                std::thread::sleep(Duration::from_millis(20));
            };
            assert!(status.success(), "{} failed: {}", self.role, self.log());
        }
    }

    impl Drop for RoleProcess {
        fn drop(&mut self) {
            if matches!(self.child.try_wait(), Ok(None)) {
                let _ = self.child.kill();
            }
            let _ = self.child.wait();
        }
    }

    /// Removes the test's scratch folder, and `ADE` in the user's cache directory when the test
    /// made it.
    struct Cleanup(Vec<PathBuf>);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = fs::remove_dir_all(path);
            }
        }
    }

    /// The bits of `path` that are not the owner's, after checking that this user owns it.
    fn others_bits(path: &Path) -> u32 {
        let meta = fs::symlink_metadata(path).expect("inspect the path");
        assert_eq!(meta.uid(), uid(), "{path:?} belongs to the user");
        meta.mode() & 0o077
    }

    /// The window, the core and the `ade` command are separate processes (platform.md 2.1): each
    /// one here has its own HOME and TMPDIR, resolves the long home's runtime directory itself and
    /// meets the others at one lock and one socket, through a stop and a restart.
    #[test]
    fn processes_with_a_long_home_share_one_core() {
        if let Some(role) = std::env::var_os(ROLE_ENV) {
            let home = PathBuf::from(std::env::var_os(HOME_ENV).expect("the long home"));
            let marker = PathBuf::from(std::env::var_os(MARKER_ENV).expect("the marker file"));
            match role.to_str() {
                Some("owner") => serve_as_owner(&home, &marker),
                Some("client") => connect_as_client(&home, &marker),
                _ => panic!("an unknown role {role:?}"),
            }
            return;
        }
        let cache = user_cache_dir().expect("the user's cache directory");
        let product = cache.join(PRODUCT_NAME);
        let scratch_name = format!("ade-long-home-{}", std::process::id());
        let scratch = std::env::temp_dir().join(scratch_name);
        let mut made = vec![scratch.clone()];
        if !product.exists() {
            made.push(product.clone());
        }
        let _cleanup = Cleanup(made);
        let home = non_ascii_home(&scratch);
        fs::create_dir_all(&home).expect("create the long home");
        let marker = scratch.join("markers");

        // The test process is a party too: it resolves on its own and asks the core to stop.
        let stopper = platform_for_home(&home);
        let rendezvous = stopper.paths.rendezvous().expect("a socket that fits");
        assert_eq!(rendezvous.runtime_dir, cache.join("ADE/run"));
        let EndpointAddress::UnixSocket(socket) = &rendezvous.endpoint else {
            panic!("a Unix socket");
        };

        for round in ["first", "restarted"] {
            let folder = scratch.join(round);
            let mut owner = RoleProcess::start("owner", &home, &marker, &folder.join("owner"));
            owner.wait_for(&marker, &format!("owner serving {}", owner.pid()));
            owner.wait_for(&marker, &resolved_line("owner", &rendezvous));
            assert_eq!(others_bits(&cache), 0);
            assert_eq!(others_bits(&product), 0);
            assert_eq!(others_bits(&rendezvous.runtime_dir), 0);
            assert_eq!(others_bits(&rendezvous.lock), 0);
            assert_eq!(others_bits(socket), 0);

            let mut client = RoleProcess::start("client", &home, &marker, &folder.join("client"));
            client.wait_success();
            for line in [
                resolved_line("client", &rendezvous),
                format!("client echoed by {}", owner.pid()),
                format!("client refused by {}", owner.pid()),
            ] {
                client.wait_for(&marker, &line);
            }

            assert_eq!(
                stopper.lifetime.stop(STOP_BUDGET).expect("stop the core"),
                Stopped::Graceful,
                "{}",
                owner.log()
            );
            owner.wait_success();
            let record = stopper.lifetime.running().expect("read the record");
            assert!(record.is_none(), "no core after the stop");
        }
    }
}
