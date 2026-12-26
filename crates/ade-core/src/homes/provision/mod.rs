//! ADE's own Node and Rulesync on the owner's machine (homes.md 1.11, card ADE-112).
//!
//! ```text
//! <data>/runtime/node/<version>/bin/node (node.exe on Windows), LICENSE
//! <data>/runtime/rulesync/46.0.0/node_modules/rulesync/...  and its dependencies
//! ```
//!
//! Both are fetched from upstream on first need (nodejs.org, the npm registry), never hosted by
//! ADE, and checked against pins in the source before anything is used:
//!
//! - the Node archive against its SHA-256 from the release's `SHASUMS256.txt`, then the extracted
//!   binary against its own SHA-256, which is also checked on every later start;
//! - each npm tarball against the registry integrity `bun.lock` records, and the `rulesync`
//!   package folder against `rulesync::PINNED_TREE_DIGEST`; then the whole installed
//!   `node_modules` folder against `pins::NODE_MODULES_DIGEST`, on every discovery too, so a
//!   changed, missing or added file in a dependency is damage and is repaired by a new install.
//!
//! The npm packages are written by ADE's own reader, so no install script of any package can run
//! (the effect of `--ignore-scripts`, without launching npm). A Node on the owner's PATH is never
//! looked at: the only Node used is the one installed in `<data>/runtime/node/<version>`.
//!
//! Each part is built in a staging folder next to its final place and renamed into it only when
//! complete, so a failed run leaves nothing half-installed.

pub(crate) mod archive;
mod fetch;
mod pins;
#[cfg(test)]
mod tests;

use std::{
    fmt, fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

use ade_platform::{Platform, restrict_to_owner};
pub use fetch::Sources;
pub use pins::{CLOSURE, NODE_VERSION, NodePin, Package, Pins};
use uuid::Uuid;

use self::{
    archive::{
        ArchiveError, Links, Rule, extract_tgz, extract_zip, file_sha256, integrity_matches,
        sha256_hex,
    },
    fetch::Fetcher,
};
use super::{
    HomeFs, ProjectionError, Reason, StdFs,
    rulesync::{self, Runtime},
};

const NODE_ARCHIVE_LIMIT: usize = 128 * 1024 * 1024;
const NODE_STREAM_LIMIT: u64 = 1024 * 1024 * 1024;
const NODE_FILE_LIMIT: u64 = 256 * 1024 * 1024;
const PACKAGE_TARBALL_LIMIT: usize = 64 * 1024 * 1024;
const PACKAGE_FILE_LIMIT: u64 = 64 * 1024 * 1024;
const PACKAGE_TOTAL_LIMIT: u64 = 256 * 1024 * 1024;
const PACKAGE_STREAM_LIMIT: u64 = 512 * 1024 * 1024;
/// Downloads in flight at once.
const PARALLEL: usize = 8;

/// The part of the runtime a failure belongs to: the provisioning step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Node,
    Rulesync,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Node => "node",
            Step::Rulesync => "rulesync",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Nothing is installed there yet (the answer of [`find_runtime`] on a fresh machine).
    NotProvisioned,
    /// ADE pins no Node release for this system.
    UnsupportedPlatform,
    /// The download did not finish: no network, a refusal, a timeout or a body past the limit.
    DownloadFailed,
    /// Bytes are not the pinned ones: a tarball, the Node binary or the package folder.
    DigestMismatch,
    /// The archive or the folder could not be unpacked or moved into place.
    InstallFailed,
}

impl Failure {
    pub fn name(self) -> &'static str {
        match self {
            Failure::NotProvisioned => "not_provisioned",
            Failure::UnsupportedPlatform => "unsupported_platform",
            Failure::DownloadFailed => "download_failed",
            Failure::DigestMismatch => "digest_mismatch",
            Failure::InstallFailed => "install_failed",
        }
    }
}

/// A typed reason and the step it happened in. `detail` is ADE's own text and holds no address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError {
    pub step: Step,
    pub failure: Failure,
    pub detail: String,
}

impl RuntimeError {
    pub fn new(step: Step, failure: Failure, detail: impl Into<String>) -> Self {
        RuntimeError {
            step,
            failure,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} ({}): {}",
            self.step.name(),
            self.failure.name(),
            self.detail
        )
    }
}

impl std::error::Error for RuntimeError {}

impl From<RuntimeError> for ProjectionError {
    fn from(error: RuntimeError) -> Self {
        ProjectionError::new(Reason::Rulesync, error.to_string())
    }
}

