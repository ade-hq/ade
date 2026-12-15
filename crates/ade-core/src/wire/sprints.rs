//! Managed sprints for the built-in task board.

use serde::{Deserialize, Serialize};

use super::{
    common::{Timestamp, Uuid7},
    tasks::{TaskActor, TaskBoardStatus},
};

wire_enum!(SprintState {
    Planned,
    Active,
    Completed
});
wire_enum!(SprintAction {
    Created,
    Updated,
    Started,
    Completed,
    Removed
});
wire_enum!(SprintStayReason { Done, Archived });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintDetails {
    pub name: String,
    pub start_date: String,
    pub end_date: String,
    pub goal: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sprint {
    pub id: Uuid7,
    pub project_id: Uuid7,
    pub state: SprintState,
    #[serde(flatten)]
    pub details: SprintDetails,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<SprintOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintTask {
    pub task_id: Uuid7,
    pub key: String,
    pub title: String,
    pub status: TaskBoardStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintStayingTask {
    #[serde(flatten)]
    pub task: SprintTask,
    pub reason: SprintStayReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintOutcome {
    pub destination_id: Option<Uuid7>,
    pub tasks: Vec<SprintOutcomeTask>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintOutcomeTask {
    #[serde(flatten)]
    pub task: SprintTask,
    // Earlier sprint snapshots and operation receipts lack a per-task outcome.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<SprintTaskOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SprintTaskOutcome {
    Done,
    Archived,
    Moved { destination_id: Option<Uuid7> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintEvent {
    pub action: SprintAction,
    pub by: TaskActor,
    pub at: Timestamp,
    pub details: SprintDetails,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintPreview {
    pub sprint_id: Uuid7,
    pub destination_id: Option<Uuid7>,
    pub tasks: Vec<SprintTask>,
    pub staying: Vec<SprintStayingTask>,
    pub preview_token: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SprintResult {
    pub sprint: Sprint,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SprintGetResult {
    pub sprint: Sprint,
    pub events: Vec<SprintEvent>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SprintListResult {
    pub sprints: Vec<Sprint>,
    pub next_before: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SprintListArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SprintIdArgs {
    pub project_id: Uuid7,
    pub sprint_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintCreateArgs {
    pub project_id: Uuid7,
    #[serde(flatten)]
    pub details: SprintDetails,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SprintPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SprintUpdateArgs {
    pub project_id: Uuid7,
    pub sprint_id: Uuid7,
    pub patch: SprintPatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintPreviewArgs {
    pub project_id: Uuid7,
    pub sprint_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub destination_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintCompleteArgs {
    #[serde(flatten)]
    pub preview: SprintPreviewArgs,
    pub preview_token: String,
}
