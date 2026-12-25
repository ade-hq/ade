//! Installs the pinned files into the vLLM slot as a staged build (local-models.md, vLLM ROCm
//! qualification package). The tree is the one `scripts/ci/vllm/package.py install` assembles; core
//! unpacks the files itself, resolves no dependency and runs nothing.
//!
//! Each download is kept in the slot until the build is published, so a second try after a break,
//! a cancel or the end of core takes what is there and continues a file that was cut off.

use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};

use ade_platform::open_regular_nofollow;
use reqwest::{StatusCode, header};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;
use uuid::Uuid;

use super::{
    ENTRYPOINT, STAGING_MARGIN_BYTES, VERSION,
    files::{File, FileList, Selection},
    serving::RUNTIME,
};
use crate::{
    homes::provision::archive::{Links, Rule, extract_tgz_stream, extract_zip},
    runtime_packages::{
        Failure, INVENTORY, InstallJob, InstallPhase, Inventory, Package, Slot, Store,
        install::{
            CancellableReader, Transport, download_transport, executable, invalid_archive,
            prune_packages, sync_tree,
        },
        remove_dir, remove_file,
    },
};

#[cfg(test)]
mod tests;

const DOWNLOADS: &str = "downloads";
const SITE: &str = "python/lib/python3.12/site-packages";
const LAUNCHER: &str = include_str!("../../../../../scripts/ci/vllm/launch.sh");

/// Installs the files of cards with `chips` (see [`FileList::for_chips`]) as the slot's staged
/// build. The Tokio runtime of `handle` must stay driven until the job finishes.
pub fn install(
    store: &Store,
    handle: &Handle,
    list: &FileList,
    chips: &[String],
) -> Result<InstallJob, Failure> {
    let selection = list.for_chips(chips).ok_or(Failure::Unqualified)?;
    if selection
        .files()
        .any(|file| download_transport(&file.url).is_none())
    {
        return Err(Failure::InvalidPin);
    }
    let slot = store.lock(RUNTIME)?;
    let job = InstallJob::new(selection.download_bytes());
    let worker = job.clone();
    let runtime = handle.clone();
    handle.spawn_blocking(move || {
        let result = run(&runtime, &slot, &selection, &worker);
        drop(slot);
        worker.finish(result);
    });
    Ok(job)
}

fn run(
    runtime: &Handle,
    slot: &Slot,
    selection: &Selection,
    job: &InstallJob,
) -> Result<(), Failure> {
    let inventory = slot.inventory()?;
    let packages = slot.path.join("packages");
    slot.ensure_private_dir(&packages)?;
    slot.sync_dir(&slot.path)?;
    prune_packages(&packages, &inventory)?;
    // A core that ended during an install left its half-unpacked tree here.
    let stage = slot.path.join("stage");
    remove_dir(&stage)?;
    let downloads = slot.path.join(DOWNLOADS);
    slot.ensure_private_dir(&downloads)?;
    forget_others(&downloads, selection)?;
    let missing: u64 = selection
        .files()
        .map(|file| file.bytes - kept(&downloads, file))
        .sum();
    slot.require_space(missing.saturating_add(selection.installed_bytes()))?;

    job.phase(InstallPhase::Downloading)?;
    runtime.block_on(async {
        tokio::select! {
            biased;
            () = job.cancel.notified() => Err(Failure::Cancelled),
            result = fetch_all(slot, &downloads, selection, job) => result,
        }
    })?;

    let package = Package {
        version: VERSION.into(),
        sha256: selection.digest(),
        download_bytes: selection.download_bytes(),
        executable: ENTRYPOINT.into(),
        directory: Uuid::now_v7(),
    };
    let result = slot.ensure_private_dir(&stage).and_then(|()| {
        let unpacked = stage.join("unpacked");
        unpack(
            slot,
            &downloads,
            &unpacked,
            &stage.join("wheel"),
            selection,
            job,
        )?;
        publish(slot, &packages, &unpacked, package, inventory, job)
    });
    let _ = remove_dir(&stage);
    let _ = remove_dir(&downloads);
    result?;
    // The build is published; the downloads are only disk now.
    let _ = remove_dir(&downloads);
    Ok(())
}

/// Removes what another list left in the downloads.
fn forget_others(downloads: &Path, selection: &Selection) -> Result<(), Failure> {
    for entry in fs::read_dir(downloads)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let name = name.strip_suffix(".part").unwrap_or(&name);
        if !selection.files().any(|file| file.name == name) {
            remove_file(&entry.path())?;
        }
    }
    Ok(())
}

