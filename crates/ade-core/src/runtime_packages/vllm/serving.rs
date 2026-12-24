//! Serves one saved vLLM profile from the `vllm` slot of the package store (local-engines.md 5.1,
//! card 20-B). Core owns the server and every process it starts; the arguments, the variables and
//! the readiness check come from the launch profile of 20-A.

use std::{
    fs,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    time::Duration,
};

use ade_platform::{Environment, HostOs, Platform, host_os};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::{
    launch::{LaunchProfile, MODELS_LIMIT, ToolParser, readiness},
    output::{Answer, AnswerBuilder},
    placement::{CheckedPlacement, DeviceMask},
};
use crate::runtime_packages::{
    Failure, ProcessState, StartPackage, Store, Supervisor, read_state, remove_dir,
    serving::{
        AnswerDelta, AnswerEvents, EffectiveBackend, GpuStatus, ModelReadiness, SILENCE_BOUND,
        ServingError, Telemetry,
    },
};
use crate::wire::local_models::{EngineBackend, Placement};

/// The slot of the vLLM package in the package store.
pub const RUNTIME: &str = "vllm";
/// The saved profile, owner-only, in the slot (local-engines.md 5.1).
const PROFILE: &str = "profile.json";
const PROFILE_SCHEMA: u32 = 1;
const STATE: &str = "state";
const RUNTIME_PREFIX: &str = "runtime-";
/// vLLM loads the whole model before it answers.
const READY_BOUND: Duration = Duration::from_secs(10 * 60);
const READY_POLL: Duration = Duration::from_millis(200);
const CONNECT_BOUND: Duration = Duration::from_secs(5);
/// One `/v1/models` request of the readiness check or of telemetry.
const MODELS_BOUND: Duration = Duration::from_secs(5);
/// The longest catalogue name the server is asked to serve.
const MODEL_NAME_LIMIT: usize = 128;

/// The owner's settings for one launch. The caller checks the requested placement against the
/// host's cards and the model first (local-engines.md 2.3) and passes the result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VllmSettings {
    /// The catalogue name, which the server serves and `/v1/models` reports back.
    pub model: String,
    /// The folder of the verified weights and configuration.
    pub model_directory: PathBuf,
    /// The backend of the row the placement asks to run on.
    pub backend: EngineBackend,
    pub requested: Placement,
    pub placement: CheckedPlacement,
    pub tool_parser: Option<ToolParser>,
}

/// What `profile.json` holds: the start without a request uses it (local-engines.md 4).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedProfile {
    pub schema_version: u32,
    pub model: String,
    pub model_directory: PathBuf,
    pub placement: Placement,
}

impl VllmSettings {
    /// Errors: `InvalidSettings` for an empty or overlong name, a name with control characters,
    /// or a model folder that is not an absolute path to a folder.
    fn saved_profile(&self) -> Result<SavedProfile, ServingError> {
        let valid_name = !self.model.is_empty()
            && self.model.len() <= MODEL_NAME_LIMIT
            && !self.model.chars().any(char::is_control);
        if !valid_name || !self.model_directory.is_absolute() || !self.model_directory.is_dir() {
            return Err(ServingError::InvalidSettings);
        }
        Ok(SavedProfile {
            schema_version: PROFILE_SCHEMA,
            model: self.model.clone(),
            model_directory: self.model_directory.clone(),
            placement: self.requested.clone(),
        })
    }

    /// `cpu` on the CPU path, the row's backend on a card launch.
    fn effective_backend(&self, version: String) -> EffectiveBackend {
        let backend = match self.placement.mask {
            DeviceMask::Cpu => EngineBackend::Cpu,
            DeviceMask::Cards(_) => self.backend,
        };
        EffectiveBackend {
            platform: host_platform(),
            backend: backend_name(backend).to_owned(),
            variant: version,
            gpu: GpuStatus::VerificationPending,
        }
    }
}

struct Launch {
    settings: VllmSettings,
    service: Service,
    backend: EffectiveBackend,
}

/// One controller for the `vllm` slot. `start`, `apply`, `rollback` and `stop` make blocking
/// platform calls: run them on a blocking-capable thread, as the other runtime adapters do.
pub struct VllmServing {
    store: Store,
    supervisor: Supervisor,
    launch: Option<Launch>,
}

impl VllmServing {
    pub fn new(platform: &Platform) -> Self {
        Self {
            store: Store::new(platform),
            supervisor: Supervisor::new(platform, RUNTIME.into())
                .with_readiness_timeout(READY_BOUND),
            launch: None,
        }
    }

    /// A server that ended without a stop is `Crashed`. The next `start` recovers from it.
    pub fn process(&mut self) -> ProcessState {
        self.supervisor.status()
    }

    /// The profile of the last start, or None before the first one.
    pub fn saved_profile(&self) -> Result<Option<SavedProfile>, ServingError> {
        Ok(read_state(&self.store.directory(RUNTIME)?.join(PROFILE))?)
    }

