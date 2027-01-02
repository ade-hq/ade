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

use super::{
    Failure, INVENTORY, ModelFile, Package, PackagePin, Slot, Store, host_os, relative, remove_dir,
};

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
    done: Arc<Notify>,
    #[cfg(test)]
    extraction_elapsed: Arc<Mutex<Option<Duration>>>,
}

impl InstallJob {
    pub(crate) fn new(total_bytes: u64) -> Self {
        Self {
            state: Arc::new(Mutex::new(InstallProgress {
                phase: InstallPhase::Downloading,
                downloaded_bytes: 0,
                total_bytes,
                failure: None,
            })),
            cancel: Arc::new(Notify::new()),
            done: Arc::new(Notify::new()),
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

    /// Wait for publication or cleanup. Each job supports one completion waiter.
    pub(crate) async fn wait(&self) -> InstallProgress {
        self.done.notified().await;
        self.progress()
    }

    pub(crate) fn running(&self) -> bool {
        !matches!(
            self.progress().phase,
            InstallPhase::Installed | InstallPhase::Cancelled | InstallPhase::Failed
        )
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

    pub(crate) fn phase(&self, phase: InstallPhase) -> Result<(), Failure> {
        let mut state = self.state.lock().expect("runtime install progress");
        if state.phase == InstallPhase::Cancelling {
            return Err(Failure::Cancelled);
        }
        state.phase = phase;
        Ok(())
    }

    pub(crate) fn finish(&self, result: Result<(), Failure>) {
        let mut state = self.state.lock().expect("runtime install progress");
        (state.phase, state.failure) = match (state.phase, result) {
            (InstallPhase::Cancelling, _) | (_, Err(Failure::Cancelled)) => {
                (InstallPhase::Cancelled, None)
            }
            (_, Ok(())) => (InstallPhase::Installed, None),
            (_, Err(error)) => (InstallPhase::Failed, Some(error)),
        };
        self.done.notify_one();
    }

    pub(super) async fn download_model(
        &self,
        source: &ModelFile,
        offset: u64,
        file: &mut File,
    ) -> Result<(), Failure> {
        let transport = download_transport(&source.url).ok_or(Failure::InvalidPin)?;
        let source = DownloadSource {
            archive: source.name.clone(),
            url: source.url.clone(),
            integrity: Integrity::Sha256(source.sha256),
            download_limit: source.bytes,
            transport,
            // Large GGUF shards have enough time to transfer at roughly 1 MiB/s.
            timeout: Duration::from_secs(source.bytes.div_ceil(1024 * 1024).max(30 * 60)),
        };
        self.transfer(&source, file, offset).await.map(|_| ())
    }

    async fn transfer(
        &self,
        source: &DownloadSource,
        file: &mut File,
        offset: u64,
    ) -> Result<(u64, [u8; 32]), Failure> {
        let (bytes, sha256, sha512) = tokio::select! {
            biased;
            () = self.cancel.notified() => Err(Failure::Cancelled),
            result = download(source, file, self, offset, 0) => result,
        }?;
        self.phase(InstallPhase::Verifying)?;
        let verified = match source.integrity {
            Integrity::Sha256(expected) => sha256 == expected,
            Integrity::NpmSha512(expected) => sha512 == Some(expected),
        };
        if !verified {
            return Err(Failure::DigestMismatch);
        }
        Ok((bytes, sha256))
    }

    /// Resumes one exact-size, SHA-256-pinned asset in a private staging file.
    /// The caller owns the staging file and decides whether to retain it after failure.
    pub(crate) async fn resume_asset(
        &self,
        pin: &ModelFile,
        file: &mut File,
        completed_bytes: u64,
    ) -> Result<(), Failure> {
        self.phase(InstallPhase::Downloading)?;
        let transport = download_transport(&pin.url).ok_or(Failure::InvalidPin)?;
        let source = DownloadSource {
            archive: pin.name.clone(),
            url: pin.url.clone(),
            integrity: Integrity::Sha256(pin.sha256),
            download_limit: pin.bytes,
            transport,
            timeout: Duration::from_secs(30 * 60),
        };
        let mut length = file.metadata()?.len();
        if length > pin.bytes {
            file.set_len(0)?;
            length = 0;
        }
        let (_, digest, _) = tokio::select! {
            biased;
            () = self.cancel.notified() => Err(Failure::Cancelled),
            result = download(&source, file, self, completed_bytes, length) => result,
        }?;
        self.phase(InstallPhase::Verifying)?;
        if digest != pin.sha256 {
            file.set_len(0)?;
            return Err(Failure::DigestMismatch);
        }
        file.sync_all()?;
        Ok(())
    }
}

impl Store {
    /// The Tokio runtime supplying this handle must stay driven until the job finishes.
    pub fn install(&self, handle: &Handle, pin: PackagePin) -> Result<InstallJob, Failure> {
        self.install_archive(handle, pin, false)
    }

    /// The reviewed llama.cpp gzip archives contain internal library links.
    pub(crate) fn install_linked_archive(
        &self,
        handle: &Handle,
        pin: PackagePin,
    ) -> Result<InstallJob, Failure> {
        self.install_archive(handle, pin, true)
    }

    fn install_archive(
        &self,
        handle: &Handle,
        pin: PackagePin,
        allow_internal_links: bool,
    ) -> Result<InstallJob, Failure> {
        Self::require_qualification()?;
        if pin.os != host_os()
            || pin.arch != std::env::consts::ARCH
            || pin.version.is_empty()
            || pin.version.len() > 128
            || !relative(&pin.executable)
        {
            return Err(Failure::InvalidPin);
        }
        let mut archive = ArchivePin::from(&pin);
        if let ArchiveFormat::TarGz { internal_links } = &mut archive.format {
            *internal_links = allow_internal_links;
        }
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
    let version = if package
        .version
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+'))
    {
        package.version.as_str()
    } else {
        "unknown version"
    };
    for archive in archives {
        let transport = download_transport(&archive.url).ok_or(Failure::InvalidPin)?;
        if archive.download_bytes == 0 || archive.unpacked_limit == 0 {
            return Err(Failure::InvalidPin);
        }
        required = required
            .saturating_add(archive.download_bytes)
            .saturating_add(archive.unpacked_limit);
        sources.push(Source {
            format: archive.format,
            directory: archive.directory,
            unpacked_limit: archive.unpacked_limit,
            download: DownloadSource {
                archive: if archive.directory.is_empty() {
                    format!("{runtime} {version}")
                } else {
                    format!("{runtime} {version} ({})", archive.directory)
                },
                url: archive.url,
                integrity: Integrity::Sha256(archive.sha256),
                download_limit: archive.download_bytes,
                transport,
                timeout: Duration::from_secs(30 * 60),
            },
        });
    }
    let slot = store.lock_package_slot(runtime)?;
    let job = InstallJob::new(package.download_bytes);
    let staging = Staging {
        sources,
        publication: Publication::Staged(package),
        required,
    };
    let worker = job.clone();
    let runtime = handle.clone();
    handle.spawn_blocking(move || {
        let result = install(&runtime, &slot, staging, &worker, verify).map(|_| ());
        drop(slot);
        worker.finish(result);
    });
    Ok(job)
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
    pub name: String,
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

pub(super) fn install_npm(
    runtime: &Handle,
    slot: &Slot,
    artifact: Artifact,
    transport: Transport,
) -> Result<PathBuf, Failure> {
    let staging = Staging {
        required: artifact
            .download_limit
            .saturating_add(artifact.unpacked_limit),
        sources: vec![Source {
            format: ArchiveFormat::TarGz {
                internal_links: false,
            },
            directory: "",
            unpacked_limit: artifact.unpacked_limit,
            download: DownloadSource {
                archive: artifact.name,
                url: artifact.url,
                integrity: artifact.integrity,
                download_limit: artifact.download_limit,
                transport,
                timeout: Duration::from_secs(5 * 60),
            },
        }],
        publication: Publication::Npm {
            version: artifact.version,
            executable: artifact.executable,
        },
    };
    install(runtime, slot, staging, &InstallJob::new(0), |_, _| Ok(()))
}

fn install(
    runtime: &Handle,
    slot: &Slot,
    staging: Staging,
    job: &InstallJob,
    verify: impl FnOnce(&Slot, &Path) -> Result<(), Failure>,
) -> Result<PathBuf, Failure> {
    let stage = slot.path.join("stage");
    remove_dir(&stage)?;
    let result = install_into(runtime, slot, &stage, staging, job, verify);
    let _ = remove_dir(&stage);
    result
}

fn install_into(
    runtime: &Handle,
    slot: &Slot,
    stage: &Path,
    staging: Staging,
    job: &InstallJob,
    verify: impl FnOnce(&Slot, &Path) -> Result<(), Failure>,
) -> Result<PathBuf, Failure> {
    let Staging {
        sources,
        publication,
        required,
    } = staging;
    let mut inventory = slot.inventory()?;
    let packages = slot.path.join("packages");
    slot.ensure_private_dir(&packages)?;
    // Persist the current index before removing directories that an older index
    // may still reference after a power loss.
    slot.sync_dir(&slot.path)?;
    prune_packages(&packages, &inventory)?;
    slot.require_space(required)?;
    let bundle = stage.join("bundle");
    let unpacked = stage.join("unpacked");
    slot.ensure_private_dir(stage)?;
    slot.ensure_private_dir(&unpacked)?;
    let mut offset = 0;
    let mut last_digest = None;
    for source in sources {
        let dest = unpacked.join(source.directory);
        fs::create_dir_all(&dest)?;
        job.phase(InstallPhase::Downloading)?;
        let (bytes, sha256) = stage_archive(runtime, slot, &bundle, &dest, &source, job, offset)?;
        offset += bytes;
        last_digest = Some(sha256);
    }

    let activate = matches!(publication, Publication::Npm { .. });
    let package = match publication {
        Publication::Staged(package) => package,
        Publication::Npm {
            version,
            executable,
        } => Package {
            version,
            sha256: last_digest.ok_or(Failure::InvalidPin)?,
            download_bytes: offset,
            executable,
            directory: uuid::Uuid::now_v7(),
        },
    };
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
    let path = destination.join(&package.executable);
    if activate {
        inventory.previous = inventory.active.replace(package);
    } else {
        inventory.staged = Some(package);
    }
    let result = slot
        .sync_dir(&packages)
        .and_then(|()| slot.save(INVENTORY, &inventory));
    if result.is_err() {
        let _ = remove_dir(&destination);
    }
    result.map(|()| path)
}

fn stage_archive(
    runtime: &Handle,
    slot: &Slot,
    bundle: &Path,
    dest: &Path,
    source: &Source,
    job: &InstallJob,
    offset: u64,
) -> Result<(u64, [u8; 32]), Failure> {
    let mut file = slot.create_private_file(bundle)?;
    let (bytes, sha256) = runtime.block_on(job.transfer(&source.download, &mut file, offset))?;
    drop(file);

    job.phase(InstallPhase::Extracting)?;
    #[cfg(test)]
    let extraction_started = std::time::Instant::now();
    let extracted = extract_archive(
        job.cancellable(File::open(bundle)?),
        dest,
        source.format,
        source.directory,
        source.unpacked_limit,
    );
    #[cfg(test)]
    {
        *job.extraction_elapsed.lock().expect("extraction timing") =
            Some(extraction_started.elapsed());
    }
    extracted?;
    fs::remove_file(bundle)?;
    Ok((bytes, sha256))
}

struct Staging {
    sources: Vec<Source>,
    publication: Publication,
    required: u64,
}

struct Source {
    format: ArchiveFormat,
    directory: &'static str,
    unpacked_limit: u64,
    download: DownloadSource,
}

struct DownloadSource {
    archive: String,
    url: url::Url,
    integrity: Integrity,
    download_limit: u64,
    transport: Transport,
    timeout: Duration,
}

enum Publication {
    Staged(Package),
    Npm {
        version: String,
        executable: PathBuf,
    },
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
    let pin = ArchivePin::from(pin);
    extract_archive(archive, dest, pin.format, pin.directory, pin.unpacked_limit)
}

fn extract_archive(
    archive: impl Read + Seek,
    dest: &Path,
    format: ArchiveFormat,
    directory: &str,
    unpacked_limit: u64,
) -> Result<(), Failure> {
    let mut rule = Rule {
        strip_first: false,
        only: None,
        links: Links::Refuse,
        file_limit: unpacked_limit,
        total_limit: unpacked_limit,
        stream_limit: unpacked_limit,
    };
    let result = match format {
        ArchiveFormat::TarGz { internal_links } => {
            if internal_links {
                rule.links = Links::WithinArchive;
            }
            extract_tgz_stream(archive, dest, &rule)
        }
        ArchiveFormat::TarZst => {
            let decoder = ruzstd::decoding::StreamingDecoder::new(archive)
                .map_err(|_| invalid_archive(directory, "the Zstandard stream is invalid"))?;
            rule.links = Links::WithinArchive;
            crate::homes::provision::archive::extract_tar_stream(decoder, dest, &rule)
        }
        ArchiveFormat::Zip { links } => {
            rule.links = links;
            extract_zip(archive, dest, &rule)
        }
    };
    result.map_err(|error| invalid_archive(directory, error.0))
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
    source: &DownloadSource,
    file: &mut File,
    job: &InstallJob,
    offset: u64,
    resume: u64,
) -> Result<(u64, [u8; 32], Option<[u8; 64]>), Failure> {
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let npm = matches!(source.integrity, Integrity::NpmSha512(_));
    let archive = &source.archive;
    let limit = source.download_limit;
    let mut digest = Sha256::new();
    file.rewind()?;
    if resume > 0 {
        let mut buffer = vec![0; 64 * 1024];
        let mut remaining = resume;
        while remaining > 0 {
            let length = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..length])?;
            digest.update(&buffer[..length]);
            remaining -= length as u64;
        }
    }
    job.state
        .lock()
        .expect("runtime install progress")
        .downloaded_bytes = offset + resume;
    if resume > 0 && resume == limit && !npm {
        return Ok((limit, digest.finalize().into(), None));
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .https_only(matches!(source.transport, Transport::Https))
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
        .timeout(source.timeout)
        .build()
        .map_err(|_| download_failed(archive, &source.url, "HTTP client setup failed"))?;
    let mut request = client.get(source.url.clone());
    if resume > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={resume}-"));
    }
    let mut response = request
        .send()
        .await
        .map_err(|error| download_failed(archive, &source.url, request_failure(&error)))?;
    let resume = match response.status() {
        reqwest::StatusCode::PARTIAL_CONTENT if resume > 0 => {
            let expected = format!("bytes {resume}-{}/{limit}", limit - 1);
            let returned = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok());
            if returned != Some(expected.as_str()) {
                return Err(download_failed(
                    archive,
                    response.url(),
                    "incorrect Content-Range",
                ));
            }
            resume
        }
        reqwest::StatusCode::OK => {
            if resume > 0 {
                file.set_len(0)?;
                file.rewind()?;
                digest = Sha256::new();
            }
            0
        }
        _ => return Err(download_status(archive, &response)),
    };
    let announced = response.content_length();
    let remaining = limit - resume;
    if let Some(bytes) = announced {
        if !npm && bytes != remaining {
            return Err(download_failed(
                archive,
                response.url(),
                format_args!("announced size {bytes} instead of {remaining} bytes"),
            ));
        }
        if bytes > limit {
            return Err(download_failed(
                archive,
                response.url(),
                format_args!("announced size {bytes} exceeds limit of {limit} bytes"),
            ));
        }
    }
    let expected = if npm { announced } else { Some(remaining) };
    let mut integrity = npm.then(Sha512::new);
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        download_interrupted(archive, response.url(), received, expected, &error)
    })? {
        received = received
            .checked_add(chunk.len() as u64)
            .filter(|total| *total <= remaining)
            .ok_or_else(|| {
                download_failed(
                    archive,
                    response.url(),
                    format_args!("body exceeds limit of {limit} bytes"),
                )
            })?;
        file.write_all(&chunk)?;
        digest.update(&chunk);
        if let Some(integrity) = &mut integrity {
            integrity.update(&chunk);
        }
        job.state
            .lock()
            .expect("runtime install progress")
            .downloaded_bytes = offset + resume + received;
    }
    if !npm && received != remaining {
        return Err(download_failed(
            archive,
            response.url(),
            format_args!("transfer ended after {received} of {remaining} bytes"),
        ));
    }
    if received == 0 {
        return Err(download_failed(
            archive,
            response.url(),
            "empty response body",
        ));
    }
    Ok((
        resume + received,
        digest.finalize().into(),
        integrity.map(|hash| hash.finalize().into()),
    ))
}