/// `<data>/runtime/node/<version>`.
pub fn node_dir(data_dir: &Path, version: &str) -> PathBuf {
    data_dir.join("runtime").join("node").join(version)
}

/// `<data>/runtime/rulesync/46.0.0`.
pub fn rulesync_dir(data_dir: &Path) -> PathBuf {
    data_dir
        .join("runtime")
        .join("rulesync")
        .join(rulesync::PINNED_VERSION)
}

fn package_folder(root: &Path, package: &Package) -> PathBuf {
    let mut path = root.join("node_modules");
    for (index, folder) in package.folders().iter().enumerate() {
        if index > 0 {
            path.push("node_modules");
        }
        path.push(folder);
    }
    path
}

/// The verified runtime that is already installed, without any network. A missing install is
/// `NotProvisioned`; one that is not the pinned bytes is `DigestMismatch`. Keep the `Runtime`:
/// it hashes the package once, and the Node binary is hashed on every call.
pub fn find_runtime(platform: &Platform) -> Result<Runtime, RuntimeError> {
    let fs = StdFs::new(Arc::clone(&platform.paths));
    find_in(&platform.paths.dirs().data, &fs, &Pins::pinned()?)
}

/// [`find_runtime`], and when something is missing or damaged, the download of it from upstream.
/// A runtime that is already complete downloads nothing.
pub async fn ensure_runtime(platform: &Platform) -> Result<Runtime, RuntimeError> {
    let fs = StdFs::new(Arc::clone(&platform.paths));
    ensure_in(
        &platform.paths.dirs().data,
        &fs,
        &Pins::pinned()?,
        Sources::upstream(),
    )
    .await
}

pub fn find_in(data_dir: &Path, fs: &dyn HomeFs, pins: &Pins) -> Result<Runtime, RuntimeError> {
    let node = find_node(data_dir, pins)?;
    let package_dir = find_rulesync(data_dir, fs, pins, &node)?;
    Ok(runtime_of(node, package_dir, pins))
}

fn runtime_of(node: PathBuf, package_dir: PathBuf, pins: &Pins) -> Runtime {
    Runtime::new(node, package_dir).with_tree_digest(&pins.tree_digest)
}

fn find_node(data_dir: &Path, pins: &Pins) -> Result<PathBuf, RuntimeError> {
    let binary = node_dir(data_dir, &pins.node.version).join(pins.node.binary_entry());
    let fail = |failure, detail: &str| RuntimeError::new(Step::Node, failure, detail);
    match fs::symlink_metadata(&binary) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(fail(Failure::NotProvisioned, "Node is not installed"));
        }
        Err(_) => {
            return Err(fail(
                Failure::InstallFailed,
                "the Node folder is unreadable",
            ));
        }
    }
    match file_sha256(&binary) {
        Ok(digest) if digest == pins.node.binary_sha256 => Ok(binary),
        _ => Err(fail(
            Failure::DigestMismatch,
            "the installed Node is not the pinned binary",
        )),
    }
}

fn find_rulesync(
    data_dir: &Path,
    fs: &dyn HomeFs,
    pins: &Pins,
    node: &Path,
) -> Result<PathBuf, RuntimeError> {
    let root = rulesync_dir(data_dir);
    let package_dir = root.join("node_modules").join("rulesync");
    let fail = |failure, detail: &str| RuntimeError::new(Step::Rulesync, failure, detail);
    if fs.metadata(&package_dir).is_err() {
        return Err(fail(Failure::NotProvisioned, "Rulesync is not installed"));
    }
    runtime_of(node.to_owned(), package_dir.clone(), pins)
        .verify(fs)
        .map_err(|_| {
            fail(
                Failure::DigestMismatch,
                "the installed Rulesync is not the pinned package",
            )
        })?;
    // Node loads the dependencies too, so the whole folder is the pinned one: a changed, missing
    // or added file anywhere below `node_modules` is damage, whatever the manifests say.
    if tree_digest(fs, &root.join("node_modules")).as_deref()
        != Some(pins.node_modules_digest.as_str())
    {
        return Err(fail(
            Failure::DigestMismatch,
            "the installed dependencies are not the pinned ones",
        ));
    }
    Ok(package_dir)
}

