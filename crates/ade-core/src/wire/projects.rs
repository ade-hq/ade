use serde::{Deserialize, Serialize};

use super::{common::Uuid7, envelope::Success};

wire_enum!(ProjectState {
    Ok,
    Missing,
    NotARepository,
    IdentityChanged
});
wire_enum!(RegisterOutcome {
    Registered,
    Restored,
    Relocated
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectOrigin {
    Local,
    Invited { inviter_installation_id: Uuid7 },
    Sandbox,
}

impl ProjectOrigin {
    pub(crate) fn public(&self) -> Self {
        match self {
            Self::Sandbox => Self::Local,
            other => other.clone(),
        }
    }

    pub(crate) fn sandbox(&self) -> Option<bool> {
        matches!(self, Self::Sandbox).then_some(true)
    }

    pub(crate) fn agent_mode(&self) -> Option<super::agents::AdapterAgentMode> {
        self.sandbox()
            .map(|_| super::agents::AdapterAgentMode::Team)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: Uuid7,
    pub key: String,
    pub name: String,
    pub path: String,
    pub canonical_path: String,
    pub common_dir: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub default_branch: Option<String>,
    pub state: ProjectState,
    /// Absent in operation results recorded before schema v2.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<ProjectOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_mode: Option<super::agents::AdapterAgentMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
    pub summary: ProjectSummary,
    pub added_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub worktrees: WorktreeCounts,
    pub terminals: TerminalCounts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCounts {
    pub total: u64,
    pub sibling: u64,
    pub external: u64,
    pub missing: u64,
    pub possible_survivors: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalCounts {
    pub running: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListResult {
    pub root: String,
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterArgs {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterResult {
    pub project: Project,
    pub outcome: RegisterOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveArgs {
    pub project_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveResult {
    pub project_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxRemoveArgs {
    pub project_id: Uuid7,
    pub confirm_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxCreateResult {
    pub project: Project,
}

pub type ListResponse = Success<ListResult>;
pub type RegisterResponse = Success<RegisterResult>;
pub type RemoveResponse = Success<RemoveResult>;
pub type SandboxCreateResponse = Success<SandboxCreateResult>;
