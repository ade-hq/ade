//! Core registry for attached and adehq-managed local model runtimes.

mod devices;
mod engines;
mod fit;
#[cfg(test)]
mod kept_free_tests;
mod llama;
mod managed;
mod ollama;
mod reviewed;
#[cfg(test)]
mod tests;
pub(crate) mod try_model;

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

use ade_platform::{
    CardMemory, GpuDevice, InferenceMemory, MachineLoadSource, Paths, Platform, PlatformError,
    card_memory, covering_mount, inference_memory, rocm_host,
};
use serde_json::json;
use tokio::{runtime::Handle, sync::oneshot};
use uuid::Uuid;

use crate::{
    ipc,
    runtime_packages::vllm::HostPrerequisites,
    wire::{
        common::{Error, ErrorCode},
        local_models::{
            Action, CatalogueModel, GpuKeptFree, GpuMemory, InstalledModel, Job, JobKind, JobState,
            Problem, Runtime, RuntimeState, View,
        },
    },
};
use engines::{Engines, Pins, Readings, Slot};
use llama::Llama;
pub(crate) use llama::LlamaView;
use managed::Managed;
pub(crate) use managed::ManagedView;
use ollama::{Fault, Ollama};

const ENDPOINT: &str = "http://127.0.0.1:11434";
const DISK_RESERVE: u64 = 128 * 1024 * 1024;
const MAX_REPLY_BYTES: usize = 64 * 1024;

static CATALOGUE: LazyLock<Vec<CatalogueModel>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("catalogue.json")).expect("bundled Ollama catalogue")
});

pub(crate) struct Registry {
    ollama: Ollama,
    state: Arc<Mutex<State>>,
    commands: Mutex<()>,
    managed: Option<Managed>,
    llama: Option<Llama>,
    /// The Strata and vLLM adapters; None in a registry built without a platform.
    engines: Option<Engines>,
    /// Reads the platform's device list (local-engines.md 11.1). Tests give their own list, since
    /// no hosted runner has a card.
    read_devices: devices::Reader,
    /// Where the two settings of local-engines.md 11.4 are read; None without a platform.
    paths: Option<Arc<dyn Paths>>,
    pub(crate) tries: try_model::ModelTries,
    #[cfg(test)]
    test_try_models: Mutex<Vec<try_model::LiveModel>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            ollama: Ollama::new(ENDPOINT.into()),
            state: Arc::new(Mutex::new(State {
                // Linux, macOS and Windows all have reviewed Ollama pins (local-models.md, ADE-23).
                runtime: RuntimeState::Unchecked,
                version: None,
                models: Vec::new(),
                memory: InferenceMemory::default(),
                cards: Vec::new(),
                devices: None,
                job: None,
                cancel: None,
                problem: None,
                managed_api: None,
                rocm: HostPrerequisites::default(),
            })),
            commands: Mutex::new(()),
            managed: None,
            llama: None,
            engines: None,
            read_devices: devices::platform_reader(),
            paths: None,
            tries: try_model::ModelTries::default(),
            #[cfg(test)]
            test_try_models: Mutex::default(),
        }
    }
}

struct State {
    runtime: RuntimeState,
    version: Option<String>,
    models: Vec<InstalledModel>,
    memory: InferenceMemory,
    /// The cards as a vLLM start reads them, taken together with `memory`.
    cards: Vec<CardMemory>,
    /// The platform's device list of the snapshot, read with `cards`; None until the first reading
    /// (local-engines.md 11.1).
    devices: Option<Vec<GpuDevice>>,
    job: Option<Job>,
    cancel: Option<oneshot::Sender<()>>,
    problem: Option<Problem>,
    managed_api: Option<Ollama>,
    /// The vLLM ROCm prerequisites of the host, read with `cards` (local-engines.md 11.1).
    rocm: HostPrerequisites,
}

impl State {
    fn clear_managed(&mut self) {
        self.managed_api = None;
        self.runtime = RuntimeState::Unchecked;
        self.version = None;
        self.models.clear();
        self.problem = None;
    }

    fn running(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| matches!(job.state, JobState::Running | JobState::Cancelling))
    }

    fn detected(&mut self, probe: Result<(String, Vec<InstalledModel>), Fault>, attach: bool) {
        self.problem = None;
        match probe {
            Ok((version, models)) => {
                self.runtime = if attach || self.runtime == RuntimeState::Connected {
                    RuntimeState::Connected
                } else {
                    RuntimeState::Available
                };
                self.version = Some(version);
                self.models = if self.runtime == RuntimeState::Connected {
                    models
                } else {
                    Vec::new()
                };
            }
            Err(fault) => {
                self.runtime = if fault == Fault::Unavailable {
                    RuntimeState::Unavailable
                } else {
                    self.problem = Some(problem(fault));
                    RuntimeState::Error
                };
                self.version = None;
                self.models.clear();
            }
        }
    }
}

