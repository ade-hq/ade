//! Serves one saved Strata profile from the active tuple (local-models.md "Strata serving
//! bridge"). Core owns the Control host and everything it starts.

use std::{
    ffi::OsString,
    fs,
    io::Read,
    net::SocketAddrV4,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use ade_platform::{Platform, ProcessSupervisor, open_regular_nofollow};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub use super::bridge::BridgeError;
use super::{
    CONTROL, LINUX, MACOS, RUNTIME, RunConfig, StrataPackages, WINDOWS,
    bridge::{Bridge, Control, DRAIN_SECONDS, HostState, HostStatus, module_args},
};
use crate::{
    local_models::try_model::LiveModel,
    runtime_packages::{Failure, ProcessState, StartPackage, Supervisor, remove_dir},
    wire::local_models::{EngineBackend, EngineId},
};

const HOST_MODULE: &str = "strata_control.runtime";
const RUNTIME_PREFIX: &str = "runtime-";
const READY_BOUND: Duration = Duration::from_secs(10 * 60);
const READY_POLL: Duration = Duration::from_millis(200);
const CONNECT_BOUND: Duration = Duration::from_secs(5);
/// Strata sends a comment while it reads a long prompt, so a silent stream is a lost one.
const SILENCE_BOUND: Duration = Duration::from_secs(120);
const TELEMETRY_LIMIT: usize = 2 * 1024 * 1024;
const EVENT_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuStatus {
    /// No live evidence on this OS, backend and card. Compatibility decides which actions fit.
    VerificationPending,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct GpuProfile {
    pub platform: &'static str,
    pub backend: &'static str,
    pub card: &'static str,
    /// Whether ADE has a reviewed Strata tuple for this profile.
    pub packaged: bool,
    pub status: GpuStatus,
}

/// Each status changes only together with the live evidence for that OS, backend and card.
pub const GPU_PROFILES: [GpuProfile; 4] = [
    GpuProfile {
        platform: LINUX.platform,
        backend: LINUX.backend,
        card: "RX 7900",
        packaged: true,
        status: GpuStatus::VerificationPending,
    },
    GpuProfile {
        platform: MACOS.platform,
        backend: MACOS.backend,
        card: "Apple Silicon",
        packaged: true,
        status: GpuStatus::VerificationPending,
    },
    GpuProfile {
        platform: WINDOWS.platform,
        backend: WINDOWS.backend,
        card: "RDNA 3",
        packaged: true,
        status: GpuStatus::VerificationPending,
    },
    GpuProfile {
        platform: WINDOWS.platform,
        backend: "cuda13",
        card: "NVIDIA",
        packaged: false,
        status: GpuStatus::VerificationPending,
    },
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ServingError {
    InvalidSettings,
    Runtime {
        failure: Failure,
    },
    Bridge {
        error: BridgeError,
    },
    /// The run configuration names an engine outside the active tuple.
    EngineMismatch,
    /// Nothing is serving, or another instance answers on the address.
    NotServing,
    Request,
    /// The stream failed or ended before its final event. The text so far is incomplete.
    Interrupted,
}

impl From<Failure> for ServingError {
    fn from(failure: Failure) -> Self {
        Self::Runtime { failure }
    }
}

impl From<BridgeError> for ServingError {
    fn from(error: BridgeError) -> Self {
        Self::Bridge { error }
    }
}

/// The owner's settings for one profile. The run configuration comes from the caller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServingSettings {
    pub profile: String,
    pub run_config: PathBuf,
    pub parallel: Option<u32>,
    pub max_queue: Option<u32>,
    pub queue_timeout_seconds: Option<u32>,
}

impl ServingSettings {
    /// The catalogue name is the folder of this model's run configuration.
    pub(crate) fn model_name(&self) -> Option<&str> {
        self.run_config.parent()?.file_name()?.to_str()
    }

    /// Strata's saved profile, version 1. The address is always loopback on a free port.
    pub(crate) fn saved_profile(&self) -> Result<Value, ServingError> {
        let mut name = self.profile.bytes();
        let valid_name = self.profile.len() <= 64
            && name.next().is_some_and(|first| first.is_ascii_lowercase())
            && name.all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            });
        let run_config = self
            .run_config
            .to_str()
            .filter(|_| {
                self.run_config.is_absolute() && open_regular_nofollow(&self.run_config).is_ok()
            })
            .ok_or(ServingError::InvalidSettings)?;
        let mut overrides = Map::from_iter([
            ("host".to_owned(), json!("127.0.0.1")),
            ("port".to_owned(), json!(0)),
            ("offline".to_owned(), json!(true)),
        ]);
        for (key, value, allowed) in [
            ("parallel", self.parallel, 1..=1024),
            ("max_queue", self.max_queue, 0..=4096),
            ("queue_timeout", self.queue_timeout_seconds, 1..=600),
        ] {
            let Some(value) = value else { continue };
            if !allowed.contains(&value) {
                return Err(ServingError::InvalidSettings);
            }
            overrides.insert(key.to_owned(), json!(value));
        }
        if !valid_name {
            return Err(ServingError::InvalidSettings);
        }
        Ok(json!({
            "schema_version": 1,
            "id": self.profile,
            "source_config": run_config,
            "overrides": overrides,
        }))
    }
}

