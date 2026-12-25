//! The engine rows of the Local models snapshot (local-engines.md 11.1): one row for each engine
//! and backend of the routing table of section 3 on this platform, in the table's order, also the
//! rows that cannot run here, with the package store's and the supervisor's state of each slot;
//! and the `engine` action that drives the Strata bridge and vLLM serving (11.2, 11.3).

use std::{
    fs,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use ade_platform::{CardDriver, CardMemory, HostOs, Platform, RocmHost, card_memory, host_os};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{runtime::Handle, sync::watch};

use super::{LlamaView, ManagedView, busy, invalid, managed::Transition, reviewed};
use crate::{
    ipc,
    runtime_packages::{
        Failure, InstallJob, InstallPhase, InstallProgress, Inventory, Package, ProcessState,
        StartPackage, Store,
        serving::ServingError,
        strata::{
            self, StrataPackages,
            serving::{
                BridgeError, GPU_PROFILES, ServingError as StrataError, ServingSettings,
                StrataServing,
            },
        },
        vllm::{
            HostPrerequisites, PrerequisiteFailure, RocmProfile,
            files::FileList,
            install as vllm_install,
            memory::ModelMemory,
            placement::{ModelShape, PlacementRow, check_placement},
            serving::{self as vllm_serving, SavedProfile, VllmServing, VllmSettings},
        },
    },
    wire::{
        common::{Error, ErrorCode},
        local_models::{
            Device, Engine, EngineBackend, EngineCommand, EngineDownload, EngineFailure, EngineGpu,
            EngineId, EngineInstall, EnginePlacement, EnginePlatform, EngineProcess, EngineRefusal,
            EngineTransition, GpuMemoryRefusal, Placement, PlacementRefusal, ServingEngine,
        },
    },
};

/// One row of the table of section 3.
#[derive(Clone, Copy)]
struct Route {
    engine: EngineId,
    /// None when ADE knows no build of the engine for the platform.
    backend: Option<EngineBackend>,
    /// A reviewed CPU launch exists for the engine on the platform.
    cpu_fallback: bool,
}

const fn route(engine: EngineId, backend: Option<EngineBackend>, cpu_fallback: bool) -> Route {
    Route {
        engine,
        backend,
        cpu_fallback,
    }
}

const LINUX_X86_64: [Route; 4] = [
    route(EngineId::Vllm, Some(EngineBackend::Rocm), false),
    route(EngineId::Strata, Some(EngineBackend::Hip), false),
    route(EngineId::LlamaServer, Some(EngineBackend::Vulkan), true),
    route(EngineId::Ollama, Some(EngineBackend::Cpu), true),
];

const LINUX_ARM64: [Route; 4] = [
    route(EngineId::Ollama, Some(EngineBackend::Cpu), true),
    route(EngineId::Vllm, None, false),
    route(EngineId::Strata, None, false),
    route(EngineId::LlamaServer, None, false),
];

const MACOS_ARM64: [Route; 4] = [
    route(EngineId::Vllm, Some(EngineBackend::Metal), false),
    route(EngineId::Strata, Some(EngineBackend::Metal), false),
    route(EngineId::LlamaServer, Some(EngineBackend::Metal), true),
    route(EngineId::Ollama, Some(EngineBackend::Metal), true),
];

const WINDOWS_X86_64: [Route; 5] = [
    route(EngineId::Vllm, None, false),
    route(EngineId::Strata, Some(EngineBackend::Hip), false),
    route(EngineId::Strata, Some(EngineBackend::Cuda13), false),
    route(EngineId::LlamaServer, Some(EngineBackend::Cpu), true),
    route(EngineId::Ollama, Some(EngineBackend::Cpu), true),
];

fn routes(platform: EnginePlatform) -> &'static [Route] {
    match platform {
        EnginePlatform::LinuxX86_64 => &LINUX_X86_64,
        EnginePlatform::LinuxArm64 => &LINUX_ARM64,
        EnginePlatform::MacosArm64 => &MACOS_ARM64,
        EnginePlatform::WindowsX86_64 => &WINDOWS_X86_64,
    }
}

/// The platform of this build, or None for a host that section 3 does not name.
pub(super) fn host_platform() -> Option<EnginePlatform> {
    match (host_os(), std::env::consts::ARCH) {
        (HostOs::Linux, "x86_64") => Some(EnginePlatform::LinuxX86_64),
        (HostOs::Linux, "aarch64") => Some(EnginePlatform::LinuxArm64),
        (HostOs::Macos, "aarch64") => Some(EnginePlatform::MacosArm64),
        (HostOs::Windows, "x86_64") => Some(EnginePlatform::WindowsX86_64),
        _ => None,
    }
}

/// The OS and architecture of a platform, as the package profiles select them.
fn system(platform: EnginePlatform) -> (HostOs, &'static str) {
    match platform {
        EnginePlatform::LinuxX86_64 => (HostOs::Linux, "x86_64"),
        EnginePlatform::LinuxArm64 => (HostOs::Linux, "aarch64"),
        EnginePlatform::MacosArm64 => (HostOs::Macos, "aarch64"),
        EnginePlatform::WindowsX86_64 => (HostOs::Windows, "x86_64"),
    }
}

/// The platform in the names of the Strata tuples.
fn platform_name(platform: EnginePlatform) -> &'static str {
    match platform {
        EnginePlatform::LinuxX86_64 => "linux-x86_64",
        EnginePlatform::LinuxArm64 => "linux-arm64",
        EnginePlatform::MacosArm64 => "macos-arm64",
        EnginePlatform::WindowsX86_64 => "windows-x86_64",
    }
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

/// The managed runtimes that core pins for the host: Ollama (local-models.md, ADE-23) and
/// llama-server. Strata and vLLM read their reviewed profiles instead.
#[derive(Clone, Copy)]
pub(super) struct Pins {
    pub(super) ollama: bool,
    pub(super) llama: bool,
}

/// Whether ADE has a reviewed package for the build of `engine` and `backend` on `platform`.
fn packaged(
    platform: EnginePlatform,
    engine: EngineId,
    backend: EngineBackend,
    pins: Pins,
) -> bool {
    match engine {
        EngineId::Strata => GPU_PROFILES.iter().any(|profile| {
            profile.packaged
                && profile.platform == platform_name(platform)
                && profile.backend == backend_name(backend)
        }),
        EngineId::Vllm => {
            let (os, arch) = system(platform);
            backend == EngineBackend::Rocm && RocmProfile::select(os, arch).is_ok()
        }
        EngineId::Ollama => pins.ollama,
        EngineId::LlamaServer => pins.llama,
    }
}

/// The host part of the vLLM ROCm qualification package, as the platform read it.
pub(super) fn host_prerequisites(host: RocmHost) -> HostPrerequisites {
    HostPrerequisites {
        glibc: host.glibc,
        amdgpu: host.amdgpu,
        kfd_access: host.kfd_access,
        render_node_access: host.render_node_access,
    }
}

