use ade_platform::CanonicalPath;
use serde::{Deserialize, Serialize};

use super::{
    accounts::{
        Account, AccountClient, AccountInstall, AccountMove, AccountMoveBlocked,
        AccountProjectSettings,
    },
    agents::{AdapterRole, DialogueUpdated, RolePermission},
    common::{CoreInfo, Cursor, EnvInfo, Exit, GitInfo, Operation, Seq, StoreInfo, Uuid7},
    envelope::EventTag,
    projects::{Project, ProjectCreation},
    sprints::SprintAction,
    tasks::{TaskMailUpdatedData, TaskUpdatedData},
    telemetry::{MachineLoad, ProjectCi},
    terminals::Terminal,
    usage::UsageChangedData,
    worktrees::{CleanupPass, Worktree},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreData {
    pub core: CoreInfo,
    pub store: StoreInfo,
    pub git: GitInfo,
    pub environment: EnvInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects_root: Option<CanonicalPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_folder_trust: Option<bool>,
    /// What a new role's client may do without asking (control.md 4.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_roles_permission: Option<RolePermission>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionEvent {
    pub t: EventTag,
    pub sub: u32,
    pub ev: Seq,
    #[serde(flatten)]
    pub event: SubscriptionData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", content = "data")]
pub enum SubscriptionData {
    #[serde(rename = "core.updated")]
    CoreUpdated(CoreData),
    #[serde(rename = "machine.load_updated")]
    MachineLoadUpdated(MachineLoad),
    #[serde(rename = "project.added")]
    ProjectAdded { project: Project },
    #[serde(rename = "project.updated")]
    ProjectUpdated { project: Project },
    #[serde(rename = "project.removed")]
    ProjectRemoved { project_id: Uuid7 },
    #[serde(rename = "project.creation.added")]
    ProjectCreationAdded { creation: ProjectCreation },
    #[serde(rename = "project.creation.updated")]
    ProjectCreationUpdated { creation: ProjectCreation },
    #[serde(rename = "project.creation.removed")]
    ProjectCreationRemoved { creation_id: Uuid7 },
    #[serde(rename = "project.ci.updated")]
    ProjectCiUpdated { project_id: Uuid7, ci: ProjectCi },
    #[serde(rename = "project.branches.updated")]
    ProjectBranchesUpdated { project_id: Uuid7, revision: u64 },
    #[serde(rename = "worktree.added")]
    WorktreeAdded { worktree: Worktree },
    #[serde(rename = "worktree.updated")]
    WorktreeUpdated { worktree: Worktree },
    #[serde(rename = "worktree.removed")]
    WorktreeRemoved {
        worktree_id: Uuid7,
        project_id: Uuid7,
    },
    /// Feature `worktree_cleanup`: an automatic pass over the project's folders ended.
    #[serde(rename = "worktree.cleanup.passed")]
    WorktreeCleanupPassed {
        project_id: Uuid7,
        last_pass: CleanupPass,
    },
    #[serde(rename = "terminal.added")]
    TerminalAdded { terminal: Terminal },
    #[serde(rename = "terminal.updated")]
    TerminalUpdated { terminal: Terminal },
    #[serde(rename = "terminal.exited")]
    TerminalExited {
        terminal_id: Uuid7,
        generation: u64,
        exit: Exit,
        final_seq: Seq,
    },
    #[serde(rename = "terminal.dialogue_updated")]
    TerminalDialogueUpdated(DialogueUpdated),
    #[serde(rename = "terminal.removed")]
    TerminalRemoved { terminal_id: Uuid7 },
    #[serde(rename = "operation.updated")]
    OperationUpdated { operation: Operation },
    #[serde(rename = "account.added")]
    AccountAdded { account: Account },
    #[serde(rename = "account.updated")]
    AccountUpdated { account: Account },
    #[serde(rename = "account.client_version.updated")]
    AccountClientVersionUpdated {
        client: AccountClient,
        program: String,
        version: Option<String>,
    },
    #[serde(rename = "account.removed")]
    AccountRemoved { account_id: Uuid7 },
    #[serde(rename = "account.project.updated")]
    AccountProjectUpdated { settings: AccountProjectSettings },
    #[serde(rename = "account.limit_policy.updated")]
    AccountLimitPolicyUpdated {
        project_id: Option<Uuid7>,
        revision: i64,
    },
    #[serde(rename = "account.install.updated")]
    AccountInstallUpdated { install: AccountInstall },
    #[serde(rename = "account.move.updated")]
    AccountMoveUpdated { r#move: AccountMove },
    #[serde(rename = "account.move.blocked")]
    AccountMoveBlocked { block: AccountMoveBlocked },
    #[serde(rename = "account.projection.updated")]
    AccountProjectionUpdated {
        account_id: Uuid7,
        projection: super::accounts::AccountProjectionState,
    },
    #[serde(rename = "role.added")]
    RoleAdded { role: AdapterRole },
    #[serde(rename = "role.updated")]
    RoleUpdated { role: AdapterRole },
    #[serde(rename = "role.removed")]
    RoleRemoved { role_id: Uuid7, project_id: Uuid7 },
    #[serde(rename = "usage.changed")]
    UsageChanged(UsageChangedData),
    #[serde(rename = "usage.limits.updated")]
    UsageLimitsUpdated { account_id: Uuid7 },
    #[serde(rename = "control.approval.updated")]
    ControlApprovalUpdated(super::control::ApprovalResult),
    #[serde(rename = "control.session.updated")]
    ControlSessionUpdated(super::control::SessionUpdated),
    #[serde(rename = "task.updated")]
    TaskUpdated(Box<TaskUpdatedData>),
    #[serde(rename = "sprint.changed")]
    SprintChanged {
        project_id: Uuid7,
        sprint_id: Uuid7,
        action: SprintAction,
    },
    #[serde(rename = "sprint.membership_changed")]
    SprintMembershipChanged { project_id: Uuid7 },
    /// The step of the project or of a branch changed, and with it what its tasks are judged by.
    #[serde(rename = "strictness.updated")]
    StrictnessUpdated { project_id: Uuid7 },
    #[serde(rename = "owner_pages.changed")]
    OwnerPagesChanged { project_id: Uuid7, section: String },
    #[serde(rename = "mail.updated")]
    MailUpdated(Box<TaskMailUpdatedData>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoticeName {
    #[serde(rename = "events.lagged")]
    EventsLagged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionNotice {
    pub t: EventTag,
    pub sub: u32,
    pub name: NoticeName,
    pub data: Lagged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lagged {
    pub cursor: Cursor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamEvent {
    pub t: EventTag,
    pub stream: u32,
    #[serde(flatten)]
    pub event: StreamData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", content = "data")]
pub enum StreamData {
    #[serde(rename = "speech.job")]
    Speech(super::speech::JobEvent),
    #[serde(rename = "stream.snapshot")]
    Snapshot {
        snap: u32,
        seq: Seq,
        generation: u64,
        cols: u16,
        rows: u16,
        encoding: SnapshotEncoding,
        bytes: u32,
    },
    #[serde(rename = "stream.resized")]
    Resized { seq: Seq, cols: u16, rows: u16 },
    #[serde(rename = "stream.size_owner")]
    SizeOwner { owner: bool },
    #[serde(rename = "stream.generation")]
    Generation { seq: Seq, generation: u64 },
    #[serde(rename = "stream.resync")]
    Resync { reason: ResyncReason },
    #[serde(rename = "stream.ended")]
    Ended {
        reason: StreamEndReason,
        final_seq: Seq,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotEncoding {
    #[serde(rename = "vt-replay-1")]
    VtReplay1,
}

wire_enum!(ResyncReason { Lagged });
wire_enum!(StreamEndReason {
    Closed,
    CoreStopping,
    Revoked
});