/// The bytes of `file` that an earlier try left, so that the space check does not ask for them.
fn kept(downloads: &Path, file: &File) -> u64 {
    [file.name.clone(), format!("{}.part", file.name)]
        .iter()
        .find_map(|name| fs::symlink_metadata(downloads.join(name)).ok())
        .map_or(0, |metadata| metadata.len().min(file.bytes))
}

async fn fetch_all(
    slot: &Slot,
    downloads: &Path,
    selection: &Selection,
    job: &InstallJob,
) -> Result<(), Failure> {
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let https_only = selection
        .files()
        .all(|file| matches!(download_transport(&file.url), Some(Transport::Https)));
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .https_only(https_only)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let secure = matches!(download_transport(attempt.url()), Some(Transport::Https));
            if attempt.previous().len() >= 5 || !secure {
                attempt.error("runtime package redirect refused")
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        // A file may take hours on a slow line; a line that says nothing does not.
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| Failure::Download)?;
    let mut before = 0;
    for file in selection.files() {
        fetch(slot, &client, downloads, file, before, job).await?;
        before += file.bytes;
    }
    Ok(())
}

/// Leaves `file` whole in the downloads. `before` is what the progress counts before it.
async fn fetch(
    slot: &Slot,
    client: &reqwest::Client,
    downloads: &Path,
    file: &File,
    before: u64,
    job: &InstallJob,
) -> Result<(), Failure> {
    let whole = downloads.join(&file.name);
    let (digest, length) = hash_kept(&whole, job)?;
    if length == file.bytes && digest.finalize()[..] == file.sha256 {
        received(job, before + length);
        return Ok(());
    }
    remove_file(&whole)?;

    let part = downloads.join(format!("{}.part", file.name));
    let (mut digest, mut length) = hash_kept(&part, job)?;
    if length > file.bytes {
        remove_file(&part)?;
        (digest, length) = (Sha256::new(), 0);
    }
    received(job, before + length);
    if length < file.bytes {
        let mut request = client.get(file.url.clone());
        if length > 0 {
            request = request.header(header::RANGE, format!("bytes={length}-"));
        }
        let mut response = request.send().await.map_err(|_| Failure::Download)?;
        let continues = length > 0
            && response.status() == StatusCode::PARTIAL_CONTENT
            && response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|range| range.to_str().ok())
                .is_some_and(|range| range.starts_with(&format!("bytes {length}-")));
        if !continues {
            if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
                remove_file(&part)?;
            }
            if response.status() != StatusCode::OK {
                return Err(Failure::Download);
            }
            // An origin that sends the whole file again replaces what was there.
            remove_file(&part)?;
            slot.create_private_file(&part)?;
            (digest, length) = (Sha256::new(), 0);
        }
        let mut output = OpenOptions::new().append(true).open(&part)?;
        while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Download)? {
            length += chunk.len() as u64;
            if length > file.bytes {
                return Err(Failure::Download);
            }
            output.write_all(&chunk)?;
            digest.update(&chunk);
            received(job, before + length);
        }
    }
    if length < file.bytes {
        return Err(Failure::Download);
    }
    if digest.finalize()[..] != file.sha256 {
        remove_file(&part)?;
        return Err(Failure::DigestMismatch);
    }
    slot.paths
        .sync_file(&open_regular_nofollow(&part)?)
        .map_err(|_| Failure::Storage)?;
    fs::rename(&part, &whole)?;
    Ok(())
}

/// The hash and length of what is at `path`; nothing there is zero bytes.
fn hash_kept(path: &Path, job: &InstallJob) -> Result<(Sha256, u64), Failure> {
    let mut digest = Sha256::new();
    let mut length = 0;
    let mut file = match open_regular_nofollow(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((digest, length)),
        Err(error) => return Err(error.into()),
    };
    let mut block = vec![0; 1 << 20];
    loop {
        // Refuses once a cancel has come.
        job.phase(InstallPhase::Downloading)?;
        let read = file.read(&mut block)?;
        if read == 0 {
            return Ok((digest, length));
        }
        digest.update(&block[..read]);
        length += read as u64;
    }
}

fn received(job: &InstallJob, bytes: u64) {
    job.state
        .lock()
        .expect("runtime install progress")
        .downloaded_bytes = bytes;
}

