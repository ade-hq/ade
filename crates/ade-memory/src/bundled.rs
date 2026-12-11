//! Option B (homes.md 4.3): ADE's own pinned Basic Memory, and the layout both modes share.
//!
//! ```text
//! <data>/runtime/basic-memory/1.1.0/   the runtime: venv/, requirements.lock, fastembed_cache/, provisioned.json
//! <data>/memory/<project id>/notes/    the Markdown notes (the owner may pick another folder)
//! <data>/memory/<project id>/bm/       config.json with exactly one local project, and the index
//! ```
//!
//! Nothing here reads or writes the owner's own Basic Memory.

use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    config::{ConfigError, EnvMap, ProjectMode, read_summary},
    process::{RunError, run_bounded},
    without_basic_memory,
};

/// The pinned release (tag published 2026-12-06 18:01 UTC). A new version is a new folder from a
/// new card; the runtime never upgrades itself.
pub const BUNDLED_VERSION: &str = "1.1.0";

/// `uv pip compile --universal --generate-hashes --python-version 3.12` for `basic-memory==1.1.0`:
/// every package with the hashes of its distributions. Installed with `--require-hashes`.
pub const LOCK: &str = include_str!("../runtime/basic-memory-1.1.0.lock");

/// The embedding model of Basic Memory's default local provider (`fastembed`, `bge-small-en-v1.5`
/// [bm-src `config_models.py`, `repository/fastembed_provider.py`]). v1.1.0 has no switch that turns
/// semantic indexing off (the flag was removed before 1.0), so ADE cannot switch it off. ADE never
/// bundles or downloads the model itself: Basic Memory fetches it from upstream on first semantic
/// use, into the runtime's own cache, unless it is already there (then the launcher forbids any
/// connection).
pub const EMBEDDING_MODEL_NAME: &str = "bge-small-en-v1.5";

/// The name of the one project in a bundled workspace's config.
pub const PROJECT_NAME: &str = "memory";

const MARKER: &str = "provisioned.json";

/// The Python the runtime needs (`requires-python >=3.12` [bm-pyproject]).
const PYTHON_CHECK: &str = "import sys; sys.exit(0 if sys.version_info >= (3, 12) else 3)";

/// The one index the runtime is installed from: upstream PyPI. Nothing of ADE's hosts a wheel.
pub const UPSTREAM_INDEX: &str = "https://pypi.org/simple";

