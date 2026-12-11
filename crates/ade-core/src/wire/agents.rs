//! Protocol types for the optional agents feature.

use serde::{Deserialize, Serialize};

use super::{
    JsonObject,
    accounts::AccountGateStop,
    common::{Seq, Size, Timestamp, Uuid7},
    envelope::{NotificationTag, Success},
    present_nullable,
    terminals::Terminal,
};

pub const FEATURE: &str = "agents";
pub const REPORT_OP: &str = "adapter.report";
pub(crate) const OPS: &[&str] = &[
    "agent.start",
    "agent.relaunch",
    "agent.stop",
    "agent.usage",
    "role.list",
    "role.remove",
    "dialogue.read",
];
pub const MAX_REPORT_BYTES: usize = 256 * 1024;

wire_enum!(AccountClient {
    ClaudeCode,
    Codex,
    QwenCode,
    Antigravity
});
wire_enum!(AdapterAgentMode { Single, Team });
wire_enum!(AdapterSessionMode { New, Resume });
wire_enum!(AdapterVerification {
    Pending,
    Verified,
    Unverified
});
wire_enum!(AdapterBoundBy { Launch, Transition });
wire_enum!(AdapterState {
    Starting,
    Running,
    WaitingInput,
    WaitingApproval,
    AtLimit,
    Ended,
    Unknown
});
wire_enum!(AdapterRoleState {
    Starting,
    Running,
    WaitingInput,
    WaitingApproval,
    AtLimit,
    Ended,
    Unknown,
    NeverStarted
});
wire_enum!(AdapterLimitKind {
    UsageLimit,
    RateLimit,
    CreditsDepleted,
    SpendLimit,
    Unknown
});
wire_enum!(AdapterLimitSource {
    Forwarder,
    SessionFile,
    AccountReading
});
wire_enum!(AdapterUsageSource {
    Transcript,
    SessionFile,
    Statusline,
    Hook
});
wire_enum!(AdapterNote {
    HooksDisabled,
    HooksPending,
    LaunchShape,
    UnsupportedVersion,
    SessionPending,
    SessionUnverified,
    ResumeUnconfirmed,
    ResumeFailed,
    LeaseHeld,
    UsageUnreadable
});
wire_enum!(AdapterErrorCode {
    RoleRunning,
    SingleAgentProject,
    NotResumable,
    SessionBusy,
    RoleTab,
    NotIdle
});
wire_enum!(AdapterReportSource {
    ClaudeHook,
    ClaudeStatusline,
    CodexNotify,
    CodexHook,
    QwenHook,
    AntigravityHook
});
wire_enum!(StopOutcome {
    Graceful,
    Forced,
    AlreadyExited
});