/// The digest of every file below `dir`: the SHA-256 of the sorted lines `path NUL SHA-256 of
/// the file`, as `rulesync::package_digest` makes it for one package, but without the credential
/// guard (a dependency may ship a file named like a key). A link, a special file or an
/// unreadable entry gives `None`.
pub fn tree_digest(fs: &dyn HomeFs, dir: &Path) -> Option<String> {
    use super::fs::EntryKind;
    fn visit(fs: &dyn HomeFs, dir: &Path, prefix: &str, lines: &mut Vec<String>) -> Option<()> {
        for entry in fs.read_dir(dir).ok()? {
            let relative = format!("{prefix}{}", entry.text());
            let path = dir.join(&entry.name);
            match entry.kind {
                EntryKind::File => lines.push(format!(
                    "{relative}\0{}\n",
                    sha256_hex(&fs.read(&path, PACKAGE_FILE_LIMIT).ok()?)
                )),
                EntryKind::Dir => visit(fs, &path, &format!("{relative}/"), lines)?,
                _ => return None,
            }
        }
        Some(())
    }
    let mut lines = Vec::new();
    visit(fs, dir, "", &mut lines)?;
    lines.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    Some(sha256_hex(lines.concat().as_bytes()))
}

pub async fn ensure_in(
    data_dir: &Path,
    fs: &dyn HomeFs,
    pins: &Pins,
    sources: Sources,
) -> Result<Runtime, RuntimeError> {
    let fetcher = Fetcher::new(sources)
        .map_err(|error| RuntimeError::new(Step::Node, Failure::DownloadFailed, error.0))?;
    let node = match find_node(data_dir, pins) {
        Ok(node) => node,
        Err(_) => install_node(data_dir, pins, &fetcher).await?,
    };
    let package_dir = match find_rulesync(data_dir, fs, pins, &node) {
        Ok(package_dir) => package_dir,
        Err(_) => install_rulesync(data_dir, fs, pins, &node, &fetcher).await?,
    };
    Ok(runtime_of(node, package_dir, pins))
}

/// A folder that is removed again unless [`Staging::keep`] was called.
struct Staging {
    path: PathBuf,
    armed: bool,
}

impl Staging {
    /// A new private folder beside `final_dir`, on the same file system.
    fn new(final_dir: &Path) -> std::io::Result<Self> {
        let parent = final_dir
            .parent()
            .ok_or_else(|| std::io::Error::other("no parent folder"))?;
        fs::create_dir_all(parent)?;
        let path = parent.join(format!(".staging-{}", Uuid::now_v7()));
        fs::create_dir(&path)?;
        let staging = Staging { path, armed: true };
        restrict_to_owner(&staging.path)?;
        Ok(staging)
    }

