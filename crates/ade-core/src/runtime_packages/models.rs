//! Private storage for reviewed, multi-file model profiles.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use ade_platform::open_regular_nofollow;
use tokio::runtime::Handle;

use super::{
    Failure, InstallJob, InstallPhase, Slot, Store, available_space, relative, remove_dir,
    valid_identifier,
};

const SLOT: &str = "llama-weights";
const DISK_MARGIN: u64 = 128 * 1024 * 1024;

pub(crate) struct ModelFile {
    pub name: String,
    pub url: url::Url,
    pub bytes: u64,
    pub sha256: [u8; 32],
}

pub(crate) struct ModelPin {
    pub id: String,
    pub files: Vec<ModelFile>,
}

impl ModelPin {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }
}

impl Store {
    pub(crate) fn model_disk_available(&self) -> Option<u64> {
        let directory = self.directory(SLOT).ok()?;
        for path in directory.ancestors() {
            if path.try_exists().ok()? {
                return available_space(self.disk.as_ref(), path).ok();
            }
        }
        None
    }

    pub(crate) fn installed_model(&self, pin: &ModelPin) -> Option<PathBuf> {
        let dir = self.directory(SLOT).ok()?.join(&pin.id);
        complete(&dir, pin).then_some(dir)
    }

    pub(crate) fn install_model(
        &self,
        handle: &Handle,
        pin: &'static ModelPin,
    ) -> Result<InstallJob, Failure> {
        let mut names = HashSet::new();
        if !valid_identifier(&pin.id)
            || pin.files.is_empty()
            || pin.files.iter().any(|file| {
                let name = Path::new(&file.name);
                !relative(name)
                    || name.components().count() != 1
                    || file.bytes == 0
                    || !names.insert(name)
            })
        {
            return Err(Failure::InvalidPin);
        }
        let slot = self.lock(SLOT)?;
        let job = InstallJob::new(pin.bytes());
        let worker = job.clone();
        let runtime = handle.clone();
        handle.spawn_blocking(move || {
            // PROBE ADE-614: longer than the pause between two looks of a test.
            #[cfg(feature = "test-loopback")]
            std::thread::sleep(std::time::Duration::from_millis(300));
            let stage = slot.path.join("stage");
            let result = remove_dir(&stage).map_err(Failure::from).and_then(|()| {
                let result = install(&runtime, &slot, &stage, pin, &worker);
                let _ = remove_dir(&stage);
                result
            });
            drop(slot);
            worker.finish(result);
        });
        Ok(job)
    }
}

fn complete(dir: &Path, pin: &ModelPin) -> bool {
    let Ok(metadata) = fs::symlink_metadata(dir) else {
        return false;
    };
    metadata.is_dir()
        && pin.files.iter().all(|file| {
            open_regular_nofollow(&dir.join(&file.name))
                .and_then(|file| file.metadata())
                .is_ok_and(|metadata| metadata.len() == file.bytes)
        })
}

fn install(
    runtime: &Handle,
    slot: &Slot,
    stage: &Path,
    pin: &ModelPin,
    job: &InstallJob,
) -> Result<(), Failure> {
    let destination = slot.path.join(&pin.id);
    if complete(&destination, pin) {
        job.phase(InstallPhase::Publishing)?;
        return Ok(());
    }
    // An incomplete directory may remain after external changes. A successful
    // retry replaces it only once all of the pinned files are ready.
    let required = pin.bytes().saturating_add(DISK_MARGIN);
    slot.require_space(required)?;
    slot.ensure_private_dir(stage)?;
    let mut offset = 0;
    for source in &pin.files {
        job.phase(InstallPhase::Downloading)?;
        let mut file = slot.create_private_file(&stage.join(&source.name))?;
        runtime.block_on(job.download_model(source, offset, &mut file))?;
        file.sync_all()?;
        offset += source.bytes;
    }
    slot.sync_dir(stage)?;
    job.phase(InstallPhase::Publishing)?;
    match fs::symlink_metadata(&destination) {
        Ok(meta) if meta.is_dir() => remove_dir(&destination)?,
        Ok(_) => fs::remove_file(&destination)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::rename(stage, &destination)?;
    let _ = slot.sync_dir(&slot.path);
    Ok(())
}
