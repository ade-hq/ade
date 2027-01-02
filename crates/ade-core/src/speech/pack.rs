use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{HostOs, Paths, host_os, is_link};
use tokio::runtime::Handle;

use crate::{
    homes::provision::archive::{Links, Rule, extract_tar_stream},
    runtime_packages::{Failure, InstallJob, InstallPhase, InstallProgress, ModelFile},
};

use super::helper::MODEL_FILES;

pub(super) const VOICE: &str = "supertonic-3-m1";
pub(super) const LICENCE: &str = "BigScience Open RAIL-M";
pub(super) const LICENCE_REVISION: &str = "aafc6e32416a594460b32413efc49d7fe4ce6d46";
pub(super) const LICENCE_URL: &str = "https://huggingface.co/supertone-oss-archive/supertonic-3/blob/aafc6e32416a594460b32413efc49d7fe4ce6d46/LICENSE";
const PACK: &str = "m1-int8-2026-05-11-sherpa-2.0.4";
const NOTICE_FILE: &str = "THIRD-PARTY-NOTICES.txt";
const NOTICE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/speech-runtime.txt"));
const MODEL: Asset = Asset {
    release: "tts-models",
    archive: "sherpa-onnx-supertonic-3-tts-int8-2026-05-11.tar.bz2",
    bytes: 128_774_318,
    sha256: "82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427",
};
const RUNTIME_RELEASE: &str = "v2.0.4";

#[derive(Clone, Copy)]
struct Asset {
    release: &'static str,
    archive: &'static str,
    bytes: u64,
    sha256: &'static str,
}

impl Asset {
    fn pin(self) -> ModelFile {
        ModelFile {
            name: self.archive.into(),
            url: url::Url::parse(&format!(
                "https://github.com/k2-fsa/sherpa-onnx/releases/download/{}/{}",
                self.release, self.archive
            ))
            .expect("publisher URL"),
            bytes: self.bytes,
            sha256: hex::decode(self.sha256)
                .expect("publisher digest")
                .try_into()
                .expect("SHA-256"),
        }
    }
}

fn runtime() -> Option<Asset> {
    let (archive, bytes, sha256) = match (host_os(), std::env::consts::ARCH) {
        (HostOs::Linux, "x86_64") => (
            "sherpa-onnx-v2.0.4-linux-x64-shared-lib.tar.bz2",
            10_803_890,
            "aa6c181dc00285bb56ad0c9d7dcce77e536d44e265f96cb87da29cc8761ab242",
        ),
        (HostOs::Linux, "aarch64") => (
            "sherpa-onnx-v2.0.4-linux-aarch64-shared-cpu-lib.tar.bz2",
            13_572_156,
            "1d2aa0aa974438cca101bb7cbf54995bf305ac0f6992d058f2b3fe29b5c2008c",
        ),
        (HostOs::Macos, "aarch64" | "x86_64") => (
            "sherpa-onnx-v2.0.4-osx-universal2-shared-lib.tar.bz2",
            20_618_611,
            "d8d86685fdc42ee5b335d7bf1192b17d07a40bb53171d4dd9422b121befabce5",
        ),
        (HostOs::Windows, "x86_64") => (
            "sherpa-onnx-v2.0.4-win-x64-shared-MD-Release-lib.tar.bz2",
            8_037_686,
            "02b6a651f12fbddab0264a5cacc91a99507e591e0407de3c3a136495797bb838",
        ),
        (HostOs::Windows, "aarch64") => (
            "sherpa-onnx-v2.0.4-win-arm64-shared-MD-Release-lib.tar.bz2",
            7_675_513,
            "3409100eb859c33ffb6922ccf274b312ba5b94621ffff09665776932a0dfb0a6",
        ),
        _ => return None,
    };
    Some(Asset {
        release: RUNTIME_RELEASE,
        archive,
        bytes,
        sha256,
    })
}

pub(super) struct Installed {
    pub(super) model: PathBuf,
    pub(super) library: PathBuf,
}

