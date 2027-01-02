//! Serves one saved vLLM profile from the `vllm` slot of the package store (local-engines.md 5.1,
//! card 20-B). Core owns the server and every process it starts; the arguments, the variables and
//! the readiness check come from the launch profile of 20-A.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use ade_platform::{
    BoxFuture, CardMemory, Environment, HostOs, Paths, Platform, card_memory, host_os,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::{
    launch::{LaunchProfile, MODELS_LIMIT, ToolParser, context_tokens, readiness},
    memory::{KeptFree, MemoryShare, ModelMemory, check_total_keeping, launch_share_keeping},
    output::{Answer, AnswerBuilder},
    placement::{CheckedPlacement, DeviceMask},
};
use crate::runtime_packages::{
    Failure, ProcessState, StartPackage, Store, Supervisor, engine_address, read_state, remove_dir,
    remove_file,
    serving::{
        AnswerDelta, AnswerEvents, EffectiveBackend, GpuStatus, ModelReadiness, SILENCE_BOUND,
        ServingError, Telemetry,
    },
};
use crate::{
    local_models::try_model::LiveModel,
    wire::local_models::{EngineBackend, EngineId, Placement},
};

/// The slot of the vLLM package in the package store.
pub const RUNTIME: &str = "vllm";
/// The saved profile, owner-only, in the slot (local-engines.md 5.1).
pub(crate) const PROFILE: &str = "profile.json";
const PROFILE_SCHEMA: u32 = 1;
const STATE: &str = "state";
const RUNTIME_PREFIX: &str = "runtime-";
/// The short socket folder of a launch in the platform's runtime folder: this letter and
/// `SOCKETS_ID_BYTES` random bytes in hexadecimal (local-engines.md 5.1).
const SOCKETS_PREFIX: char = 'v';
const SOCKETS_ID_BYTES: usize = 3;
/// vLLM names each ZeroMQ socket with a uuid4 (local-engines.md 5.1).
const SOCKET_NAME_LENGTH: usize = 36;
/// The supervisor's record of the tree in the slot, cleared once the tree is proven gone.
const PROCESS_RECORD: &str = "process.json";
/// vLLM loads the whole model before it answers.
const READY_BOUND: Duration = Duration::from_secs(10 * 60);
const READY_POLL: Duration = Duration::from_millis(200);
const CONNECT_BOUND: Duration = Duration::from_secs(5);
/// One `/v1/models` request of the readiness check or of telemetry.
const MODELS_BOUND: Duration = Duration::from_secs(5);
/// How long and how often the free memory is read again after a server of this slot has ended. The
/// driver gives the memory back later, buffer by buffer, and wipes it first (local-engines.md 5.1).
/// The share is final once this many readings in a row, one second, did not raise it: the wipe of a
/// large buffer leaves the reading unchanged for a while. All three are guesses until the first run
/// on a real card.
const MEMORY_RETURN_BOUND: Duration = Duration::from_secs(5);
const MEMORY_RETURN_POLL: Duration = Duration::from_millis(200);
const MEMORY_SETTLED_READINGS: u32 = 5;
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
    pub(crate) fn saved_profile(&self) -> Result<SavedProfile, ServingError> {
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

    /// What the model needs on each chosen card; None on the CPU path. Errors: `InvalidSettings`
    /// for a model folder without readable weights or configuration.
    pub(crate) fn needed_per_card(&self) -> Result<Option<u64>, ServingError> {
        match self.placement.mask {
            DeviceMask::Cpu => Ok(None),
            DeviceMask::Cards(_) => {
                let ranks = self.placement.tensor_parallel.ranks();
                let model = ModelMemory::read(&self.model_directory)?;
                Ok(Some(model.needed_per_card(ranks)))
            }
        }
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
    id: Uuid,
    settings: VllmSettings,
    sockets: PathBuf,
    service: Service,
    backend: EffectiveBackend,
    /// The context length the server reported once it was ready.
    context_tokens: Option<u64>,
}

/// Reads the host's cards as they are now.
type CardReader = Arc<dyn Fn() -> BoxFuture<'static, Vec<CardMemory>> + Send + Sync>;

/// Reads what a launch keeps free on a card, as the settings say now (local-engines.md 11.4).
type KeptFreeReader = Arc<dyn Fn() -> KeptFree + Send + Sync>;

/// One controller for the `vllm` slot. `start`, `apply`, `rollback` and `stop` make blocking
/// platform calls: run them on a blocking-capable thread, as the other runtime adapters do.
pub struct VllmServing {
    store: Store,
    supervisor: Supervisor,
    launch: Option<Launch>,
    /// The platform's runtime folder, which holds the short socket folders.
    runtime_folder: PathBuf,
    paths: Arc<dyn Paths>,
    cards: CardReader,
    kept_free: KeptFreeReader,
    /// When a server of this slot last ended.
    ended: Option<Instant>,
}

impl VllmServing {
    pub fn new(platform: &Platform) -> Self {
        Self {
            store: Store::new(platform),
            supervisor: Supervisor::new(platform, RUNTIME.into())
                .with_readiness_timeout(READY_BOUND),
            launch: None,
            runtime_folder: platform.paths.dirs().runtime.clone(),
            paths: platform.paths.clone(),
            cards: Arc::new(|| Box::pin(card_memory())),
            kept_free: {
                let paths = platform.paths.clone();
                Arc::new(move || crate::settings::gpu_kept_free(paths.as_ref()))
            },
            ended: None,
        }
    }

    /// A server that ended without a stop is `Crashed`. The next `start` recovers from it.
    pub fn process(&mut self) -> ProcessState {
        self.supervisor.status()
    }

    pub(crate) fn take_staged_launch(&mut self) -> Option<Uuid> {
        self.supervisor.take_staged_launch()
    }

    /// The profile of the last start, or None before the first one.
    pub fn saved_profile(&self) -> Result<Option<SavedProfile>, ServingError> {
        Ok(read_state(&self.store.directory(RUNTIME)?.join(PROFILE))?)
    }

    /// The settings of the launch, only while its server is alive and owned.
    pub(crate) fn settings(&self) -> Option<&VllmSettings> {
        self.live_launch().ok().map(|launch| &launch.settings)
    }

    /// Replaces the host's cards with the ones `read` gives at each reading. Tests only, such as
    /// the test GPU profile of the `engine` action (local-engines.md 11.2).
    #[cfg(test)]
    pub(crate) fn read_cards(
        &mut self,
        read: impl Fn() -> Vec<CardMemory> + Send + Sync + 'static,
    ) {
        self.cards = Arc::new(move || Box::pin(std::future::ready(read())));
    }

    /// The context length the running server serves the model with, as it reported it; None while
    /// nothing serves. On a card it is what fitted into the share (local-engines.md 5.1).
    pub fn context_tokens(&self) -> Option<u64> {
        self.live_launch().ok()?.context_tokens
    }

    /// Start the staged build when the slot has one, else the active build. When the staged
    /// build does not become ready, the active build starts again with the same settings and
    /// the staged build's failure is returned (local-engines.md 4).
    pub async fn start(&mut self, settings: &VllmSettings) -> Result<(), ServingError> {
        self.start_selected(settings, true).await
    }

    /// A retry after an update failed uses the active build even while the update is staged.
    pub(crate) async fn start_selected(
        &mut self,
        settings: &VllmSettings,
        use_staged: bool,
    ) -> Result<(), ServingError> {
        let kept = (self.kept_free)();
        self.start_keeping(settings, use_staged, kept).await
    }

    /// `start_selected` with the values the command read once (local-engines.md 11.4).
    async fn start_keeping(
        &mut self,
        settings: &VllmSettings,
        use_staged: bool,
        kept: KeptFree,
    ) -> Result<(), ServingError> {
        settings.saved_profile()?;
        if matches!(self.process(), ProcessState::Running { .. }) {
            return Err(Failure::Busy.into());
        }
        self.settle().await?;
        let inventory = self.store.inventory(RUNTIME)?;
        if !use_staged || inventory.staged.is_none() {
            // Without a build nothing is written (local-engines.md 5.1).
            if inventory.active.is_none() {
                return Err(Failure::PackageMissing.into());
            }
            return self.launch(settings, StartPackage::Active, kept).await;
        }
        self.launch_or_restore(settings, StartPackage::Staged, kept)
            .await
    }

    /// Stop the server and start the previous build with these settings. It becomes active only
    /// once it is ready; otherwise the active build starts again and the failure is returned.
    /// Without a previous build it refuses with `PackageMissing` before the server is touched, and
    /// so it does for a model that the chosen cards cannot hold.
    pub async fn rollback(&mut self, settings: &VllmSettings) -> Result<(), ServingError> {
        settings.saved_profile()?;
        if self.store.inventory(RUNTIME)?.previous.is_none() {
            return Err(Failure::PackageMissing.into());
        }
        // One reading for the check before the stop and the launch after it (local-engines.md 11.4).
        let kept = (self.kept_free)();
        self.check_total_memory(settings, kept).await?;
        self.stop()?;
        self.settle().await?;
        self.launch_or_restore(settings, StartPackage::Previous, kept)
            .await
    }

    /// Replace the settings. When the new ones do not start, the saved profile is written back,
    /// settings that ran in this core start again, and the first failure is returned. Without a
    /// launch in memory nothing starts, since the saved placement is unchecked (local-engines.md
    /// 5.1). `process` tells what runs afterwards. A model that the chosen cards cannot hold is
    /// refused before the server is touched.
    pub async fn apply(&mut self, settings: &VllmSettings) -> Result<(), ServingError> {
        self.apply_selected(settings, true).await
    }

    pub(crate) async fn apply_selected(
        &mut self,
        settings: &VllmSettings,
        use_staged: bool,
    ) -> Result<(), ServingError> {
        settings.saved_profile()?;
        // One reading for the check before the stop and the launch after it (local-engines.md 11.4).
        let kept = (self.kept_free)();
        self.check_total_memory(settings, kept).await?;
        // An unreadable profile has nothing to bring back.
        let saved = self.saved_profile().ok().flatten();
        let previous = self.launch.as_ref().map(|launch| launch.settings.clone());
        self.stop()?;
        let result = self.start_keeping(settings, use_staged, kept).await;
        if result.is_err() {
            // A staged build that fails brings the active build back with the rejected settings
            // (local-engines.md 5.1). The owner needs the reason for them, not these second
            // outcomes.
            let _ = self.stop();
            let _ = self.restore_profile(saved.as_ref());
            if let Some(previous) = previous {
                // A separate launch, which reads the values anew (local-engines.md 11.4).
                let kept = (self.kept_free)();
                let _ = self.launch(&previous, StartPackage::Active, kept).await;
            }
        }
        result
    }

    /// vLLM drains on the terminate signal; the supervisor proves that the whole tree is gone.
    /// The socket folder of the launch goes with it (local-engines.md 5.1).
    pub fn stop(&mut self) -> Result<(), ServingError> {
        let launch = self.launch.take();
        self.supervisor.stop()?;
        if let Some(launch) = launch {
            self.ended = Some(Instant::now());
            // A folder that stays is private and unused. The next ready launch tries again.
            let _ = remove_dir(&launch.sockets);
        }
        Ok(())
    }

    pub async fn telemetry(&self) -> Result<Telemetry, ServingError> {
        let launch = self.live_launch()?;
        let (readiness, _) = launch.service.status().await?;
        Ok(Telemetry {
            backend: launch.backend.clone(),
            model: launch.settings.model.clone(),
            readiness,
            // vLLM reports no device sensors (local-engines.md 5.1).
            devices: Vec::new(),
        })
    }

    pub(crate) fn try_model(&self) -> Option<LiveModel> {
        let launch = self.live_launch().ok()?;
        if launch.backend.variant != super::VERSION {
            return None;
        }
        Some(LiveModel {
            launch: launch.id,
            engine: EngineId::Vllm,
            backend: Some(match launch.settings.placement.mask {
                DeviceMask::Cpu => EngineBackend::Cpu,
                DeviceMask::Cards(_) => launch.settings.backend,
            }),
            model: launch.service.model.clone(),
            origin: launch.service.origin.clone(),
            key: launch.service.key.clone(),
            strata: None,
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

    /// Refuses what no stop can make fit: the free memory counts only once the running server has
    /// given its own back (local-engines.md 5.1).
    async fn check_total_memory(
        &self,
        settings: &VllmSettings,
        kept: KeptFree,
    ) -> Result<(), ServingError> {
        match settings.needed_per_card()? {
            None => Ok(()),
            Some(needed) => check_total_keeping(
                &settings.requested.devices,
                &(self.cards)().await,
                needed,
                kept,
            ),
        }
    }

    /// Stops what a crashed server left behind, then settles what an earlier core recorded in
    /// the slot. Both come before the profile changes, so a refusal keeps the saved profile
    /// (local-engines.md 5).
    async fn settle(&mut self) -> Result<(), ServingError> {
        self.stop()?;
        let left_behind = self.store.directory(RUNTIME)?.join(PROCESS_RECORD).exists();
        self.supervisor.recover().await?;
        if left_behind {
            self.ended = Some(Instant::now());
        }
        Ok(())
    }

    /// The share of a launch, from the memory that is free now. No server of this slot runs any
    /// more. Soon after one has ended its memory is still coming back, so a shortage is read again,
    /// and so is a share until it stays: a smaller one would shorten the context for the whole run.
    async fn launch_memory(
        &self,
        settings: &VllmSettings,
        kept: KeptFree,
    ) -> Result<Option<MemoryShare>, ServingError> {
        let Some(needed) = settings.needed_per_card()? else {
            return Ok(None);
        };
        let (mut largest, mut unchanged) = (None, 0);
        loop {
            let cards = (self.cards)().await;
            let share = launch_share_keeping(&settings.requested.devices, &cards, needed, kept);
            let returning = match &share {
                Ok(share) if largest.is_none_or(|largest| *share > largest) => {
                    largest = Some(*share);
                    unchanged = 0;
                    true
                }
                Ok(_) => {
                    unchanged += 1;
                    unchanged < MEMORY_SETTLED_READINGS
                }
                Err(ServingError::GpuMemoryShortage {
                    required, total, ..
                }) => required <= total,
                Err(_) => false,
            };
            let just_ended = self
                .ended
                .is_some_and(|ended| ended.elapsed() < MEMORY_RETURN_BOUND);
            if !(returning && just_ended) {
                return share.map(Some);
            }
            tokio::time::sleep(MEMORY_RETURN_POLL).await;
        }
    }

    fn restore_profile(&self, saved: Option<&SavedProfile>) -> Result<(), Failure> {
        let slot = self.store.lock(RUNTIME)?;
        match saved {
            Some(saved) => slot.save(PROFILE, saved),
            None => Ok(remove_file(&self.store.directory(RUNTIME)?.join(PROFILE))?),
        }
    }

    /// A new private folder for the sockets of one launch, short enough for a socket name of
    /// vLLM. Errors: `Process` without an absolute runtime folder or when the path exceeds the
    /// host's limit (local-engines.md 5.1).
    fn sockets_folder(&self) -> Result<PathBuf, Failure> {
        if !self.runtime_folder.is_absolute() {
            return Err(Failure::Process);
        }
        loop {
            let mut id = [0u8; SOCKETS_ID_BYTES];
            getrandom::fill(&mut id).map_err(|_| Failure::Process)?;
            let sockets = self
                .runtime_folder
                .join(format!("{SOCKETS_PREFIX}{}", hex::encode(id)));
            let length = sockets.as_os_str().len() + 1 + SOCKET_NAME_LENGTH;
            if socket_path_limit().is_some_and(|limit| length > limit) {
                return Err(Failure::Process);
            }
            if !sockets.exists() {
                return Ok(sockets);
            }
        }
    }

    async fn launch_or_restore(
        &mut self,
        settings: &VllmSettings,
        which: StartPackage,
        kept: KeptFree,
    ) -> Result<(), ServingError> {
        let result = self.launch(settings, which, kept).await;
        if result.is_err() {
            // The active build keeps serving; the caller gets the first failure. Its start is a
            // separate launch, which reads the values anew (local-engines.md 11.4).
            let kept = (self.kept_free)();
            let _ = self.launch(settings, StartPackage::Active, kept).await;
        }
        result
    }

    async fn launch(
        &mut self,
        settings: &VllmSettings,
        which: StartPackage,
        kept: KeptFree,
    ) -> Result<(), ServingError> {
        let saved_profile = settings.saved_profile()?;
        let memory = self.launch_memory(settings, kept).await?;
        let state = self.store.directory(RUNTIME)?.join(STATE);
        let runtime = state.join(format!("{RUNTIME_PREFIX}{}", Uuid::now_v7().simple()));
        let sockets = self.sockets_folder()?;
        {
            // The supervisor takes the slot next.
            let slot = self.store.lock(RUNTIME)?;
            slot.ensure_private_dir(&state)?;
            slot.ensure_private_dir(&runtime)?;
            self.paths
                .ensure_private_dir(&sockets)
                .map_err(|_| Failure::Storage)?;
            slot.save(PROFILE, &saved_profile)?;
        }
        let address = engine_address().map_err(|_| Failure::Process)?;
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
            memory,
            tool_parser: settings.tool_parser,
        };
        let env = launch_environment(&profile, &runtime, &sockets, &service.key);
        let (mut version, mut context_tokens) = (None, None);
        let (started, reported) = (&mut version, &mut context_tokens);
        let probe = &service;
        let outcome = self
            .supervisor
            .start(which, profile.arguments(), env, move |package| async move {
                loop {
                    match probe.status().await {
                        Ok((ModelReadiness::Ready, context)) => {
                            *reported = context;
                            break;
                        }
                        // Another server answers on the port.
                        Err(ServingError::NotServing) => return Err(Failure::Readiness),
                        // The supervisor owns the deadline and observes the exit of the server.
                        _ => tokio::time::sleep(READY_POLL).await,
                    }
                }
                *started = Some(package.version);
                Ok(())
            })
            .await;
        if let Err(failure) = outcome {
            self.ended = Some(Instant::now());
            // The folder of a failed launch goes once its tree is proven gone (local-engines.md 5.1).
            if !self.store.directory(RUNTIME)?.join(PROCESS_RECORD).exists() {
                let _ = remove_dir(&sockets);
            }
            return Err(failure.into());
        }
        let version = version.expect("the version of the ready package");
        self.launch = Some(Launch {
            id: Uuid::now_v7(),
            backend: settings.effective_backend(version),
            settings: settings.clone(),
            sockets: sockets.clone(),
            service,
            context_tokens,
        });
        remove_older_runtimes(&state, &runtime);
        remove_older_sockets(&self.runtime_folder, &sockets);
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
    /// Whether the server serves the model, and the context length it reports for it.
    async fn status(&self) -> Result<(ModelReadiness, Option<u64>), ServingError> {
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
        Ok((
            readiness(&body, &self.model)?,
            context_tokens(&body, &self.model),
        ))
    }
}

/// Nothing is inherited apart from the search path, or `SystemRoot` on Windows. The launch's
/// own folders hold every place vLLM writes to: the short one its sockets (local-engines.md 5.1).
fn launch_environment(
    profile: &LaunchProfile<'_>,
    runtime: &Path,
    sockets: &Path,
    key: &str,
) -> Environment {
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
        ("TMPDIR", sockets.to_owned()),
        ("VLLM_CACHE_ROOT", runtime.join("cache")),
        ("VLLM_CONFIG_ROOT", runtime.join("config")),
        ("VLLM_RPC_BASE_PATH", sockets.to_owned()),
    ] {
        env.set(name, folder.as_os_str());
    }
    env.set("VLLM_API_KEY", key);
    // 0.34.0 can log scheduler input on an engine exception even when request logging is off.
    env.set("VLLM_LOGGING_LEVEL", "CRITICAL");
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

/// The socket folders of earlier launches, which a ready launch has outlived.
fn remove_older_sockets(runtime_folder: &Path, current: &Path) {
    for entry in fs::read_dir(runtime_folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let sockets = name.to_str().is_some_and(|name| {
            name.len() == 1 + 2 * SOCKETS_ID_BYTES
                && name.starts_with(SOCKETS_PREFIX)
                && name[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        if sockets && entry.path() != current {
            // A folder that stays is private and unused. The next launch tries again.
            let _ = remove_dir(&entry.path());
        }
    }
}

/// The longest Unix socket path without the terminating NUL: 107 bytes on Linux, 103 on macOS.
/// vLLM has no Windows build (local-engines.md 3, 5.1).
fn socket_path_limit() -> Option<usize> {
    match host_os() {
        HostOs::Linux => Some(107),
        HostOs::Macos => Some(103),
        HostOs::Windows => None,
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