/// The row's refusal for the host (local-engines.md 2.4). The chips of the cards are checked
/// beside it, for a row without a build.
fn refusal(
    platform: EnginePlatform,
    route: Route,
    pins: Pins,
    host: HostPrerequisites,
) -> Option<EngineRefusal> {
    let Some(backend) = route.backend else {
        return Some(EngineRefusal::UnsupportedSystem);
    };
    if !packaged(platform, route.engine, backend, pins) {
        return Some(EngineRefusal::NoPackage);
    }
    if platform == EnginePlatform::LinuxX86_64 && backend == EngineBackend::Hip {
        if !host.amdgpu {
            return Some(EngineRefusal::AmdgpuUnavailable);
        }
        if !host.kfd_access {
            return Some(EngineRefusal::KfdAccess);
        }
    }
    if route.engine != EngineId::Vllm {
        return None;
    }
    let (os, arch) = system(platform);
    match RocmProfile::select(os, arch).and_then(|profile| profile.check_prerequisites(host)) {
        Err(PrerequisiteFailure::UnsupportedSystem) => Some(EngineRefusal::UnsupportedSystem),
        Err(PrerequisiteFailure::IncompatibleGlibc) => Some(EngineRefusal::IncompatibleGlibc),
        Err(PrerequisiteFailure::AmdgpuUnavailable) => Some(EngineRefusal::AmdgpuUnavailable),
        Err(PrerequisiteFailure::KfdAccess) => Some(EngineRefusal::KfdAccess),
        Err(PrerequisiteFailure::RenderNodeAccess) => Some(EngineRefusal::RenderNodeAccess),
        Ok(()) => None,
    }
}

/// The state of one engine's slot of the package store and the supervisor, which the engine's
/// packaged row carries (local-engines.md 2.1).
#[derive(Clone)]
pub(super) struct Slot {
    install: EngineInstall,
    version: Option<String>,
    process: EngineProcess,
    placement: Option<EnginePlacement>,
    progress: Option<InstallProgress>,
    failure: Option<EngineFailure>,
    transition: Option<EngineTransition>,
    model: Option<String>,
    /// The context of the running vLLM launch (11.5).
    served_context: Option<u32>,
    /// The staged build is marked and can be tried again (11.1).
    update_failed: bool,
    /// What Install would take, and whether the pinned list covers no card of this computer.
    download: Option<EngineDownload>,
    unsupported_card: bool,
    /// The catalogue models that a start would take; None for a row without a model folder.
    startable: Option<Vec<String>>,
}

impl Slot {
    /// Nothing installed and nothing running: every row that does not own its engine's slot.
    pub(super) fn empty() -> Self {
        Self {
            download: None,
            unsupported_card: false,
            startable: None,
            install: EngineInstall::NotInstalled,
            version: None,
            process: EngineProcess::Stopped,
            placement: None,
            progress: None,
            failure: None,
            transition: None,
            model: None,
            served_context: None,
            update_failed: false,
        }
    }

    /// A Strata or vLLM slot as its inventory and its supervisor have it. An unreadable
    /// inventory shows nothing installed and its failure. `progress`, `failure`, `transition`
    /// and `model` are otherwise the `engine` action's own state (11.2), which `Engines` adds.
    fn serving(inventory: Result<Inventory, Failure>, process: &ProcessState) -> Self {
        let (inventory, failure) = match inventory {
            Ok(inventory) => (inventory, None),
            Err(failure) => (Inventory::default(), Some(failure)),
        };
        let install = if inventory.active.is_some() {
            EngineInstall::Installed
        } else if inventory.staged.is_some() {
            EngineInstall::Staged
        } else {
            EngineInstall::NotInstalled
        };
        Self {
            install,
            version: inventory.active.map(|package| package.version),
            process: engine_process(process),
            failure: failure.map(EngineFailure::from),
            ..Self::empty()
        }
    }

    /// A managed Ollama or llama-server runtime as `managed` and `llama` report it (11.1).
    pub(super) fn managed(view: &ManagedView, model: Option<String>) -> Self {
        let installing = view
            .install
            .as_ref()
            .is_some_and(|progress| install_runs(progress.phase));
        let install = if installing {
            EngineInstall::Installing
        } else if view.installed_version.is_some() {
            EngineInstall::Installed
        } else if view.staged_version.is_some() {
            EngineInstall::Staged
        } else {
            EngineInstall::NotInstalled
        };
        Self {
            install,
            version: view.installed_version.clone(),
            process: engine_process(&view.process),
            placement: None,
            progress: view.install.clone(),
            failure: view.failure.map(EngineFailure::from),
            transition: view.transition.map(|transition| match transition {
                Transition::Starting => EngineTransition::Starting,
                Transition::Stopping => EngineTransition::Stopping,
                Transition::RollingBack => EngineTransition::RollingBack,
            }),
            model,
            served_context: None,
            update_failed: false,
            download: None,
            unsupported_card: false,
            startable: None,
        }
    }

    /// llama-server's runtime and the model that starts or runs.
    pub(super) fn llama(view: &LlamaView) -> Self {
        Self::managed(view.runtime(), view.model().map(str::to_owned))
    }
}

fn install_runs(phase: InstallPhase) -> bool {
    match phase {
        InstallPhase::Downloading
        | InstallPhase::Verifying
        | InstallPhase::Extracting
        | InstallPhase::Cancelling
        | InstallPhase::Publishing => true,
        InstallPhase::Installed | InstallPhase::Cancelled | InstallPhase::Failed => false,
    }
}

fn engine_process(process: &ProcessState) -> EngineProcess {
    match process {
        ProcessState::Stopped => EngineProcess::Stopped,
        ProcessState::Running { .. } => EngineProcess::Running,
        ProcessState::Crashed { .. } => EngineProcess::Crashed,
        ProcessState::Failed { .. } => EngineProcess::Failed,
    }
}

/// What the rows of one snapshot read besides the table.
pub(super) struct Readings {
    pub(super) pins: Pins,
    pub(super) host: HostPrerequisites,
    pub(super) ollama: Slot,
    pub(super) llama: Slot,
    pub(super) strata: Slot,
    pub(super) vllm: Slot,
}

impl Readings {
    fn slot(&self, engine: EngineId) -> &Slot {
        match engine {
            EngineId::Ollama => &self.ollama,
            EngineId::LlamaServer => &self.llama,
            EngineId::Strata => &self.strata,
            EngineId::Vllm => &self.vllm,
        }
    }
}

