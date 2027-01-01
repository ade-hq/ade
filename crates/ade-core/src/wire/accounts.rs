//! Protocol types for the optional accounts feature.

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    account_keys::AccountKey,
    common::{Error, Timestamp, Uuid7},
};

/// A page that asks for it is sent the stop kind `start_bound`.
pub const START_BOUND_FEATURE: &str = "start_bound";

/// What one page is sent of the stop kinds, whatever the stored row says. A page that did not ask
/// for `start_bound` gets the kind it knows, `project_threshold`, with the percent, the bound, the
/// window and the reset as they are. A page without the limit policy gets no `project_threshold`.
pub(crate) fn for_page(result: &mut super::JsonObject, limit_policy: bool, start_bound: bool) {
    if !start_bound {
        start_bound_as_threshold(result);
    }
    if !limit_policy {
        strip_limit_policy(result);
    }
}

fn start_bound_as_threshold(object: &mut super::JsonObject) {
    if object.get("gate").and_then(Value::as_str) == Some("start_bound") {
        object.insert("gate".into(), Value::from("project_threshold"));
    }
    for value in object.values_mut() {
        start_bound_as_threshold_value(value);
    }
}

fn start_bound_as_threshold_value(value: &mut Value) {
    match value {
        Value::Object(object) => start_bound_as_threshold(object),
        Value::Array(values) => values.iter_mut().for_each(start_bound_as_threshold_value),
        _ => {}
    }
}

/// Remove projections introduced by the opt-in policy feature for older clients.
fn strip_limit_policy(result: &mut super::JsonObject) {
    use serde_json::Value;

    let threshold = |value: &Value, key: &str| {
        value.get(key).and_then(Value::as_str) == Some("project_threshold")
    };
    if result
        .get("gate_stop")
        .is_some_and(|stop| threshold(stop, "gate"))
    {
        result.remove("gate_stop");
    }
    if result
        .get("evidence")
        .is_some_and(|evidence| threshold(evidence, "signal"))
    {
        result.insert("evidence".into(), Value::Null);
    }
    if result.get("reason").and_then(Value::as_str) == Some("gate_stop")
        && result.get("gate").and_then(Value::as_str) == Some("project_threshold")
    {
        result.remove("gate");
    }
    if let Some(gates) = result.get_mut("gates").and_then(Value::as_array_mut) {
        gates.retain(|gate| !threshold(gate, "kind"));
    }
    for value in result.values_mut() {
        strip_limit_policy_value(value);
    }
}

fn strip_limit_policy_value(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => strip_limit_policy(object),
        serde_json::Value::Array(values) => {
            for value in values {
                strip_limit_policy_value(value);
            }
        }
        _ => {}
    }
}

pub(crate) fn strip_terminal_bindings(result: &mut super::JsonObject) {
    if let Some(Value::Object(terminal)) = result.get_mut("terminal") {
        terminal.remove("accounts");
    }
    if let Some(Value::Array(terminals)) = result.get_mut("terminals") {
        for terminal in terminals.iter_mut().filter_map(Value::as_object_mut) {
            terminal.remove("accounts");
        }
    }
}

pub(crate) fn strip_receipt_bindings(operation: &mut super::common::Operation) {
    if let super::common::OperationOutcome::Succeeded { result } = &mut operation.outcome {
        strip_terminal_bindings(result);
    }
}

pub use super::agents::AccountClient;
pub const FEATURE: &str = "accounts";
pub(crate) const CONFIRM_FULL_LIMIT_FEATURE: &str = "confirm_full_limit";
pub(crate) const CONFIRM_UNKNOWN_LIMIT_FEATURE: &str = "confirm_unknown_limit";
pub(crate) const PACE_FEATURE: &str = "account_pace";
pub(crate) const PACE_SET: &str = "account.pace.set";
pub(crate) const PLAN_FEATURE: &str = "account_plan";
/// `accounts: "all"` in a plan. A window offers it only where the core names it.
pub(crate) const PLAN_ALL_FEATURE: &str = "account_plan_all";
pub(crate) const CLAUDE_COPY_APPROVAL_FEATURE: &str = "claude_copy_approval";
const PLAN_GET: &str = "account.plan.get";
const PLAN_SET: &str = "account.plan.set";
const PLAN_PREVIEW: &str = "account.plan.preview";
pub(crate) const PLAN_OPS: &[&str] = &[PLAN_GET, PLAN_SET, PLAN_PREVIEW];
pub(crate) const MODEL_CATALOG_FEATURE: &str = "account_model_catalog";
pub(crate) const PASSIVE_CATALOG_FEATURE: &str = "account_model_catalog_passive";
pub(crate) const PROFILE_STATUS_FEATURE: &str = "account_profile_status";
pub(crate) const PROFILE_RECOVERY_FEATURE: &str = "account_profile_recovery";
pub(crate) const PROFILE_RECOVERY_OPS: &[&str] = &[
    "account.profile.review",
    "account.profile.confirm",
    "account.profile.cancel",
];
pub(crate) const MODEL_CATALOG_REFRESH: &str = "account.model_options_refresh";
pub(crate) const OPS: &[&str] = &[
    "account.detect",
    "account.probe_home",
    "account.list",
    "account.register",
    "account.create",
    "account.key_add",
    "account.key_check",
    "account.key_replace",
    "account.key_remove",
    "account.key_cleanup",
    "account.spending_set",
    "account.update",
    "account.generator.get",
    "account.generator.preview",
    "account.generator.layer",
    "account.set_default",
    "account.remove",
    "account.check_sign_in",
    "account.read_limits",
    "account.sign_in",
    "account.resolve",
    "account.model_options",
    "account.project.get",
    "account.project.set",
    PLAN_GET,
    PLAN_SET,
    PLAN_PREVIEW,
    crate::accounts::limit_policy::GET,
    crate::accounts::limit_policy::SET,
    "account.move",
    "account.move.get",
    "account.move.preview",
    "account.install",
    "account.install.get",
    "account.client_icons",
];

