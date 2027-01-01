use serde::{Deserialize, Serialize};

use super::{JsonObject, present_nullable};

pub type Uuid7 = String;
pub type Seq = u64;
pub type Timestamp = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub epoch: Uuid7,
    pub ev: Seq,
}

wire_enum!(Topic {
    Core,
    Projects,
    Worktrees,
    Terminals,
    Operations,
    Machine,
    Roles,
    Accounts,
    Usage,
    Control,
    Tasks,
    OwnerPages
});

wire_enum!(ErrorCode {
    BadFrame,
    FrameTooLarge,
    UnsupportedVersion,
    UnknownOp,
    InvalidArgument,
    TooManyRequests,
    NotReady,
    ShuttingDown,
    StoreUnavailable,
    SlowConsumer,
    ResponseTooLarge,
    Unauthenticated,
    PermissionDenied,
    CapabilityRevoked,
    ApprovalRequired,
    ApprovalInvalid,
    SessionExpired,
    InvalidPickPolicy,
    HoldLastRoom,
    OpIdConflict,
    OpInProgress,
    OpIdExpired,
    Interrupted,
    NotFound,
    AlreadyExists,
    Conflict,
    Timeout,
    Unavailable,
    Unsupported,
    OsError,
    Internal,
    CursorExpired,
    PathNotFound,
    ProjectsRootNotWritable,
    ProjectsRootInsideProject,
    PathOutsideRoot,
    PathUnsupported,
    PathTooLong,
    NotARepository,
    NotMainWorktree,
    ProjectKeyTaken,
    ProjectHasLiveTerminals,
    RepositoryIdentityMismatch,
    WorktreeIdentityMismatch,
    BaseNotFound,
    BaseMoved,
    BranchExists,
    BranchNotFound,
    BranchCheckedOut,
    InvalidBranchName,
    WorktreePathTaken,
    WorktreeIsMain,
    WorktreeLocked,
    WorktreeKept,
    WorktreeDirty,
    WorktreeHasIgnored,
    WorktreeHasHolders,
    WorktreeHasSurvivors,
    BranchNotMergedOrPushed,
    BranchNotMerged,
    ExternalNeedsConfirm,
    GitFailed,
    TerminalNotRunning,
    TerminalRunning,
    GenerationMismatch,
    StreamNotFound,
    StreamViewOnly,
    CwdInvalid,
    ShellNotFound,
    SpawnFailed,
    InputBusy,
    PtyIo,
    PairingCodeInvalid,
    NoAccount,
    AccountUnusable,
    KeyUnusable,
    HomeNotADirectory,
    HomeTaken,
    ClientNotInstalled,
    SingleAccountClient,
    MoveInProgress,
    NoMoveTarget,
    MeteredTarget,
    MoveNotSupported,
    PaceResetUnknown,
    ProjectionNeedsConfirm,
    ProjectionFailed,
    RoleRunning,
    SingleAgentProject,
    NotResumable,
    SessionBusy,
    RoleTab,
    NotIdle,
    PlanChanged,
    FolderNotEmpty,
    FolderTaken,
    RegisteredBefore,
    CreationInProgress,
    CreationCancelled,
    CreationFinished,
    CreationRunning,
    FutureTime,
    NotHolder,
    TaskClosed,
    TaskBusy,
    StaleHead,
    RoleBusy,
    NotIndependent,
    RoundLimit,
    MergeRefused
});

/// Clients can decode an error code from a future feature. Use `ErrorCode` as
/// the type parameter for a protocol-1 core's outgoing error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Error<C = String> {
    pub code: C,
    pub message: String,
    pub retryable: bool,
    pub admitted: bool,
    pub details: JsonObject,
}

/// The schema's pattern of a code: `^[a-z][a-z0-9_]{0,63}$`.
pub(crate) fn is_code(value: &str) -> bool {
    value.len() <= 64
        && value.starts_with(|first: char| first.is_ascii_lowercase())
        && value
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

wire_enum!(CoreState {
    Starting,
    Ready,
    Degraded,
    Stopping
});
wire_enum!(StoreState {
    Opening,
    Migrating,
    Ok,
    StoreTooNew,
    MigrationFailed,
    Foreign,
    Locked,
    Unavailable
});
wire_enum!(EnvironmentSource {
    LoginShell,
    UserProfileBlock,
    Inherited
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreInfo {
    pub version: String,
    pub instance_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<Uuid7>,
    /// The build id (ADE-10r): `<version>-<release>+<commit>`. Cores before it omit the field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    pub boot: String,
    pub state: CoreState,
    pub started_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreInfo {
    pub state: StoreState,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub schema_version: Option<u64>,
    pub path: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub last_backup: Option<String>,
    pub last_backup_missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitInfo {
    pub available: bool,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvInfo {
    pub source: EnvironmentSource,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub warning: Option<String>,
    pub read_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub started: String,
    pub boot: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExitStatus {
    UnixCode {
        code: u8,
    },
    UnixSignal {
        signal: u8,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present_nullable"
        )]
        name: Option<Option<String>>,
        core_dumped: bool,
    },
    WindowsCode {
        code: u32,
    },
    Unknown,
}

wire_enum!(EndReason {
    Exited,
    Closed,
    CoreStop,
    CoreCrash,
    Reboot,
    SpawnFailed
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exit {
    pub status: ExitStatus,
    pub reason: EndReason,
    pub forced: bool,
    pub at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub op_id: Uuid7,
    pub op: String,
    #[serde(flatten)]
    pub outcome: OperationOutcome,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub phase: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OperationOutcome {
    Running,
    Succeeded { result: JsonObject },
    Failed { error: Error },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Scope {
    All,
    Project {
        project_id: Uuid7,
    },
    Task {
        project_id: Uuid7,
        task: String,
    },
    Generation {
        terminal_id: Uuid7,
        generation: u64,
    },
    Team {
        project_id: Uuid7,
        #[serde(skip_serializing_if = "Option::is_none")]
        role_id: Option<Uuid7>,
    },
    Role {
        role_id: Uuid7,
    },
    Leads {
        role_id: Uuid7,
    },
    Requester,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub ops: Vec<String>,
    pub scope: Scope,
}

wire_enum!(PrincipalKind {
    Owner,
    Role,
    Duty,
    Cli,
    Phone,
    Pairing
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthScheme {
    Peer,
    LoopbackToken,
    RoleCapability,
    OwnerCredential,
    CliApproval,
    PhoneSession,
    PhonePairing,
    RemoteSession,
    RemotePairing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub kind: PrincipalKind,
    pub via: AuthScheme,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<super::control::ControlSet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}