fn unpack(
    slot: &Slot,
    downloads: &Path,
    unpacked: &Path,
    scratch: &Path,
    selection: &Selection,
    job: &InstallJob,
) -> Result<(), Failure> {
    job.phase(InstallPhase::Extracting)?;
    slot.ensure_private_dir(unpacked)?;
    let open = |file: &File| {
        fs::File::open(downloads.join(&file.name)).map(|opened| CancellableReader(opened, job))
    };
    let rule = |links, limit| Rule {
        strip_first: false,
        only: None,
        links,
        file_limit: limit,
        total_limit: limit,
        stream_limit: limit,
    };
    // A tar stream holds headers and padding beside the files.
    let limit = selection
        .python
        .installed_bytes
        .saturating_add(STAGING_MARGIN_BYTES);
    extract_tgz_stream(
        open(&selection.python)?,
        unpacked,
        &rule(Links::WithinArchive, limit),
    )
    .map_err(|error| invalid_archive("runtime", error.0))?;
    let site = unpacked.join(SITE);
    fs::create_dir_all(&site)?;
    for wheel in &selection.wheels {
        job.phase(InstallPhase::Extracting)?;
        remove_dir(scratch)?;
        slot.ensure_private_dir(scratch)?;
        extract_zip(
            open(wheel)?,
            scratch,
            &rule(Links::Refuse, wheel.installed_bytes),
        )
        .map_err(|error| invalid_archive("runtime", error.0))?;
        place(scratch, &site)?;
    }
    let launcher = unpacked.join(ENTRYPOINT);
    fs::create_dir_all(launcher.parent().expect("the entrypoint is in a folder"))?;
    slot.create_private_file(&launcher)?
        .write_all(LAUNCHER.as_bytes())?;
    ade_platform::restrict_to_owner(&launcher)?;
    Ok(())
}

/// Puts an unpacked wheel where `pip install --target` and then package.py leave it: the programs
/// that pip writes into `bin` are not kept, since the launcher runs Python modules.
fn place(wheel: &Path, site: &Path) -> Result<(), Failure> {
    for entry in fs::read_dir(wheel)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().ends_with(".data") {
            merge(&entry.path(), &site.join(entry.file_name()))?;
            continue;
        }
        for category in fs::read_dir(entry.path())? {
            let category = category?;
            let skipped = match category.file_name().to_str() {
                Some("purelib" | "platlib") => None,
                Some("data") => Some("bin"),
                Some("scripts") => continue,
                _ => {
                    return Err(invalid_archive(
                        "runtime",
                        "a wheel holds a data folder that ADE does not install",
                    ));
                }
            };
            for child in fs::read_dir(category.path())? {
                let child = child?;
                if skipped.is_none_or(|name| child.file_name() != *name) {
                    merge(&child.path(), &site.join(child.file_name()))?;
                }
            }
        }
    }
    Ok(())
}

/// Moves `from` to `to`, where many wheels share folders. A file that two of them hold has to be
/// the same in both, as the empty `__init__.py` of the device wheels is.
fn merge(from: &Path, to: &Path) -> Result<(), Failure> {
    let there = match fs::symlink_metadata(to) {
        Ok(there) => there,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(fs::rename(from, to)?);
        }
        Err(error) => return Err(error.into()),
    };
    let new = fs::symlink_metadata(from)?;
    if there.is_dir() && new.is_dir() {
        for child in fs::read_dir(from)? {
            let child = child?;
            merge(&child.path(), &to.join(child.file_name()))?;
        }
        return Ok(());
    }
    if there.is_file()
        && new.is_file()
        && there.len() == new.len()
        && fs::read(from)? == fs::read(to)?
    {
        return Ok(());
    }
    Err(invalid_archive(
        "runtime",
        "two wheels hold different files of one name",
    ))
}

fn publish(
    slot: &Slot,
    packages: &Path,
    unpacked: &Path,
    package: Package,
    mut inventory: Inventory,
    job: &InstallJob,
) -> Result<(), Failure> {
    executable(unpacked, &package.executable).map_err(|_| {
        invalid_archive(
            "runtime",
            "the package entrypoint is missing or not executable",
        )
    })?;
    sync_tree(unpacked, slot, job)?;
    let destination = slot.package_dir(&package);
    job.phase(InstallPhase::Publishing)?;
    fs::rename(unpacked, &destination)?;
    inventory.staged = Some(package);
    let result = slot
        .sync_dir(packages)
        .and_then(|()| slot.save(INVENTORY, &inventory));
    if result.is_err() {
        let _ = remove_dir(&destination);
    }
    result
}