pub fn lock_sha256() -> String {
    hex(&Sha256::digest(LOCK.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn runtime_root(data_dir: &Path) -> PathBuf {
    data_dir
        .join("runtime")
        .join("basic-memory")
        .join(BUNDLED_VERSION)
}

pub fn runtime_program(data_dir: &Path) -> PathBuf {
    let venv = runtime_root(data_dir).join("venv");
    if cfg!(windows) {
        venv.join("Scripts").join("basic-memory.exe")
    } else {
        venv.join("bin").join("basic-memory")
    }
}

fn venv_python(root: &Path) -> PathBuf {
    let venv = root.join("venv");
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

pub fn fastembed_cache(data_dir: &Path) -> PathBuf {
    runtime_root(data_dir).join("fastembed_cache")
}

/// What a finished provisioning leaves beside the runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub version: String,
    pub lock_sha256: String,
}

/// Whether the embedding model is already in the runtime's own cache. Then the launcher forbids any
/// connection; otherwise Basic Memory fetches it from upstream on first semantic use.
pub fn embedding_model_present(data_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(fastembed_cache(data_dir)) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.starts_with("models--") && name.contains(EMBEDDING_MODEL_NAME) && entry.path().is_dir()
    })
}

/// The marker when the runtime is complete: the program exists and the marker names this release
/// and this lock.
pub fn ready_runtime(data_dir: &Path) -> Option<Marker> {
    let root = runtime_root(data_dir);
    if !runtime_program(data_dir).is_file() {
        return None;
    }
    let bytes = read_small(&root.join(MARKER))?;
    let marker: Marker = serde_json::from_slice(&bytes).ok()?;
    (marker.version == BUNDLED_VERSION && marker.lock_sha256 == lock_sha256()).then_some(marker)
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

#[derive(Debug)]
pub enum ProvisionError {
    /// The interpreter is older than 3.12 (or did not answer).
    PythonTooOld,
    Io(io::Error),
    Step {
        step: &'static str,
        error: RunError,
    },
    /// The install finished but the pinned program is not in the environment.
    ProgramMissing,
}

/// Provision the runtime in `<data>/runtime/basic-memory/1.1.0/`: a private environment of the given
/// Python (3.12 or newer), the package and its dependencies from the recorded hashes with no
/// resolution, from upstream PyPI. The model is not part of it. Never `uv tool`, `uvx` or Homebrew. A finished runtime is
/// returned as it is.
pub fn provision(
    data_dir: &Path,
    python: &Path,
    env: &EnvMap,
    bound: Duration,
) -> Result<Marker, ProvisionError> {
    if let Some(marker) = ready_runtime(data_dir) {
        return Ok(marker);
    }
    let root = runtime_root(data_dir);
    let child_env = provision_env(env, &fastembed_cache(data_dir));
    let step = |step: &'static str, program: &Path, args: &[&OsString]| {
        let args: Vec<OsString> = args.iter().map(|arg| (*arg).clone()).collect();
        run_bounded(program, &args, &child_env, bound)
            .map_err(|error| ProvisionError::Step { step, error })
    };
    let os = |text: &str| OsString::from(text);

    match run_bounded(python, &[os("-c"), os(PYTHON_CHECK)], &child_env, bound) {
        Ok(()) => {}
        Err(RunError::Failed { .. } | RunError::Spawn(_)) => {
            return Err(ProvisionError::PythonTooOld);
        }
        Err(error) => {
            return Err(ProvisionError::Step {
                step: "python-version",
                error,
            });
        }
    }
    // A runtime that did not finish is rebuilt from nothing, inside ADE's own folder.
    let venv = root.join("venv");
    if venv.exists() {
        fs::remove_dir_all(&venv).map_err(ProvisionError::Io)?;
    }
    fs::create_dir_all(&root).map_err(ProvisionError::Io)?;
    let lock_path = root.join("requirements.lock");
    write_atomic(&lock_path, LOCK.as_bytes()).map_err(ProvisionError::Io)?;

    step(
        "venv",
        python,
        &[&os("-m"), &os("venv"), &venv.clone().into_os_string()],
    )?;
    let in_venv = venv_python(&root);
    step(
        "install",
        &in_venv,
        &[
            &os("-m"),
            &os("pip"),
            &os("install"),
            &os("--require-hashes"),
            &os("--no-deps"),
            &os("--only-binary=:all:"),
            &os("--index-url"),
            &os(UPSTREAM_INDEX),
            &os("--disable-pip-version-check"),
            &os("--no-input"),
            &os("-r"),
            &lock_path.into_os_string(),
        ],
    )?;
    if !runtime_program(data_dir).is_file() {
        return Err(ProvisionError::ProgramMissing);
    }
    let marker = Marker {
        version: BUNDLED_VERSION.to_owned(),
        lock_sha256: lock_sha256(),
    };
    let bytes = serde_json::to_vec_pretty(&marker).map_err(io::Error::other);
    write_atomic(&root.join(MARKER), &bytes.map_err(ProvisionError::Io)?)
        .map_err(ProvisionError::Io)?;
    Ok(marker)
}

/// The provisioning environment: ADE's with `BASIC_MEMORY_*`, `PIP_*` and `PYTHON*` removed, so an
/// inherited setting cannot redirect the install, plus the pins.
pub fn provision_env(env: &EnvMap, cache: &Path) -> EnvMap {
    let mut child = without_basic_memory(env);
    child.retain(|name, _| {
        let name = name.to_string_lossy().to_ascii_uppercase();
        !name.starts_with("PIP_") && !name.starts_with("PYTHON") && name != "FASTEMBED_CACHE_PATH"
    });
    child.insert("PYTHONNOUSERSITE".into(), "1".into());
    child.insert("PIP_DISABLE_PIP_VERSION_CHECK".into(), "1".into());
    child.insert("PIP_NO_INPUT".into(), "1".into());
    child.insert("FASTEMBED_CACHE_PATH".into(), cache.as_os_str().into());
    child
}

/// One workspace: the folder of 4.3 "Per-workspace folder".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub dir: PathBuf,
    pub notes: PathBuf,
}

impl Workspace {
    pub fn bm_dir(&self) -> PathBuf {
        self.dir.join("bm")
    }
}

#[derive(Debug)]
pub enum WorkspaceError {
    NotAbsolute,
    Io(io::Error),
    /// A config is there and is not one ADE would write: it is left as it is.
    ConfigDiffers,
}

