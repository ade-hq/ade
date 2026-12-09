use serde::{Deserialize, Serialize};

use super::{
    common::{Timestamp, Uuid7},
    envelope::Success,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MachineLoad {
    #[default]
    Sampling,
    Unsupported,
    Unavailable,
    Ready {
        cpu_percent: Option<u8>,
        ram_used_bytes: u64,
        ram_total_bytes: u64,
        disk_available_bytes: u64,
        disk_total_bytes: u64,
        load_1m_hundredths: u32,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCiArgs {
    pub project_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProjectCi {
    Loading,
    NotGithub,
    ConnectGithub,
    Unavailable,
    Ready { runs: Vec<CiRun> },
}

wire_enum!(CiStatus {
    Queued,
    Running,
    Passed,
    Failed,
    Skipped,
    Cancelled,
    Neutral,
    Unknown
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiRun {
    pub number: u64,
    pub workflow: String,
    pub branch: String,
    pub head_sha: String,
    pub status: CiStatus,
    pub started_at: Timestamp,
    pub duration_seconds: Option<u64>,
}

pub type ProjectCiResponse = Success<ProjectCi>;