    /// Moves the staged folder to `final_dir`. A folder already there is set aside first and
    /// removed once the new one is in place; if the move fails the old one is put back.
    fn install(mut self, final_dir: &Path) -> std::io::Result<()> {
        let old = final_dir.with_file_name(format!(".old-{}", Uuid::now_v7()));
        let had_old = match fs::rename(final_dir, &old) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if let Err(error) = fs::rename(&self.path, final_dir) {
            if had_old {
                let _ = fs::rename(&old, final_dir);
            }
            return Err(error);
        }
        self.armed = false;
        if had_old {
            let _ = fs::remove_dir_all(&old);
        }
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn download_failed(step: Step, error: fetch::FetchError) -> RuntimeError {
    RuntimeError::new(step, Failure::DownloadFailed, error.0)
}

fn install_failed<E>(step: Step, _: E) -> RuntimeError {
    RuntimeError::new(
        step,
        Failure::InstallFailed,
        "the files could not be written into place",
    )
}

fn archive_failed(step: Step, error: ArchiveError) -> RuntimeError {
    RuntimeError::new(step, Failure::InstallFailed, error.0)
}

async fn install_node(
    data_dir: &Path,
    pins: &Pins,
    fetcher: &Fetcher,
) -> Result<PathBuf, RuntimeError> {
    let step = Step::Node;
    let pin = &pins.node;
    let url = fetcher.node_url(&pin.version, &pin.archive);
    let bytes = fetcher
        .get(&url, NODE_ARCHIVE_LIMIT)
        .await
        .map_err(|error| download_failed(step, error))?;
    if sha256_hex(&bytes) != pin.archive_sha256 {
        return Err(RuntimeError::new(
            step,
            Failure::DigestMismatch,
            "the Node archive is not the pinned release",
        ));
    }
    let final_dir = node_dir(data_dir, &pin.version);
    let zip = pin.archive.ends_with(".zip");
    let binary = pin.binary_entry();
    let binary_sha256 = pin.binary_sha256.clone();
    let staging = Staging::new(&final_dir).map_err(|error| install_failed(step, error))?;
    let staged = staging.path.clone();
    let result = tokio::task::spawn_blocking(move || {
        let files = [binary, "LICENSE"];
        let rule = Rule {
            strip_first: true,
            only: Some(&files),
            links: Links::Skip,
            file_limit: NODE_FILE_LIMIT,
            total_limit: NODE_FILE_LIMIT * 2,
            stream_limit: NODE_STREAM_LIMIT,
        };
        let complete = if zip {
            extract_zip(Cursor::new(bytes), &staged, &rule)
                .map_err(|error| archive_failed(step, error))?;
            files.iter().all(|file| staged.join(file).is_file())
        } else {
            let written =
                extract_tgz(&bytes, &staged, &rule).map_err(|error| archive_failed(step, error))?;
            written.len() == files.len()
        };
        if !complete {
            return Err(RuntimeError::new(
                step,
                Failure::InstallFailed,
                "the Node archive lacks a file ADE keeps",
            ));
        }
        match file_sha256(&staged.join(binary)) {
            Ok(digest) if digest == binary_sha256 => Ok(()),
            _ => Err(RuntimeError::new(
                step,
                Failure::DigestMismatch,
                "the Node binary in the archive is not the pinned one",
            )),
        }
    })
    .await
    .map_err(|error| install_failed(step, error))?;
    result?;
    staging
        .install(&final_dir)
        .map_err(|error| install_failed(step, error))?;
    Ok(final_dir.join(binary))
}

async fn install_rulesync(
    data_dir: &Path,
    fs: &dyn HomeFs,
    pins: &Pins,
    node: &Path,
    fetcher: &Fetcher,
) -> Result<PathBuf, RuntimeError> {
    let step = Step::Rulesync;
    let final_dir = rulesync_dir(data_dir);
    let staging = Staging::new(&final_dir).map_err(|error| install_failed(step, error))?;
    let modules = staging.path.join("node_modules");
    std::fs::create_dir(&modules).map_err(|error| install_failed(step, error))?;

    let mut pending = pins.packages.iter().cloned();
    let mut running = tokio::task::JoinSet::new();
    let mut outcome = Ok(());
    loop {
        while outcome.is_ok() && running.len() < PARALLEL {
            let Some(package) = pending.next() else { break };
            let fetcher = fetcher.clone();
            let folder = package_folder(&staging.path, &package);
            running.spawn(async move { install_package(&fetcher, &package, &folder).await });
        }
        let Some(done) = running.join_next().await else {
            break;
        };
        let done = done
            .map_err(|error| install_failed(step, error))
            .and_then(|result| result);
        if let (Err(error), true) = (done, outcome.is_ok()) {
            // The tasks in flight finish before the staging folder goes: a file writer that
            // outlived it would leave debris behind.
            outcome = Err(error);
        }
    }
    outcome?;

    let package_dir = modules.join("rulesync");
    if tree_digest(fs, &modules).as_deref() != Some(pins.node_modules_digest.as_str()) {
        return Err(RuntimeError::new(
            step,
            Failure::DigestMismatch,
            "the installed dependencies are not the pinned ones",
        ));
    }
    runtime_of(node.to_owned(), package_dir, pins)
        .verify(fs)
        .map_err(|_| {
            RuntimeError::new(
                step,
                Failure::DigestMismatch,
                "the package files are not the pinned ones",
            )
        })?;
    staging
        .install(&final_dir)
        .map_err(|error| install_failed(step, error))?;
    Ok(final_dir.join("node_modules").join("rulesync"))
}

/// One package: download, integrity, and the files into `folder`.
async fn install_package(
    fetcher: &Fetcher,
    package: &Package,
    folder: &Path,
) -> Result<(), RuntimeError> {
    let step = Step::Rulesync;
    let url = fetcher.registry_url(&package.tarball_path());
    let bytes = fetcher
        .get(&url, PACKAGE_TARBALL_LIMIT)
        .await
        .map_err(|error| download_failed(step, error))?;
    if !integrity_matches(&bytes, &package.integrity) {
        return Err(RuntimeError::new(
            step,
            Failure::DigestMismatch,
            format!("the tarball of {} is not the pinned one", package.name),
        ));
    }
    let folder = folder.to_owned();
    tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&folder).map_err(|error| install_failed(step, error))?;
        let rule = Rule {
            strip_first: true,
            only: None,
            links: Links::Refuse,
            file_limit: PACKAGE_FILE_LIMIT,
            total_limit: PACKAGE_TOTAL_LIMIT,
            stream_limit: PACKAGE_STREAM_LIMIT,
        };
        extract_tgz(&bytes, &folder, &rule)
            .map(|_| ())
            .map_err(|error| archive_failed(step, error))
    })
    .await
    .map_err(|error| install_failed(step, error))?
}