/// Create `dir`, its notes folder (default `<dir>/notes`) and `bm/config.json` with exactly one
/// local project pointing at the notes and `auto_update: false`. An existing config that already
/// matches is kept; any other is refused rather than rewritten.
pub fn create_workspace(dir: &Path, notes: Option<&Path>) -> Result<Workspace, WorkspaceError> {
    if !dir.is_absolute() || notes.is_some_and(|notes| !notes.is_absolute()) {
        return Err(WorkspaceError::NotAbsolute);
    }
    let workspace = Workspace {
        dir: dir.to_path_buf(),
        notes: notes.map_or_else(|| dir.join("notes"), Path::to_path_buf),
    };
    fs::create_dir_all(&workspace.notes).map_err(WorkspaceError::Io)?;
    let bm = workspace.bm_dir();
    fs::create_dir_all(&bm).map_err(WorkspaceError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for private in [&workspace.dir, &bm] {
            fs::set_permissions(private, fs::Permissions::from_mode(0o700))
                .map_err(WorkspaceError::Io)?;
        }
    }
    match read_summary(&bm) {
        Ok(summary) => {
            let only = summary.projects.len() == 1
                && summary.projects.get(PROJECT_NAME) == Some(&ProjectMode::Local);
            if only && summary.auto_update == Some(false) && !summary.cloud_api_key_set {
                return Ok(workspace);
            }
            return Err(WorkspaceError::ConfigDiffers);
        }
        Err(ConfigError::Missing) => {}
        Err(_) => return Err(WorkspaceError::ConfigDiffers),
    }
    let config = json!({
        "projects": {
            PROJECT_NAME: {"path": workspace.notes.to_string_lossy(), "mode": "local"}
        },
        "default_project": PROJECT_NAME,
        "auto_update": false,
        "database_backend": "sqlite",
    });
    let bytes = serde_json::to_vec_pretty(&config)
        .map_err(|error| WorkspaceError::Io(io::Error::other(error)))?;
    write_atomic(&bm.join("config.json"), &bytes).map_err(WorkspaceError::Io)?;
    Ok(workspace)
}

/// Write `path` through a sibling file and a rename, so a reader sees the old file or the new one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent folder"))?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_pins_every_package_with_hashes() {
        let mut requirements = 0;
        let mut hashed = 0;
        let mut pinned_package = false;
        for line in LOCK.lines() {
            if line.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                requirements += 1;
                assert!(line.contains("=="), "not pinned: {line}");
                pinned_package |= line.starts_with("basic-memory==1.1.0 ");
            } else if line.trim_start().starts_with("--hash=sha256:") {
                hashed += 1;
            }
        }
        assert!(pinned_package);
        assert!(requirements > 100);
        assert!(hashed >= requirements, "every package has a hash");
        assert!(!LOCK.contains("--index-url") && !LOCK.contains("git+"));
    }

    #[test]
    fn layout() {
        let data = std::env::temp_dir().join("d");
        let root = data.join("runtime").join("basic-memory").join("1.1.0");
        assert_eq!(runtime_root(&data), root);
        assert!(runtime_program(&data).starts_with(root.join("venv")));
        assert_eq!(fastembed_cache(&data), root.join("fastembed_cache"));
    }

    #[test]
    fn the_provisioning_environment_drops_inherited_settings() {
        let mut env = EnvMap::new();
        for (name, value) in [
            ("PATH", "/bin"),
            ("BASIC_MEMORY_HOME", "/x"),
            ("PIP_INDEX_URL", "http://elsewhere"),
            ("PYTHONPATH", "/y"),
            ("FASTEMBED_CACHE_PATH", "/z"),
        ] {
            env.insert(name.into(), value.into());
        }
        let child = provision_env(&env, Path::new("/cache"));
        assert!(!child.contains_key(std::ffi::OsStr::new("BASIC_MEMORY_HOME")));
        assert!(!child.contains_key(std::ffi::OsStr::new("PIP_INDEX_URL")));
        assert!(!child.contains_key(std::ffi::OsStr::new("PYTHONPATH")));
        assert_eq!(
            child[std::ffi::OsStr::new("FASTEMBED_CACHE_PATH")],
            "/cache"
        );
        assert_eq!(child[std::ffi::OsStr::new("PYTHONNOUSERSITE")], "1");
        assert_eq!(child[std::ffi::OsStr::new("PATH")], "/bin");
    }
}
