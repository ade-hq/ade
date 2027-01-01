//! Control feature wire types (control.md §§3–9).

use serde::{Deserialize, Serialize};

use super::{
    accounts::{AccountKind, AccountOverage, PaidElsewhere},
    agents::{
        AccountClient, AdapterAgentMode, AdapterLimit, AdapterRole, AdapterState, StopOutcome,
    },
    common::{Error, Principal, Seq, Timestamp, Uuid7},
    projects::Project,
    strictness::{StrictnessSource, StrictnessStep},
    tasks::{TaskCiChecks, TaskVendor},
    terminals::{State, Terminal},
};

pub const FEATURE: &str = "control";
pub(crate) const COMPACTION_OP: &str = "adapter.compaction_context";

pub(crate) const PHONE_OPS: &[&str] = &[
    "control.approval.list",
    "control.approval.decide",
    "control.session.list",
    "control.session.end",
    "control.overage.list",
    "control.overage.set",
    "role.set_control",
    "project.set_agent_mode",
    "role.keep",
    "role.reap",
    "terminal.read",
    "terminal.wait",
];

wire_enum!(ControlSet {
    Pm,
    Lead,
    Duty,
    Worker,
    Reviewer,
    Agent
});
wire_enum!(ControlSessionSet { Pm, Lead, Duty });
wire_enum!(ControlOverage { Possible, Unknown });
wire_enum!(ControlLaunchState {
    Spawned,
    BriefRunning,
    Exited,
    Unverified
});
wire_enum!(ControlLaunchReason { NoReport, NoSource });
wire_enum!(ControlApprovalReason {
    ApiAccount,
    // The settings or the environment name another payer, so nobody can say who pays.
    PayerUnknown,
    OverageAccount,
    UnmeasuredLimit,
    StandingRole,
    ExternalWorktree,
    IgnoredFiles,
    CliWrite,
    CliSession,
    LocalServer,
    Strictness
});
// How a role that no command waits for comes to read its letter (control.md 5.2).
wire_enum!(ControlApprovalLetter {
    Woken,
    Stopped,
    Unwoken,
    Later
});
wire_enum!(ControlApprovalState {
    Pending,
    Approved,
    Denied,
    Used,
    Expired
});
wire_enum!(ControlDecision { Approve, Deny });
wire_enum!(ControlCondition {
    LaunchSettled,
    BriefRunning,
    TurnEnded,
    AtRest,
    NeedsOwner,
    Ended
});
wire_enum!(ControlScreen { Normal, Alternate });
wire_enum!(ControlSubmission {
    Confirmed,
    Unconfirmed
});
wire_enum!(ControlKeepReason {
    Kept,
    Standing,
    TaskOpen,
    OwnerStarted,
    NoTask,
    Working,
    DraftPossible,
    NeedsOwner,
    NoSource,
    Waiting,
    Background,
    Busy,
    Failed,
    Gone
});
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlPermissionReason {
    NotInSet,
    OutsideScope,
    #[serde(rename = "self")]
    OwnRole,
    OwnerOnly,
    CapabilityRequired,
    UiConfirmationRequired,
    SandboxSetByOwner,
    SandboxSetByOther,
}
wire_enum!(ControlAuthenticationReason {
    CapabilityUnknown,
    CapabilityRequired,
    SessionUnknown,
    PeerGone,
    PeerUnidentified,
    ControlUnavailable
});
wire_enum!(ControlApprovalInvalidReason {
    Pending,
    Denied,
    Expired,
    Used,
    Mismatch,
    TermsChanged,
    Unknown
});
wire_enum!(ControlUnavailableCause {
    NoContainment,
    Platform
});
wire_enum!(ControlNotIdleReason {
    Working,
    DraftPossible,
    NeedsOwner,
    NoSource
});

impl ControlSet {
    pub(crate) fn for_owner_key(key: &str) -> Self {
        match key {
            "pm" => Self::Pm,
            "lead" => Self::Lead,
            "agent" => Self::Agent,
            _ => Self::Worker,
        }
    }
}

impl TryFrom<AccountOverage> for ControlOverage {
    type Error = ();

