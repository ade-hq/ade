//! Durable core state (core IPC §6). Callers publish events after a successful
//! commit; the event journal lives in memory (§7.3).

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use ade_platform::{
    BootId, CanonicalPath, ExitStatus, FileId, InstanceGuard, PlatformError, ProcessIdentity,
    RecordedTree,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) mod account_import;
pub mod account_plan;
mod accounts;
mod arguments;
#[cfg(feature = "write-census")]
mod census;
mod claude;
mod cleanup;
pub(crate) mod codex_task_starts;
pub(crate) mod control;
mod creations;
pub mod daily;
mod database;
pub(crate) mod dispatch_journal;
mod entities;
pub(crate) mod gate_continuations;
mod handovers;
pub(crate) mod limit_policy;
mod moves;
mod operations;
pub(crate) mod owner_pages;
pub(crate) mod person_stop;
mod pick;
mod project_run;
mod reader;
mod recovery;
pub(crate) mod refused_starts;
pub(crate) mod reset_attempts;
mod restoration;
pub(crate) mod search;
mod slow;
pub(crate) mod spending;
mod sprints;
mod strictness;
pub mod tasks;
mod undated_limits;
pub(crate) use undated_limits::{NewestStop, UNDATED_LIMIT_HANDOFF_MS, undated_stop_ms};
mod usage;
pub(crate) mod window_close;

pub use accounts::{AccountRecord, Answers};
pub use arguments::hash_arguments;
pub(crate) use claude::{PreparedLaunch, saved_session};
pub(crate) use cleanup::{CloseRecord, FolderTasks};
pub use creations::{CreationRecord, Journal, Substep};
pub(crate) use handovers::HandoverAccount;
pub use handovers::{DEFAULT_NOTE_TIMEOUT_MS, HandoverRecord, HandoverRequestRecord, HandoverSide};
pub use moves::{CarriedFile, Departure, MoveRecord};
pub(crate) use moves::{MoveBilling, MoveCoverage, MoveLetter, MoveSkipBilling};
pub(crate) use operations::{DAY, TERMINAL_LIFETIME, USAGE_LIFETIME};
pub(crate) use pick::AccountStay;
pub(crate) use recovery::{
    Episode, EpisodeState, HistoryRow, RecoveryMail, RecoveryPolicy, RecoveryWrite, held_limit,
};
pub(crate) use restoration::desktop_pending_daily;
pub use restoration::{pending_daily_restore, restore, restore_daily};
pub(crate) use usage::{
    AccountName, AccountScope, ClosedUsageTask, LaunchRow, LedgerFilter, LedgerRow,
    TaskModelEvidence, UsageCommit, UsageSink, WeightRow, weighted_sums,
};
#[cfg(test)]
pub(crate) use usage::{launches_sql, ledger_sql};

use crate::NotImplemented;
use crate::lan::Fence;
use crate::wire::{
    JsonObject,
    common::{Error as WireError, Principal, Size, StoreInfo},
    projects::{ProjectOrigin, ProjectState},
    terminals::{self, Shell, Survivors},
    worktrees::{self, Location, Lock, Origin, PathIssue},
};

/// Timestamp in Unix epoch milliseconds (§6.2).
pub type Millis = i64;