/// The rows of `platform` in the order of section 3. The rows of one engine share its slot: the
/// first row with a reviewed package carries it, also when the host refuses that row, so a build
/// that an earlier core installed stays visible; every other row of the engine shows nothing
/// installed and nothing running (2.1, 11.1). No row is `verified` in 24-B.
pub(super) fn rows(platform: EnginePlatform, readings: &Readings) -> Vec<Engine> {
    let mut slot_owners = Vec::new();
    routes(platform)
        .iter()
        .map(|route| {
            let owns_slot = route
                .backend
                .is_some_and(|backend| packaged(platform, route.engine, backend, readings.pins))
                && !slot_owners.contains(&route.engine);
            let slot = if owns_slot {
                slot_owners.push(route.engine);
                readings.slot(route.engine).clone()
            } else {
                Slot::empty()
            };
            let empty = slot.install == EngineInstall::NotInstalled;
            let refusal = refusal(platform, *route, readings.pins, readings.host).or_else(|| {
                (empty && slot.unsupported_card).then_some(EngineRefusal::UnsupportedCard)
            });
            Engine {
                engine: route.engine,
                platform,
                backend: route.backend,
                install: slot.install,
                version: slot.version,
                process: slot.process,
                cpu_fallback: route.cpu_fallback,
                gpu: match route.backend {
                    None | Some(EngineBackend::Cpu) => EngineGpu::NoGpu,
                    Some(_) => EngineGpu::VerificationPending,
                },
                refusal,
                download: slot.download.filter(|_| empty && refusal.is_none()),
                // A row without a build can start nothing.
                startable_models: slot.startable.filter(|_| !empty),
                placement: slot.placement,
                progress: slot.progress,
                failure: slot.failure,
                transition: slot.transition,
                model: slot.model,
                served_context: slot.served_context,
                update_failed: slot.update_failed,
            }
        })
        .collect()
}

/// The `engine` action's own state of one engine (11.1, 11.2), with copies of what its adapter
/// reported when it was last free. A snapshot reads only this and the store, so it never waits
/// for a command that holds the adapter, such as a start that waits ten minutes for readiness.
#[derive(Default)]
struct Activity {
    transition: Option<EngineTransition>,
    /// Ends the start or rollback in progress. Taken by the first `stop`.
    stop: Option<watch::Sender<bool>>,
    install: Option<InstallJob>,
    /// Only a failed update is skipped on the next Run, and only for this exact package.
    rejected: Option<Package>,
    starting_update: Option<Package>,
    failed_update: bool,
    failure: Option<EngineFailure>,
    /// The model that a command starts while it runs, else the model that the adapter serves
    /// when it was last free: the row names only what runs (11.1).
    model: Option<String>,
    /// The adapter's process state when it was last free; None before the first reading.
    process: Option<ProcessState>,
    /// The settings that the Strata server runs with, else those of the last Strata start,
    /// which its `rollback` starts again: Strata's profile names no model.
    strata: Option<ServingSettings>,
    /// The context that the running vLLM server reported when the adapter was last free (11.5).
    served_context: Option<u32>,
}

impl Activity {
    /// An install of the row's build is running.
    fn installing(&self) -> bool {
        self.install
            .as_ref()
            .is_some_and(|install| install_runs(install.progress().phase))
    }

    /// Step 5 of 11.2: another command of the engine runs.
    fn busy(&self) -> bool {
        self.transition.is_some() || self.installing()
    }

    /// The staged build is the one whose start failed in this core, beside an active one.
    fn marked(&self, inventory: &Inventory) -> bool {
        inventory.active.is_some()
            && inventory.staged.is_some()
            && inventory.staged == self.rejected
    }

    /// The slot as the snapshot shows it: the store's state with the action's own.
    fn slot(&self, inventory: Result<Inventory, Failure>) -> Slot {
        // A Stop or a later Run clears the failure, so the mark is reported on its own.
        let update_failed = !self.busy()
            && inventory
                .as_ref()
                .is_ok_and(|inventory| self.marked(inventory));
        let process = self.process.clone().unwrap_or(ProcessState::Stopped);
        let mut slot = Slot::serving(inventory, &process);
        if self.failed_update {
            // The active version stays visible alongside the staged build's failure.
            slot.install = EngineInstall::Staged;
        }
        let progress = self.install.as_ref().map(InstallJob::progress);
        if self.installing() {
            slot.install = EngineInstall::Installing;
        }
        // A cancelled install reports no failure of its own; the row's is `cancelled` (11.2).
        let install_failure = progress
            .as_ref()
            .and_then(|progress| match progress.phase {
                InstallPhase::Cancelled => Some(Failure::Cancelled),
                _ => progress.failure,
            })
            .map(EngineFailure::from);
        Slot {
            progress,
            failure: self.failure.clone().or(install_failure).or(slot.failure),
            transition: self.transition,
            model: self.model.clone(),
            // Absent while a command runs: the copy is of the launch before it (11.5).
            served_context: self.served_context.filter(|_| self.transition.is_none()),
            update_failed,
            ..slot
        }
    }
}

/// One engine's adapter and the action's state beside it. Only the action's blocking tasks lock
/// the adapter; the snapshot only tries to.
struct Served<Adapter> {
    adapter: Arc<Mutex<Adapter>>,
    activity: Arc<Mutex<Activity>>,
}

impl<Adapter> Served<Adapter> {
    fn new(adapter: Adapter) -> Self {
        Self {
            adapter: Arc::new(Mutex::new(adapter)),
            activity: Arc::default(),
        }
    }

    fn activity(&self) -> MutexGuard<'_, Activity> {
        self.activity.lock().expect("engine activity poisoned")
    }
}

/// The host that the action checks a command against: its platform, the managed pins and the
/// vLLM ROCm prerequisites, as the snapshot reads them (11.1).
pub(super) struct Host {
    pub(super) platform: Option<EnginePlatform>,
    pub(super) pins: Pins,
    pub(super) prerequisites: HostPrerequisites,
}

/// What the action knows of the row that a command names.
#[derive(Clone, Copy)]
struct Row {
    cpu_fallback: bool,
    refusal: Option<EngineRefusal>,
}

/// A fixture route for testing the adapters independently of host packaging.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(super) struct TestRow {
    pub(super) engine: ServingEngine,
    pub(super) backend: EngineBackend,
    pub(super) cpu_fallback: bool,
}

/// A launch the adapter's blocking task runs.
enum Launch {
    StrataStart(ServingSettings),
    StrataRollback(ServingSettings),
    VllmStart(VllmSettings),
    VllmRollback(VllmSettings),
}

/// How a command of the adapter ended: by itself, or by a `stop`.
enum Ended {
    Done(Result<(), EngineFailure>),
    Stopped,
}

