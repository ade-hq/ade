use serde::{Deserialize, Serialize};

use super::{
    JsonObject,
    accounts::PaidElsewhere,
    agents::AccountClient,
    common::{AuthScheme, CoreInfo, Cursor, EnvInfo, Grant, Operation, Principal, Topic, Uuid7},
    envelope::Success,
    events::CoreData,
    projects::Project,
    terminals::Terminal,
    worktrees::Worktree,
};

wire_enum!(HelloTag { Hello });
wire_enum!(WelcomeTag { Welcome });
wire_enum!(ByeTag { Bye });

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SetAutostartArgs {
    pub enabled: bool,
}

wire_enum!(AutostartState {
    On,
    Off,
    NeedsUserApproval,
    Unavailable
});

#[derive(Serialize, Deserialize)]
pub struct AutostartStatus {
    pub state: AutostartState,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NotificationChannels {
    pub desktop: bool,
    pub telegram: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TelegramPairFailure {
    Unavailable,
    Rejected,
    Expired,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TelegramPairing {
    Idle,
    Connecting,
    Waiting { link: String },
    Failed { reason: TelegramPairFailure },
}

#[derive(Serialize, Deserialize)]
pub struct NotificationStatus {
    pub channels: NotificationChannels,
    pub telegram_connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telegram_chat_label: Option<String>,
    pub pairing: TelegramPairing,
}

pub type NotificationStatusResponse = Success<NotificationStatus>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub t: HelloTag,
    pub protocol: ProtocolOffer,
    pub client: ClientInfo,
    pub features: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth: Option<Auth>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolOffer {
    pub versions: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Auth {
    pub scheme: AuthScheme,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proof: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub t: WelcomeTag,
    pub protocol: u8,
    pub core: CoreInfo,
    pub features: Vec<String>,
    pub limits: Limits,
    pub principal: Principal,
    pub grants: Vec<Grant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<PhoneSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneSession {
    pub id: Uuid7,
    pub expires_at: String,
    pub permissions: Vec<PhonePermission>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhonePermission {
    #[serde(rename = "terminal.input")]
    TerminalInput,
    #[serde(rename = "terminal.resize")]
    TerminalResize,
    #[serde(rename = "cli.approve")]
    CliApprove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bye {
    pub t: ByeTag,
    pub code: String,
    pub message: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reconnect_after_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<JsonObject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub max_frame_bytes: u64,
    pub max_inflight: u64,
    pub max_input_bytes: u64,
    pub input_queue_bytes: u64,
    pub max_snapshot_bytes: u64,
    pub journal_events: u64,
    pub journal_ms: u64,
    pub max_sub_pending: u64,
    pub max_outbound_bytes: u64,
    pub hello_timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxAvailability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_behavior: Option<CloseBehavior>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_summary: Option<Vec<RestoreEntry>>,
    /// The agents that adehq holds back after an opening, also once the summary is dismissed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_agents: Option<Vec<RestoreEntry>>,
    #[serde(flatten)]
    pub state: CoreData,
    pub limits: Limits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<super::control::ControlAvailability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxAvailability {
    pub worktree: WorktreeSandboxAvailability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSandboxAvailability {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetProjectsRootArgs {
    pub path: String,
}

#[derive(Serialize, Deserialize)]
pub struct SetProjectsRootResult {
    pub projects_root: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetFolderTrustArgs {
    pub skip_folder_trust: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetFolderTrustResult {
    pub skip_folder_trust: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadEnvironmentResult {
    pub environment: EnvInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeArgs {
    pub topics: Vec<Topic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeResult {
    pub sub: u32,
    pub cursor: Cursor,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SubscriptionSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core: Option<CoreData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine_load: Option<super::telemetry::MachineLoad>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<Project>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktrees: Option<Vec<Worktree>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminals: Option<Vec<Terminal>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operations: Option<Vec<Operation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<super::accounts::Account>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnsubscribeArgs {
    pub sub: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsubscribeResult {
    pub sub: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationGetArgs {
    pub op_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationGetResult {
    pub operation: Operation,
}

pub type StatusResponse = Success<StatusResult>;
pub type SetProjectsRootResponse = Success<SetProjectsRootResult>;
pub type SetFolderTrustResponse = Success<SetFolderTrustResult>;
pub type ReloadEnvironmentResponse = Success<ReloadEnvironmentResult>;
pub type SubscribeResponse = Success<SubscribeResult>;
pub type UnsubscribeResponse = Success<UnsubscribeResult>;
pub type OperationGetResponse = Success<OperationGetResult>;

pub(crate) const WINDOW_CLOSE_FEATURE: &str = "window_close";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehavior {
    #[default]
    Keep,
    Stop,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetCloseBehaviorArgs {
    pub behavior: CloseBehavior,
}

/// Why adehq did not start the agent, although its session is whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    /// The client or the settings name a key that pays in place of the plan.
    Key,
    /// Nothing says whether the account has room.
    LimitsUnknown,
    /// The client says that nobody is signed in. The agent goes on once somebody is.
    SignedOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RestoreOutcome {
    Continued,
    Interrupted,
    WaitingLimit {
        resets_at: Option<String>,
    },
    StartedNew,
    Removed,
    Unavailable {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<UnavailableReason>,
    },
    /// The agent comes back by itself once its client says that the plan pays.
    CheckingPayer,
    /// The same, and the client has said nothing for so long that the person is told.
    PayerSilent,
    /// adehq did not start the agent: a setting or a variable hides who pays, and it names no key.
    PayerHidden {
        paid_elsewhere: PaidElsewhere,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreEntry {
    pub role_id: Uuid7,
    pub project_id: Uuid7,
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub title: String,
    pub client: AccountClient,
    pub account_label: Option<String>,
    #[serde(flatten)]
    pub outcome: RestoreOutcome,
}

#[derive(Serialize, Deserialize)]
pub struct WindowCloseResult {
    pub stopped: Vec<WindowCloseRole>,
    pub failures: Vec<WindowCloseFailure>,
}

#[derive(Serialize, Deserialize)]
pub struct WindowCloseRole {
    pub role_id: Uuid7,
    pub project_id: Uuid7,
    pub title: String,
    pub interrupted: bool,
}

#[derive(Serialize, Deserialize)]
pub struct WindowCloseFailure {
    pub role_id: Uuid7,
    pub project_id: Uuid7,
    pub title: String,
    pub interrupted: bool,
    pub reason: String,
}
