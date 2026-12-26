//! Store and supervisor for packages selected by trusted core runtime adapters.

mod install;
mod models;
mod npm;
mod process;
pub mod serving;
pub mod strata;
#[cfg(test)]
pub(crate) mod tests;
pub mod vllm;
pub mod workload;

use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    net::SocketAddr,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use ade_platform::{HostOs, MachineLoadSource, Paths, Platform, host_os, open_regular_nofollow};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

pub use install::{InstallJob, InstallPhase, InstallProgress};
pub(crate) use models::{ModelFile, ModelPin};
pub(crate) use npm::NpmPackage;
pub use process::{ProcessState, StartPackage, Supervisor};

const INVENTORY: &str = "inventory.json";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Qualification {
    Linux,
    Macos,
    Windows,
    Unqualified,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Failure {
    Unqualified,
    InvalidPin,
    Busy,
    Storage,
    DiskShortage { required: u64, available: u64 },
    Download,
    Cancelled,
    DigestMismatch,
    InvalidArchive,
    PackageMissing,
    Process,
    Readiness,
    RecoveryRequired,
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

/// The loopback address an engine is told to listen on. The engine binds it itself, so the port is
/// free again until then.
#[cfg(not(test))]
pub(crate) fn engine_address() -> io::Result<SocketAddr> {
    use std::net::{Ipv4Addr, TcpListener};

    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).and_then(|listener| listener.local_addr())
}

/// In tests a neighbour's `bind(0)` could take the port before the engine binds it. These lie
/// between Ollama's 11434 and the ports of the LAN tests, outside the ephemeral range of every
/// supported OS, and each start of a test process takes the next port of its block.
#[cfg(test)]
pub(crate) fn engine_address() -> io::Result<SocketAddr> {
    use std::{
        net::Ipv4Addr,
        sync::atomic::{AtomicU32, Ordering},
    };

    const FIRST: u32 = 12_000;
    const BLOCK: u32 = 256;
    const BLOCKS: u32 = (20_000 - FIRST) / BLOCK;
    static TAKEN: AtomicU32 = AtomicU32::new(0);
    let taken = TAKEN.fetch_add(1, Ordering::Relaxed);
    assert!(
        taken < BLOCK,
        "more engine starts than a block of {BLOCK} ports"
    );
    let block = std::process::id() % BLOCKS;
    let port = u16::try_from(FIRST + block * BLOCK + taken).expect("below 20000");
    Ok((Ipv4Addr::LOCALHOST, port).into())
}

/// Reviewed build for the current OS and architecture. Adapters supply pins in core code.
#[derive(Clone)]
pub struct PackagePin {
    pub runtime: String,
    pub version: String,
    pub os: HostOs,
    pub arch: String,
    pub url: url::Url,
    pub sha256: [u8; 32],
    pub download_bytes: u64,
    pub unpacked_limit: u64,
    pub executable: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub version: String,
    pub sha256: [u8; 32],
    pub download_bytes: u64,
    executable: PathBuf,
    directory: Uuid,
}

impl Package {
    pub(crate) fn directory(&self) -> Uuid {
        self.directory
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub active: Option<Package>,
    pub previous: Option<Package>,
    pub staged: Option<Package>,
}

#[derive(Clone)]
pub struct Store {
    paths: Arc<dyn Paths>,
    disk: Arc<dyn MachineLoadSource>,
}

impl Store {
    pub fn new(platform: &Platform) -> Self {
        Self {
            paths: platform.paths.clone(),
            disk: platform.machine_load.clone(),
        }
    }

    pub fn qualification() -> Qualification {
        match host_os() {
            HostOs::Linux => Qualification::Linux,
            HostOs::Macos => Qualification::Macos,
            HostOs::Windows => Qualification::Windows,
        }
    }

    pub fn inventory(&self, runtime: &str) -> Result<Inventory, Failure> {
        read_inventory(&self.directory(runtime)?)
    }

    /// Select the previous package while the runtime is stopped. A later start uses that package.
    pub fn rollback(&self, runtime: &str) -> Result<Inventory, Failure> {
        let slot = self.lock(runtime)?;
        slot.rollback()
    }

    fn directory(&self, runtime: &str) -> Result<PathBuf, Failure> {
        if !valid_identifier(runtime) {
            return Err(Failure::InvalidPin);
        }
        Ok(self.paths.dirs().data.join("runtimes").join(runtime))
    }

    fn require_qualification() -> Result<(), Failure> {
        if Self::qualification() == Qualification::Unqualified {
            return Err(Failure::Unqualified);
        }
        Ok(())
    }

    fn lock(&self, runtime: &str) -> Result<Slot, Failure> {
        Self::require_qualification()?;
        self.lock_package_slot(runtime)
    }

    fn lock_package_slot(&self, runtime: &str) -> Result<Slot, Failure> {
        let path = self.directory(runtime)?;
        self.paths
            .ensure_private_dir(&self.paths.dirs().data.join("runtimes"))
            .map_err(|_| Failure::Storage)?;
        self.paths
            .ensure_private_dir(&path)
            .map_err(|_| Failure::Storage)?;
        let lock_path = path.join("lock");
        let lock = match self.paths.create_private_file(&lock_path) {
            Ok(file) => file,
            Err(_) => open_regular_nofollow(&lock_path)?,
        };
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Failure::Busy,
            TryLockError::Error(_) => Failure::Storage,
        })?;
        Ok(Slot {
            path,
            paths: self.paths.clone(),
            disk: self.disk.clone(),
            lock,
        })
    }
}

