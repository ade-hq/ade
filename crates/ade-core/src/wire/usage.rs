//! Protocol types for the optional usage feature (usage.md 5).

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::Number;

use super::{
    accounts::{
        AccountClient, AccountKind, AccountLimitGate, AccountSpendCap, LimitSource, SignInState,
    },
    agents::AdapterTokens,
    common::{Timestamp, Uuid7},
    present_nullable,
    tasks::TaskKind,
};

pub const FEATURE: &str = "usage";
pub(crate) const OPS: &[&str] = &[
    "usage.limits",
    "usage.limits.watch",
    "usage.spend",
    "usage.models",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsagePeriod {
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(untagged)]
    Calendar(CalendarMonth),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CalendarMonth(pub NaiveDate);

impl TryFrom<String> for CalendarMonth {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        const INVALID: &str = "expected a calendar month in YYYY-MM form";
        if text.len() != 7 {
            return Err(INVALID);
        }
        let month =
            NaiveDate::parse_from_str(&format!("{text}-01"), "%Y-%m-%d").map_err(|_| INVALID)?;
        if month.year() < 1 || month.format("%Y-%m").to_string() != text {
            return Err(INVALID);
        }
        Ok(Self(month))
    }
}

impl From<CalendarMonth> for String {
    fn from(month: CalendarMonth) -> Self {
        month.0.format("%Y-%m").to_string()
    }
}

wire_enum!(UsageDimension {
    Project,
    Account,
    Model,
    Role
});
wire_enum!(UsageWindowClass {
    FiveHour,
    Week,
    Other
});
wire_enum!(UsageEndsBy {
    Reset,
    Length,
    None
});
wire_enum!(UsageWindowState {
    Current,
    Reset,
    Ended
});
wire_enum!(UsageForecastVerdict {
    LastsUntilReset,
    RunsOutBeforeReset,
    NotEnoughData
});
wire_enum!(UsagePaceMode { Slowed, Full });
wire_enum!(UsagePaceReasonCode {
    NoRoom,
    ReserveReached,
    NewWorkerRoom,
    HighRiskMargin,
    ClaudeWeekSpare,
    WeeklyPace
});
wire_enum!(UsageForecastUncertainty {
    Approximate,
    Variable
});
wire_enum!(UsageForecastBoundary {
    Reset,
    Gap,
    Discontinuity
});
wire_enum!(UsageNoneWhy {
    SignedOut,
    QuotaOnly,
    ProbeBlocked,
    ProbeNotEligible,
    ClaudePlatformUnsupported,
    ClaudeClientMissing,
    ClaudeVersionUnsupported,
    ClaudeAuthUnverified,
    ClaudePlanUnsupported,
    ClaudeOutputUnrecognised,
    ClaudeProbeFailed,
    ClaudeNoAnswer,
    ClaudeModelCall,
    ClaudeCaptureIncomplete,
    CodexNoWindows,
    AgyNoWindows,
    NoReading,
    QwenConsoleClosed,
    QwenConsoleLoading,
    QwenConsoleSignIn,
    QwenConsoleUnavailable,
    OpencodeNoWindows
});
wire_enum!(UsageHomeRefusal {
    Missing,
    NotADirectory,
    Changed
});
wire_enum!(UsageCompleteness {
    Complete,
    Incomplete,
    Unknown
});
wire_enum!(UsageBasis {
    ZeroLimit,
    Reached,
    Observed,
    NoCurrentWindow,
    Unknown
});
wire_enum!(UsageRelation {
    Allowed,
    Bound,
    Saved,
    Used
});
wire_enum!(UsagePlace {
    Allowed,
    Bound,
    Saved,
    Used,
    Other
});
wire_enum!(UsageEquivalentState {
    Priced,
    Partial,
    None
});
wire_enum!(UsageIntake {
    Supported,
    NotBuilt
});
wire_enum!(UsageChargesState { Unavailable });
wire_enum!(UsageChargesReason { NoSupportedRead });
wire_enum!(UsageOutcomesState { Unavailable });
wire_enum!(UsageOutcomesReason { NoTaskJournal });
wire_enum!(UsageOutcomesAvailableState { Available });
wire_enum!(UsageTaskRating {
    Shown,
    TooFew,
    LowCoverage
});
wire_enum!(UsageKindSource { RoleKey });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsageCurrency {
    #[serde(rename = "USD")]
    Usd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimitWindow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub class: UsageWindowClass,
    pub used_percent: Option<Number>,
    pub reached: bool,
    pub resets_at: Option<Timestamp>,
    pub window_minutes: Option<u64>,
    pub ends_at: Option<Timestamp>,
    pub ends_by: UsageEndsBy,
    pub state: UsageWindowState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<UsageForecast>,
    /// Percentage points left for a new worker (usage.md 2.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_percent: Option<Number>,
}

