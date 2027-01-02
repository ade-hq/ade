use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const TRY_FEATURE: &str = "local_model_try";
pub const TRY_OPS: &[&str] = &[
    "local_models.try_targets",
    "local_models.try_start",
    "local_models.try_read",
    "local_models.try_cancel",
];

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
pub struct TryStartArgs {
    pub target_id: Uuid,
    pub question: String,
}

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
pub struct TryReadArgs {
    pub try_id: Uuid,
    pub after: usize,
}

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
pub struct TryCancelArgs {
    pub try_id: Uuid,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct TryTarget {
    pub target_id: Uuid,
    pub engine: EngineId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<EngineBackend>,
    pub model: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct TryTargetsResult {
    pub targets: Vec<TryTarget>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct TryStartResult {
    pub try_id: Uuid,
    pub engine: EngineId,
    pub model: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TryState {
    Waiting,
    Thinking,
    Answering,
    Finished,
    Cut,
    Stopped,
    Failed,
    ModelStopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TryFailure {
    Request,
    Engine,
    Deadline,
    Interrupted,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct TryMeasurements {
    pub first_word_ms: Option<u64>,
    pub tokens_per_second: Option<f64>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct TryReadResult {
    pub next: usize,
    pub delta: String,
    pub state: TryState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measurements: Option<TryMeasurements>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<TryFailure>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct TryCancelResult {
    pub state: TryState,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Refresh,
    Connect,
    Disconnect,
    InstallManaged,
    CancelInstall,
    StartManaged,
    ActivateManaged,
    StopManaged,
    RollbackManaged,
    Llama {
        command: LlamaCommand,
    },
    /// Answered in the order of local-engines.md 11.2, through the engine's adapter.
    Engine {
        engine: ServingEngine,
        /// The row: Strata on Windows has a `hip` and a `cuda13` row.
        backend: EngineBackend,
        command: EngineCommand,
    },
    Pull {
        tag: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        model_store: Option<String>,
    },
    Try {
        tag: String,
        prompt: String,
    },
    Delete {
        tag: String,
    },
    Cancel {
        job_id: String,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LlamaCommand {
    Install,
    CancelInstall,
    Download { model: String },
    CancelDownload,
    Start { model: String },
    Activate { model: String },
    Stop,
    Rollback { model: String },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Ollama,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeState {
    Unsupported,
    Unchecked,
    Unavailable,
    Available,
    Connected,
    Error,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct InstalledModel {
    pub tag: String,
    pub digest: String,
    pub bytes: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CatalogueModel {
    pub tag: String,
    pub publisher: String,
    pub licence: String,
    pub source: String,
    pub download_bytes: u64,
    pub context_tokens: u32,
    pub memory_bytes: u64,
    #[serde(default)]
    pub fit: MemoryFit,
    pub tools_declared: bool,
    pub tools_verified: bool,
    pub manifest_digest: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CatalogueSource {
    pub repository: String,
    pub revision: String,
    pub licence: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CatalogueFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CataloguePackage {
    #[serde(flatten)]
    pub source: CatalogueSource,
    pub files: Vec<CatalogueFile>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FitProfile {
    Gpu {
        cards: u8,
        vram_gib: u16,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        split_percent: Vec<u8>,
    },
    Ram {
        ram_gib: u16,
    },
    Unified {
        ram_gib: u16,
    },
    Server {
        ram_gib: u16,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ReviewedModel {
    pub name: String,
    pub model: CatalogueSource,
    pub variant: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    pub context_tokens: u32,
    pub profiles: Vec<FitProfile>,
    pub packages: Vec<CataloguePackage>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LicenceExclusion {
    pub name: String,
    pub sources: Vec<CatalogueSource>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFit {
    #[default]
    Unknown,
    Fits,
    Tight,
    Insufficient,
}

#[derive(Serialize, Deserialize)]
pub struct ReviewedFit {
    pub fit: MemoryFit,
    pub placements: Vec<MemoryFit>,
}

#[derive(Serialize, Deserialize)]
pub struct GpuMemory {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Problem {
    Runtime,
    Deadline,
    InvalidResponse,
    StoreUnknown,
    StoreUnreadable { path: String },
    DiskShortage { required: u64, available: u64 },
    ModelMissing,
    AlreadyInstalled,
    CloudModel,
    CatalogueChanged,
    ReplyLimit,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Pull,
    Try,
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Cancelling,
    Cancelled,
    Failed,
    Succeeded,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: JobKind,
    pub state: JobState,
    pub tag: String,
    pub completed_bytes: u64,
    pub total_bytes: u64,
    pub reply: String,
    pub problem: Option<Problem>,
}

#[derive(Serialize, Deserialize)]
pub struct View {
    pub runtime: Runtime,
    pub state: RuntimeState,
    pub version: Option<String>,
    pub models: Vec<InstalledModel>,
    pub ram_available_bytes: Option<u64>,
    pub vram_available_bytes: Option<u64>,
    pub catalogue: Vec<CatalogueModel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewed_catalogue: Vec<ReviewedModel>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviewed_fit: BTreeMap<String, ReviewedFit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpu_memory: Vec<GpuMemory>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub licence_exclusions: Vec<LicenceExclusion>,
    pub job: Option<Job>,
    pub problem: Option<Problem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) managed: Option<crate::local_models::ManagedView>,
    /// local-engines.md 2.1. Older cores omit it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub engines: Vec<Engine>,
    /// local-engines.md 2.2 and 11.1. None until core first reads the list, then always sent:
    /// an empty list means the platform read no card. Older cores omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<Device>>,
    /// local-engines.md 11.4. Older cores omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_kept_free: Option<GpuKeptFree>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub using_managed: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::present_nullable"
    )]
    pub(crate) llama: Option<Option<crate::local_models::LlamaView>>,
}

/// An engine that serves a local model (local-engines.md 2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineId {
    Ollama,
    LlamaServer,
    Strata,
    Vllm,
}

/// The engines that the `engine` action drives. Ollama and llama-server keep their own actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServingEngine {
    Strata,
    Vllm,
}

/// The host, in the names of the Strata tuples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnginePlatform {
    #[serde(rename = "linux-x86_64")]
    LinuxX86_64,
    #[serde(rename = "linux-arm64")]
    LinuxArm64,
    #[serde(rename = "macos-arm64")]
    MacosArm64,
    #[serde(rename = "windows-x86_64")]
    WindowsX86_64,
}

/// The compute stack of an engine build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineBackend {
    Cpu,
    Cuda13,
    Hip,
    Metal,
    Rocm,
    Vulkan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineInstall {
    NotInstalled,
    Installing,
    Staged,
    Installed,
}

/// The supervisor's `ProcessState` of the engine's slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineProcess {
    Stopped,
    Running,
    Crashed,
    Failed,
}

/// `Verified` needs live evidence on that OS, backend and card (local-engines.md, rules).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineGpu {
    #[serde(rename = "none")]
    NoGpu,
    VerificationPending,
    Verified,
}

/// Why a row cannot install or run here (local-engines.md 2.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case", deny_unknown_fields)]
pub enum EngineRefusal {
    NoAdapter,
    UnsupportedSystem,
    NoPackage,
    IncompatibleGlibc,
    AmdgpuUnavailable,
    KfdAccess,
    RenderNodeAccess,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Engine {
    pub engine: EngineId,
    pub platform: EnginePlatform,
    pub backend: Option<EngineBackend>,
    pub install: EngineInstall,
    pub version: Option<String>,
    pub process: EngineProcess,
    pub cpu_fallback: bool,
    pub gpu: EngineGpu,
    pub refusal: Option<EngineRefusal>,
    /// The catalogue models that a start would take from the disk; absent for a row that keeps
    /// no models of its own, and from an older core.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startable_models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<EnginePlacement>,
    /// The running or last install of this row's build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<crate::runtime_packages::InstallProgress>,
    /// Why the last failed command of this row failed (local-engines.md 11.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<EngineFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<EngineTransition>,
    /// The catalogue name of the model that runs or starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The context in tokens that the running launch serves (local-engines.md 11.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub served_context: Option<u32>,
    /// The staged build failed to start in this core and Run skips it (local-engines.md 11.1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub update_failed: bool,
}

/// A failure of the package store or the supervisor, or a memory refusal (local-engines.md 11.3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EngineFailure {
    Runtime(crate::runtime_packages::Failure),
    GpuMemory(GpuMemoryRefusal),
}

impl From<crate::runtime_packages::Failure> for EngineFailure {
    fn from(failure: crate::runtime_packages::Failure) -> Self {
        Self::Runtime(failure)
    }
}

/// A card launch that core refuses for card memory (local-engines.md 5.1 and 11.3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case", deny_unknown_fields)]
pub enum GpuMemoryRefusal {
    /// The card that lacks the most; all three numbers are bytes.
    GpuMemoryShortage {
        device: String,
        /// What has to be free on the card, with what is kept free at the start.
        required: u64,
        /// The words say "about" before `required` while this is true.
        required_is_estimate: bool,
        available: u64,
        total: u64,
    },
    /// A chosen card without a reading (local-engines.md 2.2).
    GpuMemoryUnknown { device: String },
}

/// What a card launch keeps free at the start, in bytes (local-engines.md 11.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuKeptFree {
    pub with_screen_bytes: u64,
    pub without_screen_bytes: u64,
}

/// The command in progress on a row, as for the managed runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineTransition {
    Starting,
    Stopping,
    RollingBack,
}

/// A GPU the host reports (local-engines.md 2.2). `id` stays the same across restarts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: String,
    /// The backends the card can run; empty when the platform cannot tell.
    pub backends: Vec<EngineBackend>,
    pub name: String,
    pub total_bytes: u64,
    pub available_bytes: Option<u64>,
    pub unified: bool,
}

/// Device ids in rank order; an empty list is the CPU (local-engines.md 2.3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub devices: Vec<String>,
    pub tensor_parallel: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnginePlacement {
    pub requested: Option<Placement>,
    pub effective: Option<Placement>,
    pub refusal: Option<PlacementRefusal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlacementRefusal {
    UnknownDevice,
    /// A chosen device does not list the backend of the row.
    BackendUnsupported,
    TensorParallelUnsupported,
    DeviceCount,
    /// An empty device list on a row without a CPU path.
    NoCpuPath,
    Shards,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EngineCommand {
    Install,
    CancelInstall,
    Start {
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placement: Option<Placement>,
        /// Try the staged build that failed to start in this core again (local-engines.md 4).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retry_failed: bool,
    },
    Stop,
    Rollback,
}
