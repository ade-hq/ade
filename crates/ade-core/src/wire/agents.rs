//! Protocol types for the optional agents feature.

use serde::{Deserialize, Serialize};

use super::{
    JsonObject,
    accounts::{AccountGateStop, AccountMove},
    common::{Seq, Size, Timestamp, Uuid7},
    envelope::{NotificationTag, Success},
    present, present_nullable,
    terminals::Terminal,
};

pub const FEATURE: &str = "agents";
pub const CODEX_TASK_STARTS_FEATURE: &str = "codex_task_starts";
pub const REPORT_OP: &str = "adapter.report";
pub const PROMPT_CONTEXT_OP: &str = "adapter.prompt_context";
pub const STOP_CONTEXT_OP: &str = "adapter.stop_context";
pub(crate) const OPS: &[&str] = &[
    "agent.start",
    "agent.codex_task_starts",
    "agent.codex_task_start_action",
    "agent.codex_task_setup",
    "agent.relaunch",
    "agent.stop",
    "project.agents.stop_all",
    "project.agents.start_all",
    "agent.usage",
    "agent.client_prompts",
    "agent.local_models",
    "role.list",
    "role.set_sandbox",
    "role.set_profile",
    "role.apply_permission_default",
    "role.remove",
    "dialogue.read",
    "dialogue.configure_codex",
    "dialogue.turn",
    "agent.handover_pack",
    "agent.handover_confirm",
    "role.recovery.set",
    "role.recovery.history",
    "agent.question",
    "agent.answer",
    GO_ON_OP,
];
/// An answer from the page to the question that a tab waits with (core-ipc 4.5.16).
pub(crate) const ANSWER_FEATURE: &str = "agent_answer";
pub(crate) const ANSWER_OPS: &[&str] = &["agent.question", "agent.answer"];
/// The person lets an agent go on whose payer changed during its work (accounts.md 1.7).
pub(crate) const LETTERS_HELD_FEATURE: &str = "letters_held";
pub(crate) const GO_ON_OP: &str = "agent.go_on";
pub(crate) const REFUSED_STARTS_FEATURE: &str = "refused_starts";
pub(crate) const REFUSED_START_OPS: &[&str] =
    &["agent.refused_start.get", "agent.refused_start.dismiss"];