/// Failures of the durable store (§2.8, §6).
#[derive(Debug)]
pub enum StoreError {
    NotImplemented(NotImplemented),
    Open {
        status: Box<StoreInfo>,
        cause: Box<StoreError>,
        unconfirmed_backups: Vec<PathBuf>,
    },
    Sqlite(rusqlite::Error),
    Platform(PlatformError),
    Io(std::io::Error),
    Json(serde_json::Error),
    InvalidData(&'static str),
    CreationProjectChanged {
        project_id: String,
    },
    InvalidOperationId,
    OperationNotRunning(Uuid),
    AccountPlanConflict {
        revision: i64,
    },
    AccountPlanEmpty,
    ManagedAccountPlan,
}

impl StoreError {
    /// Whether another connection's lock on the store caused this.
    pub(crate) fn busy(&self) -> bool {
        use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
        match self {
            Self::Open { cause, .. } => cause.busy(),
            Self::Sqlite(error) => matches!(
                error.sqlite_error_code(),
                Some(DatabaseBusy | DatabaseLocked)
            ),
            _ => false,
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotImplemented(error) => error.fmt(formatter),
            Self::Open { status, cause, .. } => {
                write!(formatter, "store at {}: {cause}", status.path)
            }
            Self::Sqlite(error) => error.fmt(formatter),
            Self::Platform(error) => error.fmt(formatter),
            Self::Io(error) => error.fmt(formatter),
            Self::Json(error) => error.fmt(formatter),
            Self::InvalidData(reason) => formatter.write_str(reason),
            Self::CreationProjectChanged { .. } => {
                formatter.write_str("the new project moved or was removed")
            }
            Self::InvalidOperationId => formatter.write_str("operation id must be a UUIDv7"),
            Self::OperationNotRunning(id) => write!(formatter, "operation {id} is not running"),
            Self::AccountPlanConflict { revision } => {
                write!(
                    formatter,
                    "account plan changed; reload revision {revision}"
                )
            }
            Self::AccountPlanEmpty => {
                formatter.write_str("account plan has no registered accounts")
            }
            Self::ManagedAccountPlan => {
                formatter.write_str("legacy write to a managed account plan")
            }
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotImplemented(error) => Some(error),
            Self::Open { cause, .. } => Some(cause.as_ref()),
            Self::Sqlite(error) => Some(error),
            Self::Platform(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::InvalidData(_) | Self::InvalidOperationId | Self::OperationNotRunning(_) => None,
            Self::AccountPlanConflict { .. }
            | Self::CreationProjectChanged { .. }
            | Self::AccountPlanEmpty
            | Self::ManagedAccountPlan => None,
        }
    }
}

/// How long to retry a write after SQLite first reports another writer's lock.
pub(crate) const WRITE_RETRY_WINDOW: std::time::Duration = std::time::Duration::from_millis(1_250);
/// The pause between retries, with the store free for other work.
pub(crate) const WRITE_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

#[derive(Clone, Copy, Default)]
pub(crate) struct StoreAttempt {
    pub held: bool,
    pub committed: bool,
}

thread_local! {
    static STORE_ATTEMPT: Cell<StoreAttempt> =
        const { Cell::new(StoreAttempt { held: false, committed: false }) };
}

/// Record SQLite lock refusals and receipt-free commits on this thread. Callers often translate
/// the SQLite error, and a read needed for the reply can fail after the requested write commits.
pub(crate) fn store_attempt<T>(work: impl FnOnce() -> T) -> (T, StoreAttempt) {
    let outer = STORE_ATTEMPT.replace(StoreAttempt::default());
    let result = work();
    let attempt = STORE_ATTEMPT.get();
    STORE_ATTEMPT.set(StoreAttempt {
        held: outer.held || attempt.held,
        committed: outer.committed || attempt.committed,
    });
    (result, attempt)
}

fn note_store_commit() {
    STORE_ATTEMPT.set(StoreAttempt {
        committed: true,
        ..STORE_ATTEMPT.get()
    });
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        let error = Self::Sqlite(error);
        if error.busy() {
            STORE_ATTEMPT.set(StoreAttempt {
                held: true,
                ..STORE_ATTEMPT.get()
            });
        }
        error
    }
}

impl From<PlatformError> for StoreError {
    fn from(error: PlatformError) -> Self {
        Self::Platform(error)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// Project identity and registry metadata, including soft-deleted projects
/// (§4.3, §6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRecord {
    pub id: String,
    pub key: String,
    pub name: String,
    pub path: String,
    pub canonical_path: CanonicalPath,
    pub file_id: FileId,
    pub common_dir: CanonicalPath,
    pub common_dir_file_id: FileId,
    pub default_branch: Option<String>,
    pub state: ProjectState,
    pub origin: ProjectOrigin,
    pub added_at: Millis,
    pub updated_at: Millis,
    pub removed_at: Option<Millis>,
}

/// Worktree metadata and identity used for reconciliation and settlement
/// (§4.4, §6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub id: String,
    pub project_id: String,
    pub path: String,
    pub canonical_path: Option<CanonicalPath>,
    pub file_id: Option<FileId>,
    pub admin_dir: Option<CanonicalPath>,
    pub location: Location,
    pub origin: Origin,
    pub task: Option<String>,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub base_commit: Option<String>,
    pub state: worktrees::State,
    pub prior_state: Option<worktrees::State>,
    pub locked: Option<Lock>,
    /// `Some("")` represents a prunable entry without a reason.
    pub prunable_reason: Option<String>,
    pub path_issue: Option<PathIssue>,
    pub failure: Option<WireError>,
    pub created_op: Option<Uuid>,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub seen_at: Option<Millis>,
}

/// Terminal metadata (§4.5, §6.3). Environment values and output are in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRecord {
    pub id: String,
    pub project_id: Option<String>,
    pub worktree_id: Option<String>,
    pub cwd: String,
    pub cwd_canonical: CanonicalPath,
    pub shell: Shell,
    pub env_names: Vec<String>,
    pub title_user: Option<String>,
    pub size: Size,
    pub state: terminals::State,
    pub generation: u64,
    pub position: u64,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub closed_at: Option<Millis>,
}

