use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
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
    fn new(total_bytes: u64) -> Self {
        Self {
            state: Arc::new(Mutex::new(InstallProgress {
                phase: InstallPhase::Downloading,
                downloaded_bytes: 0,
                total_bytes,
                failure: None,
            })),
            cancel: Arc::new(Notify::new()),
            #[cfg(test)]
            extraction_elapsed: Arc::default(),
        }
    }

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
        let transport = download_transport(&pin.url).ok_or(Failure::InvalidPin)?;
        if pin.os != host_os()
            || pin.arch != std::env::consts::ARCH
            || pin.version.is_empty()
            || pin.version.len() > 128
            || pin.download_bytes == 0
            || pin.unpacked_limit == 0
            || !relative(&pin.executable)
        {
            return Err(Failure::InvalidPin);
        }
        let slot = self.lock(&pin.runtime)?;
        let job = InstallJob::new(pin.download_bytes);
        let artifact = Artifact {
            version: pin.version,
            url: pin.url,
            integrity: Integrity::Sha256(pin.sha256),
            download_limit: pin.download_bytes,
            unpacked_limit: pin.unpacked_limit,
            executable: pin.executable,
        };
        let worker = job.clone();
        let runtime = handle.clone();
        handle.spawn_blocking(move || {
            let result = install(&runtime, &slot, artifact, transport, &worker).map(|_| ());
            drop(slot);
            worker.finish(result);
        });
        Ok(job)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Transport {
    Https,
    #[cfg(any(test, feature = "test-loopback"))]
    LoopbackFixture,
}

pub(super) fn download_transport(url: &url::Url) -> Option<Transport> {
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return None;
    }
    if url.scheme() == "https" && url.has_host() {
        return Some(Transport::Https);
    }
    #[cfg(any(test, feature = "test-loopback"))]
    if url.scheme() == "http" && url.host_str() == Some("127.0.0.1") {
        return Some(Transport::LoopbackFixture);
    }
    None
}

pub(super) struct Artifact {
    pub version: String,
    pub url: url::Url,
    pub integrity: Integrity,
    pub download_limit: u64,
    pub unpacked_limit: u64,
    pub executable: PathBuf,
}

pub(super) enum Integrity {
    Sha256([u8; 32]),
    NpmSha512([u8; 64]),
}

fn install(
    runtime: &Handle,
    slot: &Slot,
    artifact: Artifact,
    transport: Transport,
    job: &InstallJob,
) -> Result<PathBuf, Failure> {
    let stage = slot.path.join("stage");
    remove_dir(&stage)?;
    let result = install_into(runtime, slot, &stage, artifact, transport, job);
    let _ = remove_dir(&stage);
    result
}

pub(super) fn install_npm(
    runtime: &Handle,
    slot: &Slot,
    artifact: Artifact,
    transport: Transport,
) -> Result<PathBuf, Failure> {
    install(runtime, slot, artifact, transport, &InstallJob::new(0))
}

fn install_into(
    runtime: &Handle,
    slot: &Slot,
    stage: &Path,
    artifact: Artifact,
    transport: Transport,
    job: &InstallJob,
) -> Result<PathBuf, Failure> {
    let mut inventory = slot.inventory()?;
    let packages = slot.path.join("packages");
    slot.paths
        .ensure_private_dir(&packages)
        .map_err(|_| Failure::Storage)?;
    // Persist the current index before removing directories that an older index
    // may still reference after a power loss.
    slot.sync_dir(&slot.path)?;
    prune_packages(&packages, &inventory)?;
    let required = artifact
        .download_limit
        .saturating_add(artifact.unpacked_limit);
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
    slot.paths
        .ensure_private_dir(&unpacked)
        .map_err(|_| Failure::Storage)?;
    let mut file = slot
        .paths
        .create_private_file(&bundle)
        .map_err(|_| Failure::Storage)?;
    let (download_bytes, sha256, sha512) = runtime.block_on(async {
        tokio::select! {
            biased;
            () = job.cancel.notified() => Err(Failure::Cancelled),
            result = download(&artifact, transport, &mut file, job) => result,
        }
    })?;
    job.phase(InstallPhase::Verifying)?;
    let verified = match artifact.integrity {
        Integrity::Sha256(expected) => sha256 == expected,
        Integrity::NpmSha512(expected) => sha512 == Some(expected),
    };
    if !verified {
        return Err(Failure::DigestMismatch);
    }
    drop(file);

    job.phase(InstallPhase::Extracting)?;
    #[cfg(test)]
    let extraction_started = std::time::Instant::now();
    let extracted = extract_archive(
        CancellableReader(File::open(&bundle)?, job),
        &unpacked,
        &artifact.url,
        artifact.unpacked_limit,
    );
    #[cfg(test)]
    {
        *job.extraction_elapsed.lock().expect("extraction timing") =
            Some(extraction_started.elapsed());
    }
    extracted?;
    fs::remove_file(bundle)?;
    executable(&unpacked, &artifact.executable).map_err(|_| Failure::InvalidArchive)?;
    sync_tree(&unpacked, slot, job)?;

    let package = Package {
        version: artifact.version,
        sha256,
        download_bytes,
        executable: artifact.executable,
        directory: uuid::Uuid::now_v7(),
    };
    let destination = slot.package_dir(&package);
    job.phase(InstallPhase::Publishing)?;
    fs::rename(unpacked, &destination)?;
    let path = destination.join(&package.executable);
    match artifact.integrity {
        Integrity::Sha256(_) => inventory.staged = Some(package),
        Integrity::NpmSha512(_) => inventory.previous = inventory.active.replace(package),
    }
    let result = slot
        .sync_dir(&packages)
        .and_then(|()| slot.save(INVENTORY, &inventory));
    if result.is_err() {
        let _ = remove_dir(&destination);
    }
    result.map(|()| path)
}