impl Registry {
    #[cfg(test)]
    pub(crate) fn set_test_try_models(&self, models: Vec<try_model::LiveModel>) {
        *self
            .test_try_models
            .lock()
            .expect("test try models poisoned") = models;
    }

    pub(crate) fn live_try_models(&self) -> Vec<try_model::LiveModel> {
        let models: Vec<_> = [
            self.llama.as_ref().and_then(Llama::try_model),
            self.engines.as_ref().and_then(Engines::strata_try_model),
            self.engines.as_ref().and_then(Engines::vllm_try_model),
        ]
        .into_iter()
        .flatten()
        .collect();
        #[cfg(test)]
        let models = {
            let mut models = models;
            models.extend(
                self.test_try_models
                    .lock()
                    .expect("test try models poisoned")
                    .iter()
                    .cloned(),
            );
            models
        };
        models
    }

    fn live_try_model(&self, launch: Uuid) -> Option<try_model::LiveModel> {
        self.live_try_models()
            .into_iter()
            .find(|model| model.launch == launch)
    }

    pub(crate) fn new(platform: &Platform) -> Self {
        let registry = Self {
            managed: Managed::new(platform),
            llama: Llama::new(platform),
            engines: Some(Engines::new(platform)),
            paths: Some(platform.paths.clone()),
            ..Self::default()
        };
        registry.lock().rocm = engines::host_prerequisites(rocm_host());
        registry
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("local models state")
    }

    pub(crate) fn view(&self) -> View {
        let managed = self.managed.as_ref().map(Managed::snapshot);
        let llama = self.llama.as_ref().map(Llama::snapshot);
        // Read before the state's lock, since it reads a file (local-engines.md 11.4).
        let kept = self.paths.as_deref().map(crate::settings::gpu_kept_free);
        // The adapters' locks are taken before the state's and released before it is taken.
        let (strata, vllm) = self.engines.as_ref().map_or_else(
            || (Slot::empty(), Slot::empty()),
            |engines| (engines.strata(), engines.vllm()),
        );
        let state = self.lock();
        let lost =
            state.managed_api.is_some() && managed.as_ref().is_some_and(ManagedView::lost_process);
        let ram_available_bytes = state.memory.ram_available_bytes;
        let mut gpus: Vec<_> = state
            .memory
            .gpus
            .iter()
            .map(|gpu| GpuMemory {
                total_bytes: gpu.total_bytes,
                available_bytes: gpu.available_bytes,
            })
            .collect();
        gpus.sort_by_key(|gpu| std::cmp::Reverse(gpu.available_bytes));
        let vram_available_bytes = gpus.first().map(|gpu| gpu.available_bytes);
        let available = ram_available_bytes.max(vram_available_bytes);
        let engines = engines::host_platform()
            .map(|platform| {
                engines::rows(
                    platform,
                    &Readings {
                        pins: Pins {
                            ollama: self.managed.is_some(),
                            llama: self.llama.is_some(),
                        },
                        host: state.rocm,
                        ollama: managed
                            .as_ref()
                            .map_or_else(Slot::empty, |view| Slot::managed(view, None)),
                        llama: llama.as_ref().map_or_else(Slot::empty, Slot::llama),
                        strata,
                        vllm,
                    },
                )
            })
            .unwrap_or_default();
        let mut catalogue = CATALOGUE.clone();
        for model in &mut catalogue {
            model.fit = fit::estimate(model.memory_bytes, available);
        }
        View {
            runtime: Runtime::Ollama,
            state: if lost {
                RuntimeState::Unchecked
            } else {
                state.runtime
            },
            version: state.version.clone().filter(|_| !lost),
            models: if lost {
                Vec::new()
            } else {
                state.models.clone()
            },
            ram_available_bytes,
            vram_available_bytes,
            catalogue,
            reviewed_catalogue: reviewed::CATALOGUE.models.clone(),
            reviewed_fit: reviewed::CATALOGUE
                .models
                .iter()
                .map(|model| {
                    let vllm = reviewed::vllm_memory(model).map(|need| (need, &*state.cards));
                    (
                        model.name.clone(),
                        fit::reviewed_keeping(
                            &model.profiles,
                            ram_available_bytes,
                            &gpus,
                            vllm,
                            kept.unwrap_or_default(),
                        ),
                    )
                })
                .collect(),
            gpu_memory: gpus,
            licence_exclusions: reviewed::CATALOGUE.exclusions.clone(),
            job: state.job.clone(),
            problem: state.problem.clone(),
            engines,
            devices: state.devices.as_deref().map(devices::wire),
            gpu_kept_free: kept.map(|kept| GpuKeptFree {
                with_screen_bytes: kept.with_screen,
                without_screen_bytes: kept.without_screen,
            }),
            using_managed: state.managed_api.is_some() && !lost,
            managed,
            llama: Some(llama),
        }
    }