/// The lengths that `served_context` may carry (`local_models.schema.json`). Another length that
/// the server reports, such as 0, leaves the row without one (local-engines.md 11.5).
const SERVED_CONTEXT: std::ops::RangeInclusive<u64> = 1..=16_777_216;
/// The model folders of an engine slot: one folder for each reviewed catalogue name.
const MODELS: &str = "models";
/// The Strata run configuration in a model's folder (local-models.md, Strata serving bridge).
const RUN_CONFIG: &str = "run-config.json";
/// A shape that splits into every rank count up to 16, the least common multiple of 1 to 16. A
/// model whose configuration cannot be read is refused as a model by the adapter (11.3), not as
/// a placement.
const ANY_SPLIT: ModelShape = ModelShape {
    attention_heads: 720_720,
    key_value_heads: None,
};

/// The Strata and vLLM adapters of the core and the store of their slots (11.1). The `engine`
/// action (11.2) drives its commands through the same two adapters on blocking tasks.
pub(super) struct Engines {
    store: Store,
    /// The folder of the package store's slots, as managed Ollama reads its own.
    runtimes: PathBuf,
    packages: Arc<StrataPackages>,
    strata: Served<StrataServing>,
    vllm: Served<VllmServing>,
    #[cfg(test)]
    test_rows: Mutex<Vec<TestRow>>,
    #[cfg(test)]
    test_cards: Mutex<Option<Vec<CardMemory>>>,
    vllm_cards: Mutex<VllmCards>,
    on_disk: Mutex<OnDisk>,
}

/// The catalogue names that a start would take from each engine's slot (11.1), as the last
/// reading of the disk found them.
#[derive(Default)]
struct OnDisk {
    strata: Vec<String>,
    vllm: Vec<String>,
}

/// The pinned vLLM files and the chips of this computer's cards (local-engines.md 11.1).
#[derive(Default)]
struct VllmCards {
    /// None in a unit test that gives no list, so that none downloads the real files.
    files: Option<FileList>,
    /// Empty when no chip could be read.
    chips: Vec<String>,
}

impl VllmCards {
    #[cfg(not(test))]
    fn read() -> Self {
        Self {
            files: FileList::pinned().ok(),
            chips: ade_platform::gfx_targets(),
        }
    }

    #[cfg(test)]
    fn read() -> Self {
        Self::default()
    }

    /// What Install takes for these cards, and whether the list covers none of them.
    fn offer(&self) -> (Option<EngineDownload>, bool) {
        let Some(files) = &self.files else {
            return (None, false);
        };
        let Some(selection) = files.for_chips(&self.chips) else {
            return (None, true);
        };
        let download = EngineDownload {
            download_bytes: selection.download_bytes(),
            installed_bytes: selection.installed_bytes(),
        };
        (Some(download), false)
    }
}

impl Engines {
    pub(super) fn new(platform: &Platform) -> Self {
        let engines = Self {
            store: Store::new(platform),
            runtimes: platform.paths.dirs().data.join("runtimes"),
            packages: Arc::new(StrataPackages::new(platform)),
            strata: Served::new(StrataServing::new(platform)),
            vllm: Served::new(VllmServing::new(platform)),
            #[cfg(test)]
            test_rows: Mutex::default(),
            #[cfg(test)]
            test_cards: Mutex::default(),
            vllm_cards: Mutex::new(VllmCards::read()),
            on_disk: Mutex::default(),
        };
        engines.read_models();
        engines
    }

    /// Reads which models are on the disk, at the start of core and on `refresh`: a snapshot
    /// reads none of their files.
    pub(super) fn read_models(&self) {
        let read = OnDisk {
            strata: self.startable(ServingEngine::Strata),
            vllm: self.startable(ServingEngine::Vllm),
        };
        *self.on_disk() = read;
    }