#[cfg(test)]
pub(super) fn extract_bundle(
    archive: impl Read + Seek,
    dest: &Path,
    pin: &PackagePin,
) -> Result<(), Failure> {
    extract_archive(archive, dest, &pin.url, pin.unpacked_limit)
}

fn extract_archive(
    archive: impl Read + Seek,
    dest: &Path,
    url: &url::Url,
    unpacked_limit: u64,
) -> Result<(), Failure> {
    let rule = Rule {
        strip_first: false,
        only: None,
        links: Links::Refuse,
        file_limit: unpacked_limit,
        total_limit: unpacked_limit,
        stream_limit: unpacked_limit,
    };
    if url.path().ends_with(".zip") {
        // The zip reader keeps the tar reader's rules (archive/zip.rs).
        return extract_zip(
            archive,
            dest,
            &Rule {
                links: Links::WithinArchive,
                ..rule
            },
        )
        .map_err(|_| Failure::InvalidArchive);
    }
    if url.path().ends_with(".tar.zst") {
        let decoder = ruzstd::decoding::StreamingDecoder::new(archive)
            .map_err(|_| Failure::InvalidArchive)?;
        return crate::homes::provision::archive::extract_tar_stream(
            decoder,
            dest,
            &Rule {
                links: Links::WithinArchive,
                ..rule
            },
        )
        .map_err(|_| Failure::InvalidArchive);
    }
    extract_tgz_stream(archive, dest, &rule).map_err(|_| Failure::InvalidArchive)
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
    artifact: &Artifact,
    transport: Transport,
    file: &mut File,
    job: &InstallJob,
) -> Result<(u64, [u8; 32], Option<[u8; 64]>), Failure> {
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let npm = matches!(artifact.integrity, Integrity::NpmSha512(_));
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .https_only(matches!(transport, Transport::Https))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let url = attempt.url();
            if npm
                || attempt.previous().len() >= 5
                || !matches!(download_transport(url), Some(Transport::Https))
            {
                attempt.error("runtime package redirect refused")
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(if npm { 5 * 60 } else { 30 * 60 }))
        .build()
        .map_err(|_| Failure::Download)?;
    let mut response = client
        .get(artifact.url.clone())
        .send()
        .await
        .map_err(|_| Failure::Download)?;
    if response.status() != reqwest::StatusCode::OK
        || response.content_length().is_some_and(|bytes| {
            bytes > artifact.download_limit || (!npm && bytes != artifact.download_limit)
        })
    {
        return Err(Failure::Download);
    }
    let mut digest = Sha256::new();
    let mut integrity = npm.then(Sha512::new);
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Download)? {
        received = received
            .checked_add(chunk.len() as u64)
            .filter(|total| *total <= artifact.download_limit)
            .ok_or(Failure::Download)?;
        file.write_all(&chunk)?;
        digest.update(&chunk);
        if let Some(integrity) = &mut integrity {
            integrity.update(&chunk);
        }
        job.state
            .lock()
            .expect("runtime install progress")
            .downloaded_bytes = received;
    }
    if received == 0 || (!npm && received != artifact.download_limit) {
        return Err(Failure::Download);
    }
    Ok((
        received,
        digest.finalize().into(),
        integrity.map(|hash| hash.finalize().into()),
    ))
}

pub(super) fn executable(folder: &Path, path: &Path) -> Result<std::path::PathBuf, Failure> {
    if !relative(path) {
        return Err(Failure::Storage);
    }
    let file = folder.join(path);
    let metadata = fs::symlink_metadata(&file)?;
    let bits = ade_platform::permission_bits(&metadata);
    // Windows has no mode bits (`permission_bits` reads 0): any regular file runs there.
    let owner_runs = bits & 0o100 != 0 || (bits == 0 && ade_platform::is_runnable_file(&file));
    if !metadata.is_file() || !owner_runs {
        return Err(Failure::Storage);
    }
    Ok(file)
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
