use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    common::{Timestamp, Uuid7},
    envelope::Success,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
        #[serde(skip_serializing_if = "Option::is_none")]
        attribution: Option<LoadAttribution>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadAttribution {
    pub projects: Vec<ProjectLoad>,
    pub unassigned: ProcessLoad,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adehq: Option<ProcessLoad>,
    pub other: ProcessLoad,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_attribution: Option<MachineRamAttribution>,
}

/// A bounded estimate of the RAM owned by ADE, distinct from per-process RSS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRamAttribution {
    pub projects: BTreeMap<Uuid7, u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adehq_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unassigned_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectLoad {
    pub project_id: Uuid7,
    pub name: String,
    pub load: ProcessLoad,
    pub terminals: Vec<TerminalLoad>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalLoad {
    pub terminal_id: Uuid7,
    pub position: u64,
    pub title: Option<String>,
    pub agent: Option<LoadAgent>,
    pub load: ProcessLoad,
}

wire_enum!(LoadAgent { Claude, Codex });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessLoad {
    pub cpu_hundredths: Option<u16>,
    pub rss_bytes: u64,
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
    /// Started by hand: such a run says nothing about the state of the branch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual: bool,
    /// Started over 14 days ago for an earlier commit than the newest automatic run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old: bool,
    /// On the one run that stands for the project's CI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headline: Option<CiHeadline>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jobs: Option<Vec<CiJob>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiHeadline {
    /// How many other workflows of the branch ended in the same state.
    pub same_state: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiJob {
    pub name: String,
    pub status: CiStatus,
    pub duration_seconds: Option<u64>,
}

pub type ProjectCiResponse = Success<ProjectCi>;
