//! Pick policy operations and durable history (pick.md).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pick::{Candidate, Kind, Need, Revision, Risk, Selection, SlowedFrom, Tuple};

use super::{
    common::Uuid7,
    tasks::{TaskActor, TaskSubjectRef, TaskVendor},
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplaceArgs {
    pub policy: Value,
    pub expected_revision: Revision,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldListArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldSetArgs {
    pub project_id: Uuid7,
    pub account_id: Uuid7,
    pub until: String,
    pub why: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_impact: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldLiftArgs {
    pub project_id: Uuid7,
    pub account_id: Uuid7,
    pub hold_id: Uuid7,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExceptionArgs {
    pub project_id: Uuid7,
    pub start_op_id: Uuid7,
    pub tuple: Tuple,
    pub owner_words: String,
    pub said_at: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldRecord {
    pub hold_id: Uuid7,
    pub account_id: Uuid7,
    pub issuer: TaskActor,
    pub why: String,
    pub issued_at: String,
    pub until: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifted: Option<Lifted>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lifted {
    pub by: TaskActor,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExceptionRecord {
    pub exception_id: Uuid7,
    pub project_id: Uuid7,
    pub start_op_id: Uuid7,
    pub tuple: Tuple,
    pub owner_words: String,
    pub said_at: String,
    pub recorder: TaskActor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandReason {
    ExplicitRequest,
    ResumeBinding,
    OwnerPreference,
    OperatorPreference,
    CorrectedInput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "reason", rename_all = "snake_case")]
pub enum AssignmentMethod {
    Rule,
    Hand(HandReason),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionResult {
    Selected {
        selection: Selection,
    },
    Refused {
        code: String,
        retry_at: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentLabel {
    New,
    Override,
    Continue,
    Retry,
}

/// Supplied by admission, using the evaluated snapshot. The store assigns sequence numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub decision_id: Uuid7,
    pub at: String,
    pub op_id: Uuid7,
    pub actor: TaskActor,
    pub project_id: Uuid7,
    pub worktree_id: Option<Uuid7>,
    pub role_id: Option<Uuid7>,
    pub task_id: Option<Uuid7>,
    pub subject: Option<TaskSubjectRef>,
    pub intent: IntentLabel,
    pub parent_id: Option<Uuid7>,
    pub assignment: AssignmentMethod,
    pub requested_kind: Option<Kind>,
    pub effective_kind: Option<Kind>,
    pub risk: Option<Risk>,
    pub needs: Vec<Need>,
    pub policy: Revision,
    pub hold_revision: u64,
    pub plan_revision: i64,
    pub journal_revision: Option<i64>,
    pub exception_id: Option<Uuid7>,
    pub result: DecisionResult,
    /// The first candidate that slowing down near a limit kept from being chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slowed_from: Option<SlowedFrom>,
    /// The agent's own pair, when another account took its work over with another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<Tuple>,
    pub considered: Vec<Candidate<String>>,
    pub excluded_makers: Vec<TaskVendor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchState {
    Admitted,
    Spawned,
    Verified,
    Refused,
    Failed,
    Interrupted,
}

impl LaunchState {
    pub(crate) fn settled(self) -> bool {
        matches!(
            self,
            Self::Verified | Self::Refused | Self::Failed | Self::Interrupted
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeEvent {
    pub decision_id: Uuid7,
    pub at: String,
    pub state: LaunchState,
    pub generation: Option<u64>,
    pub assignment_id: Option<Uuid7>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "record", rename_all = "snake_case")]
pub enum HistoryRecord {
    Decision(Box<DecisionRecord>),
    Outcome(OutcomeEvent),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub seq: u64,
    #[serde(flatten)]
    pub entry: HistoryRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    pub next: Option<u64>,
}
