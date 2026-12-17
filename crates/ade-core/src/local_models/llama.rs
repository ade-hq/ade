//! Owned llama.cpp runtime. The wire accepts catalogue names and lifecycle commands.

use std::{
    ffi::OsString,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use ade_platform::{Environment, HostOs, Platform, host_os};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use crate::{
    runtime_packages::{
        Failure, InstallJob, InstallProgress, ModelFile, ModelPin, PackagePin, ProcessState,
        StartPackage, Store, Supervisor,
    },
    wire::{
        common::{Error, ErrorCode},
        local_models::{LlamaCommand, ReviewedModel},
    },
};

use super::{
    busy, invalid,
    managed::{LLAMA_SLOT, ManagedView, Transition, llama_pin},
    reviewed,
};

const CONTEXT_TOKENS: u32 = 4096;
const PROBE_LIMIT: usize = 128 * 1024;
const BACKOFF: Duration = Duration::from_millis(100);
const MODEL_READY_BOUND: Duration = Duration::from_secs(5 * 60);

static PROFILES: LazyLock<Vec<Profile>> = LazyLock::new(|| {
    reviewed::CATALOGUE
        .models
        .iter()
        .filter(|entry| entry.engine.as_deref() == Some("llama.cpp"))
        .filter_map(Profile::new)
        .collect()
});

struct Profile {
    name: String,
    pin: ModelPin,
    model: String,
    projector: Option<String>,
    context_tokens: u32,
}

impl Profile {
    fn new(entry: &ReviewedModel) -> Option<Self> {
        let mut files = Vec::new();
        for package in entry.packages.iter().filter(|package| !package.optional) {
            for file in &package.files {
                if !file.path.ends_with(".gguf") || file.path.contains('/') {
                    return None;
                }
                let mut url =
                    url::Url::parse("https://huggingface.co").expect("Hugging Face origin");
                url.path_segments_mut()
                    .expect("hierarchical Hugging Face URL")
                    .extend(package.source.repository.split('/'))
                    .push("resolve")
                    .push(&package.source.revision)
                    .push(&file.path);
                files.push(ModelFile {
                    name: file.path.clone(),
                    url,
                    bytes: file.bytes,
                    sha256: hex::decode(&file.sha256)
                        .expect("reviewed model digest")
                        .try_into()
                        .expect("SHA-256 length"),
                });
            }
        }
        // llama.cpp locates the remaining shards from the first file's name.
        let model = files
            .iter()
            .filter(|file| !file.name.starts_with("mmproj-"))
            .map(|file| &file.name)
            .min()?
            .clone();
        let projector = files
            .iter()
            .find(|file| file.name.starts_with("mmproj-"))
            .map(|file| file.name.clone());
        let mut identity = Sha256::new();
        for file in &files {
            identity.update(file.url.as_str().as_bytes());
            identity.update(file.bytes.to_le_bytes());
            identity.update(file.sha256);
        }
        Some(Self {
            name: entry.name.clone(),
            pin: ModelPin {
                id: hex::encode(identity.finalize()),
                files,
            },
            model,
            projector,
            context_tokens: entry.context_tokens.min(CONTEXT_TOKENS),
        })
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct LlamaView {
    runtime: ManagedView,
    models: Vec<ModelView>,
    loaded_model: Option<String>,
    download: Option<DownloadView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    running: Option<RunningView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_available_bytes: Option<u64>,
}

#[derive(Clone, Deserialize, Serialize)]
struct RunningView {
    endpoint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpus: Option<Vec<usize>>,
}

#[derive(Deserialize, Serialize)]
struct ModelView {
    name: String,
    installed: bool,
}

#[derive(Deserialize, Serialize)]
struct DownloadView {
    name: String,
    progress: InstallProgress,
}

#[derive(Default)]
struct Activity {
    transition: Option<Transition>,
    install: Option<InstallJob>,
    download: Option<(&'static Profile, InstallJob)>,
    loaded: Option<Loaded>,
    rejected: Option<String>,
    failure: Option<Failure>,
}

pub(super) struct Llama {
    pin: PackagePin,
    profiles: &'static [Profile],
    store: Store,
    home: PathBuf,
    supervisor: Arc<Mutex<Supervisor>>,
    activity: Arc<Mutex<Activity>>,
}

impl Llama {
    pub(super) fn new(platform: &Platform) -> Option<Self> {
        llama_pin().map(|pin| Self::with_pin(platform, pin))
    }

    fn with_pin(platform: &Platform, pin: PackagePin) -> Self {
        Self {
            pin,
            profiles: &PROFILES,
            store: Store::new(platform),
            home: platform.paths.dirs().data.join("runtimes").join(LLAMA_SLOT),
            supervisor: Arc::new(Mutex::new(
                Supervisor::new(platform, LLAMA_SLOT.into())
                    .with_readiness_timeout(MODEL_READY_BOUND),
            )),
            activity: Arc::default(),
        }
    }

    pub(super) fn snapshot(&self) -> LlamaView {
        let activity = self.activity.lock().expect("llama-server activity");
        let inventory = self.store.inventory(LLAMA_SLOT);
        let failure = activity
            .failure
            .or_else(|| inventory.as_ref().err().copied());
        let inventory = inventory.unwrap_or_default();
        let can_install = [&inventory.active, &inventory.staged]
            .into_iter()
            .flatten()
            .all(|package| {
                package.version != self.pin.version || package.sha256 != self.pin.sha256
            });
        let process = if activity.transition.is_some() {
            ProcessState::Stopped
        } else {
            self.supervisor
                .lock()
                .expect("llama-server supervisor")
                .status()
        };
        let running = activity
            .loaded
            .as_ref()
            .filter(|_| matches!(process, ProcessState::Running { .. }))
            .and_then(|loaded| loaded.running.clone());
        LlamaView {
            runtime: ManagedView {
                pin_version: self.pin.version.clone(),
                download_bytes: self.pin.download_bytes,
                installed_version: inventory.active.map(|package| package.version),
                staged_version: inventory
                    .staged
                    .map(|package| package.version)
                    .filter(|version| Some(version) != activity.rejected.as_ref()),
                staged_failed: activity.rejected.is_some(),
                storage_path: None,
                can_install: can_install || activity.rejected.is_some(),
                can_rollback: inventory.previous.is_some(),
                process,
                transition: activity.transition,
                install: activity.install.as_ref().map(InstallJob::progress),
                failure,
            },
            models: self
                .profiles
                .iter()
                .map(|profile| ModelView {
                    name: profile.name.clone(),
                    installed: self.store.installed_model(&profile.pin).is_some(),
                })
                .collect(),
            loaded_model: activity
                .loaded
                .as_ref()
                .map(|loaded| loaded.profile.name.clone()),
            running,
            disk_available_bytes: self.store.model_disk_available(),
            download: activity
                .download
                .as_ref()
                .map(|(profile, job)| DownloadView {
                    name: profile.name.clone(),
                    progress: job.progress(),
                }),
        }
    }

    pub(super) fn command(
        &self,
        runtime: &Handle,
        command: &LlamaCommand,
    ) -> Result<(), Error<ErrorCode>> {
        use LlamaCommand as C;
        if matches!(command, C::CancelInstall | C::CancelDownload) {
            let activity = self.activity.lock().expect("llama-server activity");
            let job = match command {
                C::CancelInstall => activity.install.as_ref(),
                _ => activity.download.as_ref().map(|(_, job)| job),
            };
            if let Some(job) = job {
                job.cancel();
            }
            return Ok(());
        }

        let view = self.snapshot().runtime;
        let mut activity = self.activity.lock().expect("llama-server activity");
        if activity.transition.is_some()
            || activity.install.as_ref().is_some_and(InstallJob::running)
            || activity
                .download
                .as_ref()
                .is_some_and(|(_, job)| job.running())
        {
            return Err(busy());
        }
        activity.failure = None;
        if let C::Download { model } = command {
            let profile = self.profile(model)?;
            activity.download = None;
            if self.store.installed_model(&profile.pin).is_none() {
                match self.store.install_model(runtime, &profile.pin) {
                    Ok(job) => activity.download = Some((profile, job)),
                    Err(failure) => activity.failure = Some(failure),
                }
            }
            return Ok(());
        }

        if matches!(command, C::Install) {
            activity.install = None;
            if view.can_install {
                match self.store.install_linked_archive(runtime, self.pin.clone()) {
                    Ok(job) => {
                        activity.rejected = None;
                        activity.install = Some(job);
                    }
                    Err(failure) => activity.failure = Some(failure),
                }
            }
            return Ok(());
        }

        let target = match command {
            C::Start { model } => {
                let profile = self.profile(model)?;
                if matches!(view.process, ProcessState::Running { .. })
                    && activity
                        .loaded
                        .as_ref()
                        .is_some_and(|loaded| loaded.profile.name == *model)
                {
                    return Ok(());
                }
                let which = if view.installed_version.is_some() {
                    StartPackage::Active
                } else {
                    StartPackage::Staged
                };
                Some((which, profile))
            }
            C::Activate { model } => Some((StartPackage::Staged, self.profile(model)?)),
            C::Rollback { model } => Some((StartPackage::Previous, self.profile(model)?)),
            C::Stop => None,
            _ => unreachable!("handled llama-server command"),
        };

        let launch = if let Some((which, profile)) = target {
            let available = match which {
                StartPackage::Active => view.installed_version.is_some(),
                StartPackage::Staged => view.staged_version.is_some(),
                StartPackage::Previous => view.can_rollback,
            };
            let Some(weights) = self
                .store
                .installed_model(&profile.pin)
                .filter(|_| available)
            else {
                activity.failure = Some(Failure::PackageMissing);
                return Ok(());
            };
            Some((
                which,
                Loaded {
                    profile,
                    weights,
                    running: None,
                },
            ))
        } else {
            None
        };

        let staged_version = view.staged_version;
        let has_active = view.installed_version.is_some();
        let fallback = activity
            .loaded
            .clone()
            .filter(|_| matches!(view.process, ProcessState::Running { .. }));
        activity.install = None;
        activity.transition = Some(match command {
            C::Rollback { .. } => Transition::RollingBack,
            C::Stop => Transition::Stopping,
            _ => Transition::Starting,
        });
        drop(activity);
        let state = self.activity.clone();
        let supervisor = self.supervisor.clone();
        let home = self.home.clone();
        let handle = runtime.clone();
        runtime.spawn_blocking(move || {
            let mut supervisor = supervisor.lock().expect("llama-server supervisor");
            let mut loaded = fallback.clone();
            let mut rejected = None;
            let result = supervisor.stop().and_then(|()| {
                loaded = None;
                let Some((which, mut model)) = launch else {
                    return Ok(());
                };
                match handle.block_on(model.start(&mut supervisor, which, &home)) {
                    Ok(()) => {
                        loaded = Some(model);
                        Ok(())
                    }
                    Err(failure) => {
                        if has_active
                            && matches!(which, StartPackage::Staged)
                            && failure == Failure::Readiness
                        {
                            rejected = staged_version;
                        }
                        loaded = fallback.and_then(|mut previous| {
                            handle
                                .block_on(previous.start(
                                    &mut supervisor,
                                    StartPackage::Active,
                                    &home,
                                ))
                                .ok()?;
                            Some(previous)
                        });
                        Err(failure)
                    }
                }
            });
            drop(supervisor);
            let mut activity = state.lock().expect("llama-server activity");
            activity.loaded = loaded;
            if rejected.is_some() {
                activity.rejected = rejected;
            }
            activity.failure = result.err();
            activity.transition = None;
        });
        Ok(())
    }

    fn profile(&self, name: &str) -> Result<&'static Profile, Error<ErrorCode>> {
        self.profiles
            .iter()
            .find(|profile| profile.name == name)
            .ok_or_else(|| invalid("Select a reviewed GGUF model", "/args/command/model"))
    }
}

#[derive(Clone)]
struct Loaded {
    profile: &'static Profile,
    weights: PathBuf,
    running: Option<RunningView>,
}

#[derive(Deserialize)]
struct Props {
    build_info: String,
    model_alias: String,
    model_path: PathBuf,
}

impl Loaded {
    async fn start(
        &mut self,
        supervisor: &mut Supervisor,
        which: StartPackage,
        home: &Path,
    ) -> Result<(), Failure> {
        let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| Failure::Process)?;
        let model = self.weights.join(&self.profile.model);
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|_| Failure::Process)?;
        let key = hex::encode(secret);
        let mut env = Environment::new();
        env.set("HOME", home.as_os_str());
        if host_os() == HostOs::Windows {
            if let Some(root) = std::env::var_os("SystemRoot") {
                env.set("SystemRoot", root);
            }
        } else {
            env.set("PATH", "/usr/bin:/bin");
        }
        env.set("LLAMA_API_KEY", &key);
        let mut args: Vec<OsString> = [
            "--host",
            "127.0.0.1",
            "--port",
            &address.port().to_string(),
            "--alias",
            &self.profile.name,
            "--ctx-size",
            &self.profile.context_tokens.to_string(),
            "--parallel",
            "1",
            "--no-webui",
            "--model",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        args.push(model.as_os_str().into());
        if let Some(projector) = &self.profile.projector {
            args.extend([
                "--mmproj".into(),
                self.weights.join(projector).into_os_string(),
            ]);
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| Failure::Process)?;
        let origin = format!("http://{address}");
        let probe = client.get(format!("{origin}/props")).bearer_auth(&key);
        let name = &self.profile.name;
        supervisor
            .start(which, args, env, |package| async move {
                loop {
                    let request = probe.try_clone().expect("readiness request without a body");
                    if let Some(props) = probe_props(request).await {
                        let version = props.build_info.split('-').next();
                        return if version == Some(package.version.as_str())
                            && &props.model_alias == name
                            && props.model_path == model
                        {
                            Ok(())
                        } else {
                            Err(Failure::Readiness)
                        };
                    }
                    // The supervisor owns the readiness deadline and observes child exit.
                    tokio::time::sleep(BACKOFF).await;
                }
            })
            .await?;
        // b13361 replays the single-model server's last load event on this stream.
        let report = client.get(format!("{origin}/models/sse")).bearer_auth(&key);
        self.running = Some(RunningView {
            endpoint: format!("{origin}/v1"),
            gpus: reported_gpus(report).await,
        });
        Ok(())
    }
}

#[derive(Deserialize)]
struct MemoryEvent {
    data: MemoryEventData,
}

#[derive(Deserialize)]
struct MemoryEventData {
    memory: MemoryReport,
}

#[derive(Deserialize)]
struct MemoryReport {
    devices: Vec<DeviceMemory>,
}

#[derive(Deserialize)]
struct DeviceMemory {
    kind: String,
    model: u64,
    context: u64,
    compute: u64,
}

async fn reported_gpus(request: reqwest::RequestBuilder) -> Option<Vec<usize>> {
    let mut response = request.send().await.ok()?.error_for_status().ok()?;
    let mut pending = Vec::new();
    let mut received = 0;
    while let Some(chunk) = response.chunk().await.ok()? {
        received += chunk.len();
        if received > PROBE_LIMIT {
            return None;
        }
        pending.extend_from_slice(&chunk);
        let Some(end) = pending.iter().rposition(|&byte| byte == b'\n') else {
            continue;
        };
        for line in pending[..end].split(|&byte| byte == b'\n') {
            if let Some(data) = line.strip_prefix(b"data: ")
                && let Ok(event) = serde_json::from_slice::<MemoryEvent>(data)
            {
                return Some(
                    event
                        .data
                        .memory
                        .devices
                        .into_iter()
                        .filter(|memory| memory.kind == "device")
                        .enumerate()
                        .filter(|(_, memory)| {
                            memory.model > 0 || memory.context > 0 || memory.compute > 0
                        })
                        .map(|(index, _)| index + 1)
                        .collect(),
                );
            }
        }
        drop(pending.drain(..=end));
    }
    None
}

async fn probe_props(request: reqwest::RequestBuilder) -> Option<Props> {
    let mut response = request.send().await.ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > PROBE_LIMIT {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

#[cfg(test)]
mod tests;