    fn on_disk(&self) -> MutexGuard<'_, OnDisk> {
        self.on_disk.lock().expect("models on disk poisoned")
    }

    /// The catalogue models whose folder passes the test that a start makes of it.
    fn startable(&self, engine: ServingEngine) -> Vec<String> {
        reviewed::CATALOGUE
            .models
            .iter()
            .filter(|entry| {
                self.model_folder(engine, &entry.name)
                    .is_some_and(|folder| match engine {
                        ServingEngine::Strata => strata_settings(&entry.name, &folder)
                            .saved_profile()
                            .is_ok(),
                        ServingEngine::Vllm => ModelMemory::read(&folder).is_ok(),
                    })
            })
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// Gives step 4 and the vLLM adapter the cards of the fake platform instead of the host's
    /// (11.2, 11.7). Product code cannot set them.
    #[cfg(test)]
    pub(super) fn test_cards(&self, cards: Vec<CardMemory>) {
        *self.test_cards.lock().expect("test cards poisoned") = Some(cards.clone());
        self.vllm
            .adapter
            .lock()
            .expect("engine adapter poisoned")
            .read_cards(move || cards.clone());
    }

    /// The cards that the platform reads for a launch, as the vLLM adapter reads them (11.2).
    fn cards(&self, runtime: &Handle) -> Vec<CardMemory> {
        #[cfg(test)]
        if let Some(cards) = self.test_cards.lock().expect("test cards poisoned").clone() {
            return cards;
        }
        runtime.block_on(card_memory())
    }

    /// Reads the chips of the cards again, as `refresh` reads the rest of the host.
    pub(super) fn read_cards(&self) {
        *self.vllm_cards() = VllmCards::read();
    }

    fn vllm_cards(&self) -> MutexGuard<'_, VllmCards> {
        self.vllm_cards.lock().expect("vLLM cards poisoned")
    }

    /// The list and the chips of a test.
    #[cfg(test)]
    pub(super) fn test_vllm_cards(&self, files: FileList, chips: &[&str]) {
        *self.vllm_cards() = VllmCards {
            files: Some(files),
            chips: chips.iter().map(|&chip| chip.to_owned()).collect(),
        };
    }

    /// Adds a synthetic route for testing the adapters (11.2).
    #[cfg(test)]
    pub(super) fn test_gpu_profile(&self, row: TestRow) {
        self.test_rows
            .lock()
            .expect("test GPU profile poisoned")
            .push(row);
    }

    /// Never waits for the adapter: while a command holds it, the copy of its last reading
    /// stands (11.2).
    pub(super) fn strata(&self) -> Slot {
        Slot {
            startable: Some(self.on_disk().strata.clone()),
            ..self
                .strata
                .snapshot()
                .slot(self.store.inventory(strata::RUNTIME))
        }
    }

    /// `placement.requested` is the saved profile of the vLLM slot, read from its file; vLLM
    /// reports no devices, so `effective` stays null (5.1, Telemetry). Never waits for the
    /// adapter (11.2).
    pub(super) fn vllm(&self) -> Slot {
        let placement = self.saved_profile().map(|profile| EnginePlacement {
            requested: Some(profile.placement),
            effective: None,
            refusal: None,
        });
        let (download, unsupported_card) = self.vllm_cards().offer();
        Slot {
            placement,
            download,
            unsupported_card,
            startable: Some(self.on_disk().vllm.clone()),
            ..self
                .vllm
                .snapshot()
                .slot(self.store.inventory(vllm_serving::RUNTIME))
        }
    }

    /// The `engine` action in the order of 11.2. Each refusal returns its error and changes
    /// nothing; a command that the adapter takes returns at once and runs on a blocking task.
    pub(super) fn action(
        &self,
        runtime: &Handle,
        host: &Host,
        engine: ServingEngine,
        backend: EngineBackend,
        command: &EngineCommand,
    ) -> Result<(), Error<ErrorCode>> {
        // Step 1.
        let row = self
            .row(host, engine, backend)
            .ok_or_else(|| no_row(engine, backend))?;
        // `stop` and `cancel_install` skip steps 2 through 4: they start nothing.
        match command {
            EngineCommand::Stop => {
                self.stop(runtime, engine);
                return Ok(());
            }
            EngineCommand::CancelInstall => {
                if let Some(install) = &self.served_activity(engine).install {
                    install.cancel();
                }
                return Ok(());
            }
            EngineCommand::Install | EngineCommand::Start { .. } | EngineCommand::Rollback => {}
        }
        // Step 2.
        if let Some(refusal) = row.refusal {
            return Err(unsupported(engine, backend, Some(refusal)));
        }
        let (model, given, retry_failed) = match command {
            EngineCommand::Start {
                model,
                placement,
                retry_failed,
            } => (Some(model.as_str()), placement.clone(), *retry_failed),
            _ => (None, None, false),
        };
        if *command == EngineCommand::Install {
            return self.install(runtime, engine);
        }
        let pointer = if given.is_some() {
            "/command/placement"
        } else {
            "/command"
        };
        let explicit_device = given.as_ref().is_some_and(|p| !p.devices.is_empty());
        // Steps 3 and 4. A missing request is distinct from an explicit CPU placement.
        let saved = given.or_else(|| self.saved_placement(engine));
        let native_strata =
            engine == ServingEngine::Strata && host.platform != Some(EnginePlatform::LinuxX86_64);
        let needs_cards = saved
            .as_ref()
            .map_or(!row.cpu_fallback && !native_strata, |p| {
                !p.devices.is_empty()
            });
        let devices = if needs_cards {
            devices(&self.cards(runtime))
        } else {
            Vec::new()
        };
        let placement = match saved {
            Some(placement) => Some(placement),
            None if row.cpu_fallback => Some(Placement {
                devices: Vec::new(),
                tensor_parallel: None,
            }),
            // Strata chooses its own device. Only Linux exposes cards for a presence check.
            None if native_strata => None,
            None => {
                let card = devices
                    .iter()
                    .filter(|device| device.backends.contains(&backend))
                    .max_by_key(|device| device.total_bytes)
                    .ok_or_else(|| {
                        refused_placement(
                            pointer,
                            engine,
                            backend,
                            if devices.is_empty() {
                                PlacementRefusal::NoCpuPath
                            } else {
                                PlacementRefusal::BackendUnsupported
                            },
                        )
                    })?;
                (engine == ServingEngine::Vllm).then(|| Placement {
                    devices: vec![card.id.clone()],
                    tensor_parallel: Some(1),
                })
            }
        };
        let folder = match model {
            Some(model) => self.model_folder(engine, model),
            None => self.saved_folder(engine),
        };
        let shape = match engine {
            ServingEngine::Vllm => folder
                .as_ref()
                .and_then(|folder| fs::read(folder.join("config.json")).ok())
                .and_then(|config| ModelShape::from_config(&config).ok())
                .unwrap_or(ANY_SPLIT),
            ServingEngine::Strata => ANY_SPLIT,
        };
        let checked = placement
            .as_ref()
            .map(|placement| {
                check_placement(
                    placement,
                    PlacementRow {
                        backend,
                        cpu_fallback: row.cpu_fallback,
                    },
                    &devices,
                    shape,
                )
            })
            .transpose()
            .map_err(|refusal| refused_placement(pointer, engine, backend, refusal))?;
        // The bridge has no device override. Keep the more specific placement errors above.
        if engine == ServingEngine::Strata && explicit_device {
            return Err(refused_placement(
                pointer,
                engine,
                backend,
                PlacementRefusal::BackendUnsupported,
            ));
        }
        // Step 5.
        let mut activity = self.served_activity(engine);
        if activity.busy() {
            return Err(busy());
        }
        // A retry starts the marked build and no other (11.2).
        if retry_failed
            && !self
                .store
                .inventory(slot_name(engine))
                .is_ok_and(|inventory| activity.marked(&inventory))
        {
            return Err(invalid(
                "There is no failed new version to try again",
                "/command/retry_failed",
            ));
        }
        // Step 6: the settings are checked before the profile is written (11.3).
        let invalid_model = || {
            refused_model(
                if model.is_some() {
                    "/command/model"
                } else {
                    "/command"
                },
                engine,
                backend,
            )
        };
        let launch = match engine {
            ServingEngine::Strata => {
                let settings = match model {
                    Some(model) => folder.map(|folder| strata_settings(model, &folder)),
                    None => activity.strata.clone(),
                }
                .filter(|settings| settings.saved_profile().is_ok())
                .ok_or_else(invalid_model)?;
                if model.is_some() {
                    Launch::StrataStart(settings)
                } else {
                    Launch::StrataRollback(settings)
                }
            }
            ServingEngine::Vllm => {
                let name = match model {
                    Some(model) => Some(model.to_owned()),
                    None => self.saved_profile().map(|profile| profile.model),
                };
                let (placement, checked) = placement.zip(checked).ok_or_else(invalid_model)?;
                let settings = name
                    .zip(folder)
                    .map(|(model, model_directory)| VllmSettings {
                        model,
                        model_directory,
                        backend,
                        requested: placement,
                        placement: checked,
                        tool_parser: None,
                    })
                    .filter(|settings| {
                        settings.saved_profile().is_ok() && settings.needed_per_card().is_ok()
                    })
                    .ok_or_else(invalid_model)?;
                if model.is_some() {
                    Launch::VllmStart(settings)
                } else {
                    Launch::VllmRollback(settings)
                }
            }
        };
        let (transition, model) = match &launch {
            Launch::StrataStart(settings) => {
                activity.strata = Some(settings.clone());
                (EngineTransition::Starting, model.map(str::to_owned))
            }
            Launch::VllmStart(settings) => {
                (EngineTransition::Starting, Some(settings.model.clone()))
            }
            Launch::StrataRollback(_) => (EngineTransition::RollingBack, activity.model.clone()),
            Launch::VllmRollback(settings) => {
                (EngineTransition::RollingBack, Some(settings.model.clone()))
            }
        };
        let mut use_staged = false;
        if transition == EngineTransition::Starting
            && let Ok(inventory) = self.store.inventory(slot_name(engine))
        {
            use_staged = inventory.staged.is_some()
                && (retry_failed
                    || inventory.active.is_none()
                    || inventory.staged != activity.rejected);
            if use_staged && inventory.active.is_some() {
                activity.starting_update = inventory.staged;
            }
        }
        let (stop_sender, stop) = watch::channel(false);
        activity.failure = None;
        activity.failed_update = false;
        activity.install = None;
        activity.transition = Some(transition);
        activity.stop = Some(stop_sender);
        activity.model = model;
        drop(activity);
        self.launch(runtime, launch, stop, use_staged);
        Ok(())
    }

    /// The row of `engine` and `backend` on the host: a fixture row of the test GPU profile, or
    /// the row of section 3 with its refusal (2.4). None is step 1 of 11.2.
    fn row(&self, host: &Host, engine: ServingEngine, backend: EngineBackend) -> Option<Row> {
        #[cfg(test)]
        if let Some(row) = self
            .test_rows
            .lock()
            .expect("test GPU profile poisoned")
            .iter()
            .find(|row| row.engine == engine && row.backend == backend)
        {
            return Some(Row {
                cpu_fallback: row.cpu_fallback,
                refusal: None,
            });
        }
        let platform = host.platform?;
        let id = engine_id(engine);
        let route = routes(platform)
            .iter()
            .find(|route| route.engine == id && route.backend == Some(backend))?;
        Some(Row {
            cpu_fallback: route.cpu_fallback,
            refusal: refusal(platform, *route, host.pins, host.prerequisites).or_else(|| {
                (engine == ServingEngine::Vllm && self.vllm_cards().offer().1 && !self.vllm_built())
                    .then_some(EngineRefusal::UnsupportedCard)
            }),
        })
    }

    /// The vLLM slot holds a build, which runs or does not on its own: the list of an install
    /// does not judge it.
    fn vllm_built(&self) -> bool {
        self.store
            .inventory(vllm_serving::RUNTIME)
            .is_ok_and(|inventory| inventory.active.is_some() || inventory.staged.is_some())
    }

    fn served_activity(&self, engine: ServingEngine) -> MutexGuard<'_, Activity> {
        match engine {
            ServingEngine::Strata => self.strata.activity(),
            ServingEngine::Vllm => self.vllm.activity(),
        }
    }

    /// The saved placement, if any. Strata does not persist one.
    fn saved_placement(&self, engine: ServingEngine) -> Option<Placement> {
        match engine {
            ServingEngine::Vllm => self.saved_profile().map(|profile| profile.placement),
            ServingEngine::Strata => None,
        }
    }

    /// The saved vLLM profile, read from the slot without the adapter.
    fn saved_profile(&self) -> Option<SavedProfile> {
        let profile = self
            .runtimes
            .join(vllm_serving::RUNTIME)
            .join(vllm_serving::PROFILE);
        serde_json::from_slice(&fs::read(profile).ok()?).ok()
    }

    /// The folder of the model that a `rollback` starts again.
    fn saved_folder(&self, engine: ServingEngine) -> Option<PathBuf> {
        match engine {
            ServingEngine::Vllm => self.saved_profile().map(|profile| profile.model_directory),
            ServingEngine::Strata => self
                .strata
                .activity()
                .strata
                .as_ref()
                .and_then(|settings| settings.run_config.parent().map(Path::to_path_buf)),
        }
    }

    /// The folder of a reviewed catalogue name that this engine serves, in the engine's slot;
    /// None for another name (local-engines.md 4).
    fn model_folder(&self, engine: ServingEngine, model: &str) -> Option<PathBuf> {
        let served_by = match engine {
            ServingEngine::Strata => "Strata",
            ServingEngine::Vllm => "vLLM",
        };
        reviewed::CATALOGUE
            .models
            .iter()
            .any(|entry| entry.name == model && entry.engine.as_deref() == Some(served_by))
            .then(|| {
                self.runtimes
                    .join(slot_name(engine))
                    .join(MODELS)
                    .join(model)
            })
    }

    /// Installs the reviewed build of the row's backend through the package store, with progress
    /// and `cancel_install`, as for the managed runtime (11.2, step 6).
    fn install(&self, runtime: &Handle, engine: ServingEngine) -> Result<(), Error<ErrorCode>> {
        let mut activity = self.served_activity(engine);
        if activity.busy() {
            return Err(busy());
        }
        activity.failure = None;
        activity.failed_update = false;
        activity.install = None;
        match engine {
            ServingEngine::Strata => match self.packages.stage(runtime) {
                Ok(install) => activity.install = Some(install),
                Err(failure) => activity.failure = Some(failure.into()),
            },
            ServingEngine::Vllm => {
                let cards = self.vllm_cards();
                match cards
                    .files
                    .as_ref()
                    .ok_or(Failure::Unqualified)
                    .and_then(|files| {
                        vllm_install::install(&self.store, runtime, files, &cards.chips)
                    }) {
                    Ok(install) => activity.install = Some(install),
                    Err(failure) => activity.failure = Some(failure.into()),
                }
            }
        }
        Ok(())
    }

    /// `stop` during a start or rollback ends it as `stop_start` does for managed Ollama: the
    /// waiting command stops the child and reports no failure. While a stop runs it changes
    /// nothing. Otherwise it is an ordinary stop of the adapter (11.2).
    fn stop(&self, runtime: &Handle, engine: ServingEngine) {
        let mut activity = self.served_activity(engine);
        if activity.transition.is_some() {
            if let Some(stop) = activity.stop.take() {
                let _ = stop.send(true);
                activity.transition = Some(EngineTransition::Stopping);
            }
            return;
        }
        activity.transition = Some(EngineTransition::Stopping);
        activity.failure = None;
        activity.failed_update = false;
        drop(activity);
        match engine {
            ServingEngine::Strata => self.strata.run(runtime, None, |_| Ended::Stopped),
            ServingEngine::Vllm => self.vllm.run(runtime, None, |_| Ended::Stopped),
        }
    }

    /// Runs a launch on a blocking task that holds the adapter until it ends. A `stop` ends a
    /// launch that waits; the child is then stopped as an ordinary stop does it (11.2).
    fn launch(
        &self,
        runtime: &Handle,
        launch: Launch,
        stop: watch::Receiver<bool>,
        use_staged: bool,
    ) {
        let handle = runtime.clone();
        match launch {
            Launch::StrataStart(settings) => {
                self.strata
                    .run(runtime, Some(stop.clone()), move |adapter| {
                        until_stop(&handle, &stop, strata_start(adapter, &settings, use_staged))
                    });
            }
            Launch::StrataRollback(settings) => {
                let packages = self.packages.clone();
                self.strata
                    .run(runtime, Some(stop.clone()), move |adapter| {
                        until_stop(
                            &handle,
                            &stop,
                            strata_rollback(adapter, &packages, &settings),
                        )
                    });
            }
            Launch::VllmStart(settings) => {
                self.vllm.run(runtime, Some(stop.clone()), move |adapter| {
                    until_stop(&handle, &stop, vllm_start(adapter, &settings, use_staged))
                });
            }
            Launch::VllmRollback(settings) => {
                self.vllm.run(runtime, Some(stop.clone()), move |adapter| {
                    until_stop(&handle, &stop, async {
                        adapter.rollback(&settings).await.map_err(vllm_failure)
                    })
                });
            }
        }
    }
}