/// The reviewed engine that the attested instance was launched with.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EffectiveBackend {
    pub platform: String,
    pub backend: String,
    pub variant: String,
    pub gpu: GpuStatus,
}

impl EffectiveBackend {
    fn of(config: &RunConfig) -> Self {
        Self {
            platform: config.platform.clone(),
            backend: config.backend.clone(),
            variant: config.variant.clone(),
            gpu: GPU_PROFILES
                .iter()
                .find(|profile| {
                    profile.platform == config.platform && profile.backend == config.backend
                })
                .map_or(GpuStatus::VerificationPending, |profile| profile.status),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelReadiness {
    Ready,
    /// The server answers and loads the model with the next request.
    Unloaded,
    Unknown,
}

/// What the attested instance reports now. The devices are sensor readings of the host.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Telemetry {
    pub backend: EffectiveBackend,
    pub model: String,
    pub readiness: ModelReadiness,
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Device {
    pub index: Option<u32>,
    pub name: Option<String>,
    #[serde(rename(deserialize = "mem_used"))]
    pub used_bytes: Option<f64>,
    #[serde(rename(deserialize = "mem_total"))]
    pub total_bytes: Option<f64>,
}

struct Launch {
    id: Uuid,
    settings: ServingSettings,
    bridge: Arc<Bridge>,
    backend: EffectiveBackend,
    service: Arc<Service>,
    try_available: bool,
}

/// One controller for the `strata` slot. `start`, `apply` and `stop` make blocking platform
/// calls: run them on a blocking-capable thread, as the other runtime adapters do.
pub struct StrataServing {
    packages: StrataPackages,
    processes: Arc<dyn ProcessSupervisor>,
    supervisor: Supervisor,
    launch: Option<Launch>,
}

impl StrataServing {
    pub fn new(platform: &Platform) -> Self {
        Self {
            packages: StrataPackages::new(platform),
            processes: platform.processes.clone(),
            supervisor: Supervisor::new(platform, RUNTIME.into())
                .with_readiness_timeout(READY_BOUND),
            launch: None,
        }
    }

    /// A host that ended without a stop is `Crashed`. The next `start` recovers from it.
    pub fn process(&mut self) -> ProcessState {
        self.supervisor.status()
    }

    pub(crate) fn take_staged_launch(&mut self) -> Option<Uuid> {
        self.supervisor.take_staged_launch()
    }

    /// Plan the profile, launch exactly that plan and wait for the attested instance.
    pub async fn start(&mut self, settings: &ServingSettings) -> Result<(), ServingError> {
        self.start_build(settings, StartPackage::Active).await
    }

    /// `start` of the active, staged or previous build. The supervisor makes a staged or
    /// previous build active only once its instance is attested, so a launch that fails or is
    /// dropped leaves the inventory as it was (local-models.md, Inventory).
    pub(crate) async fn start_build(
        &mut self,
        settings: &ServingSettings,
        which: StartPackage,
    ) -> Result<(), ServingError> {
        let saved_profile = settings.saved_profile()?;
        if matches!(self.process(), ProcessState::Running { .. }) {
            return Err(Failure::Busy.into());
        }
        // Stops what a crashed host left behind and releases the slot.
        self.stop()?;
        // After a core restart the recorded tree is settled before the profile changes, so a
        // refusal keeps the saved profile (local-models.md "Stop and recovery").
        self.supervisor.recover().await?;

        let inventory = self.packages.inventory()?;
        let package = match which {
            StartPackage::Active => inventory.active,
            StartPackage::Staged => inventory.staged,
            StartPackage::Previous => inventory.previous,
        }
        .ok_or(Failure::PackageMissing)?;
        let entry = self.packages.management_entrypoint(&package)?;
        let state = entry.state.clone();
        let profiles = state.join("profiles");
        let runtime = state.join(format!("{RUNTIME_PREFIX}{}", Uuid::now_v7().simple()));
        for directory in [&profiles, &runtime] {
            entry.slot.ensure_private_dir(directory)?;
        }
        entry.slot.save(
            &format!("state/profiles/{}.json", settings.profile),
            &saved_profile,
        )?;
        let mut env = entry.env.clone();
        env.set("STRATA_PROFILE_DIR", profiles.as_os_str());
        env.set("STRATA_RUNTIME_DIR", runtime.as_os_str());
        let bridge = Arc::new(Bridge::new(
            self.processes.clone(),
            Control {
                program: entry.program.clone(),
                cwd: entry.cwd.clone(),
                env: env.clone(),
            },
            settings.profile.clone(),
        ));
        // The staged tuple runs its own control program before the supervisor starts the host.
        let staged = matches!(which, StartPackage::Staged);
        if staged {
            self.supervisor.note_staged_launch(&package);
        }
        let plan = bridge.plan_start();
        if let Ok(plan) = &plan
            && plan.engine != entry.engine
        {
            return Err(ServingError::EngineMismatch);
        }
        // A refusal can concern the profile or model. After a valid plan the host still
        // has to pass preparation and recovery before its own spawn attempt counts.
        if staged && matches!(plan, Ok(_) | Err(BridgeError::Refused { .. })) {
            let _ = self.supervisor.take_staged_launch();
        }
        let plan = plan?;
        let backend = EffectiveBackend::of(&entry.config);
        let try_available = entry.config.control_version == super::CONTROL_VERSION
            && try_config(&settings.run_config, &plan.source_sha256);
        // The supervisor takes the slot next. The host rechecks the planned digests, and the
        // readiness check compares the package.
        drop(entry);

        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|_| Failure::Process)?;
        let key = hex::encode(secret);
        env.set("STRATA_API_KEY", &key);
        let mut args = module_args(HOST_MODULE);
        for (flag, value) in [
            ("--host", settings.profile.clone()),
            ("--shutdown-timeout", DRAIN_SECONDS.to_string()),
            ("--startup-wait", READY_BOUND.as_secs().to_string()),
            ("--expected-profile-revision", plan.profile_revision),
            ("--expected-source-sha256", plan.source_sha256),
        ] {
            args.extend([flag, value.as_str()].map(OsString::from));
        }
        let mut service = None;
        let attested = &mut service;
        let status = bridge.clone();
        self.supervisor
            .start_in(
                Some(Path::new(CONTROL)),
                which,
                args,
                env,
                move |started| async move {
                    if started != package {
                        return Err(Failure::Readiness);
                    }
                    *attested = Some(attested_service(status, key).await?);
                    Ok(())
                },
            )
            .await?;
        self.launch = Some(Launch {
            id: Uuid::now_v7(),
            settings: settings.clone(),
            bridge,
            backend,
            service: Arc::new(service.expect("attested Strata service")),
            try_available,
        });
        remove_older_runtimes(&state, &runtime);
        Ok(())
    }

    /// Replace the settings. When the new ones do not start, the previous ones are written back
    /// and started, and the first failure is returned. `process` tells what runs afterwards.
    pub async fn apply(&mut self, settings: &ServingSettings) -> Result<(), ServingError> {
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

    /// Drain through Strata, then prove that the owned process tree is gone.
    pub fn stop(&mut self) -> Result<(), ServingError> {
        let running = matches!(self.process(), ProcessState::Running { .. });
        if let Some(launch) = self.launch.take()
            && running
        {
            // A host that does not answer is stopped with its tree below.
            let _ = launch.bridge.stop();
        }
        Ok(self.supervisor.stop()?)
    }

    /// The settings of the attested launch, only while its host is alive and owned.
    pub(crate) fn settings(&self) -> Option<&ServingSettings> {
        self.live_launch().ok().map(|launch| &launch.settings)
    }

    /// The attested launch, only while its host is alive and owned. A crashed host can leave its
    /// server answering, and core sends that server nothing (local-models.md "Streamed answers").
    fn live_launch(&self) -> Result<&Launch, ServingError> {
        self.launch
            .as_ref()
            .filter(|_| self.supervisor.owns_live_root())
            .ok_or(ServingError::NotServing)
    }

    pub(crate) fn try_model(&self) -> Option<LiveModel> {
        let launch = self.live_launch().ok()?;
        if !launch.try_available {
            return None;
        }
        let backend = match launch.backend.backend.as_str() {
            "hip" => EngineBackend::Hip,
            "metal" => EngineBackend::Metal,
            _ => return None,
        };
        Some(LiveModel {
            launch: launch.id,
            engine: EngineId::Strata,
            backend: Some(backend),
            model: launch.settings.model_name()?.to_owned(),
            origin: launch.service.origin.clone(),
            key: launch.service.key.clone(),
            strata: Some(launch.service.clone()),
        })
    }

    pub async fn telemetry(&self) -> Result<Telemetry, ServingError> {
        let launch = self.live_launch()?;
        let reply = launch.service.telemetry().await?;
        Ok(Telemetry {
            backend: launch.backend.clone(),
            model: reply.model.id,
            readiness: match reply.model.loaded {
                Some(true) => ModelReadiness::Ready,
                Some(false) => ModelReadiness::Unloaded,
                None => ModelReadiness::Unknown,
            },
            devices: reply.devices,
        })
    }

    /// Stream one answer. `on_text` receives each piece as it arrives.
    pub async fn answer(
        &self,
        prompt: &str,
        max_tokens: u32,
        mut on_text: impl FnMut(&str),
    ) -> Result<(), ServingError> {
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
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ServingError::Interrupted)?
        {
            if events.read(&chunk, &mut on_text)? {
                return Ok(());
            }
        }
        Err(ServingError::Interrupted)
    }
}

/// The server of one attested instance. The key stays in core and the host's environment.
pub(crate) struct Service {
    client: reqwest::Client,
    origin: String,
    key: String,
    instance: String,
    model: String,
}

#[derive(Deserialize)]
struct TelemetryReply {
    instance: InstanceReply,
    model: ModelReply,
    #[serde(default)]
    devices: Vec<Device>,
}

#[derive(Deserialize)]
struct InstanceReply {
    id: String,
}

#[derive(Deserialize)]
struct ModelReply {
    id: String,
    loaded: Option<bool>,
}

impl Service {
    pub(crate) fn model_id(&self) -> &str {
        &self.model
    }

    pub(crate) async fn model_ready(&self) -> bool {
        self.telemetry()
            .await
            .is_ok_and(|reply| reply.model.loaded == Some(true) && reply.model.id == self.model)
    }

    async fn attest(status: HostStatus, key: String) -> Option<Self> {
        if !status.api_identity_verified || !status.launch_attested {
            return None;
        }
        let origin = status.api_url?;
        let address: SocketAddrV4 = origin.strip_prefix("http://")?.parse().ok()?;
        if !address.ip().is_loopback() {
            return None;
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_BOUND)
            .read_timeout(SILENCE_BOUND)
            .build()
            .ok()?;
        let mut service = Self {
            client,
            origin,
            key,
            instance: status.instance_id?,
            model: String::new(),
        };
        service.model = service.telemetry().await.ok()?.model.id;
        Some(service)
    }

    async fn telemetry(&self) -> Result<TelemetryReply, ServingError> {
        let mut response = self
            .client
            .get(format!("{}/v1/telemetry", self.origin))
            .bearer_auth(&self.key)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| ServingError::Request)?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ServingError::Request)? {
            if body.len() + chunk.len() > TELEMETRY_LIMIT {
                return Err(ServingError::Request);
            }
            body.extend_from_slice(&chunk);
        }
        let reply: TelemetryReply =
            serde_json::from_slice(&body).map_err(|_| ServingError::Request)?;
        if reply.instance.id != self.instance {
            return Err(ServingError::NotServing);
        }
        Ok(reply)
    }
}