pub(super) struct Pack {
    paths: Arc<dyn Paths>,
    root: PathBuf,
    job: Mutex<Option<InstallJob>>,
}

impl Pack {
    pub(super) fn new(paths: Arc<dyn Paths>) -> Self {
        Self {
            root: paths.dirs().data.join("runtime").join("speech"),
            paths,
            job: Mutex::new(None),
        }
    }

    pub(super) fn bytes(&self) -> Option<u64> {
        Some(MODEL.bytes + runtime()?.bytes)
    }

    pub(super) fn ready(&self) -> Option<Installed> {
        let path = self.root.join(PACK);
        let notice = ade_platform::open_regular_nofollow(&path.join(NOTICE_FILE)).ok()?;
        if notice.metadata().ok()?.len() != NOTICE.len() as u64 {
            return None;
        }
        self.accepted_pack(&path)
    }

    fn accepted_pack(&self, path: &Path) -> Option<Installed> {
        runtime()?;
        let accepted = ade_platform::open_regular_nofollow(&path.join("licence-revision")).ok()?;
        if accepted.metadata().ok()?.len() != LICENCE_REVISION.len() as u64
            || std::io::read_to_string(accepted).ok()? != LICENCE_REVISION
        {
            return None;
        }
        inspect(path)
    }

    pub(super) fn progress(&self) -> Option<InstallProgress> {
        self.job
            .lock()
            .expect("speech install")
            .as_ref()
            .map(InstallJob::progress)
    }

    pub(super) fn download(&self, handle: &Handle, licence: &str) -> Result<(), Failure> {
        if licence != LICENCE_REVISION {
            return Err(Failure::InvalidPin);
        }
        let runtime = runtime().ok_or(Failure::Unqualified)?;
        self.download_pins(handle, [MODEL.pin(), runtime.pin()])
    }

    pub(super) fn download_pins(
        &self,
        handle: &Handle,
        pins: [ModelFile; 2],
    ) -> Result<(), Failure> {
        let mut slot = self.job.lock().expect("speech install");
        if self.ready().is_some() || slot.as_ref().is_some_and(InstallJob::running) {
            return Ok(());
        }
        let installed = self.root.join(PACK);
        if self.accepted_pack(&installed).is_some() && !installed.join(NOTICE_FILE).exists() {
            let staged_notice = installed.join(".THIRD-PARTY-NOTICES.tmp");
            let _ = fs::remove_file(&staged_notice);
            write_pack_file(self.paths.as_ref(), &staged_notice, NOTICE)?;
            fs::rename(&staged_notice, installed.join(NOTICE_FILE))?;
            return Ok(());
        }
        let job = InstallJob::new(pins.iter().map(|pin| pin.bytes).sum());
        *slot = Some(job.clone());
        let paths = self.paths.clone();
        let root = self.root.clone();
        let runtime_handle = handle.clone();
        handle.spawn_blocking(move || {
            let stage = root.join(format!(".{PACK}.partial"));
            let extract = root.join(format!(".{PACK}.extract"));
            let result = install(
                paths.as_ref(),
                &runtime_handle,
                &job,
                &root,
                &stage,
                &extract,
                pins,
            );
            if job.progress().phase == InstallPhase::Cancelling
                || !matches!(result, Err(Failure::Download | Failure::Storage))
            {
                let _ = remove_dir(&stage);
            }
            let _ = remove_dir(&extract);
            job.finish(result);
        });
        Ok(())
    }

    pub(super) fn cancel(&self) {
        if let Some(job) = self.job.lock().expect("speech install").as_ref() {
            job.cancel();
        }
    }