    /// Start the staged build when the slot has one, else the active build. When the staged
    /// build does not become ready, the active build starts again with the same settings and
    /// the staged build's failure is returned (local-engines.md 4).
    pub async fn start(&mut self, settings: &VllmSettings) -> Result<(), ServingError> {
        settings.saved_profile()?;
        if matches!(self.process(), ProcessState::Running { .. }) {
            return Err(Failure::Busy.into());
        }
        self.settle().await?;
        if self.store.inventory(RUNTIME)?.staged.is_none() {
            return self.launch(settings, StartPackage::Active).await;
        }
        self.launch_or_restore(settings, StartPackage::Staged).await
    }

    /// Stop the server and start the previous build with these settings. It becomes active only
    /// once it is ready; otherwise the active build starts again and the failure is returned.
    pub async fn rollback(&mut self, settings: &VllmSettings) -> Result<(), ServingError> {
        settings.saved_profile()?;
        self.stop()?;
        self.settle().await?;
        self.launch_or_restore(settings, StartPackage::Previous)
            .await
    }

    /// Replace the settings. When the new ones do not start, the previous ones are written back
    /// and started, and the first failure is returned. `process` tells what runs afterwards.
    pub async fn apply(&mut self, settings: &VllmSettings) -> Result<(), ServingError> {
        settings.saved_profile()?;
        let previous = self.launch.as_ref().map(|launch| launch.settings.clone());
        self.stop()?;
        let result = self.start(settings).await;
        if result.is_err()
            && let Some(previous) = previous
        {
            // The owner needs the reason for the rejected settings, not this second outcome.
            let _ = self.start(&previous).await;
        }
        result
    }

    /// vLLM drains on the terminate signal; the supervisor proves that the whole tree is gone.
    pub fn stop(&mut self) -> Result<(), ServingError> {
        self.launch = None;
        Ok(self.supervisor.stop()?)
    }

    pub async fn telemetry(&self) -> Result<Telemetry, ServingError> {
        let launch = self.live_launch()?;
        let readiness = launch.service.readiness().await?;
        Ok(Telemetry {
            backend: launch.backend.clone(),
            model: launch.settings.model.clone(),
            readiness,
            // vLLM reports no device sensors (local-engines.md 5.1).
            devices: Vec::new(),
        })
    }

    /// Stream one answer. `on_text` receives each piece of text as it arrives. Errors:
    /// `NotServing` without the live server that core owns, `Request` for a refused request or a
    /// malformed piece, `Interrupted` for a stream that fails or ends before `[DONE]`.
    pub async fn answer(
        &self,
        prompt: &str,
        max_tokens: u32,
        mut on_text: impl FnMut(&str),
    ) -> Result<Answer, ServingError> {
        let service = &self.live_launch()?.service;
        let mut response = service
            .client
            .post(format!("{}/v1/chat/completions", service.origin))
            .bearer_auth(&service.key)
            .json(&json!({
                "model": service.model,
                "messages": [{ "role": "user", "content": prompt }],
                "max_tokens": max_tokens,
                "stream": true,
            }))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| ServingError::Request)?;
        let mut events = AnswerEvents::default();
        let mut builder = AnswerBuilder::default();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ServingError::Interrupted)?
        {
            let mut failure = None;
            let done = events.read(&chunk, &mut |delta| {
                if failure.is_some() {
                    return;
                }
                if let AnswerDelta::Text(text) = &delta {
                    on_text(text);
                }
                failure = builder.push(delta).err();
            })?;
            if let Some(failure) = failure {
                return Err(failure);
            }
            if done {
                return builder.finish();
            }
        }
        // A finish reason without `[DONE]` is still an interrupted answer (local-engines.md 5).
        Err(ServingError::Interrupted)
    }

    /// Stops what a crashed server left behind, then settles what an earlier core recorded in
    /// the slot. Both come before the profile changes, so a refusal keeps the saved profile
    /// (local-engines.md 5).
    async fn settle(&mut self) -> Result<(), ServingError> {
        self.stop()?;
        Ok(self.supervisor.recover().await?)
    }

    async fn launch_or_restore(
        &mut self,
        settings: &VllmSettings,
        which: StartPackage,
    ) -> Result<(), ServingError> {
        let result = self.launch(settings, which).await;
        if result.is_err() {
            // The active build keeps serving; the caller gets the first failure.
            let _ = self.launch(settings, StartPackage::Active).await;
        }
        result
    }

    async fn launch(
        &mut self,
        settings: &VllmSettings,
        which: StartPackage,
    ) -> Result<(), ServingError> {
        let saved_profile = settings.saved_profile()?;
        let state = self.store.directory(RUNTIME)?.join(STATE);
        let runtime = state.join(format!("{RUNTIME_PREFIX}{}", Uuid::now_v7().simple()));
        {
            // The supervisor takes the slot next.
            let slot = self.store.lock(RUNTIME)?;
            slot.ensure_private_dir(&state)?;
            slot.ensure_private_dir(&runtime)?;
            slot.save(PROFILE, &saved_profile)?;
        }
        let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| Failure::Process)?;
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|_| Failure::Process)?;
        let service = Service {
            client: reqwest::Client::builder()
                .no_proxy()
                .retry(reqwest::retry::never())
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_BOUND)
                .read_timeout(SILENCE_BOUND)
                .build()
                .map_err(|_| Failure::Process)?,
            origin: format!("http://{address}"),
            key: hex::encode(secret),
            model: settings.model.clone(),
        };
        let profile = LaunchProfile {
            model_directory: &settings.model_directory,
            served_name: &settings.model,
            port: address.port(),
            placement: settings.placement.clone(),
            tool_parser: settings.tool_parser,
        };
        let env = launch_environment(&profile, &runtime, &service.key);
        let mut version = None;
        let started = &mut version;
        let probe = &service;
        self.supervisor
            .start(which, profile.arguments(), env, move |package| async move {
                loop {
                    match probe.readiness().await {
                        Ok(ModelReadiness::Ready) => break,
                        // Another server answers on the port.
                        Err(ServingError::NotServing) => return Err(Failure::Readiness),
                        // The supervisor owns the deadline and observes the exit of the server.
                        _ => tokio::time::sleep(READY_POLL).await,
                    }
                }
                *started = Some(package.version);
                Ok(())
            })
            .await?;
        let version = version.expect("the version of the ready package");
        self.launch = Some(Launch {
            backend: settings.effective_backend(version),
            settings: settings.clone(),
            service,
        });
        remove_older_runtimes(&state, &runtime);
        Ok(())
    }

    /// The launch, only while its server is alive and owned. A crashed server can leave its
    /// children answering, and core sends them nothing (local-engines.md 5).
    fn live_launch(&self) -> Result<&Launch, ServingError> {
        self.launch
            .as_ref()
            .filter(|_| self.supervisor.owns_live_root())
            .ok_or(ServingError::NotServing)
    }
}