    pub(crate) fn action(
        &self,
        runtime: &Handle,
        disk: &Arc<dyn MachineLoadSource>,
        action: &Action,
    ) -> Result<View, Error<ErrorCode>> {
        if let Action::Engine {
            engine,
            backend,
            command,
        } = action
        {
            let Some(engines) = &self.engines else {
                return Err(engines::no_row(*engine, *backend));
            };
            let host = engines::Host {
                platform: engines::host_platform(),
                pins: Pins {
                    ollama: self.managed.is_some(),
                    llama: self.llama.is_some(),
                },
                prerequisites: self.lock().rocm,
            };
            // The engine's own activity answers `busy` (local-engines.md 11.2, step 5).
            engines.action(runtime, &host, *engine, *backend, command)?;
            return Ok(self.view());
        }
        let _command = self.commands.try_lock().map_err(|_| busy())?;
        if let Action::Llama { command } = action {
            if let Some(llama) = &self.llama {
                llama.command(runtime, command)?;
            }
            return Ok(self.view());
        }
        if self.lock().runtime == RuntimeState::Unsupported {
            return Ok(self.view());
        }
        if self
            .managed
            .as_ref()
            .is_some_and(|managed| managed.snapshot().lost_process())
        {
            let mut state = self.lock();
            if state.managed_api.is_some() && !state.running() {
                state.clear_managed();
            }
        }
        match action {
            Action::CancelInstall => {
                if let Some(managed) = &self.managed {
                    managed.cancel_install();
                }
            }
            Action::Cancel { job_id } => {
                let mut state = self.lock();
                if state.job.as_ref().is_some_and(|job| job.id == *job_id)
                    && let Some(cancel) = state.cancel.take()
                    && cancel.send(()).is_ok()
                {
                    state.job.as_mut().expect("matching job").state = JobState::Cancelling;
                }
            }
            Action::Refresh if self.lock().running() => {}
            _ if self.lock().running() => return Err(busy()),
            Action::Refresh
                if self
                    .managed
                    .as_ref()
                    .is_some_and(Managed::running_operation) => {}
            Action::StopManaged if self.managed.as_ref().is_some_and(Managed::stop_start) => {}
            _ if self
                .managed
                .as_ref()
                .is_some_and(Managed::running_operation) =>
            {
                return Err(busy());
            }
            Action::InstallManaged
            | Action::StartManaged
            | Action::ActivateManaged
            | Action::StopManaged
            | Action::RollbackManaged => {
                if let Some(managed) = &self.managed {
                    managed.command(runtime, self.state.clone(), action)?;
                }
            }
            Action::Connect | Action::Disconnect if self.lock().managed_api.is_some() => {
                return Err(ipc::error(
                    ErrorCode::Conflict,
                    "Stop managed Ollama before switching engines",
                    false,
                    json!({}),
                ));
            }
            Action::Refresh | Action::Connect => {
                let managed = self.lock().managed_api.clone();
                let ollama = managed.as_ref().unwrap_or(&self.ollama);
                let (probe, memory, cards, devices) = runtime.block_on(async {
                    tokio::join!(
                        ollama.probe(),
                        inference_memory(),
                        card_memory(),
                        (self.read_devices)()
                    )
                });
                let rocm = engines::host_prerequisites(rocm_host());
                if *action == Action::Refresh
                    && let Some(engines) = &self.engines
                {
                    engines.read_models();
                }
                let mut state = self.lock();
                state.memory = memory;
                state.cards = cards;
                state.devices = Some(devices);
                state.rocm = rocm;
                state.detected(probe, managed.is_some() || *action == Action::Connect);
            }
            Action::Disconnect => {
                let mut state = self.lock();
                if state.runtime == RuntimeState::Connected {
                    state.runtime = RuntimeState::Available;
                }
                state.models.clear();
                state.job = None;
            }
            action => {
                if self.lock().runtime != RuntimeState::Connected {
                    return Err(ipc::error(
                        ErrorCode::Conflict,
                        "Connect Ollama first",
                        false,
                        json!({}),
                    ));
                }
                let mut work = Work::from_action(action)?;
                if self.lock().managed_api.is_some() {
                    work.model_store = self.managed.as_ref().map(Managed::models_dir);
                }
                self.start(runtime, disk.clone(), work);
            }
        }
        Ok(self.view())
    }