impl AdapterReportSource {
    pub(crate) fn client(self) -> AccountClient {
        match self {
            Self::ClaudeHook | Self::ClaudeStatusline => AccountClient::ClaudeCode,
            Self::CodexNotify | Self::CodexHook => AccountClient::Codex,
            Self::QwenHook => AccountClient::QwenCode,
            Self::AntigravityHook => AccountClient::Antigravity,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterSession {
    pub client: AccountClient,
    pub id: Option<String>,
    pub bound_by: Option<AdapterBoundBy>,
    pub verification: AdapterVerification,
    pub resumable: bool,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub bound_at: Option<Option<Timestamp>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterLimit {
    pub kind: AdapterLimitKind,
    pub resets_at: Option<Timestamp>,
    pub source: AdapterLimitSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterTokens {
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterBinding {
    pub role_id: Uuid7,
    pub client: AccountClient,
    pub session_mode: AdapterSessionMode,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub session: AdapterSession,
    pub state: AdapterState,
    pub state_since: Timestamp,
    pub idle_confirmed_at: Option<Timestamp>,
    pub limit: Option<AdapterLimit>,
    pub last_error: Option<String>,
    pub usage: Option<AdapterTokens>,
    pub notes: Vec<AdapterNote>,
    /// Omitted unless a ceiling or a project share stopped this generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_stop: Option<AccountGateStop>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterRole {
    pub id: Uuid7,
    pub project_id: Uuid7,
    pub key: String,
    pub title: String,
    pub client: AccountClient,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub worktree_id: Option<Uuid7>,
    pub terminal_id: Option<Uuid7>,
    pub session: Option<AdapterSession>,
    pub history: Vec<AdapterSession>,
    pub state: AdapterRoleState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AdapterTokens>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub removed_at: Option<Timestamp>,
    /// Feature `create_project`: why a standing role waits (projects.md 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<super::projects::CreateStanding>,
    /// Feature `create_project`: a first prompt is stored for the first start. Never the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_prompt_set: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdapterCwd {
    Worktree { worktree_id: Uuid7 },
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleName {
    pub key: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartArgs {
    pub project_id: Uuid7,
    pub role: RoleName,
    pub client: AccountClient,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<AdapterCwd>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelaunchArgs {
    pub role_id: Uuid7,
    pub expect_generation: u64,
    pub session: AdapterSessionMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopArgs {
    pub role_id: Uuid7,
    pub expect_generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchResult {
    pub role: AdapterRole,
    pub terminal: Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopResult {
    pub role: AdapterRole,
    pub terminal: Terminal,
    pub outcome: StopOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleListArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_removed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleListResult {
    pub roles: Vec<AdapterRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleRemoveArgs {
    pub role_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportArgs {
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub source: AdapterReportSource,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub event: Option<String>,
    pub payload: JsonObject,
    pub truncated: bool,
    pub payload_bytes: u64,
    /// `codex_hook`: the forwarder's parent, the Codex process that ran the hook (homes.md 3.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<ReportHost>,
}

/// A process by id and start time (`/proc/<pid>/stat` field 22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportHost {
    pub pid: u32,
    pub start: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportOp {
    #[serde(rename = "adapter.report")]
    Report,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportNotification {
    pub t: NotificationTag,
    pub op: ReportOp,
    pub args: ReportArgs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageKey {
    pub hour: Timestamp,
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub session_id: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageArgs {
    pub from: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<UsageKey>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageBucket {
    pub project_id: Uuid7,
    pub role_id: Uuid7,
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub client: AccountClient,
    pub account_id: Option<Uuid7>,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub hour: Timestamp,
    pub tokens: AdapterTokens,
    pub cost_usd_estimate: Option<f64>,
    pub source: AdapterUsageSource,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageResult {
    pub buckets: Vec<UsageBucket>,
    pub next: Option<UsageKey>,
}

pub type StartResponse = Success<LaunchResult>;
pub type RelaunchResponse = Success<LaunchResult>;
pub type StopResponse = Success<StopResult>;
pub type RoleListResponse = Success<RoleListResult>;
pub type RoleRemoveResponse = Success<RoleRemoveArgs>;
pub type UsageResponse = Success<UsageResult>;

wire_enum!(DialogueUnavailable {
    SessionPending,
    SessionUnverified,
    UnsupportedClient,
    FileMissing,
    FileUnreadable
});
wire_enum!(DialogueState {
    Available,
    Unavailable
});
wire_enum!(DialogueRole { User, Assistant });

/// One thing the agent CLI's own record says (adapters.md 13.1). `offset` is the
/// byte offset of the record's line and `n` the item's index within that line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DialogueItem {
    Message {
        offset: Seq,
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        role: DialogueRole,
        text: String,
        truncated: bool,
    },
    ToolCall {
        offset: Seq,
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        call_id: String,
        name: String,
        summary: String,
    },
    ToolResult {
        offset: Seq,
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        call_id: String,
        text: String,
        truncated: bool,
        is_error: bool,
    },
    Error {
        offset: Seq,
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        text: String,
    },
}

impl DialogueItem {
    pub fn offset(&self) -> Seq {
        match self {
            Self::Message { offset, .. }
            | Self::ToolCall { offset, .. }
            | Self::ToolResult { offset, .. }
            | Self::Error { offset, .. } => *offset,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueReadArgs {
    pub terminal_id: Uuid7,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Seq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Seq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `state` available carries the file's part; unavailable carries `reason` only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueReadResult {
    pub state: DialogueState,
    pub client: AccountClient,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<DialogueUnavailable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<DialogueItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Seq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<Seq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Seq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<bool>,
}

impl DialogueReadResult {
    pub fn unavailable(client: AccountClient, reason: DialogueUnavailable) -> Self {
        Self {
            state: DialogueState::Unavailable,
            client,
            reason: Some(reason),
            session_id: None,
            generation: None,
            items: None,
            start: None,
            end: None,
            size: None,
            older: None,
            more: None,
        }
    }
}

pub type DialogueReadResponse = Success<DialogueReadResult>;

/// `terminal.dialogue_updated` (adapters.md 13.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueUpdated {
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub size: Seq,
}