/// Durable generation state (§4.5.10, §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerationState {
    Spawning,
    Running,
    Ended,
}

/// How a generation ended (§4.5.10, §4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Exited,
    Closed,
    CoreStop,
    CoreCrash,
    Reboot,
    SpawnFailed,
}

/// Containment kind at launch, including an instance's first launch
/// (§4.4.8, §4.5.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitKind {
    Cgroup,
    Job,
    Session,
    Unknown,
}

/// Positive end evidence for the writers of a managed conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionEndProof {
    Tab,
    TabAndPrivateServer,
}

impl SessionEndProof {
    pub(crate) fn for_client(client: crate::wire::accounts::AccountClient) -> Self {
        if client == crate::wire::accounts::AccountClient::OpenCode2 {
            Self::TabAndPrivateServer
        } else {
            Self::Tab
        }
    }
}

/// Generation and survivor evidence, including generations of closed
/// terminals (§4.5.10, §4.6, §6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationRecord {
    pub terminal_id: String,
    pub n: u64,
    pub op_id: Option<Uuid>,
    pub state: GenerationState,
    pub boot: BootId,
    pub process: Option<ProcessIdentity>,
    pub tree: Option<RecordedTree>,
    pub unit_kind: UnitKind,
    pub cwd_canonical: CanonicalPath,
    pub core_instance: String,
    pub started_at: Millis,
    pub ended_at: Option<Millis>,
    pub end_reason: Option<EndReason>,
    pub exit_status: Option<ExitStatus>,
    pub forced: Option<bool>,
    pub final_seq: Option<u64>,
    pub survivors: Survivors,
}

/// Scope as resolved at admission (§2.8, §3.2). A terminal generation can also
/// have a project and task, so this retains all applicable scope components.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OperationScope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester: Option<crate::wire::control::ControlReceiptRequester>,
    pub project_id: Option<String>,
    pub task: Option<String>,
    pub terminal_id: Option<String>,
    pub generation: Option<u64>,
}

/// The entity named by the admitted operation (§2.8, §6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationTarget {
    pub kind: String,
    pub id: String,
}

/// Admission data fixed for the lifetime of a receipt (§2.8, §6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationRequest {
    pub op_id: Uuid,
    pub op: String,
    pub args_hash: [u8; 32],
    pub target: Option<OperationTarget>,
    pub scope: OperationScope,
    pub principal: Principal,
    pub core_instance: String,
}

/// Progress for an admitted operation (§2.8, §4.4.8, §4.6). Plans carry
/// recovery evidence and must omit environment values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationProgress {
    pub phase: Option<String>,
    pub plan: Option<JsonObject>,
    pub trees: Vec<RecordedTree>,
    pub unit_kind: Option<UnitKind>,
    pub survivors: Survivors,
}

/// Outcome retained for replay (§2.8). Success holds the original result
/// object, and failure holds the original admitted error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    Succeeded(JsonObject),
    Failed(WireError),
}

