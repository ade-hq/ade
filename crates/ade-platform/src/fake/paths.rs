//! Fake paths (contract section 4) on the real file system below the fake root, with the
//! durability calls' outcomes chosen by `PathsFaults`.

use std::fs::File;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::{Durability, Instance};
use crate::api::ipc::{EndpointAddress, Rendezvous};
use crate::api::paths::{
    AdeDirs, CanonicalPath, CaseSensitivity, FileId, LongPathSupport, NameProblem, Paths,
};
use crate::error::PlatformError;
use crate::portable::{names, paths as portable};

#[cfg(windows)]
const STYLE: portable::PathStyle = portable::PathStyle::Windows;
#[cfg(not(windows))]
const STYLE: portable::PathStyle = portable::PathStyle::Unix;

/// `sun_path` holds 108 bytes on Linux, the terminating zero included (2.1). The fakes model Linux.
const SOCKET_PATH_MAX: usize = 107;
/// The same limit for the test `Paths` on this OS: macOS's `sun_path` holds 104 bytes.
#[cfg(target_os = "macos")]
const TEST_SOCKET_PATH_MAX: usize = 103;
#[cfg(not(target_os = "macos"))]
const TEST_SOCKET_PATH_MAX: usize = 107;

enum Source {
    /// A fake machine's paths: faults and the endpoint's form come from the machine.
    Fake(Arc<Instance>),
    /// `test_paths`: no faults, and this OS's endpoint form with the test suffix.
    Test { suffix: String },
}

pub(crate) struct FakePaths {
    source: Source,
    home: PathBuf,
    dirs: AdeDirs,
}

/// The person's home below `root`, as the system names it. On Windows a test's canonicalized root has
/// the `\\?\` form, which `SHGetKnownFolderPath` never gives for a home.
pub(super) fn home_below(root: &Path) -> PathBuf {
    let plain = (root.to_str()).and_then(|root| portable::strip_final_path(root).ok());
    plain.map_or(root, Path::new).join("home")
}

impl FakePaths {
    pub(crate) fn new(inst: Arc<Instance>) -> Self {
        let home = inst.home();
        let dirs = portable::override_dirs(&inst.root.join("ade"));
        FakePaths {
            source: Source::Fake(inst),
            home,
            dirs,
        }
    }

    fn durability(&self, pick: impl Fn(&super::PathsFaults) -> Durability) -> Durability {
        match &self.source {
            Source::Fake(inst) => pick(&inst.faults().paths),
            Source::Test { .. } => Durability::Works,
        }
    }

    fn not_durable_onto(&self, to: &Path) -> bool {
        match &self.source {
            Source::Fake(inst) => inst.faults().paths.not_durable_onto.iter().any(|p| p == to),
            Source::Test { .. } => false,
        }
    }
}

/// The `Paths` the native contract rows use when the row is not a paths card's own (decision 25),
/// so the IPC and lifetime cards need no paths card: home `<root>/home`, the ADE directories as
/// `PlatformConfig::root_override` places them under `root`, the lock and a Unix socket under
/// `<root>/run`, and on Windows the pipe `\\.\pipe\ade-core-test-<suffix>`. The fixture builds the
/// same one from its `--test-paths` flag, so a test and its fixture core agree on the rendezvous.
/// The durability calls flush for real and inject nothing.
pub fn test_paths(root: &Path, suffix: &str) -> Result<Arc<dyn Paths>, PlatformError> {
    absolute("test root", root)?;
    names::check_instance_suffix(suffix).map_err(|reason| PlatformError::InvalidInput {
        what: "instance_suffix",
        reason,
    })?;
    Ok(Arc::new(FakePaths {
        source: Source::Test {
            suffix: suffix.to_owned(),
        },
        home: root.join("home"),
        dirs: portable::override_dirs(root),
    }))
}

fn socket_endpoint(runtime_dir: &Path, max: usize) -> Result<EndpointAddress, PlatformError> {
    let socket = runtime_dir.join(names::SOCKET_FILE);
    let len = socket.as_os_str().len();
    if len > max {
        return Err(PlatformError::PathTooLong { len, max });
    }
    Ok(EndpointAddress::UnixSocket(socket))
}

fn absolute(what: &'static str, path: &Path) -> Result<(), PlatformError> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(PlatformError::InvalidInput {
            what,
            reason: "the path must be absolute".into(),
        })
    }
}

