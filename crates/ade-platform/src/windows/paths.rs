//! Windows paths (contract section 4). Owned by card W3; this is P0's stub (contract section 10).

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::portable::paths::PathStyle;
use crate::{
    AdeDirs, CanonicalPath, CaseSensitivity, FileId, LongPathSupport, NameProblem, NativeContext,
    Paths, PlatformError, Rendezvous,
};

pub(crate) fn paths(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    // Stub: the standard library's answer; the card reads the OS's own record (4.2).
    let home = std::env::home_dir().unwrap_or_default();
    let dirs = match &ctx.root_override {
        Some(root) => crate::portable::paths::override_dirs(root),
        // Stub: LocalAppData's default place under the profile; W3 asks SHGetKnownFolderPath (4.2).
        None => {
            let base = home.join("AppData").join("Local").join("ADE");
            AdeDirs {
                config: base.join("config"),
                state: base.join("state"),
                data: base.join("data"),
                cache: base.join("cache"),
                logs: base.join("logs"),
                runtime: base.join("run"),
            }
        }
    };
    Ok(Arc::new(Stub { home, dirs }))
}

struct Stub {
    home: PathBuf,
    dirs: AdeDirs,
}

const WHAT: &str = "Windows paths (card W3)";

impl Paths for Stub {
    fn home(&self) -> &Path {
        &self.home
    }

    fn dirs(&self) -> &AdeDirs {
        &self.dirs
    }

    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn projects_root_default(&self) -> PathBuf {
        self.home.join("project")
    }

    fn ensure_private_dir(&self, _dir: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn ensure_private_file(&self, _file: &File) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn empty_dir(&self) -> Result<PathBuf, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn canonicalize(&self, _path: &Path) -> Result<CanonicalPath, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool {
        crate::portable::paths::is_within(root.as_str(), path.as_str(), PathStyle::Windows)
    }

    fn file_id(&self, _path: &Path) -> Result<FileId, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn case_sensitivity(&self, _dir: &Path) -> Result<CaseSensitivity, PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn check_slug(&self, name: &str) -> Result<(), NameProblem> {
        crate::portable::names::check_slug(name)
    }

    fn sync_file(&self, _file: &File) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn durable_rename(&self, _from: &Path, _to: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn sync_dir(&self, _dir: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::unsupported(WHAT))
    }

    fn long_paths(&self) -> LongPathSupport {
        // Stub: the Win32 default until W3 reads the registry (4.5).
        LongPathSupport::Disabled { limit: 260 }
    }

    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        crate::portable::paths::bundled_exe(name)
    }
}
