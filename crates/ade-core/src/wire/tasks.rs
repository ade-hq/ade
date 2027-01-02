//! Protocol 1 task journal types (tasks.md 7.6).

use serde::{Deserialize, Serialize};

use super::{
    accounts::{AccountClient, LimitGateKind},
    common::{Timestamp, Topic, Uuid7},
    present_nullable,
    strictness::{
        StrictnessInForce, StrictnessSource, StrictnessStep, StrictnessUnavailable,
        StrictnessValues,
    },
};

pub const FEATURE: &str = "tasks";
pub const DIFF_FEATURE: &str = "task_diff";
pub const DIFF_OP: &str = "task.diff";
/// What a return left out (strictness.md 6): the answer of `task.return`, the list of a task and
/// the person's «seen».
pub const NOT_DONE_FEATURE: &str = "not_done";
pub const NOT_DONE_OP: &str = "task.not_done.seen";
/// The end that an `event.wait` was given by its caller (tasks.md 4.2).
pub const WAIT_END_FEATURE: &str = "wait_end";
pub const TOPIC: Topic = Topic::Tasks;
pub const OPS: &[&str] = &[
    "task.list",
    "task.get",
    DIFF_OP,
    "task.events",
    "task.report",
    "task.create",
    "task.update",
    "task.comment",
    "task.archive",
    "sprint.list",
    "sprint.get",
    "sprint.create",
    "sprint.update",
    "sprint.start",
    "sprint.preview",
    "sprint.complete",
    "task.dispatch",
    "task.return",
    "task.recall",
    "task.reassign",
    "task.close",
    "task.reopen",
    NOT_DONE_OP,
    "task.policy.get",
    "task.policy.set",
    super::strictness::GET_OP,
    super::strictness::SET_OP,
    "mail.send",
    "mail.inbox",
    "mail.ack",
    "mail.list",
    "event.wait",
    "review.submit",
    "review.resolve",
    "review.verify_fix",
    "review.allow_same_maker",
    "merge.check",
    "merge.approve",
    "merge.record",
];

pub type TaskKey = String;

pub type TaskPrefix = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum TaskRef {
    Id { task_id: Uuid7 },
    Key { project_id: Uuid7, key: TaskKey },
}

wire_enum!(TaskKind {
    Implementation,
    Critical,
    Design,
    Research,
    Routine
});

wire_enum!(TaskState { Open, Closed });

wire_enum!(TaskStep {
    Pm,
    Lead,
    Worker,
    Review,
    Merge
});

wire_enum!(TaskStatus {
    Working,
    Waiting,
    Owner,
    Returned,
    Failed,
    Closed
});

wire_enum!(TaskOutcome {
    Merged,
    Abandoned,
    Superseded,
    Unknown
});

wire_enum!(TaskPurpose {
    Plan,
    Lead,
    Work,
    Review
});

wire_enum!(TaskVendor {
    Anthropic,
    Openai,
    Google,
    Alibaba,
    Deepseek,
    Zhipu,
    Unknown
});

