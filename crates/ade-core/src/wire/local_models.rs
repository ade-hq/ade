use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Refresh,
    Connect,
    Disconnect,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFit {
    #[default]
    Unknown,
    Fits,
    Tight,
    Insufficient,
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
    pub job: Option<Job>,
    pub problem: Option<Problem>,
}