// Log only the host and a cause built from predicates, status codes or byte counts.
pub(super) fn download_failed(
    archive: &str,
    url: &url::Url,
    cause: impl std::fmt::Display,
) -> Failure {
    let host = url.host_str().unwrap_or("unknown");
    tracing::warn!(archive, host, cause = %cause, "managed package download failed");
    Failure::Download
}

pub(super) fn request_failure(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "request timed out"
    } else if error.is_connect() {
        "connection failed"
    } else if error.is_redirect() {
        "redirect refused"
    } else {
        "request failed"
    }
}

pub(super) fn download_status(archive: &str, response: &reqwest::Response) -> Failure {
    let status = response.status().as_u16();
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        download_failed(
            archive,
            response.url(),
            format_args!("HTTP {status} (redirect refused)"),
        )
    } else {
        download_failed(archive, response.url(), format_args!("HTTP {status}"))
    }
}

pub(super) fn download_interrupted(
    archive: &str,
    url: &url::Url,
    received: u64,
    expected: Option<u64>,
    error: &reqwest::Error,
) -> Failure {
    let cause = if error.is_timeout() {
        "transfer timed out"
    } else {
        "transfer broke off"
    };
    if let Some(expected) = expected {
        download_failed(
            archive,
            url,
            format_args!("{cause} after {received} of {expected} bytes"),
        )
    } else {
        download_failed(archive, url, format_args!("{cause} after {received} bytes"))
    }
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

pub(crate) struct CancellableReader<'a>(File, &'a InstallJob);

impl InstallJob {
    pub(crate) fn cancellable(&self, file: File) -> CancellableReader<'_> {
        CancellableReader(file, self)
    }
}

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