/// What the action needs of an adapter besides its launches.
trait Adapter: Send + 'static {
    fn take_staged_launch(&mut self) -> Option<uuid::Uuid>;

    fn stop_now(&mut self) -> Result<(), EngineFailure>;
    /// Copies what the snapshot shows of the adapter into the activity.
    fn read(&mut self, activity: &mut Activity);
}

impl Adapter for StrataServing {
    fn take_staged_launch(&mut self) -> Option<uuid::Uuid> {
        StrataServing::take_staged_launch(self)
    }

    fn stop_now(&mut self) -> Result<(), EngineFailure> {
        self.stop().map_err(strata_failure)
    }

    fn read(&mut self, activity: &mut Activity) {
        activity.process = Some(self.process());
        let running = self.settings();
        activity.model = running.and_then(strata_model);
        if let Some(running) = running {
            activity.strata = Some(running.clone());
        }
    }
}

impl Adapter for VllmServing {
    fn take_staged_launch(&mut self) -> Option<uuid::Uuid> {
        VllmServing::take_staged_launch(self)
    }

    fn stop_now(&mut self) -> Result<(), EngineFailure> {
        self.stop().map_err(vllm_failure)
    }

    fn read(&mut self, activity: &mut Activity) {
        activity.process = Some(self.process());
        activity.model = self.settings().map(|running| running.model.clone());
        activity.served_context = self
            .context_tokens()
            .filter(|tokens| SERVED_CONTEXT.contains(tokens))
            .and_then(|tokens| u32::try_from(tokens).ok());
    }
}