/// Whether an account slows down near its limits, and why it does now (usage.md 2.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsagePace {
    pub mode: UsagePaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
    pub reasons: Vec<UsagePaceReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsagePaceReason {
    pub reason: UsagePaceReasonCode,
    pub window: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub some_models: bool,
    pub used_percent: Number,
    pub until: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_out_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageForecast {
    pub verdict: UsageForecastVerdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<UsageForecastBoundary>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<UsageForecastEstimate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageForecastEstimate {
    pub rate_pp_per_hour: Number,
    pub sample_span_ms: i64,
    pub runs_out_at: Option<Timestamp>,
    pub uncertainty: UsageForecastUncertainty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReadingWindows {
    pub source: LimitSource,
    pub read_at: Timestamp,
    /// The client was asked again after `read_at` and gave nothing newer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_new_data: bool,
    pub completeness: UsageCompleteness,
    pub headline: Option<String>,
    pub windows: Vec<UsageLimitWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UsageLimitsReading {
    None {
        why: UsageNoneWhy,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked_at: Option<Timestamp>,
    },
    Empty {
        source: LimitSource,
        read_at: Timestamp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<UsageNoneWhy>,
    },
    Fresh(UsageReadingWindows),
    Stale(UsageReadingWindows),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimitShare {
    pub limit_percent: Option<u8>,
    pub gate: AccountLimitGate,
    pub basis: UsageBasis,
    pub inferred_end: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attributed_percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimitsProject {
    pub project_id: Uuid7,
    pub name: String,
    pub relations: Vec<UsageRelation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<UsageLimitShare>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_limits: Option<crate::wire::accounts::AccountPlanLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_cap: Option<AccountSpendCap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimitsAccount {
    pub account_id: Uuid7,
    pub client: AccountClient,
    pub label: String,
    pub kind: AccountKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metered: Option<bool>,
    pub is_default: bool,
    pub sign_in: SignInState,
    /// Why no start and no reading can use the account's folder now; absent when they can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<UsageHomeRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<UsagePlace>,
    pub reading: UsageLimitsReading,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewal: Option<LimitRenewal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_credits: Option<super::accounts::CodexCredits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_reset_grants: Option<super::accounts::CodexResetGrants>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_grant: Option<ApiGrantObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qwen_console_why: Option<UsageNoneWhy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<UsageLimitShare>,
    /// On subscriptions only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace: Option<UsagePace>,
    pub projects: Vec<UsageLimitsProject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiGrantObservation {
    pub observed_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_usd: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spent_usd: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_usd_per_day: Option<Number>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageLimitsArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LimitRenewal {
    Reading,
    Working,
    Failed { since: Timestamp, why: UsageNoneWhy },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageLimitsWatchArgs {
    pub account_ids: Vec<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimitsResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_refresh: Option<bool>,
    pub as_of: Timestamp,
    pub fresh_ms: i64,
    pub next_change_at: Option<Timestamp>,
    pub accounts: Vec<UsageLimitsAccount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UsageSpendKey {
    Project {
        id: Uuid7,
        label: String,
        removed: bool,
    },
    Account {
        id: Uuid7,
        label: String,
        client: AccountClient,
        removed: bool,
    },
    Model {
        client: AccountClient,
        model: String,
    },
    Role {
        id: Uuid7,
        key: String,
        label: String,
        project_id: Uuid7,
        project_label: String,
        removed: bool,
    },
    NoAccount {
        client: AccountClient,
    },
    NoModel {
        client: AccountClient,
    },
    Rest {
        rows: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEquivalent {
    pub state: UsageEquivalentState,
    pub amount_micros: u64,
    pub currency: UsageCurrency,
    pub unpriced_tokens: u64,
    pub lower_bound: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCharges {
    pub state: UsageChargesState,
    pub reason: UsageChargesReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSpendTotals {
    pub tokens: AdapterTokens,
    pub counted_tokens: u64,
    pub sessions: u64,
    pub equivalent: UsageEquivalent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSpendRow {
    pub key: UsageSpendKey,
    #[serde(flatten)]
    pub totals: UsageSpendTotals,
    pub rate_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charges: Option<UsageCharges>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLocalRow {
    pub client: AccountClient,
    pub engine: String,
    pub model: String,
    pub tokens: AdapterTokens,
    pub counted_tokens: u64,
    pub sessions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageMicros {
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
}

/// One entry of the rate table (usage.md 3.4, 5.11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageRate {
    pub id: String,
    pub client: AccountClient,
    pub model: String,
    pub from: String,
    pub currency: UsageCurrency,
    pub source: String,
    pub read_on: String,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_on: Option<String>,
    pub lower_bound: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub micros_per_mtok: UsageMicros,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCoverageClient {
    pub client: AccountClient,
    pub intake: UsageIntake,
    pub launches: u64,
    pub with_usage: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCoverage {
    pub model_filter_ignored: bool,
    pub clients: Vec<UsageCoverageClient>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageSpendFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    /// Omitted: all accounts; `null`: buckets without an account; a UUID: that account.
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub account_id: Option<Option<Uuid7>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<AccountClient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageSpendArgs {
    pub period: UsagePeriod,
    pub by: UsageDimension,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<UsageSpendFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_kinds: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSpendResult {
    pub as_of: Timestamp,
    pub period: UsagePeriod,
    pub from: Timestamp,
    pub to: Timestamp,
    pub by: UsageDimension,
    pub total: UsageSpendTotals,
    pub rows: Vec<UsageSpendRow>,
    pub unallocated: Vec<UsageSpendRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local: Vec<UsageLocalRow>,
    pub coverage: UsageCoverage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<UsageCalendar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month_coverage: Option<UsageMonthCoverage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<UsageSpendMatrix>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_kinds: Option<Vec<UsageTaskKindTotal>>,
    pub rates: Vec<UsageRate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCalendar {
    pub months: Vec<CalendarMonth>,
    pub refresh_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTaskKindTotal {
    pub kind: TaskKind,
    pub tasks: u64,
    pub counted_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMatrixAmount {
    pub counted_tokens: u64,
    pub equivalent: UsageEquivalent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMatrixColumn {
    pub key: UsageSpendKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_kind: Option<AccountKind>,
    #[serde(flatten)]
    pub amount: UsageMatrixAmount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMatrixCell {
    pub column: usize,
    #[serde(flatten)]
    pub amount: UsageMatrixAmount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMatrixRow {
    pub cells: Vec<UsageMatrixCell>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSpendMatrix {
    pub columns: Vec<UsageMatrixColumn>,
    pub rows: Vec<UsageMatrixRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMonthCoverage {
    pub retained_from: Option<Timestamp>,
    pub first_recorded_hour: Option<Timestamp>,
    pub last_recorded_hour: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_history_partial: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageKind {
    pub source: UsageKindSource,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageModelMeasures {
    pub sessions: u64,
    pub usage_hours: u64,
    pub roles: u64,
    pub projects: u64,
    pub tokens: AdapterTokens,
    pub counted_tokens: u64,
    pub equivalent: UsageEquivalent,
    pub rate_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageModelKind {
    pub kind: UsageKind,
    #[serde(flatten)]
    pub measures: UsageModelMeasures,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageModelRow {
    pub client: AccountClient,
    /// `null`: buckets without a model.
    pub model: Option<String>,
    #[serde(flatten)]
    pub measures: UsageModelMeasures,
    pub kinds: Vec<UsageModelKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<UsageTaskMeasures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_kinds: Option<Vec<UsageTaskKindMeasures>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageOutcomes {
    pub state: UsageOutcomesState,
    pub reason: UsageOutcomesReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTaskMeasures {
    pub closed: u64,
    pub known_first_review: u64,
    pub passed_first_review: u64,
    pub sent_back: u64,
    pub reopened: u64,
    pub regressions: u64,
    pub counted_tokens_per_task: Option<u64>,
    pub rating: UsageTaskRating,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTaskKindMeasures {
    pub kind: TaskKind,
    #[serde(flatten)]
    pub measures: UsageTaskMeasures,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageOutcomesAvailable {
    pub state: UsageOutcomesAvailableState,
    pub closed: u64,
    pub mixed: u64,
    pub unattributed: u64,
    pub min_tasks: u64,
    pub min_coverage_percent: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UsageModelOutcomes {
    Unavailable(UsageOutcomes),
    Available(UsageOutcomesAvailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageModelsFilter {
    pub project_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageModelsArgs {
    pub period: UsagePeriod,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<UsageModelsFilter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageModelsResult<O = UsageOutcomes> {
    pub as_of: Timestamp,
    pub period: UsagePeriod,
    pub from: Timestamp,
    pub to: Timestamp,
    pub models: Vec<UsageModelRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local: Vec<UsageLocalRow>,
    pub coverage: UsageCoverage,
    pub outcomes: O,
    pub rates: Vec<UsageRate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageChangedData {
    pub project_id: Uuid7,
    pub first_hour: Timestamp,
    pub last_hour: Timestamp,
    pub account_ids: Vec<Uuid7>,
}

pub type UsageLimitsResponse = super::envelope::Success<UsageLimitsResult>;
pub type UsageSpendResponse = super::envelope::Success<UsageSpendResult>;
pub type UsageModelsResponse = super::envelope::Success<UsageModelsResult<UsageModelOutcomes>>;