impl Slot {
    fn rollback(&self) -> Result<Inventory, Failure> {
        let mut inventory = self.inventory()?;
        if inventory.previous.is_none() {
            return Err(Failure::PackageMissing);
        }
        std::mem::swap(&mut inventory.active, &mut inventory.previous);
        self.save(INVENTORY, &inventory)?;
        Ok(inventory)
    }
}

fn valid_identifier(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn read_inventory(path: &Path) -> Result<Inventory, Failure> {
    read_state(&path.join(INVENTORY)).map(|state| state.unwrap_or_default())
}

fn read_state<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Failure> {
    match open_regular_nofollow(path) {
        Ok(file) => serde_json::from_reader(file.take(1024 * 1024))
            .map(Some)
            .map_err(|_| Failure::Storage),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

struct Slot {
    path: PathBuf,
    paths: Arc<dyn Paths>,
    disk: Arc<dyn MachineLoadSource>,
    lock: File,
}

impl Drop for Slot {
    fn drop(&mut self) {
        // A concurrent fork can retain the file description until exec. Release
        // the advisory lock here so the next operation does not depend on that close.
        let _ = self.lock.unlock();
    }
}

impl Slot {
    fn inventory(&self) -> Result<Inventory, Failure> {
        read_inventory(&self.path)
    }

    fn package_dir(&self, package: &Package) -> PathBuf {
        package_dir(&self.path, package)
    }

    fn save(&self, name: &str, data: &impl Serialize) -> Result<(), Failure> {
        let next = self.path.join("state.next");
        remove_file(&next)?;
        let result = (|| {
            let mut file = self.create_private_file(&next)?;
            serde_json::to_writer(&mut file, data).map_err(|_| Failure::Storage)?;
            file.flush()?;
            file.sync_all()?;
            drop(file);
            fs::rename(&next, self.path.join(name))?;
            // The rename is the commit point. A failure to sync the directory after
            // it cannot be retried as if the previous inventory were still current.
            let _ = self.sync_dir(&self.path);
            Ok(())
        })();
        if result.is_err() {
            let _ = remove_file(&next);
        }
        result
    }
    fn require_space(&self, required: u64) -> Result<(), Failure> {
        let available = available_space(self.disk.as_ref(), &self.path)?;
        if available < required {
            return Err(Failure::DiskShortage {
                required,
                available,
            });
        }
        Ok(())
    }

    fn sync_dir(&self, path: &Path) -> Result<(), Failure> {
        self.paths.sync_dir(path).map_err(|_| Failure::Storage)
    }

    fn ensure_private_dir(&self, path: &Path) -> Result<(), Failure> {
        self.paths
            .ensure_private_dir(path)
            .map_err(|_| Failure::Storage)
    }

    fn create_private_file(&self, path: &Path) -> Result<File, Failure> {
        self.paths
            .create_private_file(path)
            .map_err(|_| Failure::Storage)
    }
}

fn package_dir(slot: &Path, package: &Package) -> PathBuf {
    slot.join("packages").join(package.directory.to_string())
}

fn available_space(disk: &dyn MachineLoadSource, path: &Path) -> Result<u64, Failure> {
    disk.disk_space(path)
        .map(|space| space.available_bytes)
        .map_err(|_| Failure::Storage)
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
