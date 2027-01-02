use serde::{Deserialize, Serialize};

use super::{
    JsonObject,
    agents::{AccountClient, AdapterAgentMode},
    common::{Error, ErrorCode, Uuid7},
    envelope::Success,
};

pub(crate) const MEMORY_FEATURE: &str = "project_memory_discovery";
pub(crate) const MEMORY_OPS: &[&str] = &["project.memory_preview", "project.memory_confirm"];

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryScope {
    pub project_id: Uuid7,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<Uuid7>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryConfirmArgs {
    pub scope: MemoryScope,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Rules,
    Decisions,
    Corrections,
    Restart,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryState {
    Suggested,
    Connected,
    Sensitive,
    TooLarge,
    Unavailable,
}

#[derive(Serialize, Deserialize)]
pub struct MemoryFile {
    pub path: String,
    pub kind: MemoryKind,
    pub state: MemoryState,
}

#[derive(Serialize, Deserialize)]
pub struct MemoryPreview {
    pub files: Vec<MemoryFile>,
    pub required: Vec<MemoryKind>,
    pub configured: bool,
}

pub(crate) const BRANCHES_FEATURE: &str = "project_branches";
pub(crate) const BRANCHES_READ: &str = "project.branches";
pub(crate) const BRANCH_PREPARE: &str = "project.branch.prepare";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchesArgs {
    pub project_id: Uuid7,
    #[serde(default, skip_serializing_if = "BranchRefresh::is_none")]
    pub refresh: BranchRefresh,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub search: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchRefresh {
    #[default]
    None,
    Open,
    Force,
}

impl BranchRefresh {
    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareBranchArgs {
    pub project_id: Uuid7,
    pub name: String,
    pub remote: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct BranchRow {
    pub name: String,
    pub remote: Option<String>,
    pub last_commit_at: Option<i64>,
    pub is_main: bool,
    pub on_disk: bool,
    pub gone: bool,
}

#[derive(Serialize, Deserialize)]
pub struct BranchRemote {
    pub name: String,
    pub asked_at: Option<i64>,
    pub answered: Option<bool>,
    pub checking: bool,
    pub cut: bool,
}

#[derive(Serialize, Deserialize)]
pub struct BranchesResult {
    pub revision: u64,
    pub branches: Vec<BranchRow>,
    pub remotes: Vec<BranchRemote>,
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchFailure {
    Timeout,
    Offline,
    SignInRequired,
    Gone,
    Failed,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub enum PrepareBranchResult {
    Ready { r#ref: String },
    Refused { reason: BranchFailure },
}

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
    /// Feature `create_project`: the project's creation while it is not done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation: Option<ProjectCreationRef>,
    /// The terminal history of the project's terminals (core-ipc 5.1, 24.1);
    /// a core of an older build does not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_history_lines: Option<u32>,
    /// `true` while the owner's pick policy pauses the project (pick.md); otherwise absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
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
    /// Feature `create_project`: creations that are not done or dismissed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creations: Option<Vec<ProjectCreation>>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsBatchResult {
    pub held_projects: Vec<HeldProject>,
    pub failures: Vec<AgentFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldProject {
    pub project_id: Uuid7,
    pub role_ids: Vec<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentFailure {
    pub role_id: Uuid7,
    pub error: Error<ErrorCode>,
}

pub type ListResponse = Success<ListResult>;
pub type RegisterResponse = Success<RegisterResult>;
pub type RemoveResponse = Success<RemoveResult>;
pub type SandboxCreateResponse = Success<SandboxCreateResult>;

pub const CREATE_FEATURE: &str = "create_project";
pub(crate) const CREATE_OPS: &[&str] = &[
    "project.plan",
    "project.create",
    "project.create_choose_account",
    "project.create_cancel",
    "project.creation_dismiss",
];

wire_enum!(CreationKind { New, Folder, Clone });
wire_enum!(CreateStart { Now, Later });
wire_enum!(StandingArea {
    Development,
    Design,
    Marketing,
    Content,
    Outreach,
    Devops,
    Other
});
wire_enum!(StandingReason {
    Account,
    Channel,
    Schedule,
    Queue,
    Approval,
    // The router kept the role as standing and gave no reason (import.md). No creation asks for it.
    Router
});
wire_enum!(PlanFound {
    None,
    EmptyDir,
    OwnLeftover,
    Repository
});
wire_enum!(CreationStepName {
    Folder,
    Repository,
    Register,
    Roles,
    Start
});
wire_enum!(PlanWriteKind {
    Root,
    Dir,
    GitInit,
    Commit,
    Clone,
    Register,
    Role,
    Start
});
wire_enum!(PlanWriteState { Pending, Done });
wire_enum!(CreationState {
    Running,
    Failed,
    Cancelling,
    Cancelled,
    Done
});
wire_enum!(CreationStepState {
    Pending,
    Running,
    Done,
    Skipped,
    Failed
});
wire_enum!(CreationItemState {
    Pending,
    Done,
    Kept,
    Started,
    StartedLost,
    Failed
});
wire_enum!(CreationNext {
    Retry,
    ChooseAnotherName,
    OpenAsFolder,
    OpenProject,
    ChooseAccount,
    SignIn,
    InstallClient,
    Restart
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CreateCode {
    New,
    Folder { path: String },
    Clone { url: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateStanding {
    pub area: StandingArea,
    pub reason: StandingReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRole {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<super::agents::LocalDestination>,
    pub key: String,
    pub title: String,
    pub client: AccountClient,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    pub start: CreateStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<CreateStanding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The single agent's additional instructions, passed at every launch (adapters.md 4.6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduction: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateArgs {
    pub name: String,
    pub key: String,
    pub code: CreateCode,
    pub agent_mode: AdapterAgentMode,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_up_memory: bool,
    pub roles: Vec<CreateRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseAccount {
    pub key: String,
    pub account_id: Uuid7,
}

/// The request of `project.plan`: the wizard's answers, or a failed creation
/// to plan again, optionally with a new account for one role (projects.md 2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlanArgs {
    New {
        args: CreateArgs,
    },
    Continue {
        #[serde(rename = "continue")]
        creation_id: Uuid7,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choose: Option<ChooseAccount>,
    },
}

/// The request of `project.create`: a new creation, or the continue of a failed one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CreateRequestArgs {
    New {
        args: CreateArgs,
        plan_hash: String,
    },
    Continue {
        #[serde(rename = "continue")]
        creation_id: Uuid7,
        plan_hash: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseAccountArgs {
    pub creation_id: Uuid7,
    pub key: String,
    pub account_id: Uuid7,
    pub plan_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreationArgs {
    pub creation_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanPath {
    pub display: String,
    pub canonical: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRole {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<super::agents::LocalDestination>,
    pub key: String,
    pub title: String,
    pub client: AccountClient,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub account_id: Option<Uuid7>,
    pub start: CreateStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<CreateStanding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduction_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanWrite {
    pub step: CreationStepName,
    pub what: PlanWriteKind,
    pub state: PlanWriteState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanProblem {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    pub details: JsonObject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanIdentity {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRepository {
    pub top_level: String,
    pub top_level_file_id: String,
    pub common_dir: String,
    pub common_dir_file_id: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanMemoryFile {
    pub path: String,
    pub contents: String,
    pub kind: MemoryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatePlan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_id: Option<Uuid7>,
    pub root: PlanPath,
    pub target: PlanPath,
    pub root_missing: bool,
    pub kind: CreationKind,
    pub found: PlanFound,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<PlanIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<PlanRepository>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone_url: Option<String>,
    pub key: String,
    pub name: String,
    pub agent_mode: AdapterAgentMode,
    pub roles: Vec<PlanRole>,
    pub writes: Vec<PlanWrite>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_files: Vec<PlanMemoryFile>,
    pub problems: Vec<PlanProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanResult {
    pub plan: CreatePlan,
    pub plan_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreationItem {
    pub key: String,
    pub state: CreationItemState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreationStep {
    pub step: CreationStepName,
    pub state: CreationStepState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<CreationItem>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreationFailure {
    pub step: CreationStepName,
    pub error: Error,
    pub next: Vec<CreationNext>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCreation {
    pub id: Uuid7,
    pub op_id: Uuid7,
    pub name: String,
    pub key: String,
    pub kind: CreationKind,
    pub path: String,
    pub agent_mode: AdapterAgentMode,
    pub plan_hash: String,
    pub state: CreationState,
    pub steps: Vec<CreationStep>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub project_id: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub failure: Option<CreationFailure>,
    pub left: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCreationRef {
    pub id: Uuid7,
    pub state: CreationState,
    pub step: CreationStepName,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreationResult {
    pub creation: ProjectCreation,
    pub project: Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelResult {
    pub creation: ProjectCreation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DismissResult {
    pub creation_id: Uuid7,
}

pub type PlanResponse = Success<PlanResult>;
pub type CreateResponse = Success<CreationResult>;
pub type CancelResponse = Success<CancelResult>;
pub type DismissResponse = Success<DismissResult>;
