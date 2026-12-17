use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub using_managed: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::present_nullable"
    )]
    pub(crate) llama: Option<Option<crate::local_models::LlamaView>>,
}