    fn try_from(value: AccountOverage) -> Result<Self, Self::Error> {
        match value {
            AccountOverage::Possible => Ok(Self::Possible),
            AccountOverage::Unknown => Ok(Self::Unknown),
            AccountOverage::None => Err(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlStartedBy {
    Owner,
    Cli,
    Role { role_id: Uuid7 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlRequester {
    Role {
        role_id: Uuid7,
        key: String,
        title: String,
    },
    Cli {
        #[serde(skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlReceiptRequester {
    Role { role_id: Uuid7 },
    Session { name: String, project_id: Uuid7 },
    Outside,
}

// Optional wire members are omitted, while nullable members are sent explicitly.
macro_rules! wire_struct {
    ($name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $($(#[$attr])* pub $field: $ty,)*
        }
    };
}

wire_struct!(ControlAvailability {
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<ControlUnavailableCause>,
});
wire_struct!(ControlStart { set: ControlSet });
wire_struct!(ControlKeep { #[serde(deserialize_with = "Deserialize::deserialize")] until: Option<Timestamp> });
wire_struct!(ControlRole {
    set: ControlSet,
    started_by: ControlStartedBy,
    keep: Option<ControlKeep>,
    launch: Option<ControlLaunch>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    idle_compaction: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restart_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    corrections_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compaction: Option<CompactionEvidence>,
    /// The client that a person chose for the role. Omitted when the plan chooses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chosen_client: Option<AccountClient>,
    /// The running agent has handed its task in and the core, which keeps that stop itself, has
    /// not stopped it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    runs_after_hand_in: bool,
});

wire_struct!(CompactionEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    context_used_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reread: Option<CompactionReread>,
});

impl ControlRole {
    pub(crate) fn owner(set: ControlSet) -> Self {
        Self {
            set,
            started_by: ControlStartedBy::Owner,
            keep: None,
            launch: None,
            idle_compaction: false,
            restart_path: None,
            corrections_path: None,
            compaction: None,
            chosen_client: None,
            runs_after_hand_in: false,
        }
    }
}

wire_struct!(ControlLaunch {
    generation: u64,
    state: ControlLaunchState,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<ControlLaunchReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<String>,
    spawned_at: Timestamp,
    at: Timestamp,
});

wire_struct!(ControlConsent {
    account_id: Uuid7,
    overage: ControlOverage,
    consented_at: Timestamp,
    in_force: bool
});
wire_struct!(ControlSession {
    name: String,
    project_id: Uuid7,
    set: ControlSessionSet,
    created_at: Timestamp,
    expires_at: Timestamp
});
/// The step a PM proposes for a branch or for a task (strictness.md 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlStrictness {
    /// The branch, or the one the task is merged into.
    pub branch: String,
    /// Its own step now. `null`: it inherits.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub from: Option<StrictnessStep>,
    /// What counts there now: `from`, else what it inherits. `null`: no step.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub before: Option<StrictnessStep>,
    /// `null`: it inherits again.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub step: Option<StrictnessStep>,
    /// What counts there after a yes: `step`, else what it inherits. `null`: no step.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub after: Option<StrictnessStep>,
    /// The task whose own step is proposed. Absent: the step is the branch's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<ControlTaskStep>,
}

/// What a proposed step of a task binds besides the steps themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlTaskStep {
    pub task_id: Uuid7,
    pub key: String,
    /// Where `before` comes from. Absent: no step counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_source: Option<StrictnessSource>,
    /// Where `after` comes from. Absent: no step counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_source: Option<StrictnessSource>,
    /// The checks the merge waits for after a yes.
    pub checks: TaskCiChecks,
    /// Those of `checks` that only the branch asks for. Absent: it adds none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_checks: Option<TaskCiChecks>,
}
// A review by the maker of the work, where the step asks for another maker (strictness.md 2).
wire_struct!(ControlSameMaker {
    task_id: Uuid7,
    key: String,
    title: String,
    vendors: Vec<TaskVendor>,
    why: String
});
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlTerms {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<super::agents::LocalDestination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<super::agents::SandboxMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_by: Option<super::agents::SandboxAuthority>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<ControlSet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    /// The role opens in "Write in Dialogue".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_kind: Option<AccountKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overage: Option<AccountOverage>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::present_nullable"
    )]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::present_nullable"
    )]
    pub effort: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strictness: Option<ControlStrictness>,
    /// What `payer_unknown` is for: the file or the variable by its name, never a value from there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paid_elsewhere: Option<PaidElsewhere>,
}
wire_struct!(ControlIgnoredGroup {
    path: String,
    files: u64
});
wire_struct!(ControlIgnored { count: u64, groups: Vec<ControlIgnoredGroup>, truncated: bool });
wire_struct!(ControlReplaces {
    created_at: Timestamp,
    open_tasks: u64
});
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlApprovalSubject {
    pub terms: ControlTerms,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored: Option<ControlIgnored>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_expires_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<ControlReplaces>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_maker: Option<ControlSameMaker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_truncated: Option<bool>,
}
wire_struct!(ControlApproval {
    id: Uuid7, project_id: Option<Uuid7>, requester: ControlRequester, op: String,
    reasons: Vec<ControlApprovalReason>, subject: ControlApprovalSubject, state: ControlApprovalState,
    created_at: Timestamp, expires_at: Timestamp, decided_at: Option<Timestamp>,
});
wire_struct!(ControlProject {
    id: Uuid7, key: String, name: String, path: String, default_branch: Option<String>,
    agent_mode: AdapterAgentMode,
});
wire_struct!(ControlOperation {
    op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    ask: Option<bool>,
});
wire_struct!(ContextResult { principal: Principal, project: Option<ControlProject>, role: Option<AdapterRole>, operations: Vec<ControlOperation> });
wire_struct!(ApprovalWaitArgs {
    approval_id: Uuid7,
    wait_ms: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>
});
wire_struct!(ApprovalListArgs { #[serde(skip_serializing_if = "Option::is_none")] project_id: Option<Uuid7> });
wire_struct!(ApprovalDecideArgs {
    approval_id: Uuid7,
    decision: ControlDecision
});
wire_struct!(ApprovalResult {
    approval: ControlApproval
});
wire_struct!(ApprovalDecideResult {
    approval: ControlApproval,
    #[serde(skip_serializing_if = "Option::is_none")]
    letter: Option<ControlApprovalLetter>
});
wire_struct!(ApprovalListResult { approvals: Vec<ControlApproval> });
wire_struct!(OverageListArgs { project_id: Uuid7 });
wire_struct!(OverageSetArgs {
    project_id: Uuid7,
    account_id: Uuid7,
    allowed: bool
});
wire_struct!(OverageResult { consents: Vec<ControlConsent> });
wire_struct!(SessionOpenArgs {
    name: String,
    project_id: Uuid7,
    set: ControlSessionSet
});
// Contains the proof, so do not implement Debug.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionOpenResult {
    pub session: ControlSession,
    pub proof: String,
}
wire_struct!(SessionEndArgs { name: String });
wire_struct!(SessionResult {
    session: ControlSession
});
wire_struct!(SessionListResult { sessions: Vec<ControlSession> });
wire_struct!(SessionUpdated {
    session: ControlSession,
    ended: bool
});
wire_struct!(SetControlArgs {
    role_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    set: Option<ControlSet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    idle_compaction: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    corrections_path: Option<String>,
});
wire_enum!(CompactionStatus {
    Prepared,
    Partial,
    Unavailable
});
// How a role's last compaction went: what the hook's answer said, or `missed` when none was given.
wire_enum!(CompactionReread {
    Prepared,
    Partial,
    Unavailable,
    Missed
});
impl From<CompactionStatus> for CompactionReread {
    fn from(status: CompactionStatus) -> Self {
        match status {
            CompactionStatus::Prepared => Self::Prepared,
            CompactionStatus::Partial => Self::Partial,
            CompactionStatus::Unavailable => Self::Unavailable,
        }
    }
}
wire_enum!(CompactionTrigger { Auto, Manual });
wire_enum!(CompactionSource { Compact });
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompactionEvent {
    PreCompact,
    SessionStart,
}
wire_struct!(CompactionContextArgs {
    terminal_id: Uuid7,
    generation: u64,
    session_id: String,
    event: CompactionEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    trigger: Option<CompactionTrigger>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<CompactionSource>,
});
wire_struct!(CompactionContextResult {
    status: CompactionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
});
wire_struct!(RoleResult { role: AdapterRole });
wire_struct!(KeepArgs {
    role_id: Uuid7, keep: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<Timestamp>,
});
wire_struct!(ReapArgs {
    project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    role_ids: Option<Vec<Uuid7>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dry_run: Option<bool>,
});
wire_struct!(ControlReaped { role_id: Uuid7, key: String, worktree_id: Option<Uuid7>, outcome: StopOutcome });
wire_struct!(ControlKept {
    role_id: Uuid7, key: String, reason: ControlKeepReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_since: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Error>,
});
wire_struct!(ReapResult { reaped: Vec<ControlReaped>, kept: Vec<ControlKept>, more: bool });
wire_struct!(SetAgentModeArgs {
    project_id: Uuid7,
    mode: AdapterAgentMode
});
wire_struct!(SetAgentModeResult { project: Project });
wire_struct!(ReadArgs { terminal_id: Uuid7, #[serde(skip_serializing_if = "Option::is_none")] lines: Option<u16> });
wire_struct!(ReadResult { terminal: Terminal, seq: Seq, screen: ControlScreen, lines: Vec<String>, truncated: bool });
wire_struct!(SendArgs {
    terminal_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    expect_generation: Option<u64>,
    text: String,
});
wire_struct!(SendResult {
    terminal_id: Uuid7, generation: u64, sent_at: Timestamp, submission: ControlSubmission,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
});
wire_struct!(ControlWatch {
    terminal_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<Timestamp>,
});
wire_struct!(WaitArgs { watch: Vec<ControlWatch>, until: Vec<ControlCondition>, wait_ms: u32 });
wire_struct!(ControlMet {
    terminal_id: Uuid7,
    generation: u64,
    condition: ControlCondition,
    at: Timestamp
});
wire_struct!(ControlTab {
    terminal_id: Uuid7, generation: u64, state: State, agent_state: Option<AdapterState>,
    launch: Option<ControlLaunch>, at_rest: Option<bool>, last_error: Option<String>, limit: Option<AdapterLimit>,
});
wire_struct!(WaitResult { met: Vec<ControlMet>, tabs: Vec<ControlTab>, as_of: Timestamp });

wire_struct!(ApprovalRequiredDetails { approval_id: Uuid7, reasons: Vec<ControlApprovalReason>, expires_at: Timestamp });
wire_struct!(ApprovalInvalidDetails {
    approval_id: Uuid7, reason: ControlApprovalInvalidReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<Vec<String>>,
});
wire_struct!(SessionExpiredDetails { name: String });

pub(crate) fn strip_result(result: &mut super::JsonObject) {
    if let Some(role) = result
        .get_mut("role")
        .and_then(serde_json::Value::as_object_mut)
    {
        role.remove("control");
    }
    if let Some(roles) = result
        .get_mut("roles")
        .and_then(serde_json::Value::as_array_mut)
    {
        for role in roles
            .iter_mut()
            .filter_map(serde_json::Value::as_object_mut)
        {
            role.remove("control");
        }
    }
}

pub(crate) fn filter_operation(
    operation: &mut super::common::Operation,
    control: bool,
    local_owner: bool,
) {
    if let super::common::OperationOutcome::Succeeded { result } = &mut operation.outcome {
        if !control {
            strip_result(result);
        } else if !local_owner {
            strip_compaction_paths(result);
        }
    }
}

pub(crate) fn strip_compaction_paths(result: &mut super::JsonObject) {
    fn redact(role: &mut serde_json::Value) {
        if let Some(control) = role
            .get_mut("control")
            .and_then(serde_json::Value::as_object_mut)
        {
            control.remove("restart_path");
            control.remove("corrections_path");
        }
    }
    if let Some(role) = result.get_mut("role") {
        redact(role);
    }
    if let Some(roles) = result
        .get_mut("roles")
        .and_then(serde_json::Value::as_array_mut)
    {
        roles.iter_mut().for_each(redact);
    }
}