fn utf8(path: &Path) -> Result<&str, PlatformError> {
    path.to_str().ok_or(PlatformError::UnsupportedPath {
        reason: crate::error::PathRefusal::NotUtf8,
    })
}

/// The real directory flush where the OS has one (Unix); nothing to do elsewhere.
fn flush_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// On Windows the real platform's flush, which also takes a file open only for reading (4.8).
fn flush_file(file: &File) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        crate::windows::flush_file(file)
    }
    #[cfg(not(windows))]
    {
        file.sync_all()
            .map_err(|e| PlatformError::io("sync a file", e))
    }
}

pub(crate) fn canonical_path(path: &Path) -> Result<CanonicalPath, PlatformError> {
    let text = utf8(path)?;
    let text = portable::check_input(text, STYLE)
        .map_err(|reason| PlatformError::UnsupportedPath { reason })?;
    let path = Path::new(text);
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail.push(name.to_owned());
        if !existing.pop() {
            break;
        }
    }
    let tail_names: Vec<String> = tail
        .iter()
        .rev()
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    portable::check_new_tail(tail_names.iter().map(String::as_str))
        .map_err(|reason| PlatformError::UnsupportedPath { reason })?;
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        && !tail.is_empty()
    {
        return Err(PlatformError::UnsupportedPath {
            reason: crate::error::PathRefusal::DotComponent,
        });
    }
    let mut out = std::fs::canonicalize(&existing)
        .map_err(|e| PlatformError::io("canonicalize a path", e))?;
    for name in tail_names {
        out.push(name);
    }
    let out = utf8(&out)?;
    // Only Windows returns `\\?\` forms that need stripping (4.3).
    let out = if cfg!(windows) {
        portable::strip_final_path(out)
            .map_err(|reason| PlatformError::UnsupportedPath { reason })?
    } else {
        out
    };
    Ok(CanonicalPath::new(out.to_owned()))
}

impl Paths for FakePaths {
    fn home(&self) -> &Path {
        &self.home
    }