    fn start(&self, runtime: &Handle, disk: Arc<dyn MachineLoadSource>, work: Work) {
        let id = Uuid::now_v7().to_string();
        let (send, receive) = oneshot::channel();
        {
            let mut state = self.lock();
            state.cancel = (work.kind != JobKind::Delete).then_some(send);
            state.job = Some(Job {
                id,
                kind: work.kind,
                state: JobState::Running,
                tag: work.tag.clone(),
                completed_bytes: 0,
                total_bytes: work.catalogue.map_or(0, |model| model.download_bytes),
                reply: String::new(),
                problem: None,
            });
        }
        let state = self.state.clone();
        let managed = self.lock().managed_api.clone();
        let uses_managed = managed.is_some();
        let ollama = managed.unwrap_or_else(|| self.ollama.clone());
        runtime.spawn(async move {
            let result = tokio::select! {
                biased;
                Ok(()) = receive => None,
                result = work.execute(&ollama, disk, &state) => Some(result),
            };
            state.lock().expect("local models state").cancel.take();
            let probe = ollama.probe().await;
            let mut state = state.lock().expect("local models state");
            let result = result.map(|outcome| {
                outcome?;
                let (_, models) = probe.as_ref().map_err(|_| Problem::Runtime)?;
                work.confirm(models)
            });
            state.detected(probe, uses_managed);
            let job = state.job.as_mut().expect("running local models job");
            (job.state, job.problem) = match result {
                None => (JobState::Cancelled, None),
                Some(Ok(())) => (JobState::Succeeded, None),
                Some(Err(problem)) => (JobState::Failed, Some(problem)),
            };
        });
    }
}

struct Work {
    kind: JobKind,
    tag: String,
    catalogue: Option<&'static CatalogueModel>,
    model_store: Option<PathBuf>,
    prompt: String,
}

impl Work {
    fn from_action(action: &Action) -> Result<Self, Error<ErrorCode>> {
        let (kind, tag, model_store, prompt) = match action {
            Action::Pull { tag, model_store } => (JobKind::Pull, tag, model_store.as_deref(), ""),
            Action::Try { tag, prompt } => (JobKind::Try, tag, None, prompt.as_str()),
            Action::Delete { tag } => (JobKind::Delete, tag, None, ""),
            _ => unreachable!("only model actions start jobs"),
        };
        let catalogue = CATALOGUE.iter().find(|model| model.tag == *tag);
        if kind == JobKind::Pull && catalogue.is_none() {
            return Err(invalid(
                "Choose a model from the Ollama catalogue",
                "/args/tag",
            ));
        }
        if kind == JobKind::Try && (prompt.trim().is_empty() || prompt.len() > 16 * 1024) {
            return Err(invalid("Enter a prompt up to 16 KiB", "/args/prompt"));
        }
        let model_store = model_store.map(PathBuf::from);
        if model_store.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(invalid(
                "Enter the absolute Ollama model folder",
                "/args/model_store",
            ));
        }
        Ok(Self {
            kind,
            tag: tag.clone(),
            catalogue,
            model_store,
            prompt: prompt.into(),
        })
    }

    async fn execute(
        &self,
        ollama: &Ollama,
        disk: Arc<dyn MachineLoadSource>,
        state: &Mutex<State>,
    ) -> Result<(), Problem> {
        let models = ollama.tags().await.map_err(problem)?;
        let installed = models.iter().any(|model| model.tag == self.tag);
        match self.kind {
            JobKind::Pull if installed => Err(Problem::AlreadyInstalled),
            JobKind::Pull => {
                let bytes = self.catalogue.expect("catalogue pull").download_bytes;
                let available = self.disk_available(ollama, &models, disk).await?;
                ollama
                    .pull(
                        &self.tag,
                        bytes + DISK_RESERVE,
                        available,
                        |completed, total| {
                            let mut state = state.lock().expect("local models state");
                            let job = state.job.as_mut().expect("pull job");
                            job.completed_bytes = completed;
                            job.total_bytes = total.max(bytes);
                        },
                    )
                    .await
                    .map_err(problem)
            }
            _ if !installed => Err(Problem::ModelMissing),
            JobKind::Delete => ollama.delete(&self.tag).await.map_err(problem),
            JobKind::Try => ollama
                .generate(&self.tag, &self.prompt, |delta| {
                    let mut state = state.lock().expect("local models state");
                    let job = state.job.as_mut().expect("try job");
                    if job.reply.len() + delta.len() > MAX_REPLY_BYTES {
                        return Err(Fault::ReplyLimit);
                    }
                    job.reply.push_str(delta);
                    Ok(())
                })
                .await
                .map_err(problem),
        }
    }

    async fn disk_available(
        &self,
        ollama: &Ollama,
        models: &[InstalledModel],
        disk: Arc<dyn MachineLoadSource>,
    ) -> Result<u64, Problem> {
        // An explicit host folder takes precedence over paths in the daemon's namespace.
        if let Some(store) = self.model_store.clone() {
            return tokio::task::spawn_blocking(move || {
                let path = store_disk_path(&store).ok_or(Problem::StoreUnknown)?;
                disk_space(&*disk, &path)
            })
            .await
            .unwrap_or(Err(Problem::StoreUnknown));
        }
        let weight = match models.first() {
            Some(model) => ollama
                .show(&model.tag)
                .await
                .ok()
                .and_then(|info| info.weight_path()),
            None => None,
        };
        tokio::task::spawn_blocking(move || {
            let path = weight
                .filter(|path| path.is_file())
                .and_then(|path| fs::canonicalize(path.parent()?).ok())
                .ok_or(Problem::StoreUnknown)?;
            disk.read(&path)
                .map(|reading| reading.disk_available_bytes)
                .map_err(|_| Problem::StoreUnknown)
        })
        .await
        .unwrap_or(Err(Problem::StoreUnknown))
    }

    fn confirm(&self, models: &[InstalledModel]) -> Result<(), Problem> {
        let installed = models.iter().find(|model| model.tag == self.tag);
        match self.kind {
            JobKind::Pull => {
                let model = installed.ok_or(Problem::Runtime)?;
                let digest = model
                    .digest
                    .strip_prefix("sha256:")
                    .unwrap_or(&model.digest);
                if digest != self.catalogue.expect("catalogue pull").manifest_digest {
                    return Err(Problem::CatalogueChanged);
                }
            }
            JobKind::Delete if installed.is_some() => return Err(Problem::Runtime),
            _ => {}
        }
        Ok(())
    }
}