    pub(super) fn delete(&self) -> Result<(), Failure> {
        let mut slot = self.job.lock().expect("speech install");
        if slot.as_ref().is_some_and(InstallJob::running) {
            return Err(Failure::Busy);
        }
        // Rename the complete directory first. A cleanup failure cannot expose a partial pack.
        let active = self.root.join(PACK);
        let retired = self.root.join(format!(".{PACK}.retired"));
        remove_dir(&retired)?;
        match fs::rename(&active, &retired) {
            Ok(()) => remove_dir(&retired)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        remove_dir(&self.root.join(format!(".{PACK}.partial")))?;
        *slot = None;
        Ok(())
    }
}

fn install(
    paths: &dyn Paths,
    handle: &Handle,
    job: &InstallJob,
    root: &Path,
    stage: &Path,
    extract: &Path,
    pins: [ModelFile; 2],
) -> Result<(), Failure> {
    paths
        .ensure_private_dir(root)
        .map_err(|_| Failure::Storage)?;
    paths
        .ensure_private_dir(stage)
        .map_err(|_| Failure::Storage)?;
    remove_dir(extract)?;
    paths
        .ensure_private_dir(extract)
        .map_err(|_| Failure::Storage)?;
    let mut completed = 0;
    for (pin, name) in pins.into_iter().zip(["model", "runtime"]) {
        let mut archive = open_stage(paths, &stage.join(&pin.name))?;
        handle.block_on(job.resume_asset(&pin, &mut archive, completed))?;
        completed += pin.bytes;
        job.phase(InstallPhase::Extracting)?;
        archive.rewind()?;
        let dest = extract.join(name);
        paths
            .ensure_private_dir(&dest)
            .map_err(|_| Failure::Storage)?;
        let rule = Rule {
            strip_first: true,
            only: None,
            links: if name == "model" {
                Links::Refuse
            } else {
                Links::WithinArchive
            },
            file_limit: 384 * 1024 * 1024,
            total_limit: 640 * 1024 * 1024,
            stream_limit: 650 * 1024 * 1024,
        };
        let unpacked = extract_tar_stream(
            bzip2_rs::DecoderReader::new(job.cancellable(archive)),
            &dest,
            &rule,
        );
        job.phase(InstallPhase::Extracting)?;
        unpacked.map_err(|_| Failure::InvalidArchive)?;
    }
    inspect(extract).ok_or(Failure::InvalidArchive)?;
    write_pack_file(
        paths,
        &extract.join("licence-revision"),
        LICENCE_REVISION.as_bytes(),
    )?;
    write_pack_file(paths, &extract.join(NOTICE_FILE), NOTICE)?;
    job.phase(InstallPhase::Publishing)?;
    let destination = root.join(PACK);
    remove_dir(&destination)?;
    fs::rename(extract, destination)?;
    Ok(())
}

fn write_pack_file(paths: &dyn Paths, path: &Path, contents: &[u8]) -> Result<(), Failure> {
    let mut file = paths
        .create_private_file(path)
        .map_err(|_| Failure::Storage)?;
    file.write_all(contents)?;
    paths.sync_file(&file).map_err(|_| Failure::Storage)
}

fn inspect(path: &Path) -> Option<Installed> {
    let model = path.join("model");
    if !MODEL_FILES.iter().all(|file| {
        fs::symlink_metadata(model.join(file))
            .is_ok_and(|meta| meta.is_file() && !is_link(&meta) && meta.len() > 0)
    }) {
        return None;
    }
    let runtime = path.join("runtime");
    let name = match host_os() {
        HostOs::Windows => "sherpa-onnx-c-api.dll",
        HostOs::Macos => "libsherpa-onnx-c-api.dylib",
        HostOs::Linux => "libsherpa-onnx-c-api.so",
    };
    let library = ["lib", "bin", ""]
        .into_iter()
        .map(|directory| runtime.join(directory).join(name))
        .find(|file| {
            fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file() && !is_link(&meta))
        })?;
    Some(Installed { model, library })
}

fn open_stage(paths: &dyn Paths, path: &Path) -> Result<File, Failure> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link(&meta) => {}
        Ok(_) => return Err(Failure::Storage),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            paths
                .create_private_file(path)
                .map_err(|_| Failure::Storage)?;
        }
        Err(error) => return Err(error.into()),
    }
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    paths
        .ensure_private_file(&file)
        .map_err(|_| Failure::Storage)?;
    Ok(file)
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