wire_enum!(RefusedAction {
    Start,
    Relaunch,
    Lead
});
wire_enum!(RefusedReason {
    VendorLimitReached,
    VendorLimitUnknown
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedRole {
    pub key: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedAsker {
    pub role_id: Uuid7,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedStart {
    pub refusal_id: Uuid7,
    pub asker: RefusedAsker,
    pub action: RefusedAction,
    pub reason: RefusedReason,
    pub account_id: Uuid7,
    pub account_label: String,
    pub generation: Option<u64>,
    pub at: Timestamp,
    pub resets_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_role: Option<RefusedRole>,
    pub can_start: bool,
    pub needs_person: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefusalIdArgs {
    pub refusal_id: Uuid7,
}

pub const MAX_REPORT_BYTES: usize = 256 * 1024;

/// Which session a hook asks for. `adapter.stop_context` has the same arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptContextArgs {
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub session_id: String,
    /// Only at a `Stop`: the client's id of the turn, where the client does not report each begin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptContextResult {
    pub phone: bool,
    /// The text of an unread `strictness_changed`, for a hook that knows the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// What the agent gets with the begin of its turn, from a role of Antigravity CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopContextResult {
    /// What the agent goes on with in the same turn. Absent: the turn ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

wire_enum!(AccountClient {
    ClaudeCode,
    Codex,
    QwenCode,
    Antigravity,
    OpenCode2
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
    UsageUnreadable,
    OwnershipQuestion,
    OwnershipDeliveryUnconfirmed,
    ManagedDialogue,
    StatuslineUnavailable,
    LanguageNotApplied,
    EndedUnreported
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
    AntigravityHook,
    OpenCode2Server
});
wire_enum!(StopOutcome {
    Graceful,
    Forced,
    AlreadyExited,
    Pending
});

impl AdapterReportSource {
    pub(crate) fn client(self) -> AccountClient {
        AccountClient::REGISTERED
            .into_iter()
            .find(|client| client.definition().report_sources.contains(&self))
            .expect("every report source belongs to a registered client")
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
    /// What ADE asked the client for at this launch, not what the client did with it. Omitted
    /// when it asked for nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<RoleProfile>,
}

/// An OpenCode session that this launch took up goes on with another model than it last ran on
/// (adapters.md 6.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterModelChange {
    pub model: String,
    pub before: String,
    /// `model` is the person's choice in ADE, and else what OpenCode's settings name.
    pub picked: bool,
}

wire_enum!(AnswerLanguage { Ru, En });

/// What the client may do without asking the person.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RolePermission {
    /// As the client's own settings say.
    #[default]
    Default,
    /// The client runs commands and edits files without asking.
    Full,
}

impl RolePermission {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::Default
    }
}

/// What a role's launches ask of its client (control.md 4.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleProfile {
    /// `None`: as the client's own settings say.
    pub answer_language: Option<AnswerLanguage>,
    /// Omitted while it is `default`, as a core before this member answered.
    #[serde(default, skip_serializing_if = "RolePermission::is_default")]
    pub permission: RolePermission,
}

/// A patch over the saved profile: a member left out keeps its value, `null` clears it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleProfileInput {
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub answer_language: Option<Option<AnswerLanguage>>,
    /// `default` clears it, so `null` is no value here.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub permission: Option<RolePermission>,
}

impl RoleProfile {
    /// A role that asks for nothing carries no profile.
    pub(crate) fn kept(self) -> Option<Self> {
        (self != Self::default()).then_some(self)
    }
}

impl RoleProfileInput {
    pub(crate) fn over(self, saved: Option<RoleProfile>) -> RoleProfile {
        let saved = saved.unwrap_or_default();
        RoleProfile {
            answer_language: self.answer_language.unwrap_or(saved.answer_language),
            permission: self.permission.unwrap_or(saved.permission),
        }
    }

    /// Whether the patch asks for something a client has to apply. A clear asks for nothing.
    pub(crate) fn sets_a_value(self) -> bool {
        self.answer_language.flatten().is_some() || self.permission == Some(RolePermission::Full)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetProfileArgs {
    pub role_id: Uuid7,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub answer_language: Option<Option<AnswerLanguage>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub permission: Option<RolePermission>,
    /// Whether the client that a person chose holds. `false` gives it back to the plan.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub client_chosen: Option<bool>,
}

impl SetProfileArgs {
    pub(crate) fn patch(&self) -> RoleProfileInput {
        RoleProfileInput {
            answer_language: self.answer_language,
            permission: self.permission,
        }
    }
}

/// The app-wide permission put on the roles that exist. `permission` is the setting as the
/// person saw it, so a setting that has changed since is a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyPermissionDefaultArgs {
    pub permission: RolePermission,
}

/// Counts of live roles. OpenCode roles are `unsupported` and keep what they have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyPermissionDefaultResult {
    pub changed: usize,
    pub unchanged: usize,
    pub unsupported: usize,
}

wire_enum!(ClientPrompts {
    Asks,
    DoesNotAsk,
    // The client's own model reviews its actions, and the person is asked only sometimes.
    Reviews,
    Unknown,
});

/// Owner-only discovery. The key is never part of a role, action receipt or trace.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalModelsArgs {
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModel {
    pub id: String,
    pub context: Option<u64>,
    pub tools: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelsResult {
    /// The address to use when discovery normalised or extended the supplied one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// None means the server has no catalogue. An empty catalogue is a real answer.
    pub models: Option<Vec<LocalModel>>,
    pub minimum: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<Uuid7>,
}

/// One start as the person set it up, with nothing pressed yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientPromptsArgs {
    pub client: AccountClient,
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<AdapterCwd>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
}

/// Nothing else that the client's settings say is told (adapters.md 2.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientPromptsResult {
    pub prompts: ClientPrompts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionArgs {
    pub terminal_id: Uuid7,
}

/// Null: the tab waits with no question, or the core cannot read it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionResult {
    pub question: Option<AgentQuestion>,
}

wire_enum!(AgentQuestionKind {
    Permission,
    Question
});

