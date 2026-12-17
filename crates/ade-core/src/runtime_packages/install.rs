use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{runtime::Handle, sync::Notify};

use crate::homes::provision::archive::{Links, Rule, extract_tgz_stream, extract_zip};

use super::{Failure, INVENTORY, Package, PackagePin, Slot, Store, host_os, relative, remove_dir};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallPhase {
    Downloading,
    Verifying,
    Extracting,
    Cancelling,
    Publishing,
    Installed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstallProgress {
    pub phase: InstallPhase,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub failure: Option<Failure>,
}

#[derive(Clone)]
pub struct InstallJob {
    state: Arc<Mutex<InstallProgress>>,
    cancel: Arc<Notify>,
    #[cfg(test)]
    extraction_elapsed: Arc<Mutex<Option<Duration>>>,
}

impl InstallJob {
    #[cfg(test)]
    pub(crate) fn extraction_elapsed(&self) -> Option<Duration> {
        *self.extraction_elapsed.lock().expect("extraction timing")
    }

    pub fn progress(&self) -> InstallProgress {
        self.state.lock().expect("runtime install progress").clone()
    }

    /// Returns true if this request won the race with publication or failure.
    pub fn cancel(&self) -> bool {
        let mut state = self.state.lock().expect("runtime install progress");
        if !matches!(
            state.phase,
            InstallPhase::Downloading | InstallPhase::Verifying | InstallPhase::Extracting
        ) {
            return false;
        }
        state.phase = InstallPhase::Cancelling;
        self.cancel.notify_one();
        true
    }

    fn phase(&self, phase: InstallPhase) -> Result<(), Failure> {
        let mut state = self.state.lock().expect("runtime install progress");
        if state.phase == InstallPhase::Cancelling {
            return Err(Failure::Cancelled);
        }
        state.phase = phase;
        Ok(())
    }

    fn finish(&self, result: Result<(), Failure>) {
        let mut state = self.state.lock().expect("runtime install progress");
        (state.phase, state.failure) = match (state.phase, result) {
            (InstallPhase::Cancelling, _) | (_, Err(Failure::Cancelled)) => {
                (InstallPhase::Cancelled, None)
            }
            (_, Ok(())) => (InstallPhase::Installed, None),
            (_, Err(error)) => (InstallPhase::Failed, Some(error)),
        };
    }
}

impl Store {
    /// The Tokio runtime supplying this handle must stay driven until the job finishes.
    pub fn install(&self, handle: &Handle, pin: PackagePin) -> Result<InstallJob, Failure> {
        Self::require_qualification()?;
        if pin.os != host_os()
            || pin.arch != std::env::consts::ARCH
            || pin.version.is_empty()
            || pin.version.len() > 128
            || !relative(&pin.executable)
        {
            return Err(Failure::InvalidPin);
        }
        let archive = ArchivePin::from(&pin);
        let package = pin.package();
        stage_package(
            self,
            handle,
            &pin.runtime,
            vec![archive],
            package,
            |_, _| Ok(()),
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum ArchiveFormat {
    TarGz { internal_links: bool },
    TarZst,
    Zip { links: Links },
}

#[derive(Clone)]
pub(super) struct ArchivePin {
    pub(super) format: ArchiveFormat,
    pub(super) directory: &'static str,
    pub(super) url: url::Url,
    pub(super) sha256: [u8; 32],
    pub(super) download_bytes: u64,
    pub(super) unpacked_limit: u64,
}

impl From<&PackagePin> for ArchivePin {
    fn from(pin: &PackagePin) -> Self {
        let format = if pin.url.path().ends_with(".zip") {
            ArchiveFormat::Zip {
                links: Links::WithinArchive,
            }
        } else if pin.url.path().ends_with(".tar.zst") {
            ArchiveFormat::TarZst
        } else {
            ArchiveFormat::TarGz {
                internal_links: false,
            }
        };
        Self {
            format,
            directory: "",
            url: pin.url.clone(),
            sha256: pin.sha256,
            download_bytes: pin.download_bytes,
            unpacked_limit: pin.unpacked_limit,
        }
    }
}

pub(super) fn stage_package(
    store: &Store,
    handle: &Handle,
    runtime: &str,
    archives: Vec<ArchivePin>,
    package: Package,
    verify: impl FnOnce(&Slot, &Path) -> Result<(), Failure> + Send + 'static,
) -> Result<InstallJob, Failure> {
    let mut required = 0u64;
    let mut sources = Vec::with_capacity(archives.len());
    for archive in archives {
        let transport = download_transport(&archive.url).ok_or(Failure::InvalidPin)?;
        if archive.download_bytes == 0 || archive.unpacked_limit == 0 {
            return Err(Failure::InvalidPin);
        }
        required = required
            .saturating_add(archive.download_bytes)
            .saturating_add(archive.unpacked_limit);
        sources.push((archive, transport));
    }
    let slot = store.lock_package_slot(runtime)?;
    let staging = Staging {
        sources,
        package,
        required,
    };
    let job = InstallJob {
        state: Arc::new(Mutex::new(InstallProgress {
            phase: InstallPhase::Downloading,
            downloaded_bytes: 0,
            total_bytes: staging.package.download_bytes,
            failure: None,
        })),
        cancel: Arc::new(Notify::new()),
        #[cfg(test)]
        extraction_elapsed: Arc::default(),
    };
    let worker = job.clone();
    let runtime = handle.clone();
    handle.spawn_blocking(move || {
        let stage = slot.path.join("stage");
        let result = remove_dir(&stage).map_err(Failure::from).and_then(|()| {
            let result = install(&runtime, &slot, &stage, staging, &worker, verify);
            let _ = remove_dir(&stage);
            result
        });
        drop(slot);
        worker.finish(result);
    });
    Ok(job)
}

#[derive(Clone, Copy)]
enum Transport {
    Https,
    #[cfg(test)]
    LoopbackFixture,
}

fn download_transport(url: &url::Url) -> Option<Transport> {
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return None;
    }
    if url.scheme() == "https" && url.has_host() {
        return Some(Transport::Https);
    }
    #[cfg(test)]
    if url.scheme() == "http" && url.host_str() == Some("127.0.0.1") {
        return Some(Transport::LoopbackFixture);
    }
    None
}

fn install(
    runtime: &Handle,
    slot: &Slot,
    stage: &Path,
    staging: Staging,
    job: &InstallJob,
    verify: impl FnOnce(&Slot, &Path) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let Staging {
        sources,
        package,
        required,
    } = staging;
    let mut inventory = slot.inventory()?;
    let packages = slot.path.join("packages");
    slot.ensure_private_dir(&packages)?;
    // Persist the current index before removing directories that an older index
    // may still reference after a power loss.
    slot.sync_dir(&slot.path)?;
    prune_packages(&packages, &inventory)?;
    let available = slot
        .disk
        .disk_space(&slot.path)
        .map_err(|_| Failure::Storage)?
        .available_bytes;
    if available < required {
        return Err(Failure::DiskShortage {
            required,
            available,
        });
    }
    let bundle = stage.join("bundle");
    let unpacked = stage.join("unpacked");
    slot.ensure_private_dir(stage)?;
    slot.ensure_private_dir(&unpacked)?;
    let mut offset = 0;
    for source in sources {
        let pin = &source.0;
        let dest = unpacked.join(pin.directory);
        fs::create_dir_all(&dest)?;
        job.phase(InstallPhase::Downloading)?;
        offset += stage_archive(runtime, slot, &bundle, &dest, source, job, offset)?;
    }

    executable(&unpacked, &package.executable).map_err(|_| {
        invalid_archive(
            "runtime",
            "the package entrypoint is missing or not executable",
        )
    })?;
    verify(slot, &unpacked)?;
    sync_tree(&unpacked, slot, job)?;

    let destination = slot.package_dir(&package);
    job.phase(InstallPhase::Publishing)?;
    fs::rename(&unpacked, &destination)?;
    inventory.staged = Some(package);
    let result = slot
        .sync_dir(&packages)
        .and_then(|()| slot.save(INVENTORY, &inventory));
    if result.is_err() {
        let _ = remove_dir(&destination);
    }
    result
}

fn stage_archive(
    runtime: &Handle,
    slot: &Slot,
    bundle: &Path,
    dest: &Path,
    (pin, transport): (ArchivePin, Transport),
    job: &InstallJob,
    offset: u64,
) -> Result<u64, Failure> {
    let mut file = slot.create_private_file(bundle)?;
    let digest = runtime.block_on(async {
        tokio::select! {
            biased;
            () = job.cancel.notified() => Err(Failure::Cancelled),
            result = download(&pin, transport, &mut file, job, offset) => result,
        }
    })?;
    job.phase(InstallPhase::Verifying)?;
    if digest != pin.sha256 {
        return Err(Failure::DigestMismatch);
    }
    drop(file);

    job.phase(InstallPhase::Extracting)?;
    #[cfg(test)]
    let extraction_started = std::time::Instant::now();
    let extracted = extract_archive(CancellableReader(File::open(bundle)?, job), dest, &pin);
    #[cfg(test)]
    {
        *job.extraction_elapsed.lock().expect("extraction timing") =
            Some(extraction_started.elapsed());
    }
    extracted?;
    fs::remove_file(bundle)?;
    Ok(pin.download_bytes)
}

struct Staging {
    sources: Vec<(ArchivePin, Transport)>,
    package: Package,
    required: u64,
}

/// Record the failed check without including archive member names or download URLs.
pub(super) fn invalid_archive(component: &str, reason: &str) -> Failure {
    let component = if component.is_empty() {
        "runtime"
    } else {
        component
    };
    eprintln!("Managed package {component}: {reason}");
    Failure::InvalidArchive
}

#[cfg(test)]
pub(super) fn extract_bundle(
    archive: impl Read + Seek,
    dest: &Path,
    pin: &PackagePin,
) -> Result<(), Failure> {
    extract_archive(archive, dest, &ArchivePin::from(pin))
}

fn extract_archive(
    archive: impl Read + Seek,
    dest: &Path,
    pin: &ArchivePin,
) -> Result<(), Failure> {
    let mut rule = Rule {
        strip_first: false,
        only: None,
        links: Links::Refuse,
        file_limit: pin.unpacked_limit,
        total_limit: pin.unpacked_limit,
        stream_limit: pin.unpacked_limit,
    };
    let result = match pin.format {
        ArchiveFormat::TarGz { internal_links } => {
            if internal_links {
                rule.links = Links::WithinArchive;
            }
            extract_tgz_stream(archive, dest, &rule)
        }
        ArchiveFormat::TarZst => {
            let decoder = ruzstd::decoding::StreamingDecoder::new(archive)
                .map_err(|_| invalid_archive(pin.directory, "the Zstandard stream is invalid"))?;
            rule.links = Links::WithinArchive;
            crate::homes::provision::archive::extract_tar_stream(decoder, dest, &rule)
        }
        ArchiveFormat::Zip { links } => {
            rule.links = links;
            extract_zip(archive, dest, &rule)
        }
    };
    result.map_err(|error| invalid_archive(pin.directory, error.0))
}

fn prune_packages(packages: &Path, inventory: &super::Inventory) -> Result<(), Failure> {
    let retained = [
        inventory.active.as_ref(),
        inventory.previous.as_ref(),
        inventory.staged.as_ref(),
    ];
    for entry in fs::read_dir(packages)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|id| uuid::Uuid::parse_str(id).ok()) else {
            continue;
        };
        if entry.file_type()?.is_dir()
            && !retained
                .into_iter()
                .flatten()
                .any(|package| package.directory == id)
        {
            remove_dir(&entry.path())?;
        }
    }
    Ok(())
}

async fn download(
    pin: &ArchivePin,
    transport: Transport,
    file: &mut File,
    job: &InstallJob,
    offset: u64,
) -> Result<[u8; 32], Failure> {
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .https_only(matches!(transport, Transport::Https))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() >= 5
                || !matches!(download_transport(url), Some(Transport::Https))
            {
                attempt.error("runtime package redirect refused")
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(30 * 60))
        .build()
        .map_err(|_| Failure::Download)?;
    let mut response = client
        .get(pin.url.clone())
        .send()
        .await
        .map_err(|_| Failure::Download)?;
    if response.status() != reqwest::StatusCode::OK
        || response
            .content_length()
            .is_some_and(|bytes| bytes != pin.download_bytes)
    {
        return Err(Failure::Download);
    }
    let mut digest = Sha256::new();
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Download)? {
        received = received
            .checked_add(chunk.len() as u64)
            .filter(|total| *total <= pin.download_bytes)
            .ok_or(Failure::Download)?;
        file.write_all(&chunk)?;
        digest.update(&chunk);
        job.state
            .lock()
            .expect("runtime install progress")
            .downloaded_bytes = offset + received;
    }
    if received != pin.download_bytes {
        return Err(Failure::Download);
    }
    Ok(digest.finalize().into())
}