impl<A: Adapter> Served<A> {
    /// The snapshot's reading: the adapter's own when no command runs and it is free, else the
    /// copy, which keeps the model of a command that has not taken the adapter yet.
    fn snapshot(&self) -> MutexGuard<'_, Activity> {
        let mut activity = self.activity();
        if activity.transition.is_none()
            && let Ok(mut adapter) = self.adapter.try_lock()
        {
            adapter.read(&mut activity);
        }
        activity
    }

    /// Runs `command` on a blocking task that holds the adapter, then ends the command. The
    /// activity's lock settles a `stop` that meets the end of a launch: it is seen here, or it
    /// finds no transition and is an ordinary stop.
    fn run(
        &self,
        runtime: &Handle,
        stop: Option<watch::Receiver<bool>>,
        command: impl FnOnce(&mut A) -> Ended + Send + 'static,
    ) {
        let (adapter, activity) = (self.adapter.clone(), self.activity.clone());
        runtime.spawn_blocking(move || {
            let mut adapter = adapter.lock().expect("engine adapter poisoned");
            let ended = command(&mut adapter);
            let stopping = matches!(ended, Ended::Stopped);
            let mut result = match ended {
                Ended::Done(result) => result,
                Ended::Stopped => adapter.stop_now(),
            };
            let mut current = activity.lock().expect("engine activity poisoned");
            if !stopping && stop.as_ref().is_some_and(|stop| *stop.borrow()) {
                drop(current);
                result = adapter.stop_now();
                current = activity.lock().expect("engine activity poisoned");
            }
            // The model is what the adapter serves now, also after a failure that left a server
            // running (11.2, 11.3).
            adapter.read(&mut current);
            current.transition = None;
            current.stop = None;
            let update = current.starting_update.take();
            let launched = adapter.take_staged_launch();
            // Only a retry starts the build that is already marked. It reads as a failed update
            // whatever stopped it, a refusal before the launch included (11.2).
            let retried = !stopping && update.is_some() && update == current.rejected;
            current.failed_update = (retried && result.is_err())
                || matches!(
                    result,
                    Err(EngineFailure::Runtime(
                        Failure::Process | Failure::Readiness
                    ))
                ) && update
                    .as_ref()
                    .is_some_and(|package| Some(package.directory()) == launched);
            if current.failed_update {
                current.rejected = update;
            }
            current.failure = result.err();
        });
    }
}

/// Waits for `launch` unless `stop` turns true first. Dropping the launch stops the child it
/// started; the supervisor makes a staged or previous build active only once it is ready, so the
/// inventory stays as it was before the command (`Supervisor::start`, local-models.md Inventory).
fn until_stop(
    handle: &Handle,
    stop: &watch::Receiver<bool>,
    launch: impl Future<Output = Result<(), EngineFailure>>,
) -> Ended {
    let mut stop = stop.clone();
    handle.block_on(async move {
        tokio::select! {
            biased;
            Ok(_) = stop.wait_for(|stop| *stop) => Ended::Stopped,
            result = launch => Ended::Done(result),
        }
    })
}

/// A start while a server runs leaves it when the same settings run and no build is staged, as
/// `start_managed` does; otherwise it changes the server through `apply` (local-engines.md 4,
/// 5.1).
async fn vllm_start(
    adapter: &mut VllmServing,
    settings: &VllmSettings,
    staged: bool,
) -> Result<(), EngineFailure> {
    let same = adapter
        .settings()
        .map(|running| running.model == settings.model && running.requested == settings.requested);
    match same {
        Some(true) if !staged => Ok(()),
        Some(_) => adapter
            .apply_selected(settings, staged)
            .await
            .map_err(vllm_failure),
        None => adapter
            .start_selected(settings, staged)
            .await
            .map_err(vllm_failure),
    }
}

/// Starts the staged tuple when the slot has one, else the active one; a server that runs stops
/// first, unless the same settings run and no tuple is staged. The supervisor makes the staged
/// tuple active only once it is ready. When the launch fails, the active tuple starts again with
/// the settings that ran, or after a staged tuple with these, and the first failure is returned
/// (local-engines.md 4).
async fn strata_start(
    adapter: &mut StrataServing,
    settings: &ServingSettings,
    staged: bool,
) -> Result<(), EngineFailure> {
    let running = adapter.settings().cloned();
    if !staged && running.as_ref() == Some(settings) {
        return Ok(());
    }
    adapter.stop().map_err(strata_failure)?;
    let which = if staged {
        StartPackage::Staged
    } else {
        StartPackage::Active
    };
    let result = adapter
        .start_build(settings, which)
        .await
        .map_err(strata_failure);
    if result.is_err()
        && let Some(again) = running.as_ref().or(staged.then_some(settings))
    {
        // The owner needs the reason of the first launch, not this second outcome.
        let _ = adapter.start(again).await;
    }
    result
}