/// An admitted operation, with its original request identity (§2.8, §6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationRecord {
    pub request: OperationRequest,
    pub progress: OperationProgress,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub finished: Option<(Millis, Completion)>,
}

/// A receipt lookup before target resolution (§2.6, §2.8). `Future` maps to
/// invalid_argument for retries and op_id_expired for operation.get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationLookup {
    Missing,
    Expired,
    Future,
    Found(Box<OperationRecord>),
}

/// Result of an atomic admission attempt (§2.8). Only `Admitted` commits
/// the supplied initial entity changes and permits side effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Admitted,
    Replay(Box<OperationRecord>),
    Conflict,
    Expired,
    Future,
    /// The request's device was revoked before it reached admission (core IPC §4.7).
    Revoked,
}

/// What an exit means for whoever gave out the work (tasks.md 2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterExit {
    Stays,
    /// Recovery starts the role again.
    GoesOn,
    /// An attempt of a recovery that is still open: its outcome is told, not this end.
    SameStop,
    /// The core's own move after a stop of its own, which is not over: what follows the move tells.
    MoveTells,
}

/// Ordered entity changes applied inside one SQLite transaction
/// (§2.8, §4.3, §4.4, §4.5).
#[derive(Debug, Clone, Copy)]
pub enum Change<'a> {
    PutWindowClose {
        list: &'a str,
    },
    PutAccount(&'a AccountRecord),
    PutAccountSpending {
        account_id: &'a str,
        terms: &'a crate::wire::accounts::AccountSpending,
        key_slot: Option<Uuid>,
        consent: Option<(&'a str, Millis)>,
    },
    ClearAccountPreferences(&'a str),
    PutProject(&'a ProjectRecord),
    SnapshotAccountPlan(&'a str),
    RemoveProjectRoles {
        project_id: &'a str,
        at: Millis,
    },
    PutWorktree(&'a WorktreeRecord),
    RemoveWorktree(&'a str),
    /// Nothing is left that a finished Git step could still change, so its flag goes (§4.4.5).
    ClearGitSurvivors(Uuid),
    PutTerminal(&'a TerminalRecord),
    SetTerminalAccounts(&'a str, &'a [crate::wire::accounts::AccountBinding]),
    PutGeneration(&'a GenerationRecord),
    /// The same row as its process ends, with what recovery makes of that end.
    EndGeneration(&'a GenerationRecord, AfterExit, Option<SessionEndProof>),
    RecordGateContinuation(&'a str, u64),
    SettleLiveGateContinuation(&'a str, u64),
    SetPersonStop(&'a str, &'a person_stop::PersonStop),
    ClearPersonStop(&'a str, &'a str),
    /// Recovery gave up on the role, so its open work stays stopped (tasks.md 2.4).
    StaysStopped {
        role: &'a str,
        at: Millis,
    },
    /// The role's recovery was called off: its open work no longer waits for it.
    WaitsNoMore(&'a str),
    /// The role starts with a fresh session (tasks.md 3.2).
    RepeatNotices {
        role: &'a str,
        within: Millis,
    },
    PutRole(&'a crate::wire::agents::AdapterRole, Millis),
    PromoteRole(&'a str),
    LinkRole {
        terminal: &'a str,
        role: &'a str,
    },
    /// The role's saved account by a writer that is not the person. In a project with a plan it
    /// leaves the person's choice alone (accounts.md 3.4).
    PutRoleAccount {
        role: &'a str,
        binding: &'a crate::wire::accounts::AccountBinding,
    },
    /// The account the person named for the role: the only one that counts as their choice.
    ChooseRoleAccount {
        role: &'a str,
        binding: &'a crate::wire::accounts::AccountBinding,
    },
    /// The person went back to the project's plan.
    ClearRoleAccounts(&'a str),
    /// The open work of a role that a person removes, right before its removal: whoever gave it out
    /// hears who did it.
    PersonEndsWork {
        role: &'a str,
        at: Millis,
    },
    RemoveRole {
        role: &'a str,
        by: Option<&'a crate::wire::tasks::TaskHolder>,
        at: Millis,
    },
    /// A creation row with its journal (projects.md 9).
    PutCreation(&'a creations::CreationRecord),
    /// A role a creation writes before its first start, with its standing fields and first prompt.
    PutWaitingRole {
        role: &'a crate::wire::agents::AdapterRole,
        standing: Option<&'a crate::wire::projects::CreateStanding>,
        first_prompt: Option<&'a str>,
        at: Millis,
    },
    PutCodexTaskStart {
        start: &'a codex_task_starts::HeldStart,
        first_prompt: Option<&'a str>,
    },
    RemoveCodexTaskStart(&'a str),
    SetCodexTaskSetup {
        home: &'a str,
        revision: &'a str,
        terminal: &'a str,
    },
    /// Connect the approved files and the creation journal in one transaction.
    PutCreatedMemory {
        project: &'a ProjectRecord,
        roles: &'a std::collections::BTreeMap<String, String>,
        files: &'a [crate::wire::projects::PlanMemoryFile],
    },
    /// The owner's Add Role form, saved in the same transaction as PutRole.
    PutTeamRules {
        role: &'a str,
        text: &'a str,
    },
    /// The introduction of a project's one agent, written with its role (projects.md 1.2).
    PutRoleIntroduction {
        role: &'a str,
        text: &'a str,
    },
    /// The removal of a role that never started: `removed_at`, its account rows and its first prompt
    /// in one transaction (projects.md 7.5).
    RemoveWaitingRole {
        role: &'a str,
        by: Option<&'a crate::wire::tasks::TaskHolder>,
        at: Millis,
    },
    /// A project's mode, written with its registration (projects.md 5).
    SetAgentMode {
        project: &'a str,
        mode: crate::wire::agents::AdapterAgentMode,
    },
    /// A project's terminal history (core-ipc 24.1).
    SetTerminalHistory {
        project: &'a str,
        lines: u32,
    },
    /// The person's pin on a task folder (core-ipc 4.4.9). `PutWorktree` leaves it alone, so a
    /// writer that holds an older copy of the row cannot lose it.
    SetWorktreePin {
        worktree: &'a str,
        pinned_at: Option<Millis>,
    },
    /// The folder as it was when its last task closed (core-ipc 4.4.9). `PutWorktree` leaves it
    /// alone too.
    SetCloseRecord {
        worktree: &'a str,
        record: &'a CloseRecord,
    },
    /// The result of a project's last automatic cleanup (core-ipc 4.4.9).
    SetCleanupPass {
        project: &'a str,
        pass: &'a crate::wire::worktrees::CleanupPass,
    },
    /// A handover row, inserted or updated with the writes that go with it (core-ipc 16.4).
    PutHandover(&'a HandoverRecord),
    SetRoleSandbox(&'a str, &'a crate::wire::agents::SandboxPreference, Millis),
    /// Only the values the profile names. The permission column keeps what it holds.
    SetRoleProfile(&'a str, crate::wire::agents::RoleProfile, Millis),
    /// The client that a person chose for the role of this tab, or `None` for the plan's.
    SetChosenClient(&'a str, Option<crate::wire::agents::AccountClient>),
    PutClaudeLaunch(&'a claude::PreparedLaunch),
    PutAdapterState(&'a str, &'a crate::claude::Generation),
    PutMove(&'a MoveRecord),
    PutDeparture(Departure<'a>),
    PutTaskPolicy(&'a str, &'a crate::wire::tasks::TaskPolicy),
    /// The step of a project, or of one of its branches (strictness.md 8). None takes it away.
    SetStrictness {
        project: &'a str,
        branch: Option<&'a str>,
        strictness: Option<&'a crate::wire::strictness::Strictness>,
    },
    /// The branch is not there any more, and its step goes with it.
    BranchGone {
        project: &'a str,
        branch: &'a str,
    },
    InsertTask(&'a tasks::TaskRecord, u64, &'a tasks::TaskJournalEntry),
    UpdateTask(&'a tasks::TaskRecord, &'a tasks::TaskJournalEntry),
    PutSprint(
        &'a crate::wire::sprints::Sprint,
        &'a crate::wire::sprints::SprintEvent,
    ),
    MutateTask(&'a tasks::TaskRecord, &'a tasks::TaskMutation),
    PutTaskMerge(&'a crate::wire::tasks::TaskMergeReceipt, Millis),
    ReassignTaskMail(&'a crate::wire::tasks::TaskReassignArgs),
    ObserveTaskHead(&'a str, &'a str, Millis),
    PutMail(&'a tasks::NewMail),
    /// Retire the core's unsent document instruction when its generation is replaced.
    ClearPendingDocumentMail {
        role: &'a str,
        keep: Option<&'a str>,
    },
    PutPlainNotice(&'a tasks::PlainNotice),
    OwnerRound(&'a serde_json::Value),
    OwnerVerdict(
        &'a str,
        u32,
        &'a serde_json::Value,
        Option<&'a tasks::NewMail>,
    ),
    OwnerDecision(&'a serde_json::Value),
    OwnerImport(&'a str, &'a str, &'a str),
    SetPickHold(&'a crate::wire::pick::HoldRecord, Millis),
    LiftPickHold(&'a crate::wire::pick::HoldRecord, Millis),
    PutPickException(&'a crate::wire::pick::ExceptionRecord),
    AppendPickDecision(&'a crate::wire::pick::DecisionRecord),
    AppendPickOutcome(&'a crate::wire::pick::OutcomeEvent),
    PutRunBinding(&'a str, Option<&'a crate::project_run::Binding>),
    PutProjectRun(&'a crate::project_run::Run),
    /// A recovery policy, episode, history rows and notice written together (recovery.md).
    PutRecovery(RecoveryWrite<'a>),
    /// A running role generation ended during an orderly core drain (recovery.md).
    RecoveryDrain {
        terminal: &'a str,
        generation: u64,
        at: Millis,
        at_limit: bool,
    },
    /// A generation ended while its adapter held a verified limit (recovery.md).
    RecoveryLimit {
        terminal: &'a str,
        generation: u64,
        resets_at: Option<Millis>,
        at: Millis,
    },
}

/// Counts of records removed by retention (§6.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    pub operations: usize,
    pub terminals: usize,
}

#[derive(Clone, Default)]
struct CodexPayerState {
    revision: u64,
    discarded_quota_asked_at: Option<Millis>,
}

/// The core's SQLite connection (§6.2). It shares the supervisor's instance
/// guard, so the lock outlives the connection whoever drops the store last.
pub struct Store {
    connection: rusqlite::Connection,
    slow: slow::Clock,
    installation_id: Uuid,
    path: PathBuf,
    unconfirmed_backups: Vec<PathBuf>,
    fence: Option<Arc<Fence>>,
    /// Cursors that moved over bytes without usage records, not yet stored.
    pending_cursors: std::collections::HashMap<claude::CursorKey, (u64, std::time::Instant)>,
    /// The service's directory identity provider for saved generation reads.
    profile_paths: Option<Arc<dyn ade_platform::Paths>>,
    /// Hears of each commit of usage buckets (usage.md 5.6).
    usage_sink: Option<UsageSink>,
    pub(crate) account_reading_fresh_ms: i64,
    /// Revisions and quota probe times that only matter within this core instance.
    codex_payers: std::collections::HashMap<String, CodexPayerState>,
    /// For cases: the limit of the handler that waits for another connection's lock.
    #[cfg(test)]
    lock_wait: std::time::Duration,
    /// Fields drop in order: the instance lock goes only after `connection` has closed.
    _instance: Option<Arc<InstanceGuard>>,
}

impl Store {
    pub(crate) fn hold_instance(&mut self, guard: Arc<InstanceGuard>) {
        self._instance = Some(guard);
    }

    pub(crate) fn close_for_shutdown(self) -> Result<(), StoreError> {
        self.connection
            .close()
            .map_err(|(_, error)| StoreError::Sqlite(error))
    }

    /// How long whoever has the lock now waited for it. The log names a long wait.
    pub(crate) fn waited(&self, waited: std::time::Duration) {
        self.slow.waited(waited);
    }
}