pub type TaskText = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskActor {
    Owner,
    Core,
    Role {
        role_id: Uuid7,
        #[serde(skip_serializing_if = "Option::is_none")]
        terminal_id: Option<Uuid7>,
        #[serde(skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
    },
    Cli {
        session: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskHolder {
    Role { role_id: Uuid7 },
    Cli { session: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskWords {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReportRef {
    pub report_id: Uuid7,
    pub bytes: u64,
    pub sha256: String,
    pub kept: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskSubject {
    Commit { base: String, head: String },
    Report { report_id: Uuid7, sha256: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskSubjectRef {
    Commit { head: String },
    Report { report_id: Uuid7 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskGeneration {
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub client: AccountClient,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub model: Option<String>,
    pub vendors: Vec<TaskVendor>,
    pub started_at: Timestamp,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub ended_at: Option<Timestamp>,
}

wire_enum!(TaskWorkerEndedReason {
    TurnEnded,
    Exited,
    AtLimit,
    NeedsApproval,
    NeedsAnswer,
    LimitReset,
    NoAccount,
    ResumedIdle,
    StartUnconfirmed,
    SignedOut,
    TurnFailed,
    Refused,
    GateStop,
    AccountRemoved,
    StoppedByPerson
});

wire_enum!(TaskWorkerEndedEvidence {
    ConfirmedIdle,
    TurnReport,
    Quiet,
    ProcessExit,
    AdapterState,
    TurnError
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWorkerEnded {
    pub reason: TaskWorkerEndedReason,
    pub evidence: TaskWorkerEndedEvidence,
    pub at: Timestamp,
    /// `quiet`, in rows of an older core: the last sign of work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Timestamp>,
    /// The id of the tab's wait it stands on (waiting.md 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<String>,
    /// The reset of the limit or of the bound; for `no_account` the first known time that can bring
    /// an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
    /// `gate_stop`: the bound that adehq stopped the agent at (accounts.md 4.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<LimitGateKind>,
    /// `at_limit`, `gate_stop`, `no_account` and `exited`: the agent goes on without anybody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goes_on: Option<bool>,
    /// `no_account`: the hold or the overload that it waited for is over, and nobody goes on.
    /// `at_limit`: the reset was due, nothing proves it, and the agent did not go on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_over: Option<bool>,
    /// The one try after an announced reset did not start, and nothing says when another can be made:
    /// a person has to start the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub try_failed: Option<bool>,
    /// `stopped_by_person`: the agent stood at its usage limit then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_limit: Option<bool>,
    /// The client's own code of a failed turn, never its message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `no_account`: this client of another account did not say who is signed in there. With
    /// `goes_on` it is asked again at `until`; without, the person has to start the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<AccountClient>,
}

wire_enum!(TaskWorkerWarningKind {
    Silent,
    Repeating,
    Refusals
});

/// Something that looks wrong about a worker that runs (tasks.md 2.4). It stands while the case
/// lasts, in memory only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWorkerWarning {
    pub kind: TaskWorkerWarningKind,
    pub since: Timestamp,
    pub at: Timestamp,
    /// `repeating` and `refusals`: how many there were when it was told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// `silent`: since when the client says that a command of its own runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_since: Option<Timestamp>,
}

wire_enum!(TaskContinuesCause {
    Limit,
    Exited,
    Replaced
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskContinues {
    pub assignment_id: Uuid7,
    pub cause: TaskContinuesCause,
}

wire_enum!(TaskAssignmentEndReason {
    Returned,
    Reviewed,
    Withdrawn,
    TakenOver,
    Closed,
    RoleRemoved,
    StartFailed
});

wire_enum!(TaskReturnResult {
    Ready,
    Blocked,
    Declined
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAssignmentEnd {
    pub reason: TaskAssignmentEndReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<TaskReturnResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<TaskText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<TaskReportRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handin_receipt_ids: Option<Vec<Uuid7>>,
    pub at: Timestamp,
}

wire_enum!(TaskAssignmentState { Open, Ended });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReviewPartSpec {
    pub id: String,
    pub scope: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReviewPart {
    pub id: String,
    pub scope: String,
    pub paths: Vec<String>,
    pub position: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReviewProgress {
    pub round: u64,
    pub declared: u64,
    pub submitted: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_continue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAssignment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_round: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<TaskReviewPart>,
    pub id: Uuid7,
    pub task_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub parent_id: Option<Uuid7>,
    pub holder: TaskHolder,
    pub purpose: TaskPurpose,
    pub attempt: u64,
    pub by: TaskActor,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub note: Option<TaskText>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub subject: Option<TaskSubject>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub continues: Option<TaskContinues>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub same_maker_id: Option<Uuid7>,
    pub state: TaskAssignmentState,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub end: Option<TaskAssignmentEnd>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub worker_ended: Option<TaskWorkerEnded>,
    /// Never stored: the core adds the one that stands when it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_warning: Option<TaskWorkerWarning>,
    pub generations: Vec<TaskGeneration>,
    pub started_at: Timestamp,
}

wire_enum!(TaskCloseGateResult { Pass, Fail, None });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCloseGate {
    pub result: TaskCloseGateResult,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
    pub receipt_ids: Vec<Uuid7>,
}

wire_enum!(TaskCloseFirstGate { Pass, Fail });

wire_enum!(TaskVerdict { Approve, Changes });

wire_enum!(TaskCloseAcceptedBy { Review, Lead });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCloseAccepted {
    pub by: TaskCloseAcceptedBy,
    pub receipt_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCloseFindings {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub fixed: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub backlog: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub dropped: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub open: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCloseSize {
    pub files: u64,
    pub added: u64,
    pub deleted: u64,
}

wire_enum!(TaskCloseTypedItem {
    Gate,
    FirstGate,
    Reviews,
    Verdict,
    Serious,
    Dropped,
    Rollback,
    Commits
});

wire_enum!(TaskCloseMissingItem {
    Gate,
    FirstGate,
    Reviews,
    Verdict,
    Accepted,
    Serious,
    Findings,
    Rollback,
    Commits,
    Size
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskClose {
    pub outcome: TaskOutcome,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub gate: Option<TaskCloseGate>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub first_gate: Option<TaskCloseFirstGate>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reviews: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub verdict: Option<TaskVerdict>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub accepted: Option<TaskCloseAccepted>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub serious: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub findings: Option<TaskCloseFindings>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub rollback: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub commits: Option<Vec<String>>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub size: Option<TaskCloseSize>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub worker_ended_at: Option<Timestamp>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub superseded_by: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub note: Option<TaskText>,
    pub typed: Vec<TaskCloseTypedItem>,
    pub missing: Vec<TaskCloseMissingItem>,
    pub by: TaskActor,
    pub at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCurrentHolder {
    pub holder: TaskHolder,
    pub assignment_id: Uuid7,
    pub purpose: TaskPurpose,
}

wire_enum!(TaskReviewSummaryVerdict { Approve, Changes });

wire_enum!(TaskReviewSummaryAcceptedBy { Review, Lead });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReviewGrant {
    pub opening: Timestamp,
    pub rounds_used: u64,
    pub max_rounds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReviewSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold: Option<Box<TaskReviewHold>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opening: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub round_granted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<TaskReviewProgress>,
    pub rounds_used: u64,
    pub max_rounds: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub verdict: Option<TaskReviewSummaryVerdict>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub accepted_by: Option<TaskReviewSummaryAcceptedBy>,
    pub covers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReviewHold {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<TaskCurrentHolder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split_assignment_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts_left: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_approval: Option<bool>,
}

wire_enum!(TaskCiState {
    None,
    Missing,
    Running,
    Passed,
    Failed,
    Unavailable
});

wire_enum!(TaskCiReason { NoChecks });

wire_enum!(TaskCiStandingState {
    NotStarted,
    NoChange,
    Approval
});

/// What stands still in the CI of a head, or waits for a person (tasks.md 5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCiStanding {
    pub state: TaskCiStandingState,
    pub check: String,
    pub since: Timestamp,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_approve: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSummary {
    pub id: Uuid7,
    pub project_id: Uuid7,
    pub key: TaskKey,
    pub title: String,
    pub kind: TaskKind,
    pub state: TaskState,
    pub step: TaskStep,
    pub status: TaskStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<TaskBoard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_count: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub holder: Option<TaskCurrentHolder>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub parent_id: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub worktree_id: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub report_id: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub stacked_on: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub review: Option<TaskReviewSummary>,
    pub ci: TaskCiState,
    /// Why `ci` is `none` although checks are asked for. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_reason: Option<TaskCiReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_standing: Option<TaskCiStanding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_told: Option<Vec<Uuid7>>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub outcome: Option<TaskOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_done: Option<TaskNotDone>,
    /// Where the task is merged when it or a parent says so. Absent: the policy's target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<TaskTarget>,
    /// The step that counts for the task (strictness.md 3). Absent: none does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strictness: Option<StrictnessInForce>,
    /// The checks of the branch the task is merged into that the merge still waits for, where the
    /// step of the task or of a task above it asks for none (strictness.md 3). Absent: the branch
    /// adds none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_checks: Option<TaskCiChecks>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What the ready returns of a task left out (strictness.md 6). Absent while nothing was handed
/// in, and for a hand-in from before this field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNotDone {
    /// One line each, "what: why". Empty: everything was done. Null: the return did not say.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub items: Option<Vec<String>>,
    /// The return that last changed the list.
    pub assignment_id: Uuid7,
    pub at: Timestamp,
    /// When the person took note of the items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<Timestamp>,
}

wire_enum!(TaskBoardStatus {
    Backlog,
    Todo,
    InProgress,
    Done
});

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskBoardAssignee {
    Person {
        id: Uuid7,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Role {
        id: Uuid7,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBoard {
    pub status: TaskBoardStatus,
    pub position: u32,
    pub assignees: Vec<TaskBoardAssignee>,
    pub labels: Vec<String>,
    pub sprint_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_sprint_id: Option<Uuid7>,
    pub archived_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_url: Option<String>,
}

impl Default for TaskBoard {
    fn default() -> Self {
        Self {
            status: TaskBoardStatus::Backlog,
            position: 0,
            assignees: Vec::new(),
            labels: Vec::new(),
            sprint_id: None,
            legacy_sprint_id: None,
            archived_at: None,
            pull_request_url: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskBoardPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<TaskBoardStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<TaskBoardAssignee>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nullable"
    )]
    pub sprint_id: Option<Option<Uuid7>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nullable"
    )]
    pub pull_request_url: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskBoardFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<TaskBoardStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<TaskBoardAssignee>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sprint_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetail {
    #[serde(flatten)]
    pub summary: TaskSummary,
    pub body: String,
    pub words: Vec<TaskWords>,
    pub max_review_rounds: u64,
    pub created_by: TaskActor,
    pub assignments: Vec<TaskAssignment>,
    pub reviews: Vec<TaskReviewReceipt>,
    pub verifications: Vec<TaskFixVerification>,
    pub findings: Vec<TaskFinding>,
    pub same_maker: Vec<TaskSameMaker>,
    pub checks: Vec<TaskCiReceipt>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub merge: Option<TaskMergeReceipt>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub close: Option<TaskClose>,
    pub earlier_closes: Vec<TaskClose>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_dispatches: Vec<TaskQueuedDispatch>,
    /// The picker of the task's own step (strictness.md 4). Absent for a closed task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strictness_picker: Option<TaskStrictnessPicker>,
}

/// What the picker of a task's own step shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStrictnessPicker {
    /// The branch the task is merged into.
    pub destination: String,
    /// What each choice would give the task: inheritance first, then the five named steps.
    pub choices: Vec<TaskStrictnessChoice>,
}

/// One choice in the picker of a task's own step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStrictnessChoice {
    /// `null`: the task holds no step of its own and inherits.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub step: Option<StrictnessStep>,
    /// The step that counts for the task with this choice. Absent: none does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<StrictnessStep>,
    /// Where that step comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StrictnessSource>,
    /// What it asks for from a task of this kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<StrictnessValues>,
    /// The most reviews per opening of the task then.
    pub rounds: u64,
    /// The checks the merge waits for then.
    pub checks: TaskCiChecks,
    /// Those of `checks` that only the branch the task is merged into asks for. Absent: it adds
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_checks: Option<TaskCiChecks>,
    /// Why the project cannot hold this step now. Absent: it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<StrictnessUnavailable>,
}

wire_enum!(TaskEventKind {
    Created,
    Updated,
    Dispatched,
    DispatchQueued,
    DispatchSettled,
    Returned,
    Withdrawn,
    SessionChanged,
    Reassigned,
    WorkerEnded,
    WorkerWarned,
    Raised,
    HeadChanged,
    ReviewSubmitted,
    ReviewSplitCalledOff,
    FindingResolved,
    FixVerified,
    SameMakerAllowed,
    ReviewCarried,
    CiUpdated,
    MergeApproved,
    Merged,
    Closed,
    Reopened,
    Regression
});

wire_enum!(TaskRaisedTo { Pm, Owner });

wire_enum!(TaskEventDataCause {
    Restart,
    Resume,
    Move,
    Handover,
    Limit,
    Exited,
    Replaced,
    NoPlanner
});

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEventData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_review_round: Option<TaskReviewGrant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_dispatch: Option<TaskQueuedDispatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<TaskBoard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finding: Option<TaskFindingId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<TaskEventDataCause>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<TaskHolder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<TaskHolder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<TaskText>,
    /// `worker_ended`: a copy of the record as it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_ended: Option<TaskWorkerEnded>,
    /// `worker_warned`: the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_warning: Option<TaskWorkerWarning>,
    /// `raised`: the question or the unread notice. `to` is then the PM that was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<Uuid7>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised_to: Option<TaskRaisedTo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEvent {
    pub n: u64,
    pub task_id: Uuid7,
    pub project_id: Uuid7,
    pub kind: TaskEventKind,
    pub by: TaskActor,
    pub at: Timestamp,
    pub data: TaskEventData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskMailTo {
    Role { role_id: Uuid7 },
    Cli { session: String },
    RoleKey { key: String },
    Dispatcher,
    Owner,
}

pub type TaskMailText = String;

wire_enum!(TaskNoticeEvent {
    Dispatched,
    DispatchSettled,
    HandIn,
    Verdict,
    Withdrawn,
    WorkerStopped,
    WorkerStarted,
    WorkerWarning,
    Unanswered,
    Unread,
    Answered,
    CiFinal,
    CiStalled,
    Reassigned,
    Closed,
    MailFailed,
    Recovered,
    RecoveryFailed,
    StrictnessChanged
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNoticeRun {
    pub id: u64,
    pub attempt: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNotice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_dispatch_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<super::common::Error<super::common::ErrorCode>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<TaskSubjectRef>,
    /// `unanswered` and `answered`: the question. `unread`: the oldest unread notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<Uuid7>,
    pub event: TaskNoticeEvent,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub n: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub assignment_id: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub receipt_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<TaskNoticeRun>,
}

wire_enum!(TaskMailDeliveryState {
    Queued,
    Delivered,
    Acked,
    Failed
});

wire_enum!(TaskMailDeliveryReach {
    Waiting,
    Nudge,
    OnRead,
    Stopped,
    Owner
});

wire_enum!(TaskMailDeliveryNudgeResult {
    Confirmed,
    Unconfirmed,
    NoSource,
    Pending
});

// What keeps a letter from its agent until the plan pays again or a person lets the agent go on
// (accounts.md 1.7), or until the client has said who pays. The sender learns no more than that: no
// file, variable or account.
wire_enum!(TaskMailKept {
    Key,
    KeySignIn,
    Unknown,
    Asking
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMailDeliveryNudge {
    pub at: Timestamp,
    pub result: TaskMailDeliveryNudgeResult,
}

wire_enum!(TaskMailDeliveryFailed {
    RoleRemoved,
    NotAcknowledged
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMailDelivery {
    pub state: TaskMailDeliveryState,
    pub reach: TaskMailDeliveryReach,
    pub deliveries: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub delivered_at: Option<Timestamp>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub acked_at: Option<Timestamp>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub nudge: Option<TaskMailDeliveryNudge>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub failed: Option<TaskMailDeliveryFailed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<TaskMailKept>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMailOrigin {
    pub installation_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskMailbox {
    Role { role_id: Uuid7 },
    Cli { session: String },
    Owner,
}

wire_enum!(TaskMailKind {
    Note,
    Question,
    Answer,
    Notice
});

wire_enum!(TaskMailSource { Computer, Phone });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalVerdictMail {
    pub proposal_id: Uuid7,
    pub round: u32,
    pub revision: u32,
    pub option_id: String,
}

/// The last step a question or an unread event went up (tasks.md 3.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMailRaised {
    pub to: TaskRaisedTo,
    pub at: Timestamp,
    /// The role that was asked at the step to the PM, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pm: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMail {
    pub id: Uuid7,
    pub project_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub task_id: Option<Uuid7>,
    pub origin: TaskMailOrigin,
    pub from: TaskActor,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_source: Option<TaskMailSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal_verdict: Option<ProposalVerdictMail>,
    pub to: TaskMailbox,
    pub kind: TaskMailKind,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub notice: Option<TaskNotice>,
    pub text: TaskMailText,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reply_to: Option<Uuid7>,
    pub sent_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised: Option<TaskMailRaised>,
    pub delivery: TaskMailDelivery,
}

pub type TaskFindingId = String;

wire_enum!(TaskFindingSeverity { Blocking, Minor });

wire_enum!(TaskFindingReportedItemSeverity { Blocking, Minor });

wire_enum!(TaskFindingReportedItemTrigger {
    Observed,
    Constructed
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFindingReportedItem {
    pub receipt_id: Uuid7,
    pub severity: TaskFindingReportedItemSeverity,
    pub trigger: TaskFindingReportedItemTrigger,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub r#where: Option<String>,
    pub text: String,
}

wire_enum!(TaskFindingActionAction {
    Fixed,
    Backlog,
    Dropped
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFindingAction {
    pub action: TaskFindingActionAction,
    pub r#ref: TaskText,
    pub by: TaskActor,
    pub at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFinding {
    pub id: TaskFindingId,
    pub severity: TaskFindingSeverity,
    pub reported: Vec<TaskFindingReportedItem>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub action: Option<TaskFindingAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReviewReceiptFiles {
    pub changed: u64,
    pub unnamed_count: u64,
    pub unnamed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReviewReceipt {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_round: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<TaskReviewPart>,
    pub id: Uuid7,
    pub task_id: Uuid7,
    pub assignment_id: Uuid7,
    pub round: u64,
    pub subject: TaskSubject,
    pub by: TaskActor,
    pub vendors: Vec<TaskVendor>,
    pub author_vendors: Vec<TaskVendor>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub same_maker_id: Option<Uuid7>,
    pub verdict: TaskVerdict,
    pub blocking: u64,
    pub minor: u64,
    pub finding_ids: Vec<TaskFindingId>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub files: Option<TaskReviewReceiptFiles>,
    pub report: TaskReportRef,
    pub at: Timestamp,
}

wire_enum!(TaskFixVerificationCause {
    Findings,
    Ci,
    Conflict
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFixVerificationSize {
    pub files: u64,
    pub added: u64,
    pub deleted: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFixVerification {
    pub id: Uuid7,
    pub task_id: Uuid7,
    pub review_id: Uuid7,
    pub cause: TaskFixVerificationCause,
    pub from: TaskSubject,
    pub subject: TaskSubject,
    pub finding_ids: Vec<TaskFindingId>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub ci_receipt_id: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub size: Option<TaskFixVerificationSize>,
    pub outside: Vec<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub why_bounded: Option<TaskText>,
    pub report: TaskReportRef,
    pub by: TaskActor,
    pub at: Timestamp,
}

wire_enum!(TaskSameMakerPoolItemReason {
    HomeMissing,
    HomeChanged,
    OwnHome,
    SignedOut,
    Expired,
    ClientNotInstalled,
    RuntimeUnavailable,
    CeilingReached,
    CeilingUnknown,
    ShareReached,
    ShareUnknown,
    OverflowMaximumExceeded,
    OverflowMaximumUnknown,
    VendorLimitReached,
    VendorLimitUnknown,
    AccountHeld,
    KeyMissing,
    KeyLocked,
    KeyRejected,
    KeySpendingOff,
    KeyRemoving,
    KeyRoute,
    LimitReached,
    NeedsApproval
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSameMakerPoolItem {
    pub account_id: Uuid7,
    pub client: AccountClient,
    pub vendor: TaskVendor,
    pub reason: TaskSameMakerPoolItemReason,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub until: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSameMaker {
    pub id: Uuid7,
    pub task_id: Uuid7,
    pub reviewer_vendors: Vec<TaskVendor>,
    pub author_vendors: Vec<TaskVendor>,
    pub pool: Vec<TaskSameMakerPoolItem>,
    pub why: TaskText,
    pub by: TaskActor,
    pub at: Timestamp,
}

wire_enum!(TaskCiReceiptStatus {
    Queued,
    Running,
    Completed,
    Unknown
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCiReceiptRun {
    pub id: u64,
    pub attempt: u64,
    pub head: String,
    pub repository: String,
    pub workflow: String,
    pub event: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub r#ref: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCiReceiptRunner {
    pub labels: Vec<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub group: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub name: Option<String>,
}

wire_enum!(TaskCiReceiptRefused {
    Conclusion,
    App,
    RunHead,
    Repository,
    Workflow,
    Event,
    Ref,
    Runner,
    Malformed
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCiReceipt {
    pub id: Uuid7,
    pub project_id: Uuid7,
    pub head: String,
    pub check: String,
    pub check_id: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub app: Option<String>,
    pub status: TaskCiReceiptStatus,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub conclusion: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub run: Option<TaskCiReceiptRun>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub runner: Option<TaskCiReceiptRunner>,
    pub accepted: bool,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub refused: Option<TaskCiReceiptRefused>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub superseded_by: Option<Uuid7>,
    pub read_at: Timestamp,
}

wire_enum!(TaskMergeCheckItemName {
    HeadIsTip,
    BaseContained,
    WorktreeClean,
    ReviewApproved,
    ReviewIndependent,
    FindingsSettled,
    FilesNamed,
    CiPassed,
    NoAttribution
});

wire_enum!(TaskMergeCheckItemState {
    Pass,
    Fail,
    Pending,
    NotRequired
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMergeCheckItemEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_hold: Option<Box<TaskReviewHold>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_ids: Option<Vec<Uuid7>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMergeCheckItem {
    pub name: TaskMergeCheckItemName,
    pub state: TaskMergeCheckItemState,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reason: Option<String>,
    pub evidence: TaskMergeCheckItemEvidence,
}

wire_enum!(TaskMergeMemberCoveredByItemKind {
    Review,
    FixVerification
});

wire_enum!(TaskMergeMemberCoveredByItemHow { Same, Carried });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMergeMemberCoveredByItem {
    pub receipt_id: Uuid7,
    pub kind: TaskMergeMemberCoveredByItemKind,
    pub how: TaskMergeMemberCoveredByItemHow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMergeMember {
    pub task_id: Uuid7,
    pub subject: TaskSubject,
    pub items: Vec<TaskMergeCheckItem>,
    pub covered_by: Vec<TaskMergeMemberCoveredByItem>,
    pub commits: Vec<String>,
    /// The step the member was measured by. Absent: none counted, and on older receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strictness: Option<StrictnessInForce>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<TaskClose>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMergeCheck {
    pub project_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub target: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub target_head: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub integration_head: Option<String>,
    pub ready: bool,
    pub items: Vec<TaskMergeCheckItem>,
    pub members: Vec<TaskMergeMember>,
    pub at: Timestamp,
}

wire_enum!(TaskMergeReceiptState {
    Approved,
    Merged,
    Void
});

wire_enum!(TaskMergeReceiptMethod {
    Ff,
    Merge,
    Squash,
    None,
    Other
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMergeReceipt {
    pub id: Uuid7,
    pub project_id: Uuid7,
    pub state: TaskMergeReceiptState,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub target: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub target_before: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub integration_head: Option<String>,
    pub items: Vec<TaskMergeCheckItem>,
    pub members: Vec<TaskMergeMember>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub approved_by: Option<TaskActor>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub approved_at: Option<Timestamp>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub method: Option<TaskMergeReceiptMethod>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub commit: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub recorded_by: Option<TaskActor>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub merged_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCiRequirementRunner {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCiRequirement {
    pub check: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner: Option<TaskCiRequirementRunner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskCiChecks {
    None,
    All,
    Required { required: Vec<TaskCiRequirement> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskTarget {
    pub branch: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub remote: Option<String>,
}

wire_enum!(TaskIndependence { Vendor, Role, None });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskHandin {
    pub pushed: bool,
    pub ci: TaskCiChecks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPolicy {
    pub prefix: TaskPrefix,
    pub target: TaskTarget,
    pub independence: TaskIndependence,
    pub max_review_rounds: u64,
    pub handin: TaskHandin,
    pub ci: TaskCiChecks,
    pub refuse_attribution: bool,
    pub require_files_named: bool,
}

wire_enum!(TaskWaitForChecks { Merge, Handin });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskWaitForAttempt {
    pub run_id: u64,
    pub attempt: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskWaitFor {
    Mail,
    Task {
        task_id: Uuid7,
    },
    Ci {
        project_id: Uuid7,
        head: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        checks: Option<TaskWaitForChecks>,
        #[serde(skip_serializing_if = "Option::is_none")]
        newer_than: Option<Uuid7>,
        #[serde(skip_serializing_if = "Option::is_none")]
        attempt: Option<TaskWaitForAttempt>,
    },
    Delivered {
        message_id: Uuid7,
    },
}

wire_enum!(TaskErrorCode {
    FutureTime,
    NotHolder,
    TaskClosed,
    TaskBusy,
    StaleHead,
    WorktreeDirty,
    RoleBusy,
    NotIndependent,
    RoundLimit,
    MergeRefused
});

wire_enum!(TaskDispatchPurpose { Lead, Work, Review });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskAssignArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_part: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_plan: Option<Vec<TaskReviewPartSpec>>,
    pub task_id: Uuid7,
    pub purpose: TaskDispatchPurpose,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<TaskText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continues: Option<TaskContinues>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_maker: Option<TaskSameMakerArgs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSameMakerArgs {
    pub why: TaskText,
}

wire_enum!(TaskListArgsState { Open, Closed, All });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskListArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<TaskBoardFilter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<TaskListArgsState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holder: Option<TaskHolder>,
    /// Only tasks with something left out that the person has not taken note of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_done: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskListResult {
    pub tasks: Vec<TaskSummary>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub next: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskGetArgs {
    pub task: TaskRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskGetResult {
    pub task: TaskDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDiffArgs {
    pub task_id: Uuid7,
    pub project_id: Uuid7,
    pub base: String,
    pub head: String,
}

wire_enum!(TaskDiffStatus {
    Added,
    Deleted,
    Modified,
    Renamed
});

wire_enum!(TaskDiffKind {
    Context,
    Add,
    Delete,
    Hunk
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDiffLine {
    pub kind: TaskDiffKind,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub old_line: Option<u32>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub new_line: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDiffFile {
    pub status: TaskDiffStatus,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub old_path: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub new_path: Option<String>,
    pub binary: bool,
    pub truncated: bool,
    pub lines: Vec<TaskDiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDiffResult {
    pub task_id: Uuid7,
    pub project_id: Uuid7,
    pub base: String,
    pub head: String,
    pub files: Vec<TaskDiffFile>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskEventsArgs {
    pub task_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_n: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEventsResult {
    pub events: Vec<TaskEvent>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub next: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReportArgs {
    pub report_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReportResult {
    pub report: TaskReportRef,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCreateArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<TaskBoardPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<TaskKey>,
    pub title: String,
    pub kind: TaskKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<TaskWords>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stacked_on: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_review_rounds: Option<u64>,
    /// The branch it is merged into. Without it the parent task's, else the policy's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskResult {
    pub task: TaskSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_dispatch: Option<TaskQueuedDispatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_dispatch: Option<TaskUnreadDispatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskUnreadDispatch {
    pub role: String,
    pub title: String,
    pub resume: bool,
    pub resume_by_owner: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<TaskMailKept>,
}

wire_enum!(TaskDispatchQueueState {
    Queued,
    Admitted,
    Refused,
    Withdrawn,
    Superseded
});

wire_enum!(TaskDispatchQueueReason {
    AuthorRunning,
    ApprovalPending,
    StoppedByPerson
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskQueuedDispatch {
    pub op_id: Uuid7,
    pub task_id: Uuid7,
    pub dispatcher: TaskActor,
    pub target_role_id: Uuid7,
    pub purpose: TaskDispatchPurpose,
    pub attempt: u64,
    pub created_at: Timestamp,
    pub superseded_at: Option<Timestamp>,
    pub state: TaskDispatchQueueState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<TaskDispatchQueueReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<super::common::Error<super::common::ErrorCode>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskUpdateArgs {
    pub task_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_review_round: Option<TaskReviewGrant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<TaskBoardPatch>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nullable"
    )]
    pub board_before_id: Option<Option<Uuid7>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nullable"
    )]
    pub parent_id: Option<Option<Uuid7>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<TaskKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_words: Option<Vec<TaskWords>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_id: Option<Uuid7>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nullable"
    )]
    pub stacked_on: Option<Option<Uuid7>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_review_rounds: Option<u64>,
    /// `null`: the parent task's again, else the policy's.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nullable"
    )]
    pub target: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCommentArgs {
    pub task_id: Uuid7,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskArchiveArgs {
    pub task_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDispatchArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_part: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_plan: Option<Vec<TaskReviewPartSpec>>,
    pub task_id: Uuid7,
    pub to: TaskHolder,
    pub purpose: TaskDispatchPurpose,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<TaskText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continues: Option<TaskContinues>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_maker: Option<TaskSameMakerArgs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReturnArgs {
    pub task_id: Uuid7,
    pub result: TaskReturnResult,
    pub summary: TaskText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// Everything a ready return left out, "what: why"; empty when nothing was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_done: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskNotDoneSeenArgs {
    pub task_id: Uuid7,
    /// `at` of the list that was on the screen.
    pub at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecallArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split_round: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_dispatch_id: Option<Uuid7>,
    pub why: TaskText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReassignArgs {
    pub project_id: Uuid7,
    pub from: TaskHolder,
    pub to: TaskHolder,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_ids: Option<Vec<Uuid7>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReassignResult {
    pub tasks: Vec<TaskSummary>,
    pub messages: u64,
}

wire_enum!(TaskCloseArgsTypedGate { Pass, Fail, None });

wire_enum!(TaskCloseArgsTypedFirstGate { Pass, Fail });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCloseArgsTyped {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<TaskCloseArgsTypedGate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_gate: Option<TaskCloseArgsTypedFirstGate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviews: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<TaskVerdict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serious: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rollback: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCloseArgs {
    pub task_id: Uuid7,
    pub outcome: TaskOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<TaskText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withdraw: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typed: Option<TaskCloseArgsTyped>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReopenArgs {
    pub task_id: Uuid7,
    pub why: TaskText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regression: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPolicyGetArgs {
    pub project_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPolicySetArgs {
    pub project_id: Uuid7,
    pub policy: TaskPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPolicyResult {
    pub policy: TaskPolicy,
}

wire_enum!(MailSendArgsKind {
    Note,
    Question,
    Answer
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedTask {
    pub assignment_id: Uuid7,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailSendArgs {
    pub project_id: Uuid7,
    pub to: TaskMailTo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<MailSendArgsKind>,
    pub text: TaskMailText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_task: Option<ExpectedTask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<Uuid7>,
    /// With a person's answer: the `payer_unanswered` of the tab whose line stood beside the button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_shown: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailResult {
    pub message: TaskMail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailInboxArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailInboxResult {
    pub messages: Vec<TaskMail>,
    pub more: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailAckArgs {
    pub message_ids: Vec<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailAckResult {
    pub messages: Vec<TaskMail>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailListArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holder: Option<TaskHolder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_owner: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_raised: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailListResult {
    pub messages: Vec<TaskMail>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub next: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventWaitArgs {
    pub r#for: Vec<TaskWaitFor>,
    pub wait_ms: u64,
    /// In how many milliseconds the caller itself stops waiting, where that comes within `wait_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_in_ms: Option<u64>,
}

wire_enum!(EventWaitResultState {
    Met,
    Timeout,
    Replaced
});

wire_enum!(EventWaitResultMetItemCiState { Passed, Failed });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventWaitResultMetItemCi {
    pub head: String,
    pub state: EventWaitResultMetItemCiState,
    pub receipts: Vec<TaskCiReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventWaitResultMetItem {
    pub index: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci: Option<EventWaitResultMetItemCi>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<TaskMail>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventWaitResult {
    pub state: EventWaitResultState,
    pub met: Vec<EventWaitResultMetItem>,
    pub messages: Vec<TaskMail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<bool>,
    pub now: Timestamp,
}

wire_enum!(ReviewSubmitArgsFindingsItemSeverity { Blocking, Minor });

wire_enum!(ReviewSubmitArgsFindingsItemTrigger {
    Observed,
    Constructed
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewSubmitArgsFindingsItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<TaskFindingId>,
    pub severity: ReviewSubmitArgsFindingsItemSeverity,
    pub trigger: ReviewSubmitArgsFindingsItemTrigger,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#where: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewSubmitArgs {
    pub task_id: Uuid7,
    pub of: TaskSubjectRef,
    pub verdict: TaskVerdict,
    pub findings: Vec<ReviewSubmitArgsFindingsItem>,
    pub report: String,
}

wire_enum!(ReviewResolveArgsAction {
    Fixed,
    Backlog,
    Dropped
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewResolveArgs {
    pub task_id: Uuid7,
    pub finding: TaskFindingId,
    pub action: ReviewResolveArgsAction,
    pub r#ref: TaskText,
}

wire_enum!(ReviewVerifyFixArgsCause {
    Findings,
    Ci,
    Conflict
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewVerifyFixArgs {
    pub task_id: Uuid7,
    pub review_id: Uuid7,
    pub of: TaskSubjectRef,
    pub cause: ReviewVerifyFixArgsCause,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_receipt_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why_bounded: Option<TaskText>,
    pub report: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewAllowSameMakerArgs {
    pub task_id: Uuid7,
    pub review_id: Uuid7,
    pub why: TaskText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCheckArgs {
    pub project_id: Uuid7,
    pub task_ids: Vec<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeCheckResult {
    pub check: TaskMergeCheck,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeApproveArgsMembersItem {
    pub task_id: Uuid7,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeApproveArgs {
    pub project_id: Uuid7,
    pub members: Vec<MergeApproveArgsMembersItem>,
    pub integration_head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeRecordArgsMembersItem {
    pub task_id: Uuid7,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeRecordArgs {
    pub project_id: Uuid7,
    pub commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<MergeRecordArgsMembersItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accept_unverified: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeReceiptResult {
    pub receipt: TaskMergeReceipt,
    pub tasks: Vec<TaskSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskUpdatedData {
    pub task: TaskSummary,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub event: Option<TaskEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMailUpdatedData {
    pub message: TaskMail,
}

impl From<TaskErrorCode> for super::common::ErrorCode {
    fn from(code: TaskErrorCode) -> Self {
        match code {
            TaskErrorCode::FutureTime => Self::FutureTime,
            TaskErrorCode::NotHolder => Self::NotHolder,
            TaskErrorCode::TaskClosed => Self::TaskClosed,
            TaskErrorCode::TaskBusy => Self::TaskBusy,
            TaskErrorCode::StaleHead => Self::StaleHead,
            TaskErrorCode::WorktreeDirty => Self::WorktreeDirty,
            TaskErrorCode::RoleBusy => Self::RoleBusy,
            TaskErrorCode::NotIndependent => Self::NotIndependent,
            TaskErrorCode::RoundLimit => Self::RoundLimit,
            TaskErrorCode::MergeRefused => Self::MergeRefused,
        }
    }
}