/// It can hold a command or a file's content, so it has no `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentQuestion {
    /// That of the tab's wait.
    pub id: String,
    pub kind: AgentQuestionKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    pub text: String,
    /// `text` is only the start.
    pub cut: bool,
    /// How many more open requests a refusal closes.
    pub others: u64,
    /// Empty: the question is answered in the terminal only.
    pub choices: Vec<AgentQuestionChoice>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentQuestionChoice {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerArgs {
    pub terminal_id: Uuid7,
    pub id: String,
    pub choice: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerResult {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoOnArgs {
    pub terminal_id: Uuid7,
    /// The `id` of the tab's `letters_held` that the person was shown.
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoOnResult {}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    #[default]
    Off,
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SandboxAuthority {
    Owner,
    Role { role_id: Uuid7 },
    Session { project_id: Uuid7, name: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPreference {
    pub mode: SandboxMode,
    pub by: Option<SandboxAuthority>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSandboxArgs {
    pub role_id: Uuid7,
    pub sandbox: SandboxMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterRole {
    /// Core IPC 13.2: the refusal projection for a role without an open tab.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_starts: Vec<RefusedStart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<LocalDestination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxMode>,
    #[serde(skip)]
    pub sandbox_by: Option<SandboxAuthority>,
    /// Omitted while the role has nothing saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<RoleProfile>,
    pub id: Uuid7,
    pub project_id: Uuid7,
    pub key: String,
    pub title: String,
    /// The display name assigned once to a saved role during migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_title: Option<String>,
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
    /// The role's newest handover, present once it has had one (handover.md 4.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<AdapterHandover>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control: Option<super::control::ControlRole>,
    /// Present once the owner has saved a recovery policy (recovery.md). Absent: every
    /// switch off and no recovery authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<RoleRecovery>,
    /// Unread mail of a role that never started. Once it has a tab, the tab carries the mark.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread_mail: bool,
    /// How many messages `unread_mail` stands for. Absent without unread mail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_mail_count: Option<u64>,
}

impl AdapterRole {
    pub(crate) fn shown_title(&self) -> &str {
        self.legacy_title.as_deref().unwrap_or(&self.title)
    }

    pub(crate) fn sandbox_preference(&self) -> SandboxPreference {
        SandboxPreference {
            mode: self.sandbox.unwrap_or_default(),
            by: self.sandbox_by.clone(),
        }
    }

    /// The permission of this launch, or the saved one before a request's patch.
    pub(crate) fn permission(&self) -> RolePermission {
        self.profile.unwrap_or_default().permission
    }

    /// Put a request's patch over the profile of this launch. Returns what to save once the
    /// client has launched.
    pub(crate) fn patch_profile(&mut self, patch: Option<RoleProfileInput>) -> Option<RoleProfile> {
        let profile = patch?.over(self.profile);
        self.profile = profile.kept();
        Some(profile)
    }

    pub(crate) fn filter_control(&mut self, control: bool, local_owner: bool) {
        if !control {
            self.control = None;
        } else if !local_owner && let Some(control) = &mut self.control {
            control.restart_path = None;
            control.corrections_path = None;
        }
    }
}

wire_enum!(RecoveryAuthority {
    None,
    Ade,
    Duty,
    Outside
});
wire_enum!(RecoveryCause {
    Reboot,
    Reset,
    Crash
});
wire_enum!(RecoveryState {
    Idle,
    Waiting,
    Starting,
    Verifying,
    Watching
});
wire_enum!(RecoveryOutcome {
    Recovered,
    Failed,
    Cancelled
});
wire_enum!(RecoveryHistoryKind {
    Opened,
    Waiting,
    Attempt,
    Proof,
    Recovered,
    Failed,
    Cancelled,
    PmNotice,
    OwnerNotice,
    Authority,
    Policy,
    Continuation
});
wire_enum!(RecoverySource { Core, Owner, Duty });

/// The owner's recovery policy of a role and where its recovery stands (recovery.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleRecovery {
    pub on_reboot: bool,
    pub on_reset: bool,
    pub on_crash: bool,
    pub pm_role_id: Option<Uuid7>,
    pub authority: RecoveryAuthority,
    pub revision: u64,
    /// The duty role whose `agent.relaunch` may ask for recovery while the
    /// authority is `duty`.
    pub duty_role_id: Option<Uuid7>,
    pub state: RecoveryState,
    /// The open episode's cause.
    pub cause: Option<RecoveryCause>,
    pub attempts: u32,
    /// Why the open episode waits, a reason code.
    pub waiting: Option<String>,
    pub next_check_at: Option<Timestamp>,
    pub deadline_at: Option<Timestamp>,
    pub last: Option<RecoveryLast>,
    /// When adehq last restarted the role by itself because it stood after a limit reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted_at: Option<Timestamp>,
    /// The account that needs a sign-in or permission to receive the conversation, present only for sign_in or claude_copy_approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_account_id: Option<Uuid7>,
    /// Another account whose known limit reset the recovery is waiting for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_reset_account_id: Option<Uuid7>,
    /// That account's reset, which can be later than the next recovery check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_reset_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryLast {
    pub outcome: RecoveryOutcome,
    pub cause: RecoveryCause,
    pub reason: Option<String>,
    /// Accounts ruled out only by their extra charges after a refused subscription resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor_charges: Option<RecoverySuccessorCharges>,
    /// A separate verified conversation began with context from the readable old one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_session: Option<RecoveryFreshSession>,
    /// The new generation where recovery started a separate conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_generation: Option<u64>,
    pub at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryFreshSession {
    /// The new program, or null when the same program could not resume.
    pub switched_to: Option<AccountClient>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoverySuccessorCharges {
    pub possible: RecoveryChargeGroup,
    pub unchecked: RecoveryChargeGroup,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryChargeGroup {
    pub names: Vec<String>,
    pub more: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverySetArgs {
    pub role_id: Uuid7,
    pub on_reboot: bool,
    pub on_reset: bool,
    pub on_crash: bool,
    /// The PM that hears of the outcome; omitted, the project's one PM.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pm_role_id: Option<Uuid7>,
    pub authority: RecoveryAuthority,
    /// The revision `role.list` showed: a change since refuses the save.
    pub expect_revision: u64,
    /// With the authority `duty`: the duty role that may ask; omitted, the
    /// project's one duty role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duty_role_id: Option<Uuid7>,
    /// Taking the session back from an outside launcher: the owner turned
    /// that launcher and its crash watch off and no launch of it is pending.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outside_drained: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryHistoryArgs {
    pub role_id: Uuid7,
    /// Entries after this sequence number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryHistoryEntry {
    pub seq: u64,
    pub episode_id: Option<Uuid7>,
    pub at: Timestamp,
    pub kind: RecoveryHistoryKind,
    pub source: RecoverySource,
    pub cause: Option<RecoveryCause>,
    pub from_generation: Option<u64>,
    pub to_generation: Option<u64>,
    pub account_id: Option<Uuid7>,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_session: Option<RecoveryFreshSession>,
    pub due_at: Option<Timestamp>,
    pub op_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryHistoryResult {
    pub entries: Vec<RecoveryHistoryEntry>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdapterCwd {
    Worktree { worktree_id: Uuid7 },
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDestination {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    pub address: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<Uuid7>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleName {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeFromSession {
    pub terminal_id: Uuid7,
    pub expect_generation: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub session_id: Option<String>,
    pub confirm_stop: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PastSessionRef {
    pub client: AccountClient,
    pub session_id: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub account_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmFullLimit {
    pub read_at: Timestamp,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm_extra_charge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmUnknownLimit {
    pub offer_id: uuid::Uuid,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm_extra_charge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal_id: Option<Uuid7>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<LocalDestination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<RoleProfileInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_past: Option<PastSessionRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
    pub project_id: Uuid7,
    pub role: RoleName,
    /// Absent only by a project's plan, which gives the client then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    /// The caller chose the client, so the plan picks within it (pick.md). Without this the plan
    /// can take another one, unless the request names a model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub client_chosen: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_from_session: Option<ResumeFromSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<AdapterCwd>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    /// Start by the project's plan and forget the account the person chose (accounts.md 3.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_plan: bool,
    /// The account the form showed: another one starts nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expect_account_id: Option<Uuid7>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_full_limit: Option<ConfirmFullLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_unknown_limit: Option<ConfirmUnknownLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control: Option<super::control::ControlStart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<super::tasks::TaskAssignArgs>,
}

wire_enum!(CodexTaskStartState {
    Checking,
    Waiting,
    Declined,
    Starting,
    Reorder
});

wire_enum!(CodexTaskStartAction {
    Decline,
    Proceed,
    Cancel
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodexTaskStartActionArgs {
    pub start_id: Uuid7,
    pub action: CodexTaskStartAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodexTaskSetupArgs {
    pub start_id: Uuid7,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodexTaskStartView {
    pub start_id: Uuid7,
    pub project_id: Uuid7,
    pub role_id: Uuid7,
    pub task_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup_terminal_id: Option<Uuid7>,
    pub state: CodexTaskStartState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<super::common::Error>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelaunchArgs {
    /// Vendor session observed by the owner when pressing Have it read them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_mail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<LocalDestination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<RoleProfileInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
    pub role_id: Uuid7,
    pub expect_generation: u64,
    pub session: AdapterSessionMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    /// As in `agent.start`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_plan: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expect_account_id: Option<Uuid7>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_full_limit: Option<ConfirmFullLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_unknown_limit: Option<ConfirmUnknownLimit>,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub effort: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<AdapterHandoverRequest>,
    /// An integrated duty's recovery request: the authority revision `role.list` showed
    /// (recovery.md, one recovery authority).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_revision: Option<u64>,
    /// The id of the `limit_reset` wait this restart answers: the resumed session gets adehq's
    /// line to go on (recovery.md, a role that stands at its limit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub go_on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopArgs {
    pub role_id: Uuid7,
    pub expect_generation: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop_now: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchResult {
    pub role: AdapterRole,
    pub terminal: Terminal,
    /// `agent.relaunch` with a `handover` (handover.md 4.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<AdapterHandover>,
    /// A resume under another account (handover.md 1.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#move: Option<AccountMove>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<Uuid7>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_dispatch_after_reset: Option<UnreadDispatchAfterReset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadDispatchAfterReset {
    pub by_itself: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_work: Vec<PersonStoppedWork>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonStoppedWork {
    pub project_id: Uuid7,
    pub role_id: Uuid7,
    pub task: String,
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
    /// `codex_hook`: the Codex process that ran the hook (homes.md 3.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<ReportHost>,
}

/// A process by id and start time (`ade_platform::ProcessFacts::start`).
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_engine: Option<String>,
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
// What a client wrote of its own where the person's words stand (adapters.md 13.1).
wire_enum!(DialogueNotice {
    CommandEnded,
    TaskEnded,
    TaskUpdate,
    CommandAnswer,
    Interrupted
});

/// Who sent a user message that the person did not write (adapters.md 13.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DialogueSender {
    Role { title: String },
    Session { session: String },
    Core,
}

/// Where one paste stands in a message's `text`, in UTF-16 code units (adapters.md 13.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialoguePaste {
    pub start: u32,
    pub end: u32,
}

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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<DialogueSender>,
        text: String,
        truncated: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pastes: Vec<DialoguePaste>,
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
    /// The client compacted the session's context here; `text` is its own summary.
    Compaction {
        offset: Seq,
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        text: String,
        truncated: bool,
    },
    /// A text of the client's own under the person's role; only which one it is travels.
    Notice {
        offset: Seq,
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
        notice: DialogueNotice,
    },
}

impl DialogueItem {
    pub fn offset(&self) -> Seq {
        match self {
            Self::Message { offset, .. }
            | Self::ToolCall { offset, .. }
            | Self::ToolResult { offset, .. }
            | Self::Error { offset, .. }
            | Self::Compaction { offset, .. }
            | Self::Notice { offset, .. } => *offset,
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

wire_enum!(CodexHookSetupState {
    Missing,
    ApprovalNeeded,
    ApprovalRecorded,
    Unreadable
});

/// Read-only setup advice for an unconfirmed Codex generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodexDialogueSetup {
    pub hooks_path: String,
    pub state: CodexHookSetupState,
    pub launch_shape: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub launcher_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureCodexArgs {
    pub terminal_id: Uuid7,
    pub change: ConfigureCodexChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConfigureCodexChange {
    AddHooks { revision: String },
    UseLauncher { path: String },
}

/// `state` available carries the file's part; unavailable carries its reason and optional advice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueReadResult {
    pub state: DialogueState,
    pub client: AccountClient,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<DialogueUnavailable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_setup: Option<CodexDialogueSetup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<DialogueItem>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speech_replies: Vec<super::speech::Reply>,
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
            codex_setup: None,
            session_id: None,
            generation: None,
            items: None,
            speech_replies: Vec::new(),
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

// The handover wire (handover.md 4, core-ipc 16).

wire_enum!(AdapterHandoverNoteMode { Request, Skip });
wire_enum!(AdapterHandoverKind {
    OtherClient,
    FreshSession
});
wire_enum!(AdapterHandoverPhase {
    WaitingIdle,
    RequestingNote,
    Stopping,
    Building,
    Confirming,
    Starting,
    Done,
    Failed,
    Cancelled
});
wire_enum!(AdapterHandoverNoteState {
    Pending,
    Received,
    Skipped,
    Failed
});
wire_enum!(AdapterHandoverNoteReason {
    NotRequested,
    NoNoteTransport,
    NotRunning,
    Unverified,
    ClientCannotConfirmIdle,
    NotIdle,
    DraftPossible,
    NotSubmitted,
    ToolRequested,
    Error,
    Exited,
    NoMarker,
    TooLong,
    Empty,
    Timeout,
    NotKept
});
wire_enum!(AdapterHandoverRunning {
    Outgoing,
    None,
    Incoming
});
wire_enum!(AdapterHandoverPartKind {
    Header,
    OwnerNote,
    Role,
    Task,
    Instructions,
    Worktree,
    Note,
    Transcript,
    Messages,
    Sessions
});
wire_enum!(AdapterHandoverPartState {
    Included,
    Cut,
    Empty,
    Unavailable
});
wire_enum!(AdapterHandoverTaskSource {
    TaskRecord,
    RoleBrief,
    PreviousPack,
    FirstMessage
});
wire_enum!(AdapterHandoverUnavailable {
    SessionPending,
    SessionUnverified,
    UnsupportedClient,
    FileMissing,
    FileUnreadable,
    NoMailbox,
    GitFailed,
    Timeout,
    Unreadable
});
wire_enum!(AdapterHandoverOperation {
    Merge,
    Rebase,
    CherryPick
});
wire_enum!(AdapterHandoverInstructionState {
    Copied,
    Cut,
    Listed
});
wire_enum!(AdapterHandoverInstructionReason {
    Personal,
    Untracked,
    Ignored,
    Link,
    OutsideRepository,
    Subfolder,
    OverLimit
});
wire_enum!(AdapterHandoverResumeReason {
    Pending,
    Unverified,
    Missing,
    LeaseHeld,
    OtherClient,
    NotFound,
    ClientMismatch,
    SameAccount,
    PlainHome,
    ClientNotYet,
    MoveInProgress,
    HistoryConflict,
    OneAccount,
    Home,
    SignedOut,
    LeftOnLimit,
    Metered,
    ReadingFull,
    CeilingReached,
    ShareReached,
    OverflowMaximumExceeded,
    AccountHeld
});
wire_enum!(AdapterHandoverResumeVia { Relaunch, Move });
wire_enum!(AdapterHandoverChecked {
    Target,
    Home,
    SignIn,
    LeftOnLimit,
    Metered,
    Reading,
    Gates
});
wire_enum!(AdapterHandoverDeferred {
    SignInReported,
    ReadingNow,
    GateRead
});
wire_enum!(AdapterHandoverAction {
    Start,
    Rebuild,
    Cancel
});

/// `agent.relaunch`'s `handover` argument (handover.md 4.1). The owner's text is never stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<AdapterHandoverNoteMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_timeout_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandoverFrom {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<LocalDestination>,
    pub generation: u64,
    pub client: AccountClient,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub account_id: Option<Uuid7>,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandoverTo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<LocalDestination>,
    pub generation: Option<u64>,
    pub client: AccountClient,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub account_id: Option<Uuid7>,
    /// The request's patch; absent when it left the role's saved profile alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<RoleProfileInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandoverNote {
    pub state: AdapterHandoverNoteState,
    pub reason: Option<AdapterHandoverNoteReason>,
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandoverFailure {
    pub code: String,
    pub phase: AdapterHandoverPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// The reason code of the error's details; absent in records from before the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The core's own message, never what a library or a client answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverTaskDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverDiffStat {
    pub files: u64,
    pub insertions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverWorktreeDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u64>,
    pub default_branch: String,
    pub ahead_of_default: u64,
    pub behind_default: u64,
    pub commits_listed: u32,
    pub commits_more: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<AdapterHandoverOperation>,
    pub staged: u64,
    pub unstaged: u64,
    pub conflicted: u64,
    pub untracked: u64,
    pub diff: AdapterHandoverDiffStat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverInstructionFile {
    pub path: String,
    pub state: AdapterHandoverInstructionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AdapterHandoverInstructionReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverInstructionsDetail {
    pub files: Vec<AdapterHandoverInstructionFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverTranscriptDetail {
    pub turns: u64,
    pub items: u64,
    pub tool_results_left_out: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverMessagesDetail {
    pub open: u64,
    pub included: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverSessionsDetail {
    pub earlier: u32,
    pub transcript_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverOwnerNoteDetail {
    pub chars: u32,
}

/// A part that has no detail: header, role and note (handover.md 4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverPlainPart {
    pub state: AdapterHandoverPartState,
    pub file: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AdapterHandoverUnavailable>,
}

/// A part whose detail has the shape `D` of its kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    deny_unknown_fields,
    bound(serialize = "D: Serialize", deserialize = "D: Deserialize<'de>")
)]
pub struct AdapterHandoverDetailedPart<D> {
    pub state: AdapterHandoverPartState,
    pub file: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AdapterHandoverUnavailable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<D>,
}

/// The task part: the only one with a `source`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverTaskPart {
    pub state: AdapterHandoverPartState,
    pub file: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<AdapterHandoverTaskSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AdapterHandoverUnavailable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<AdapterHandoverTaskDetail>,
}

/// One part of a pack, tagged by its kind so the detail it can carry is the one of that kind and
/// no other (handover.md 4.4): a pair that the wire schema forbids cannot be built, serialized or
/// stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdapterHandoverPart {
    Header(AdapterHandoverPlainPart),
    OwnerNote(AdapterHandoverDetailedPart<AdapterHandoverOwnerNoteDetail>),
    Role(AdapterHandoverPlainPart),
    Task(AdapterHandoverTaskPart),
    Instructions(AdapterHandoverDetailedPart<AdapterHandoverInstructionsDetail>),
    Worktree(AdapterHandoverDetailedPart<AdapterHandoverWorktreeDetail>),
    Note(AdapterHandoverPlainPart),
    Transcript(AdapterHandoverDetailedPart<AdapterHandoverTranscriptDetail>),
    Messages(AdapterHandoverDetailedPart<AdapterHandoverMessagesDetail>),
    Sessions(AdapterHandoverDetailedPart<AdapterHandoverSessionsDetail>),
}

impl AdapterHandoverPart {
    pub fn kind(&self) -> AdapterHandoverPartKind {
        match self {
            Self::Header(_) => AdapterHandoverPartKind::Header,
            Self::OwnerNote(_) => AdapterHandoverPartKind::OwnerNote,
            Self::Role(_) => AdapterHandoverPartKind::Role,
            Self::Task(_) => AdapterHandoverPartKind::Task,
            Self::Instructions(_) => AdapterHandoverPartKind::Instructions,
            Self::Worktree(_) => AdapterHandoverPartKind::Worktree,
            Self::Note(_) => AdapterHandoverPartKind::Note,
            Self::Transcript(_) => AdapterHandoverPartKind::Transcript,
            Self::Messages(_) => AdapterHandoverPartKind::Messages,
            Self::Sessions(_) => AdapterHandoverPartKind::Sessions,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandover {
    pub id: Uuid7,
    pub kind: AdapterHandoverKind,
    pub phase: AdapterHandoverPhase,
    pub phase_started_at: Timestamp,
    pub deadline_at: Option<Timestamp>,
    pub input_held: bool,
    pub confirm: bool,
    pub from: AdapterHandoverFrom,
    pub to: AdapterHandoverTo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_stop: Option<crate::wire::accounts::AccountGateStop>,
    pub note: AdapterHandoverNote,
    pub parts: Vec<AdapterHandoverPart>,
    pub pack_sha256: Option<String>,
    pub pack_bytes: Option<u64>,
    pub pack_kept: bool,
    pub failure: Option<AdapterHandoverFailure>,
    pub running: AdapterHandoverRunning,
    pub created_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterHandoverTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<LocalDestination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub session: AdapterSessionMode,
}

/// `agent.handover_pack`: exactly one of `target` (the preview) and `handover_id` (a built pack).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HandoverPackArgs {
    Preview(HandoverPreviewArgs),
    Read(HandoverReadArgs),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverPreviewArgs {
    pub role_id: Uuid7,
    pub target: AdapterHandoverTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverReadArgs {
    pub role_id: Uuid7,
    pub handover_id: Uuid7,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandoverResume {
    pub available: bool,
    pub via: Option<AdapterHandoverResumeVia>,
    pub reasons: Vec<AdapterHandoverResumeReason>,
    pub checked: Vec<AdapterHandoverChecked>,
    pub deferred: Vec<AdapterHandoverDeferred>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandoverNotePreview {
    pub possible_after_wait: bool,
    pub eligible_now: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AdapterHandoverNoteReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_now: Option<AdapterHandoverNoteReason>,
}

/// One file of a pack, filtered (handover.md 2.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterHandoverFile {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverPreviewResult {
    pub estimate: bool,
    pub resume: AdapterHandoverResume,
    pub note: AdapterHandoverNotePreview,
    pub confirm_default: bool,
    pub parts: Vec<AdapterHandoverPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<AdapterHandoverFile>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverReadResult {
    pub handover_id: Uuid7,
    pub pack_sha256: Option<String>,
    pub changed: bool,
    pub pack_kept: bool,
    pub parts: Vec<AdapterHandoverPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<AdapterHandoverFile>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HandoverPackResult {
    Preview(HandoverPreviewResult),
    Read(HandoverReadResult),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoverConfirmArgs {
    pub role_id: Uuid7,
    pub handover_id: Uuid7,
    pub action: AdapterHandoverAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoverConfirmResult {
    pub role: AdapterRole,
    pub handover: AdapterHandover,
}

pub type HandoverPackResponse = Success<HandoverPackResult>;
pub type HandoverConfirmResponse = Success<HandoverConfirmResult>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueTurnArgs {
    pub terminal_id: Uuid7,
    pub expect_generation: u64,
    pub action: DialogueTurnAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DialogueTurnAction {
    Status {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<uuid::Uuid>,
    },
    Submit {
        id: uuid::Uuid,
        text: String,
    },
    /// Reads the waiting request's whole input in parts; it changes nothing.
    Input {
        request_id: String,
        offset: usize,
    },
    Decide {
        request_id: String,
        allow: bool,
    },
    /// Allows a request that `can_allow` does not cover, once `allow_after` is met.
    Allow {
        request_id: String,
        /// How much of the input the reader holds.
        input_bytes: usize,
        /// One answer per question of `AskUserQuestion`, in their order.
        #[serde(skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<ManagedAnswer>>,
    },
    Dismiss {
        id: uuid::Uuid,
    },
    /// Takes the person's waiting message back, also from a stopped agent's queue.
    Withdraw {
        id: uuid::Uuid,
    },
    /// Send a waiting message from an earlier session in this one.
    SendWaiting {
        id: uuid::Uuid,
    },
    /// A retry belongs to the same press, even after the tab changes session.
    TakeWaiting {
        id: uuid::Uuid,
        claim: uuid::Uuid,
    },
    /// Remove a message from the read-only list outside managed Dialogue.
    ForgetWaiting {
        id: uuid::Uuid,
    },
}

/// Choices by their place in the question, and the person's own words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedAnswer {
    pub choices: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<String>,
}

wire_enum!(ManagedTurnState {
    Queued,
    Submitting,
    Running,
    Complete,
    Failed,
    Interrupted,
    Unknown
});

#[derive(Clone, Serialize, Deserialize)]
pub struct ManagedTurnView {
    pub id: uuid::Uuid,
    pub state: ManagedTurnState,
    pub mail: bool,
}

wire_enum!(ManagedAllowAfter { Whole, Answers });

#[derive(Serialize, Deserialize)]
pub struct ManagedApprovalView {
    pub request_id: String,
    pub tool: String,
    pub input: String,
    pub can_allow: bool,
    /// What an allow still needs; absent with `can_allow` false: only a denial is possible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_after: Option<ManagedAllowAfter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_bytes: Option<usize>,
    /// The start of every field, where `input` is cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<ManagedApprovalField>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ManagedApprovalField {
    pub name: String,
    pub text: String,
    /// The size of the whole text.
    pub bytes: usize,
}

#[derive(Serialize, Deserialize)]
pub struct ManagedInputPart {
    pub request_id: String,
    pub offset: usize,
    pub text: String,
    /// Where the next part begins; null after the last one.
    pub next: Option<usize>,
}

/// A message of the person that waits in the queue.
#[derive(Serialize, Deserialize)]
pub struct ManagedWaitingTurn {
    pub id: uuid::Uuid,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previous: bool,
    /// The start of its text.
    pub text: String,
    /// Whether the text goes on after that.
    pub cut: bool,
    /// The whole message when the short preview was cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text: Option<String>,
}

/// A message taken back, with its whole text.
#[derive(Serialize, Deserialize)]
pub struct ManagedWithdrawnTurn {
    pub id: uuid::Uuid,
    pub text: String,
}

/// Why the person's messages wait: the usage limit is used up.
#[derive(Serialize, Deserialize)]
pub struct ManagedHold {
    pub until: Timestamp,
    /// The project lets adehq move the agent, and nothing stands in the way so far.
    pub may_move: bool,
}

#[derive(Serialize, Deserialize)]
pub struct DialogueTurnResult {
    pub online: bool,
    pub queued: usize,
    /// What the person can take back, in the order of the queue.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<ManagedWaitingTurn>,
    pub current: Option<ManagedTurnView>,
    pub submission: Option<ManagedTurnView>,
    pub approval: Option<ManagedApprovalView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_part: Option<ManagedInputPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<ManagedWithdrawnTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<ManagedHold>,
}