/// The Control host attests the source used at launch. The optional API monitor keeps text.
fn try_config(path: &Path, source_sha256: &str) -> bool {
    const SOURCE_LIMIT: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    let Ok(file) = open_regular_nofollow(path) else {
        return false;
    };
    if file.take(SOURCE_LIMIT + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > SOURCE_LIMIT
        || hex::encode(Sha256::digest(&bytes)) != source_sha256
    {
        return false;
    }
    serde_json::from_slice::<Map<String, Value>>(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
    )
    .is_ok_and(|config| config.get("api_monitor").and_then(Value::as_bool) != Some(true))
}

/// The supervisor owns the deadline and observes the exit of the host.
async fn attested_service(bridge: Arc<Bridge>, key: String) -> Result<Service, Failure> {
    loop {
        let query = bridge.clone();
        let status = tokio::task::spawn_blocking(move || query.status())
            .await
            .map_err(|_| Failure::Process)?;
        match status {
            Ok(status) if status.state == HostState::Ready => {
                return Service::attest(status, key).await.ok_or(Failure::Readiness);
            }
            Ok(status) if status.state == HostState::Failed => return Err(Failure::Readiness),
            // The host reports `stopped`, or refuses, until it has published its own state.
            _ => tokio::time::sleep(READY_POLL).await,
        }
    }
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

#[derive(Deserialize)]
struct ChatEvent {
    #[serde(default)]
    choices: Vec<ChatChoice>,
    error: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct ChatChoice {
    #[serde(default)]
    delta: ChatDelta,
}

#[derive(Default, Deserialize)]
struct ChatDelta {
    content: Option<String>,
}

/// Server-sent events of one answer. A chunk can end anywhere, inside a character included.
#[derive(Default)]
struct AnswerEvents {
    line: Vec<u8>,
    data: Vec<u8>,
}

impl AnswerEvents {
    /// True once the final `[DONE]` event has arrived.
    fn read(&mut self, chunk: &[u8], on_text: &mut impl FnMut(&str)) -> Result<bool, ServingError> {
        for &byte in chunk {
            if byte != b'\n' {
                self.line.push(byte);
                if self.line.len() + self.data.len() > EVENT_LIMIT {
                    return Err(ServingError::Interrupted);
                }
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let line = line.strip_suffix(b"\r").unwrap_or(&line);
            if !line.is_empty() {
                // Comments keep the connection alive. The other fields carry nothing here.
                if let Some(data) = line.strip_prefix(b"data:") {
                    if !self.data.is_empty() {
                        self.data.push(b'\n');
                    }
                    self.data
                        .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                }
                continue;
            }
            let data = std::mem::take(&mut self.data);
            if data.is_empty() {
                continue;
            }
            if data == b"[DONE]" {
                return Ok(true);
            }
            let event: ChatEvent =
                serde_json::from_slice(&data).map_err(|_| ServingError::Interrupted)?;
            if event.error.is_some() {
                return Err(ServingError::Interrupted);
            }
            for choice in event.choices {
                if let Some(text) = choice.delta.content.filter(|text| !text.is_empty()) {
                    on_text(&text);
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