    fn dirs(&self) -> &AdeDirs {
        &self.dirs
    }

    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        let runtime_dir = self.dirs.runtime.clone();
        let lock = runtime_dir.join(names::LOCK_FILE);
        let endpoint = match &self.source {
            Source::Fake(inst) => match inst.world.lock().containment {
                super::FakeContainment::Job => EndpointAddress::NamedPipe(format!(
                    "{}fake-{}",
                    names::PIPE_PREFIX,
                    inst.root.display().to_string().len()
                )),
                _ => socket_endpoint(&runtime_dir, SOCKET_PATH_MAX)?,
            },
            Source::Test { suffix } => {
                if cfg!(windows) {
                    EndpointAddress::NamedPipe(format!("{}test-{suffix}", names::PIPE_PREFIX))
                } else {
                    socket_endpoint(&runtime_dir, TEST_SOCKET_PATH_MAX)?
                }
            }
        };
        Ok(Rendezvous {
            runtime_dir,
            lock,
            endpoint,
        })
    }

    fn projects_root_default(&self) -> PathBuf {
        self.home.join("project")
    }

    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        absolute("private directory", dir)?;
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(PlatformError::Conflict {
                    what: "private directory",
                    reason: format!("{} is a link", dir.display()),
                });
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(PlatformError::Conflict {
                    what: "private directory",
                    reason: format!("{} is not a directory", dir.display()),
                });
            }
            _ => {}
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| PlatformError::io("create a private directory", e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| PlatformError::io("make a directory private", e))?;
        }
        Ok(())
    }

    fn ensure_private_file(&self, file: &File) -> Result<(), PlatformError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| PlatformError::io("make a file private", e))?;
        }
        #[cfg(not(unix))]
        let _ = file;
        Ok(())
    }

    fn empty_dir(&self) -> Result<PathBuf, PlatformError> {
        let dir = self.dirs.data.join("empty");
        self.ensure_private_dir(&dir)?;
        let mut entries = std::fs::read_dir(&dir)
            .map_err(|e| PlatformError::io("read the empty directory", e))?;
        if entries.next().is_some() {
            return Err(PlatformError::Conflict {
                what: "empty directory",
                reason: format!("{} is not empty", dir.display()),
            });
        }
        Ok(dir)
    }

    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError> {
        canonical_path(path)
    }

    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool {
        portable::is_within(root.as_str(), path.as_str(), STYLE)
    }

    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError> {
        absolute("file id path", path)?;
        let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => PlatformError::NotFound {
                what: "file",
                detail: path.display().to_string(),
            },
            _ => PlatformError::io("read a file id", e),
        })?;
        if meta.is_dir()
            && let Source::Fake(inst) = &self.source
            && let Some((target, id)) = inst.faults().paths.file_id_override
            && canonical_path(path)?.as_path() == target.as_path()
        {
            return Ok(id);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(FileId::new(format!("{}:{}", meta.dev(), meta.ino())))
        }
        #[cfg(not(unix))]
        {
            // A published file and its staging name can be hard links to the same object.
            if meta.is_file() {
                return crate::windows::file_id(path);
            }
            let canonical =
                std::fs::canonicalize(path).map_err(|e| PlatformError::io("read a file id", e))?;
            Ok(FileId::new(format!("path:{}", canonical.display())))
        }
    }

    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError> {
        absolute("probed directory", dir)?;
        let probe = dir.join(format!(".ade-case-probe-{}", std::process::id()));
        if File::create(&probe).is_err() {
            return Ok(CaseSensitivity::Unknown);
        }
        let upper = dir.join(format!(".ADE-CASE-PROBE-{}", std::process::id()));
        let answer = if upper.exists() {
            CaseSensitivity::Insensitive
        } else {
            CaseSensitivity::Sensitive
        };
        let _ = std::fs::remove_file(&probe);
        Ok(answer)
    }

    fn check_slug(&self, name: &str) -> Result<(), NameProblem> {
        names::check_slug(name)
    }

    fn sync_file(&self, file: &File) -> Result<(), PlatformError> {
        match self.durability(|f| f.sync_file) {
            Durability::Works => flush_file(file),
            Durability::Unsupported => {
                Err(PlatformError::unsupported("file sync on this file system"))
            }
            Durability::Fails => Err(PlatformError::io(
                "sync a file",
                std::io::Error::other("injected failure"),
            )),
        }
    }

    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        absolute("rename source", from)?;
        absolute("rename target", to)?;
        if std::fs::symlink_metadata(to).is_ok() {
            return Err(PlatformError::Conflict {
                what: "rename target",
                reason: format!("{} exists", to.display()),
            });
        }
        if self.durability(|f| f.rename) == Durability::Unsupported {
            return Err(PlatformError::unsupported(
                "durable rename on this file system",
            ));
        }
        std::fs::rename(from, to).map_err(|e| PlatformError::io("rename", e))?;
        let flushed = match self.durability(|f| f.rename) {
            Durability::Fails => Err("injected directory flush failure".to_owned()),
            _ if self.not_durable_onto(to) => Err("injected directory flush failure".to_owned()),
            _ => to.parent().map_or(Ok(()), flush_dir),
        };
        flushed.map_err(|detail| PlatformError::NotDurable {
            path: to.to_path_buf(),
            detail,
        })
    }

    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        absolute("synced directory", dir)?;
        match self.durability(|f| f.sync_dir) {
            Durability::Unsupported => Err(PlatformError::unsupported(
                "directory sync on this file system",
            )),
            Durability::Fails => Err(PlatformError::io(
                "sync a directory",
                std::io::Error::other("injected failure"),
            )),
            Durability::Works => flush_dir(dir).map_err(|detail| {
                PlatformError::io("sync a directory", std::io::Error::other(detail))
            }),
        }
    }

    fn long_paths(&self) -> LongPathSupport {
        LongPathSupport::NotLimited
    }

    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        if let Source::Fake(inst) = &self.source
            && let Some(dir) = &inst.bundled_dir
        {
            return portable::bundled_exe_in(dir, name);
        }
        portable::bundled_exe(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_below_a_canonicalized_root_is_an_ordinary_path() {
        for (root, plain) in [
            (r"\\?\C:\scene", r"C:\scene"),
            (r"C:\scene", r"C:\scene"),
            ("/tmp/scene", "/tmp/scene"),
        ] {
            assert_eq!(home_below(Path::new(root)), Path::new(plain).join("home"));
        }
    }

    /// 4.8: `sync_file` takes a file open only for reading, on Windows too, as the store's
    /// install passes one.
    #[test]
    fn a_file_open_for_reading_is_flushed() {
        let root = std::env::temp_dir().join(format!("ade-fake-flush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let file = root.join("file");
        std::fs::write(&file, b"data").expect("file");
        let paths = test_paths(&root, "flush").expect("test paths");
        paths
            .sync_file(&File::open(&file).expect("open for reading"))
            .expect("flush a file open for reading");
        let _ = std::fs::remove_dir_all(&root);
    }
}