pub(super) fn executable(folder: &Path, path: &Path) -> Result<std::path::PathBuf, Failure> {
    if !relative(path) {
        return Err(Failure::Storage);
    }
    let file = folder.join(path);
    let metadata = fs::symlink_metadata(&file)?;
    let bits = ade_platform::permission_bits(&metadata);
    // Windows has no mode bits (permission_bits reads 0).
    let owner_runs = bits & 0o100 != 0 || (bits == 0 && ade_platform::is_runnable_file(&file));
    if !metadata.is_file() || ade_platform::is_link(&metadata) || !owner_runs {
        return Err(Failure::Storage);
    }
    Ok(file)
}

impl PackagePin {
    fn package(&self) -> Package {
        Package {
            version: self.version.clone(),
            sha256: self.sha256,
            download_bytes: self.download_bytes,
            executable: self.executable.clone(),
            directory: uuid::Uuid::now_v7(),
        }
    }
}

struct CancellableReader<'a>(File, &'a InstallJob);

/// A zip is read from its end, so the reader seeks; the cancel check is on every read.
impl Seek for CancellableReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

impl Read for CancellableReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.1.state.lock().expect("runtime install progress").phase == InstallPhase::Cancelling
        {
            return Err(io::Error::other("runtime installation cancelled"));
        }
        self.0.read(buffer)
    }
}

fn sync_tree(path: &Path, slot: &Slot, job: &InstallJob) -> Result<(), Failure> {
    for entry in fs::read_dir(path)? {
        job.phase(InstallPhase::Extracting)?;
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path(), slot, job)?;
        } else {
            // Through the platform: on Windows a flush needs write access, which it arranges.
            slot.paths
                .sync_file(&File::open(entry.path())?)
                .map_err(|_| Failure::Storage)?;
        }
    }
    slot.sync_dir(path)
}