/// Starts the previous tuple with the last settings; it becomes active only once it is ready.
/// Without a previous tuple it refuses before the server is touched (11.3). When the previous
/// tuple does not become ready, the active one starts again and the first failure is returned
/// (local-engines.md 4).
async fn strata_rollback(
    adapter: &mut StrataServing,
    packages: &StrataPackages,
    settings: &ServingSettings,
) -> Result<(), EngineFailure> {
    if packages
        .inventory()
        .map_err(EngineFailure::from)?
        .previous
        .is_none()
    {
        return Err(Failure::PackageMissing.into());
    }
    let running = adapter.settings().cloned();
    adapter.stop().map_err(strata_failure)?;
    let result = adapter
        .start_build(settings, StartPackage::Previous)
        .await
        .map_err(strata_failure);
    if result.is_err() {
        // The owner needs the reason of the first launch, not this second outcome.
        let _ = adapter.start(running.as_ref().unwrap_or(settings)).await;
    }
    result
}

/// The catalogue name of a Strata launch: the name of the model folder of its run configuration.
fn strata_model(settings: &ServingSettings) -> Option<String> {
    settings
        .run_config
        .parent()?
        .file_name()?
        .to_str()
        .map(str::to_owned)
}

/// The Strata errors on the wire (local-engines.md 11.3). The bridge's own reason stays out,
/// since its sentences can name local paths.
fn strata_failure(error: StrataError) -> EngineFailure {
    EngineFailure::from(match error {
        StrataError::Runtime { failure } => failure,
        StrataError::Bridge {
            error: BridgeError::Timeout,
        }
        | StrataError::NotServing => Failure::Readiness,
        StrataError::Bridge { .. }
        | StrataError::EngineMismatch
        // Settings are checked before the launch; answers are not this action's.
        | StrataError::InvalidSettings
        | StrataError::Request
        | StrataError::Interrupted => Failure::Process,
    })
}

/// The vLLM errors on the wire, the two memory refusals with their fields (local-engines.md
/// 11.3).
fn vllm_failure(error: ServingError) -> EngineFailure {
    match error {
        ServingError::GpuMemoryShortage {
            device,
            required,
            required_is_estimate,
            available,
            total,
        } => EngineFailure::GpuMemory(GpuMemoryRefusal::GpuMemoryShortage {
            device,
            required,
            required_is_estimate,
            available,
            total,
        }),
        ServingError::GpuMemoryUnknown { device } => {
            EngineFailure::GpuMemory(GpuMemoryRefusal::GpuMemoryUnknown { device })
        }
        ServingError::Runtime { failure } => failure.into(),
        ServingError::NotServing => Failure::Readiness.into(),
        ServingError::EngineMismatch
        // Settings are checked before the launch; answers are not this action's.
        | ServingError::InvalidSettings
        | ServingError::Request
        | ServingError::Interrupted => Failure::Process.into(),
    }
}

/// The cards as devices of 2.2, with the backends each driver runs (2.2: one Radeon lists `rocm`,
/// `hip` and `vulkan`).
fn devices(cards: &[CardMemory]) -> Vec<Device> {
    cards
        .iter()
        .map(|card| Device {
            id: card.id.clone(),
            backends: match card.driver {
                CardDriver::Amdgpu => {
                    vec![
                        EngineBackend::Rocm,
                        EngineBackend::Hip,
                        EngineBackend::Vulkan,
                    ]
                }
                CardDriver::Nvidia => vec![EngineBackend::Cuda13, EngineBackend::Vulkan],
            },
            name: card.id.clone(),
            total_bytes: card.memory.map_or(0, |memory| memory.total_bytes),
            available_bytes: card.memory.map(|memory| memory.available_bytes),
            unified: false,
        })
        .collect()
}

/// What a Strata start of the model in `folder` runs with.
fn strata_settings(model: &str, folder: &Path) -> ServingSettings {
    ServingSettings {
        profile: profile_name(model),
        run_config: folder.join(RUN_CONFIG),
        parallel: None,
        max_queue: None,
        queue_timeout_seconds: None,
    }
}

/// A Strata profile name from a catalogue name: lowercase letters, digits, `-` and `_`.
fn profile_name(model: &str) -> String {
    model
        .chars()
        .map(|character| match character.to_ascii_lowercase() {
            lower @ ('a'..='z' | '0'..='9' | '-' | '_') => lower,
            _ => '-',
        })
        .collect()
}

fn engine_id(engine: ServingEngine) -> EngineId {
    match engine {
        ServingEngine::Strata => EngineId::Strata,
        ServingEngine::Vllm => EngineId::Vllm,
    }
}

fn slot_name(engine: ServingEngine) -> &'static str {
    match engine {
        ServingEngine::Strata => strata::RUNTIME,
        ServingEngine::Vllm => vllm_serving::RUNTIME,
    }
}

/// The code of a refusal, as the error details name it.
fn code(refusal: impl Serialize) -> Value {
    serde_json::to_value(refusal)
        .ok()
        .and_then(|mut value| value.get_mut("code").map(Value::take))
        .unwrap_or(Value::Null)
}

fn unsupported(
    engine: ServingEngine,
    backend: EngineBackend,
    refusal: Option<EngineRefusal>,
) -> Error<ErrorCode> {
    let mut details = json!({"what": "local_engine", "engine": engine, "backend": backend});
    if let Some(refusal) = refusal {
        details["refusal"] = code(refusal);
    }
    let message = "This local engine cannot run here";
    ipc::error(ErrorCode::Unsupported, message, false, details)
}

/// Step 1 of 11.2: no row of section 3 for the engine and backend on this platform.
pub(super) fn no_row(engine: ServingEngine, backend: EngineBackend) -> Error<ErrorCode> {
    unsupported(engine, backend, None)
}

fn refused_placement(
    pointer: &str,
    engine: ServingEngine,
    backend: EngineBackend,
    refusal: PlacementRefusal,
) -> Error<ErrorCode> {
    ipc::error(
        ErrorCode::InvalidArgument,
        "This placement cannot start here",
        false,
        json!({
            "pointer": pointer,
            "what": "placement",
            "engine": engine,
            "backend": backend,
            "refusal": code(refusal),
        }),
    )
}

fn refused_model(pointer: &str, engine: ServingEngine, backend: EngineBackend) -> Error<ErrorCode> {
    ipc::error(
        ErrorCode::InvalidArgument,
        "Select a reviewed model that this engine can serve",
        false,
        json!({"pointer": pointer, "what": "model", "engine": engine, "backend": backend}),
    )
}

#[cfg(test)]
mod tests;
