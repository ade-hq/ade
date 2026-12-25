//! The engine rows of the Local models snapshot (local-engines.md 11.1): one row for each engine
//! and backend of the routing table of section 3 on this platform, in the table's order, also the
//! rows that cannot run here, with the package store's and the supervisor's state of each slot.

use std::sync::Mutex;

use ade_platform::{HostOs, Platform, RocmHost, host_os};

use super::{LlamaView, ManagedView, managed::Transition};
use crate::{
    runtime_packages::{
        Failure, InstallPhase, InstallProgress, Inventory, ProcessState, Store,
        strata::{self, serving::GPU_PROFILES, serving::StrataServing},
        vllm::{
            HostPrerequisites, PrerequisiteFailure, RocmProfile,
            serving::{self as vllm_serving, VllmServing},
        },
    },
    wire::local_models::{
        Engine, EngineBackend, EngineFailure, EngineGpu, EngineId, EngineInstall, EnginePlacement,
        EnginePlatform, EngineProcess, EngineRefusal, EngineTransition,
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

/// The row's refusal (local-engines.md 2.4): no build, then no reviewed package, then the first
/// vLLM ROCm prerequisite that the host misses. `no_adapter` is sent for no row (11.1).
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
    if route.engine != EngineId::Vllm {
        return None;
    }
    let (os, arch) = system(platform);
    let failure = RocmProfile::select(os, arch)
        .and_then(|profile| profile.check_prerequisites(host))
        .err()?;
    Some(match failure {
        PrerequisiteFailure::UnsupportedSystem => EngineRefusal::UnsupportedSystem,
        PrerequisiteFailure::IncompatibleGlibc => EngineRefusal::IncompatibleGlibc,
        PrerequisiteFailure::AmdgpuUnavailable => EngineRefusal::AmdgpuUnavailable,
        PrerequisiteFailure::KfdAccess => EngineRefusal::KfdAccess,
        PrerequisiteFailure::RenderNodeAccess => EngineRefusal::RenderNodeAccess,
    })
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
    failure: Option<Failure>,
    transition: Option<EngineTransition>,
    model: Option<String>,
}

impl Slot {
    /// Nothing installed and nothing running: every row that does not own its engine's slot.
    pub(super) fn empty() -> Self {
        Self {
            install: EngineInstall::NotInstalled,
            version: None,
            process: EngineProcess::Stopped,
            placement: None,
            progress: None,
            failure: None,
            transition: None,
            model: None,
        }
    }

    /// A Strata or vLLM slot as its inventory and its supervisor have it. An unreadable
    /// inventory shows nothing installed and its failure. `progress`, `failure`, `transition`
    /// and `model` are otherwise the `engine` action's own state (11.2), which it adds here.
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
            failure,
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
            failure: view.failure,
            transition: view.transition.map(|transition| match transition {
                Transition::Starting => EngineTransition::Starting,
                Transition::Stopping => EngineTransition::Stopping,
                Transition::RollingBack => EngineTransition::RollingBack,
            }),
            model,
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
                refusal: refusal(platform, *route, readings.pins, readings.host),
                placement: slot.placement,
                progress: slot.progress,
                failure: slot.failure.map(EngineFailure::from),
                transition: slot.transition,
                model: slot.model,
                // The `engine` action reports it once a launch runs (local-engines.md 11.5).
                served_context: None,
            }
        })
        .collect()
}

/// The Strata and vLLM adapters of the core and the store of their slots (11.1). The `engine`
/// action (11.2) drives its commands through the same two adapters.
pub(super) struct Engines {
    store: Store,
    strata: Mutex<StrataServing>,
    vllm: Mutex<VllmServing>,
}

impl Engines {
    pub(super) fn new(platform: &Platform) -> Self {
        Self {
            store: Store::new(platform),
            strata: Mutex::new(StrataServing::new(platform)),
            vllm: Mutex::new(VllmServing::new(platform)),
        }
    }

    pub(super) fn strata(&self) -> Slot {
        let process = self
            .strata
            .lock()
            .expect("Strata serving poisoned")
            .process();
        Slot::serving(self.store.inventory(strata::RUNTIME), &process)
    }

    /// `placement.requested` is the saved profile of the vLLM slot; vLLM reports no devices, so
    /// `effective` stays null (5.1, Telemetry).
    pub(super) fn vllm(&self) -> Slot {
        let mut vllm = self.vllm.lock().expect("vLLM serving poisoned");
        let process = vllm.process();
        let placement = vllm
            .saved_profile()
            .ok()
            .flatten()
            .map(|profile| EnginePlacement {
                requested: Some(profile.placement),
                effective: None,
                refusal: None,
            });
        drop(vllm);
        Slot {
            placement,
            ..Slot::serving(self.store.inventory(vllm_serving::RUNTIME), &process)
        }
    }
}

#[cfg(test)]
mod tests;