wire_enum!(AccountKind {
    Subscription,
    ApiKey,
    Prepaid
});
wire_enum!(AccountOverage {
    None,
    Possible,
    Unknown
});
wire_enum!(PaidElsewhereKind {
    // A key: the account's own, one in a settings file, or one that its client names.
    Key,
    KeyCommand,
    // Another address of the service. Who pays there is not known, nor with the two below.
    Address,
    Way,
    Unreadable
});
wire_enum!(HomeLocation {
    ClientDefault,
    Ade,
    Elsewhere
});
wire_enum!(HomeOrigin { Adopted, Created });
wire_enum!(HomeState {
    Ok,
    Missing,
    NotADirectory
});
wire_enum!(Projection {
    Ade,
    External,
    None
});
wire_enum!(SignInState {
    SignedIn,
    SignedOut,
    Expired,
    Configured,
    Unknown
});
wire_enum!(SignInSource {
    VendorStatus,
    CredentialPresent,
    Session,
    None
});
wire_enum!(LimitSource {
    ClaudeStatusline,
    ClaudeUsageCommand,
    ClaudeUsageControl,
    CodexAppServer,
    AgyUsage,
    QwenQuotaError,
    QwenConsole,
    OpenCode2Console
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum QwenConsoleReport {
    Closed,
    Loading,
    SignIn,
    Unavailable,
    Month {
        used_percent: serde_json::Number,
        resets_at_ms: i64,
        read_at_ms: i64,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QwenConsoleArgs {
    pub account_id: Uuid7,
    pub report: QwenConsoleReport,
}
wire_enum!(LimitVerdict {
    Room,
    Full,
    Unknown
});
wire_enum!(FoundBy {
    ClientDefault,
    Environment,
    Scan
});
wire_enum!(GeneratorName { Rulesync, Unknown });
wire_enum!(ResolvedBy {
    Explicit,
    Role,
    Project,
    ClientDefault
});
wire_enum!(RegisterOutcome {
    Registered,
    Restored
});
wire_enum!(SpendPeriod { Day, Week, Month });
wire_enum!(InstallPlatform {
    Linux,
    Macos,
    Windows
});
wire_enum!(ProfileEdit {
    None,
    ShellProfile,
    UserPath
});
wire_enum!(InstallNote {
    AlibabaBucket,
    WindowsSandboxAdmin,
    NeedsSecretService,
    ClearsQuarantine
});
wire_enum!(InstallState {
    Downloading,
    Running,
    Detecting,
    Succeeded,
    Failed
});
wire_enum!(InstallFailure {
    DownloadFailed,
    SpawnFailed,
    ExitNonzero,
    TimedOut,
    NotFoundAfter
});
wire_enum!(MoveSignal {
    ClaudeStopFailureRateLimit,
    ClaudeUsageLimitLine,
    CodexUsageLimitExceeded,
    CodexUsageLimitLine,
    QwenQuotaExhausted,
    AccountHeld,
    ModelOverloaded,
    Slowed,
    ProjectThreshold
});
wire_enum!(MoveTrigger {
    Manual,
    LimitPrompt,
    Relaunch
});
wire_enum!(MoveState {
    WaitingTurnEnd,
    Stopping,
    Preparing,
    Starting,
    Verifying,
    RollingBack,
    Done,
    Failed
});
wire_enum!(MoveOutcome {
    Moved,
    RolledBack,
    OldLost
});
wire_enum!(MoveLoss {
    PendingContinuation,
    PromptInput
});
wire_enum!(MoveAsked { NoRoom, NoAnswer });
wire_enum!(ClientVersion { TooOld, Blocked });
wire_enum!(MoveSkipReason {
    Home,
    SignedOut,
    LeftOnLimit,
    ReadingFull,
    ReadingUnknown,
    Metered,
    BillingRouteUnknown,
    CodexTrustPending,
    AccountHeld,
    Slowed,
    ModelOverloaded,
    Unavailable
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: Uuid7,
    pub client: AccountClient,
    pub label: String,
    pub kind: AccountKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<AccountKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spending: Option<AccountSpending>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_ceiling_percent: Option<u8>,
    pub overage: AccountOverage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_charges: Option<ExtraCharges>,
    /// The Antigravity launch may use Google Cloud instead of this subscription.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub antigravity_google_cloud: bool,
    pub home: AccountHome,
    pub is_default: bool,
    pub sign_in: AccountSignIn,
    pub limits: Option<AccountLimitReading>,
    /// The subscription ceiling's gate, computed when the account is read (4.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<AccountLimitGate>,
    pub projection: Projection,
    /// ADE's projection into the home (homes.md 1.9), only when `projection` is `ade`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection_state: Option<AccountProjectionState>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

wire_enum!(LimitGateState {
    None,
    Under,
    At,
    Unknown
});

wire_enum!(CodexTopUp { Off, On, DontKnow });

wire_enum!(ExtraChargeSource {
    Person,
    ClaudeUsage,
    CodexCredits,
    AntigravitySettings
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraCharges {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ExtraChargeSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask_codex_top_up: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex_top_up: Option<CodexTopUp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_known: Option<LastKnownExtraCharges>,
}

/// A program answer for display. Launches use the account's current effective overage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastKnownExtraCharges {
    pub overage: AccountOverage,
    pub source: ExtraChargeSource,
    pub checked_at: Timestamp,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check_failed: bool,
}

/// One of the owner's limits checked against a reading (accounts.md 4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLimitGate {
    pub state: LimitGateState,
    pub percent: Option<u8>,
    pub window: Option<String>,
    pub resets_at: Option<Timestamp>,
}

wire_enum!(LimitGateKind {
    Ceiling,
    ProjectShare,
    FiveHourShare,
    OverflowMaximum,
    VendorLimit,
    ProjectThreshold,
    StartBound
});

/// The gate that stopped a role's generation at the end of its turn, as the
/// core recorded it (accounts.md 4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGateStop {
    pub gate: LimitGateKind,
    pub limit_percent: u8,
    pub percent: Option<u8>,
    pub window: Option<String>,
    pub resets_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProjectShare {
    pub account_id: Uuid7,
    #[serde(flatten)]
    pub gate: AccountLimitGate,
}

/// A managed entry's gate and, for a share, the vendor total in the same window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPlanGate {
    pub kind: LimitGateKind,
    pub limit_percent: Option<u8>,
    pub gate: AccountLimitGate,
    pub vendor_percent: Option<u8>,
}

/// Stored account evidence for one row of the plan in Settings and Usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPlanLimits {
    pub account_id: Uuid7,
    pub gates: Vec<AccountPlanGate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<AccountPlanUnavailable>,
}

wire_enum!(AccountPlanUnavailable {
    Removed,
    SignedOut,
    Expired,
    Metered
});

/// Who pays, by the last answer of the account's client (accounts.md 1.4). An answer counts until
/// the client gives another one, however old it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Payer {
    /// The plan. Also a client that has no such report, whose account keeps the kind that the person
    /// gave it, and an account in which nobody is signed in: its refusal is about the sign-in.
    Plan,
    /// A plan, by a token that can be another person's. adehq cannot check whose it is.
    Token,
    /// The use is paid: a key, a cloud provider, or a way that adehq does not know.
    Key,
    /// The client has never said it.
    Untold,
}

/// What pays for the work on an account in place of its plan, or hides who pays. It names the file or
/// the variable and never holds a value from there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidElsewhere {
    pub kind: PaidElsewhereKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variable: Option<String>,
}

impl PaidElsewhere {
    /// Whether it is known that a key pays. Of the rest nobody can say who does.
    pub(crate) fn is_key(&self) -> bool {
        matches!(
            self.kind,
            PaidElsewhereKind::Key | PaidElsewhereKind::KeyCommand
        )
    }

    /// The account's own kind or its client says that a key pays.
    pub(crate) fn by_key() -> Self {
        Self {
            kind: PaidElsewhereKind::Key,
            path: None,
            variable: None,
        }
    }

    pub(crate) fn is_unnamed(&self) -> bool {
        !self.is_key() && self.path.is_none() && self.variable.is_none()
    }

    /// Something hides who pays, and there is no file or variable to name for it.
    pub(crate) fn unnamed() -> Self {
        Self {
            kind: PaidElsewhereKind::Way,
            ..Self::by_key()
        }
    }
}

impl Account {
    pub fn payer(&self) -> Payer {
        if self.key.is_some() {
            return Payer::Key;
        }
        let plan = match self.client {
            AccountClient::ClaudeCode => "claude.ai",
            AccountClient::Codex => "chatgpt",
            _ => return Payer::Plan,
        };
        if self.sign_in.state == SignInState::SignedOut {
            return Payer::Plan;
        }
        match self.sign_in.method.as_deref() {
            None => Payer::Untold,
            Some("none") => Payer::Plan,
            Some(method) if method == plan => Payer::Plan,
            Some("oauth_token") if self.client == AccountClient::ClaudeCode => Payer::Token,
            Some(_) => Payer::Key,
        }
    }

    /// Whether no plan pays at all: the account is stored as one that pays by use, or its client names
    /// a key. «Can spend past its plan» is not true of it.
    pub fn has_no_plan(&self) -> bool {
        self.kind != AccountKind::Subscription || self.payer() == Payer::Key
    }

    /// Whether work on the account can cost money: the one rule for the plan, a session's own
    /// account, a move, a recovery and the question to the person.
    pub fn is_metered(&self) -> bool {
        self.has_no_plan() || self.overage != AccountOverage::None
    }

    /// Whether the plan of a project may take the account by itself: work there costs nothing more,
    /// and adehq can tell whose subscription it is.
    pub fn plan_may_take(&self) -> bool {
        !self.is_metered() && self.payer() != Payer::Token
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHome {
    pub path: String,
    pub canonical_path: Option<String>,
    pub location: HomeLocation,
    pub origin: HomeOrigin,
    pub state: HomeState,
    /// Another folder stands at the account's path, and nobody has said whose it is (1.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// Whom the client named in such a folder, when it is not the account's own person (1.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in_as: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSignIn {
    pub state: SignInState,
    pub source: SignInSource,
    pub method: Option<String>,
    pub identity: Option<String>,
    pub plan: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub checked_at: Option<Timestamp>,
}

impl Default for AccountSignIn {
    fn default() -> Self {
        Self {
            state: SignInState::Unknown,
            source: SignInSource::None,
            method: None,
            identity: None,
            plan: None,
            expires_at: None,
            checked_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLimitReading {
    pub source: LimitSource,
    pub read_at: Timestamp,
    pub verdict: LimitVerdict,
    pub windows: Vec<AccountLimitWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_credits: Option<CodexCredits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_reset_grants: Option<CodexResetGrants>,
    /// The source reported a window that is not here or could not be read whole. The verdict does
    /// not show it: one window above the move bound already makes that `full`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexCredits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_credits: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexResetGrants {
    pub available_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_reported_expires_at: Option<Timestamp>,
}

impl AccountLimitReading {
    /// Recheck a stored reading at the time it is used. Move admission supplies
    /// its freshness limit in milliseconds.
    pub fn verdict_at(&self, at: i64, max_age_ms: Option<i64>) -> LimitVerdict {
        let too_old = max_age_ms.is_some_and(|limit| self.age_ms(at).is_none_or(|age| age > limit));
        let reset_passed = self.verdict == LimitVerdict::Room
            && self.windows.iter().any(|window| {
                window.resets_at.as_deref().is_some_and(|reset| {
                    parse_limit_timestamp(reset).is_none_or(|reset| reset < at)
                })
            });
        if too_old || reset_passed {
            LimitVerdict::Unknown
        } else {
            self.verdict
        }
    }

    /// Whether a window is used up at `at`. One without a reset is, until a newer answer comes.
    pub(crate) fn used_up_at(&self, at: i64) -> bool {
        self.windows.iter().any(|window| {
            let used = window.used_percent.as_ref().and_then(|used| used.as_f64());
            let reset = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            (window.reached || used.is_some_and(|used| used >= 100.0))
                && reset.is_none_or(|reset| reset > at)
        })
    }

    pub(crate) fn age_ms(&self, at: i64) -> Option<i64> {
        Some(at.saturating_sub(parse_limit_timestamp(&self.read_at)?))
    }
}

pub(crate) fn parse_limit_timestamp(value: &str) -> Option<i64> {
    Some(DateTime::parse_from_rfc3339(value).ok()?.timestamp_millis())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLimitWindow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub used_percent: Option<serde_json::Number>,
    pub resets_at: Option<Timestamp>,
    pub window_minutes: Option<u64>,
    pub reached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountClientInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_server: Option<LocalServerSupport>,
    pub client: AccountClient,
    pub installed: bool,
    pub program: Option<String>,
    pub version: Option<String>,
    pub home_variable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_variables: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_available: Option<bool>,
    pub default_home: String,
    pub multi_account: bool,
    pub checked_at: Timestamp,
    /// What installing the client would do on this OS (accounts.md 2.7); only for a client that
    /// is not installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<AccountInstallPlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalServerSupport {
    pub platform: InstallPlatform,
    pub qualified: bool,
    pub versions: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInstallPlan {
    pub platform: InstallPlatform,
    pub command: String,
    pub script_url: String,
    pub source_host: String,
    pub other_hosts: Vec<String>,
    pub files: Vec<String>,
    pub profile_edit: ProfileEdit,
    pub profile_files: Vec<String>,
    pub notes: Vec<InstallNote>,
}

/// The latest install of one client, kept in the core's memory (accounts.md 2.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInstall {
    pub install_id: Uuid7,
    pub client: AccountClient,
    pub state: InstallState,
    pub script_sha256: Option<String>,
    pub exit_code: Option<u32>,
    pub output: String,
    pub output_truncated: bool,
    pub failure: Option<InstallFailure>,
    pub failure_detail: Option<String>,
    pub program: Option<String>,
    pub version: Option<String>,
    pub started_at: Timestamp,
    pub finished_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHomeCandidate {
    pub client: AccountClient,
    pub path: String,
    pub found_by: FoundBy,
    pub exists: bool,
    pub account_id: Option<Uuid7>,
    pub generator: Option<AccountGenerator>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGenerator {
    pub name: GeneratorName,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBinding {
    pub client: AccountClient,
    pub account_id: Uuid7,
    pub resolved_by: ResolvedBy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSpendCap {
    pub amount_minor: u64,
    pub currency: String,
    pub period: SpendPeriod,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSpending {
    pub revision: u64,
    pub on: bool,
    pub restored: bool,
    pub replaced: bool,
    pub limit: Option<AccountSpendCap>,
    pub task_limit_minor: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spent: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountSpendingSetArgs {
    pub account_id: Uuid7,
    pub expected_revision: u64,
    pub on: bool,
    pub limit: AccountSpendCap,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_limit_minor: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm_spend: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProjectEntry {
    pub account_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    pub spend_cap: Option<AccountSpendCap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProjectSettings {
    pub project_id: Uuid7,
    pub auto_move: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_share_percent: Option<u8>,
    pub allowed: Vec<AccountProjectEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProjectResult {
    pub settings: AccountProjectSettings,
    /// Only `account.project.get` computes the project's current shares (4.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shares: Option<Vec<AccountProjectShare>>,
    /// Present for managed projects, in primary then overflow order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_limits: Option<Vec<AccountPlanLimits>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMoveEvidence {
    pub signal: MoveSignal,
    pub detail: String,
    pub reading: Option<AccountLimitReading>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_stop: Option<AccountGateStop>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMove {
    pub move_id: Uuid7,
    pub terminal_id: Uuid7,
    pub role_id: Option<Uuid7>,
    pub client: AccountClient,
    pub from_account_id: Uuid7,
    pub to_account_id: Uuid7,
    pub trigger: MoveTrigger,
    pub evidence: Option<AccountMoveEvidence>,
    pub vendor_session_id: String,
    pub state: MoveState,
    pub outcome: Option<MoveOutcome>,
    pub lost: Vec<MoveLoss>,
    pub failure: Option<Error>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The account whose limit made the core move an agent by itself to the one it works on now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLimitMove {
    pub from_account_id: Uuid7,
    pub resets_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMoveSkip {
    pub account_id: Uuid7,
    pub reason: MoveSkipReason,
    /// The end of the hold, for `account_held`. Absent once that hold is over. For `slowed`, when
    /// the account stops keeping its reserve and the core tries the move again; absent once it has,
    /// while no reset is known, and where the project would not move the agent there. For
    /// `model_overloaded`, when the core tries the move again; absent once it has. For
    /// `reading_unknown`, the same where the reserve of that account has ended and only its
    /// reading is still to come.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
    /// For `left_on_limit` of a person's move: what came of asking the account then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<MoveAsked>,
    /// `reading_unknown`: the account's client did not say who is signed in. With `until` the core
    /// asks it again then; without, it asks no more, and the person has to start the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<UnansweredSignIn>,
    /// `reading_unknown`: the installed Claude Code does not tell how much of the limit is left. The
    /// core tries the move again when another version is installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<ClientVersion>,
    /// `reading_unknown`: when the core first found the account without a reading after its kept
    /// reserve. With `until` it looks again then; without, it looks no more, and the person has to
    /// start the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_since: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnansweredSignIn {
    pub client: AccountClient,
    /// When the client was silent for the first time.
    pub since: Timestamp,
    /// The question under way. The store alone keeps it, and nobody else is told.
    #[serde(skip)]
    pub(crate) asking: Option<SignInQuestion>,
}

/// A question that has been put and has no answer yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SignInQuestion {
    /// The running core that puts it (`instance_id`). In the record of another core it was cut off.
    pub(crate) core: String,
    /// It stands in for one that was cut off before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) repeats: bool,
}

impl AccountMoveSkip {
    /// The account keeps its reserve, or has only no reading since that ended (accounts.md 5.3).
    /// With `until` the core tries the move again then.
    pub(crate) const fn keeps_reserve(&self) -> bool {
        matches!(
            self.reason,
            MoveSkipReason::Slowed | MoveSkipReason::ReadingUnknown
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMoveBlocked {
    pub block_id: Uuid7,
    pub terminal_id: Uuid7,
    pub role_id: Option<Uuid7>,
    pub client: AccountClient,
    pub from_account_id: Uuid7,
    pub evidence: AccountMoveEvidence,
    pub skipped: Vec<AccountMoveSkip>,
    pub created_at: Timestamp,
}

wire_enum!(ClientIconId {
    ClaudeCode,
    Codex,
    QwenCode,
    Antigravity,
    GeminiCli,
    CopilotCli,
    Cursor,
    OpenCode2
});

impl ClientIconId {
    pub const ALL: [Self; 8] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::QwenCode,
        Self::Antigravity,
        Self::GeminiCli,
        Self::CopilotCli,
        Self::Cursor,
        Self::OpenCode2,
    ];

    /// The file stem in the icon folder, the same word as on the wire.
    pub fn stem(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::QwenCode => "qwen_code",
            Self::Antigravity => "antigravity",
            Self::GeminiCli => "gemini_cli",
            Self::CopilotCli => "copilot_cli",
            Self::Cursor => "cursor",
            Self::OpenCode2 => "open_code2",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconMediaType {
    #[serde(rename = "image/svg+xml")]
    Svg,
    #[serde(rename = "image/png")]
    Png,
}

/// The owner's own copy of a client's icon (core-ipc 14): base64 of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientIcon {
    pub client: ClientIconId,
    pub media_type: IconMediaType,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientIconsResult {
    pub icons: Vec<ClientIcon>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectResult {
    pub clients: Vec<AccountClientInfo>,
    pub candidates: Vec<AccountHomeCandidate>,
    pub scan_partial: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListResult {
    pub accounts: Vec<Account>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_key_adds: Vec<super::account_keys::PendingKeyAdd>,
}

macro_rules! args {
    ($name:ident { $($required:ident: $ty:ty),+ $(,)? } optional { $($optional:ident: $opt:ty),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(pub $required: $ty,)+
            $(#[serde(skip_serializing_if = "Option::is_none")]
            pub $optional: Option<$opt>,)*
        }
    };
}

args!(RegisterArgs { client: AccountClient, path: String, kind: AccountKind } optional {
    label: String, overage: AccountOverage, projection: Projection, confirm_sole_writer: bool,
    make_default: bool,
});
args!(CreateArgs { client: AccountClient, label: String, kind: AccountKind } optional {
    overage: AccountOverage, make_default: bool,
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateArgs {
    pub account_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<AccountKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overage: Option<AccountOverage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_top_up: Option<CodexTopUp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection: Option<Projection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_sole_writer: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handover: Option<GeneratorHandover>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "ceiling_patch"
    )]
    pub limit_ceiling_percent: Option<Option<u8>>,
}

args!(GeneratorGetArgs { account_id: Uuid7 } optional { source: String });
args!(GeneratorPreviewArgs { account_id: Uuid7, source: String } optional {});
args!(GeneratorLayerArgs { account_id: Uuid7, source: String, action: GeneratorLayerAction } optional {
    destination: String, content: String,
});

wire_enum!(GeneratorLayerAction {
    Add,
    Check,
    Disable
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneratorHandover {
    pub review: Uuid7,
    pub targets: Vec<usize>,
}

#[derive(Serialize, Deserialize)]
pub struct GeneratorOptions {
    pub evidence: Vec<String>,
    /// The kind of each line of `evidence`, in its order. A core before them sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signs: Option<Vec<GeneratorSign>>,
    pub sources: Vec<String>,
    pub layer: Option<GeneratorLayerPlan>,
    pub layer_on: bool,
}

wire_enum!(GeneratorSignKind {
    Source,
    Fence,
    HooksLock,
    HomeLink,
    OutsideLink
});

#[derive(Serialize, Deserialize)]
pub struct GeneratorSign {
    pub kind: GeneratorSignKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct GeneratorLayerPlan {
    pub base: String,
    pub folder: String,
    pub destination: String,
    pub content: String,
    pub blockers: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct GeneratorLayerResult {
    pub state: String,
    pub paths: Vec<String>,
    pub items: Vec<GeneratorLayerItem>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub node_download_failed: bool,
}

#[derive(Serialize, Deserialize)]
pub struct GeneratorLayerItem {
    pub name: String,
    pub path: String,
    pub state: String,
}

#[derive(Serialize, Deserialize)]
pub struct GeneratorPreview {
    pub review: Uuid7,
    pub targets: Vec<GeneratorTarget>,
    pub left_out: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct GeneratorTarget {
    pub id: usize,
    pub path: String,
    pub key: Option<Vec<String>>,
    pub scope: String,
    pub kind: String,
    pub size: Option<u64>,
    pub current_hash: Option<String>,
    pub generated_hash: Option<String>,
    pub blocked: bool,
    /// Handed over before the owner's Rulesync changed, so ticked in the new review.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen: bool,
}

fn ceiling_patch<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<Option<u8>>, D::Error> {
    Option::<u8>::deserialize(value).map(Some)
}

args!(AccountIdArgs { account_id: Uuid7 } optional {});
args!(CheckSignInArgs { account_id: Uuid7 } optional { same_account: bool });
args!(AccountProjectGetArgs { project_id: Uuid7 } optional {});
args!(MoveArgs { terminal_id: Uuid7, expect_generation: u64, to_account_id: Uuid7 } optional {
    confirm_spend: bool, expect_billing_route_verified: bool,
});
args!(MoveGetArgs { move_id: Uuid7 } optional {});
args!(MovePreviewArgs { terminal_id: Uuid7, expect_generation: u64, to_account_id: Uuid7 } optional {});
args!(InstallArgs { client: AccountClient } optional {});
args!(InstallGetArgs { client: AccountClient } optional {});
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rescan: Option<bool>,
}
args!(ProbeHomeArgs { client: AccountClient, path: String } optional {});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountModelOption {
    pub id: String,
    pub output_micros_per_mtok: Option<u64>,
    pub efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// The model behind `id`, where that is a name for the newest one of a family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOptionsResult {
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model_source: Option<DefaultModelSource>,
    pub models: Vec<AccountModelOption>,
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<ModelCatalog>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_throttled: Option<bool>,
    /// The next start on the resolved account opens Codex's question about ADE's hooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_hooks_question: Option<bool>,
}

wire_enum!(DefaultModelSource {
    AccountSettings,
    ProjectSettings,
    LaunchEnvironment,
    Program
});

wire_enum!(ModelCatalogSource {
    VendorApi,
    VendorClient,
    VendorCache,
    Configured,
    AdeBuiltin,
    Documented
});
wire_enum!(ModelCatalogStatus {
    Ready,
    Stale,
    Offline,
    Unavailable
});
wire_enum!(ModelCatalogError {
    Offline,
    Timeout,
    RateLimited,
    AuthRequired,
    AccessDenied,
    Unsupported,
    InvalidCatalog,
    SourceFailed,
    ProfileChanged,
    ProfileMissing,
    ProfileNotDirectory,
    ProfileUnreadable
});
wire_enum!(ModelRefreshMode { IfStale, Force });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalog {
    pub account_id: Option<Uuid7>,
    pub account_kind: Option<AccountKind>,
    pub source: Option<ModelCatalogSource>,
    pub fetched_at: Option<Timestamp>,
    pub stale_at: Option<Timestamp>,
    pub published_on: Option<String>,
    pub refreshable: bool,
    pub status: ModelCatalogStatus,
    pub error: Option<ModelCatalogError>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_by_organization: bool,
}

args!(ModelOptionsArgs { client: AccountClient } optional {
    account_id: Uuid7, role_id: Uuid7, project_id: Uuid7, passive: bool,
});

args!(ModelOptionsRefreshArgs {
    account_id: Uuid7, client: AccountClient, mode: ModelRefreshMode
} optional {});

args!(ResolveArgs { client: AccountClient } optional {
    account_id: Uuid7, role_id: Uuid7, project_id: Uuid7,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterResult {
    pub account: Account,
    pub outcome: RegisterOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeHomeResult {
    pub sign_in: AccountSignIn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountResult {
    pub account: Account,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSignInResult {
    pub account: Account,
    /// The settings file because of which no client was asked (accounts.md 1.5, rule 11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<CheckedSettings>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedSettings {
    pub path: String,
    pub reason: SettingsReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsReason {
    Unreadable,
    NamesKey,
    /// It names a command that prints the key.
    NamesKeyCommand,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadLimitsResult {
    pub account_id: Uuid7,
    pub reading: Option<AccountLimitReading>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaceSetArgs {
    pub account_id: Uuid7,
    pub pace: super::usage::UsagePaceMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaceSetResult {
    pub pace: super::usage::UsagePaceMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInResult {
    pub terminal_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetDefaultResult {
    pub account: Account,
    pub previous_default_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallResult {
    pub install: AccountInstall,
}

wire_enum!(ProjectionStateName {
    Never,
    Ok,
    Waiting,
    Paused,
    Failed
});

/// The account's projection (homes.md 1.8, 1.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountProjectionState {
    pub state: ProjectionStateName,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reason: Option<String>,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<AccountProjectionPause>,
}

/// What the owner reviews before a resolution answers the pause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountProjectionPause {
    pub pause_id: Uuid7,
    pub targets: Vec<AccountPausedTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPausedTarget {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<Vec<String>>,
    /// `None` for a removed target or one holding entries the guard refuses.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub hash: Option<String>,
    pub refused: Vec<String>,
    /// «Взять изменения в источник» can take this target (a skill folder of the home); otherwise
    /// only «Вернуть версию adehq» is offered.
    pub take_changes: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnSkillsPreviewArgs {
    /// Absent: the folder approved before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

/// Each decision takes its own arguments and no others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum OwnSkillsSetArgs {
    /// The folder and the content the person was shown.
    Apply {
        folder: String,
        hash: String,
    },
    Back {},
    Off {},
    /// One account that failed, once more.
    Retry {
        account_id: Uuid7,
    },
}

wire_enum!(OwnSkillsFolder {
    Same,
    Changed,
    Gone,
    Unusable
});

wire_enum!(OwnSkillsAccountState {
    Current,
    Applying,
    Waiting,
    Paused,
    Failed
});

/// A person's own skills and rules (2.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkills {
    /// False where ADE cannot copy yet (Windows).
    pub available: bool,
    pub on: bool,
    /// The approved folder, or the last one after it was switched off.
    pub folder: Option<String>,
    /// How the folder compares with the copy; `None` while it is off.
    pub folder_state: Option<OwnSkillsFolder>,
    /// The version `back` returns; `None` without one.
    pub previous: Option<OwnSkillsVersion>,
    pub skills: usize,
    pub rules: usize,
    pub accounts: Vec<OwnSkillsAccount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkillsVersion {
    pub skills: usize,
    pub rules: usize,
    pub approved_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkillsAccount {
    pub account_id: Uuid7,
    pub label: String,
    pub client: AccountClient,
    pub state: OwnSkillsAccountState,
    /// The agents whose end a waiting account waits for.
    pub agents: Vec<OwnSkillsAgent>,
    /// The client also runs outside ADE.
    pub outside: bool,
    pub projection: AccountProjectionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkillsAgent {
    pub name: Option<String>,
    pub project: Option<String>,
}

wire_enum!(OwnSkillsKind { Skill, Rule });
wire_enum!(OwnSkillsChange {
    Added,
    Changed,
    Removed,
    Same
});
wire_enum!(OwnSkillsEverywhere { All, Codex });
wire_enum!(OwnSkillsWhy {
    Credential,
    Hooks,
    Mcp,
    Link,
    NoSkillFile,
    NoDescription,
    SameName,
    Unreadable,
    TooLarge,
    Unsupported,
    OtherClient,
    Other
});

/// What the folder holds now, against the copy in use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkillsPreview {
    pub folder: String,
    pub hash: String,
    pub items: Vec<OwnSkillsItem>,
    pub left_out: Vec<OwnSkillsLeftOut>,
    /// The first copy downloads Node and Rulesync.
    pub needs_download: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkillsItem {
    pub kind: OwnSkillsKind,
    pub name: String,
    pub change: OwnSkillsChange,
    /// The files that differ, for a changed item.
    pub files: Vec<OwnSkillsFile>,
    pub everywhere: Option<OwnSkillsEverywhere>,
    pub dropped: Vec<String>,
    pub only: Option<AccountClient>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkillsFile {
    pub path: String,
    pub change: OwnSkillsChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSkillsLeftOut {
    pub item: String,
    pub why: OwnSkillsWhy,
    pub detail: Option<String>,
}

args!(ProjectionRollbackArgs { account_id: Uuid7, manifest: u64 } optional {});

wire_enum!(ProjectionChoice {
    TakeChanges,
    Restore
});

args!(ProjectionResolveArgs { account_id: Uuid7, pause_id: Uuid7, choice: ProjectionChoice } optional {});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionResult {
    pub account_id: Uuid7,
    pub projection: AccountProjectionState,
}

wire_enum!(ResolveOutcome { Resolved, Refused });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionResolveResult {
    pub account_id: Uuid7,
    pub projection: AccountProjectionState,
    pub outcome: ResolveOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveResult {
    pub r#move: AccountMove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovePreviewResult {
    pub billing_route_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveResult {
    pub account_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolveResult {
    pub binding: AccountBinding,
    pub account: Account,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_elsewhere: Option<PaidElsewhere>,
}

/// Owner's decisions are indexed by source row, in file order. Absent entries keep native settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportChoices {
    #[serde(default)]
    pub accounts: Vec<ImportAccountChoice>,
    #[serde(default)]
    pub pins: Vec<ImportPinChoice>,
    #[serde(default)]
    pub roles: Vec<ImportRoleChoice>,
    #[serde(default)]
    pub holds_reviewed: bool,
    /// Answers about the preview's rules, by their IDs. A rule without one stays as it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<ImportRuleChoice>,
    /// Answers about the files a project's roles reread, by the project's ID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rereads: Vec<ImportRuleChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRuleChoice {
    pub id: String,
    pub take: bool,
}

impl ImportChoices {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportAccountChoice {
    pub label: Option<String>,
    #[serde(default)]
    pub skip: bool,
    pub kind: Option<AccountKind>,
    pub overage: Option<AccountOverage>,
    pub ceiling: Option<u8>,
    #[serde(default)]
    pub make_default: bool,
    #[serde(default)]
    pub reviewed: bool,
    /// Existing Qwen account selected as a replacement for a key-backed source row.
    pub replacement: Option<Uuid7>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportPinChoice {
    #[serde(default)]
    pub skip: bool,
    #[serde(default)]
    pub apply: bool,
    #[serde(default)]
    pub reduced: bool,
    pub share: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotas: Vec<ImportQuota>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_move: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportQuota {
    pub source_id: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub limit_share_percent: Option<u8>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub five_hour_share_percent: Option<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRoleChoice {
    #[serde(default)]
    pub skip: bool,
    pub project_id: Option<Uuid7>,
    pub key: Option<String>,
    pub account: Option<String>,
    /// The project's plan picks the account of each start, and the model and effort with it. In
    /// place of `account`, for a project that has a plan.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_plan: bool,
    /// `true` gives the role the file's model and effort. `false` leaves an existing role its own
    /// and a new one the client's default. Without it an existing role keeps its own, and a new
    /// one takes the file's unless the client does not list that model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take_model: Option<bool>,
    /// The role's two files, `None` for one that is left out. Without it the import takes those
    /// the router would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reread: Option<ImportRereadChoice>,
    /// Without it a new role stands and one that ADE has stays as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRereadChoice {
    pub corrections: Option<String>,
    pub restart: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportPreviewArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_preview_id: Option<Uuid7>,
    pub accounts_path: String,
    pub compact_path: String,
    #[serde(default, skip_serializing_if = "ImportChoices::is_empty")]
    pub choices: ImportChoices,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileConfirmArgs {
    pub review_id: Uuid7,
    pub accept_new_registration: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileCancelArgs {
    pub review_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileChoice {
    pub id: Uuid7,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileReview {
    pub review_id: Uuid7,
    pub account_id: Uuid7,
    pub expires_at: Timestamp,
    pub was_default: bool,
    pub projects: Vec<ProfileChoice>,
    pub roles: Vec<ProfileChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRegistration {
    pub account_id: Uuid7,
    pub new_account_id: Uuid7,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCancellation {
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportTokenArgs {
    pub preview_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreview {
    pub preview_id: Uuid7,
    pub ready: bool,
    pub accounts: Vec<ImportAccountRow>,
    pub pins: Vec<ImportPinRow>,
    pub roles: Vec<ImportRoleRow>,
    pub projects: Vec<ImportProject>,
    pub account_options: Vec<ImportAccountOption>,
    pub not_imported: Vec<String>,
    /// Entries of `not_imported` about money, limits and prohibitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub without_effect: Vec<String>,
    /// Omitted when no rule of the router differs from the pick policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<ImportRules>,
    /// Projects whose list of files in the router differs from ADE's or cannot be taken whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rereads: Vec<ImportProjectReread>,
}

// What a file of the router's list cannot be: `outside` the project, or there at all. `native`:
// Claude Code rereads it itself. `not_markdown`: ADE cuts decisions by the line.
wire_enum!(ImportFileRefusal {
    Outside,
    Native,
    Missing,
    NotMarkdown
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRefusedFile {
    /// As the router's file names it.
    pub file: String,
    pub reason: ImportFileRefusal,
}

/// The files all roles of a project reread after a compaction (import.md, Rereading).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProjectReread {
    pub project_id: Uuid7,
    pub name: String,
    pub current_rules: Vec<String>,
    /// The rule files after the import, if the owner takes the router's list.
    pub rules: Vec<String>,
    pub current_decisions: Option<String>,
    pub decisions: Option<String>,
    /// Whether the two lists differ, which is what the owner answers about.
    pub differs: bool,
    /// How many of the files fit into what a role gets. Omitted when all do, and otherwise the
    /// list cannot be taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    pub refused: Vec<ImportRefusedFile>,
}

// `enabled`: the role gets its two files after a compaction. `incomplete`: not until both are
// chosen. `kept`: the role has both in ADE already, and the import leaves them.
// `seat_unavailable`: the role is not standing. `too_long`: the names do not fit beside the
// project's.
wire_enum!(ImportRereadStatus {
    Enabled,
    Incomplete,
    Kept,
    ClientUnavailable,
    SeatUnavailable,
    TooLong
});

/// What of the role's `read` list becomes the two files it rereads after a compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRoleReread {
    pub status: ImportRereadStatus,
    /// The client of the role's account.
    pub client: AccountClient,
    /// The files that can be chosen, by the names the role's settings take.
    pub files: Vec<String>,
    pub corrections: Option<String>,
    pub restart: Option<String>,
    /// With `too_long`: how many files fit, the project's included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    pub refused: Vec<ImportRefusedFile>,
}

/// The router's rules that differ from the pick policy (import.md, Selection rules).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRules {
    /// The policy file is damaged or unreadable, so no rule can be taken and none is listed.
    pub damaged: bool,
    /// There is no policy file yet. The first rule taken creates it, with the release's table of
    /// models in it.
    pub creates_file: bool,
    pub rows: Vec<ImportRuleRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRuleRow {
    /// Names the rule in `ImportRuleChoice`.
    pub id: String,
    #[serde(flatten)]
    pub rule: ImportRule,
}

/// What the policy has now beside what the router has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case")]
pub enum ImportRule {
    Fable {
        current: bool,
        router: bool,
    },
    /// The ceilings that differ.
    Effort {
        efforts: Vec<ImportEffort>,
    },
    ClaudeReserve {
        current: ImportClaudeReserve,
        router: ImportClaudeReserve,
    },
    /// New sessions of each imported account in 20 minutes.
    Burst {
        /// The numbers the accounts have now, each once.
        current: Vec<u32>,
        /// `None` when the router allows none: the policy cannot say that, and the rule cannot be
        /// taken.
        router: Option<u32>,
    },
    AccountReserve {
        source_id: String,
        label: String,
        current: u8,
        router: u8,
    },
    ProjectPause {
        project_id: Uuid7,
        name: String,
        current: bool,
        router: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportEffort {
    /// `None` for the Fable models.
    pub client: Option<AccountClient>,
    pub current: crate::pick::Effort,
    pub router: crate::pick::Effort,
    /// The router's word when the policy has no such level and takes `router` in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_level: Option<ImportEffortLevel>,
}

wire_enum!(ImportEffortLevel { Persistent, Ultra });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportClaudeReserve {
    pub enabled: bool,
    /// The kinds of work that stay on Claude.
    pub stay_kinds: Vec<crate::pick::Kind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProject {
    pub id: Uuid7,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportAccountOption {
    /// A live ADE account ID or an import row selector.
    pub selection: String,
    pub label: String,
    pub client: AccountClient,
    pub home: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportAccountRow {
    pub source_id: String,
    pub label: String,
    pub client: Option<AccountClient>,
    pub home: Option<String>,
    pub disposition: String,
    pub issue: Option<String>,
    pub review: bool,
    pub replacement_required: bool,
    pub paused: bool,
    pub kind: Option<AccountKind>,
    pub overage: Option<AccountOverage>,
    pub current_ceiling: Option<u8>,
    pub switch_ceiling: Option<u8>,
    pub ceiling: Option<u8>,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPinRow {
    pub name: String,
    pub project_id: Option<Uuid7>,
    pub disposition: String,
    pub issue: Option<String>,
    pub original: Vec<String>,
    pub reduced: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omitted: Vec<ImportOmission>,
    pub current: Vec<String>,
    pub current_share: Option<u8>,
    pub share: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<ImportPinPlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportOmission {
    pub source_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPinPlan {
    pub managed: bool,
    pub current_auto_move: bool,
    pub auto_move: bool,
    pub quotas: Vec<ImportQuota>,
    pub candidates: Vec<ImportCandidates>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportCandidates {
    pub kind: crate::pick::Kind,
    pub model: Option<String>,
    pub accounts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub policy_clients: Vec<AccountClient>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRoleRow {
    pub title: String,
    pub session_id: String,
    /// Digest of the role's importable source metadata, independent of owner choices.
    pub source_revision: String,
    pub project_id: Option<Uuid7>,
    pub key: String,
    pub seat: super::control::ControlSet,
    pub disposition: String,
    pub issue: Option<String>,
    pub suggested_account: Option<String>,
    pub selected_account: Option<String>,
    /// Whether the project's plan picks the account. Omitted when the project has no plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_plan: Option<bool>,
    /// Whether the import makes the role a standing one. Omitted when it stands already, by its
    /// set or its record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<bool>,
    /// Omitted when the file names neither a model nor an effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ImportRoleModel>,
    /// Omitted when the file lists nothing to read, and while the role has no account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reread: Option<ImportRoleReread>,
    /// Omitted when the file names no language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<ImportRoleLanguage>,
    /// What the role has now, or gets when the import creates it. The file never names one.
    /// Omitted while no role is settled for the row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<super::agents::RolePermission>,
}

wire_enum!(ImportModelStatus {
    Listed,
    NotListed,
    NotChecked
});
// What a confirmation does. `choose` waits for the owner's answer and writes nothing until then.
wire_enum!(ImportModelOutcome {
    Unchanged,
    Take,
    Keep,
    Choose
});

/// The file's model and effort for one role beside those the role has (import.md, Model and
/// effort).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRoleModel {
    /// As the file names them.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Whether the chosen account's client lists the file's model.
    pub status: ImportModelStatus,
    /// The client or the listed model has no such effort. With the file's model the role then
    /// runs at the client's default.
    pub effort_unsupported: bool,
    pub current_model: Option<String>,
    pub current_effort: Option<String>,
    pub outcome: ImportModelOutcome,
}

wire_enum!(ImportLanguageStatus {
    Copied,
    Kept,
    Unknown,
    ClientUnavailable
});

/// What becomes of the file's language for one role (import.md, Answer language). Never the
/// file's own word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRoleLanguage {
    pub status: ImportLanguageStatus,
    /// The language the role gets or keeps.
    pub answer_language: Option<super::agents::AnswerLanguage>,
}

/// A role that got its language from the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedLanguage {
    pub role_id: Uuid7,
    pub title: String,
    pub answer_language: super::agents::AnswerLanguage,
}

/// The permission of a role the import wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedPermission {
    pub role_id: Uuid7,
    pub title: String,
    pub permission: super::agents::RolePermission,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReceipt {
    pub accounts: usize,
    pub pins: usize,
    pub roles: usize,
    /// Omitted when no role got one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<ImportedLanguage>,
    /// Omitted when the import wrote no role.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<ImportedPermission>,
    /// Omitted when the owner took no rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<ImportedRules>,
}

/// The rules the owner took. They go to the policy file after the store has committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedRules {
    pub count: usize,
    pub state: ImportedRulesState,
}

// `not_saved`: the same confirmation writes them again. `changed`: the policy file is no longer
// the one the owner saw. `expired`: the preview is gone, and a new one compares again.
wire_enum!(ImportedRulesState {
    Saved,
    NotSaved,
    Changed,
    Expired
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPlanGetArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountPlanPreviewTarget {
    NewAgent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountPlanListTarget {
    AutomaticAccounts,
}

/// The account the next press on a role starts on (accounts.md 3.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPlanLaunchPreview {
    pub project_id: Uuid7,
    pub role_id: Uuid7,
    pub session: super::agents::AdapterSessionMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum AccountPlanPreviewArgs {
    /// Before the others: its `session` is what tells it from a role's preview.
    Launch(AccountPlanLaunchPreview),
    Role {
        project_id: Uuid7,
        role_id: Uuid7,
        #[serde(skip_serializing_if = "Option::is_none")]
        plan: Option<crate::store::account_plan::AccountPlan>,
    },
    AutomaticAccounts {
        project_id: Uuid7,
        target: AccountPlanListTarget,
        #[serde(skip_serializing_if = "Option::is_none")]
        plan: Option<crate::store::account_plan::AccountPlan>,
    },
    Start {
        project_id: Uuid7,
        target: AccountPlanPreviewTarget,
        /// The client the person chose. Without one the plan gives it.
        #[serde(skip_serializing_if = "Option::is_none")]
        client: Option<AccountClient>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPlanSetArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    pub revision: i64,
    pub plan: Option<crate::store::account_plan::AccountPlan>,
    /// The exact list shown when allowing copies, or an empty list to withdraw approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_copy_accounts: Option<Vec<Uuid7>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// ADE-1143: only a page that asked for the stop kind of the start bound is sent it. A page
    /// of an older build gets the threshold with the same figures, and one that does not know the
    /// threshold either gets no stop kind.
    #[test]
    fn an_older_page_never_gets_the_start_bound_kind() {
        let stop = json!({
            "gate": "start_bound", "limit_percent": 98, "percent": 98,
            "window": "five_hour", "resets_at": "2027-01-01T07:00:00.000Z",
        });
        let sent = |limit_policy, start_bound| {
            let mut result = crate::ipc::object(json!({
                "terminals": [{"agent": {"gate_stop": stop}}],
                "ended": {"reason": "gate_stop", "gate": "start_bound"},
            }));
            for_page(&mut result, limit_policy, start_bound);
            Value::Object(result)
        };
        let stop_of = |page: &Value| page["terminals"][0]["agent"]["gate_stop"].clone();
        let mut threshold = stop.clone();
        threshold["gate"] = json!("project_threshold");

        let both = sent(true, true);
        assert_eq!(stop_of(&both), stop);
        assert_eq!(both["ended"]["gate"], "start_bound");

        let with_policy = sent(true, false);
        assert_eq!(stop_of(&with_policy), threshold);
        assert_eq!(with_policy["ended"]["gate"], "project_threshold");

        let with_kind = sent(false, true);
        assert_eq!(stop_of(&with_kind), stop);
        assert_eq!(with_kind["ended"]["gate"], "start_bound");

        let neither = sent(false, false);
        assert_eq!(stop_of(&neither), Value::Null);
        assert_eq!(neither["ended"], json!({"reason": "gate_stop"}));

        for older in [with_policy, neither] {
            assert!(!older.to_string().contains("start_bound"), "{older}");
        }
    }
}