/// The server of one launch. The key stays in core and the server's environment.
struct Service {
    client: reqwest::Client,
    origin: String,
    key: String,
    model: String,
}

impl Service {
    async fn readiness(&self) -> Result<ModelReadiness, ServingError> {
        let mut response = self
            .client
            .get(format!("{}/v1/models", self.origin))
            .bearer_auth(&self.key)
            .timeout(MODELS_BOUND)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| ServingError::Request)?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ServingError::Request)? {
            if body.len() + chunk.len() > MODELS_LIMIT {
                return Err(ServingError::Request);
            }
            body.extend_from_slice(&chunk);
        }
        readiness(&body, &self.model)
    }
}

/// Nothing is inherited apart from the search path, or `SystemRoot` on Windows. The launch's
/// own folder holds every place vLLM writes to (local-engines.md 5.1).
fn launch_environment(profile: &LaunchProfile<'_>, runtime: &Path, key: &str) -> Environment {
    let mut env = Environment::new();
    if host_os() == HostOs::Windows {
        if let Some(root) = std::env::var_os("SystemRoot") {
            env.set("SystemRoot", root);
        }
    } else {
        env.set("PATH", "/usr/bin:/bin");
    }
    // The variables that 20-A removes are never set here.
    for (name, value) in profile.environment().set {
        env.set(name, value);
    }
    for (name, folder) in [
        ("HOME", runtime.to_owned()),
        ("TMPDIR", runtime.to_owned()),
        ("VLLM_CACHE_ROOT", runtime.join("cache")),
        ("VLLM_CONFIG_ROOT", runtime.join("config")),
        ("VLLM_RPC_BASE_PATH", runtime.to_owned()),
    ] {
        env.set(name, folder.as_os_str());
    }
    env.set("VLLM_API_KEY", key);
    env
}

fn remove_older_runtimes(state: &Path, current: &Path) {
    for entry in fs::read_dir(state).into_iter().flatten().flatten() {
        let runtime = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(RUNTIME_PREFIX));
        if runtime && entry.path() != current {
            // A folder that stays is private and unused. The next launch tries again.
            let _ = remove_dir(&entry.path());
        }
    }
}

/// The host in the names of local-engines.md 2.1.
fn host_platform() -> String {
    let system = match host_os() {
        HostOs::Linux => "linux",
        HostOs::Macos => "macos",
        HostOs::Windows => "windows",
    };
    let architecture = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{system}-{architecture}")
}

fn backend_name(backend: EngineBackend) -> &'static str {
    match backend {
        EngineBackend::Cpu => "cpu",
        EngineBackend::Cuda13 => "cuda13",
        EngineBackend::Hip => "hip",
        EngineBackend::Metal => "metal",
        EngineBackend::Rocm => "rocm",
        EngineBackend::Vulkan => "vulkan",
    }
}

#[cfg(test)]
mod tests;