fn store_disk_path(store: &Path) -> Option<PathBuf> {
    let blobs = store.join("blobs");
    match fs::metadata(&blobs) {
        Ok(metadata) if metadata.is_dir() => Some(blobs),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Some(blobs),
        _ => store.is_dir().then(|| store.to_owned()),
    }
}

fn disk_space(disk: &dyn MachineLoadSource, path: &Path) -> Result<u64, Problem> {
    let reading = match disk.read(path) {
        Ok(reading) => reading,
        Err(error)
            if matches!(&error, PlatformError::PermissionDenied { .. })
                || matches!(&error, PlatformError::Io { source, .. } if source.kind() == io::ErrorKind::PermissionDenied) =>
        {
            resolved_mount(path)
                .and_then(|mount| disk.read(&mount).ok())
                .ok_or_else(|| Problem::StoreUnreadable {
                    path: path.to_string_lossy().into_owned(),
                })?
        }
        Err(_) => return Err(Problem::StoreUnknown),
    };
    Ok(reading.disk_available_bytes)
}

fn resolved_mount(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors() {
        if let Ok(known) = fs::canonicalize(ancestor) {
            let suffix = path.strip_prefix(ancestor).ok()?;
            return covering_mount(&known.join(suffix));
        }
        if fs::symlink_metadata(ancestor).is_ok_and(|entry| entry.is_symlink()) {
            // The link is visible, but the filesystem containing its target is unknown.
            return None;
        }
    }
    None
}

fn problem(fault: Fault) -> Problem {
    match fault {
        Fault::Runtime | Fault::Unavailable => Problem::Runtime,
        Fault::Deadline => Problem::Deadline,
        Fault::InvalidResponse => Problem::InvalidResponse,
        Fault::CloudModel => Problem::CloudModel,
        Fault::ReplyLimit => Problem::ReplyLimit,
        Fault::DiskShortage {
            required,
            available,
        } => Problem::DiskShortage {
            required,
            available,
        },
    }
}

fn busy() -> Error<ErrorCode> {
    ipc::error(
        ErrorCode::Conflict,
        "A local model operation is in progress",
        true,
        json!({}),
    )
}

fn invalid(message: &str, pointer: &str) -> Error<ErrorCode> {
    ipc::error(
        ErrorCode::InvalidArgument,
        message,
        false,
        json!({"pointer":pointer}),
    )
}
