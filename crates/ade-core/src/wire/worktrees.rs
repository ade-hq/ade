use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    JsonObject,
    common::{Error, OperationOutcome, Timestamp, Uuid7},
    envelope::Success,
    present_nullable,
    tasks::TaskDiffFile,
};

/// Cleaning up the folders of finished tasks (core-ipc 4.4.9).
pub(crate) const CLEANUP_FEATURE: &str = "worktree_cleanup";
pub(crate) const CLEANUP_OPS: [&str; 3] = [
    "worktree.pin",
    "worktree.cleanup.plan",
    "worktree.cleanup.log",
];

/// What an agent changed in a folder and Git does not have yet (core-ipc 4.4.10).
pub(crate) const CHANGES_FEATURE: &str = "worktree_changes";
pub(crate) const CHANGES_OP: &str = "worktree.changes";

/// What the commits in a folder changed that are not handed in yet (core-ipc 4.4.11).
pub(crate) const COMMITS_FEATURE: &str = "worktree_commits";
pub(crate) const COMMITS_OP: &str = "worktree.commits";

/// A connection without the feature sees no pin on a worktree of a result.
pub(crate) fn strip_pins(result: &mut JsonObject) {
    let listed = result
        .get_mut("worktrees")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut);
    for worktree in listed {
        worktree.remove("pinned_at");
    }
    if let Some(worktree) = result.get_mut("worktree").and_then(Value::as_object_mut) {
        worktree.remove("pinned_at");
    }
}

/// The pin holds for a connection without the feature too, under the code it knows (4.4.9).
pub(crate) fn hide_kept<C: PartialEq>(error: &mut Error<C>, kept: C, locked: C) {
    if error.code == kept {
        error.code = locked;
        error.details.retain(|name, _| name == "reason");
    }
}

pub(crate) fn hide_cleanup(operation: &mut super::common::Operation) {
    match &mut operation.outcome {
        OperationOutcome::Succeeded { result } => {
            strip_pins(result);
            // Only a removal by the list goes by a squash merge. To others the commit is merged.
            if let Some(kind) = result
                .get_mut("evidence")
                .and_then(|evidence| evidence.get_mut("kind"))
                .filter(|kind| **kind == "squashed")
            {
                *kind = "merged".into();
            }
        }
        OperationOutcome::Failed { error } => {
            hide_kept(error, "worktree_kept".into(), "worktree_locked".into());
        }
        OperationOutcome::Running => {}
    }
}

wire_enum!(Location {
    Main,
    Sibling,
    External
});
wire_enum!(Origin { Ade, Discovered });
wire_enum!(State {
    Creating,
    Ready,
    Missing,
    Removing,
    Failed
});
wire_enum!(PathIssue {
    NonUtf8,
    Unc,
    TooLong
});
wire_enum!(HolderState { Starting, Running });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Holder {
    Terminal {
        terminal_id: Uuid7,
        state: HolderState,
    },
    PossibleSurvivors {
        terminal_id: Uuid7,
        generation: u64,
    },
    PossibleGitSurvivors {
        op_id: Uuid7,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeStatus {
    pub modified: u64,
    pub untracked: u64,
    pub ignored: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub upstream: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub ahead: Option<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub behind: Option<u64>,
    pub computed_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub id: Uuid7,
    pub project_id: Uuid7,
    pub path: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub canonical_path: Option<String>,
    pub location: Location,
    pub origin: Origin,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub task: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub base_commit: Option<String>,
    pub state: State,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub locked: Option<Lock>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub prunable: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub path_issue: Option<PathIssue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<Error>,
    pub holders: Vec<Holder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<WorktreeStatus>,
    /// Feature `worktree_cleanup`: the time of the person's pin, or null. Absent without it.
    #[serde(
        default,
        deserialize_with = "present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub pinned_at: Option<Option<Timestamp>>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListResult {
    pub worktrees: Vec<Worktree>,
}

wire_enum!(BranchMode { New, Existing });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    pub name: String,
    pub mode: BranchMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Base {
    pub r#ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expect_commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateArgs {
    pub project_id: Uuid7,
    pub task: String,
    pub branch: Branch,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Base>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateResult {
    pub worktree: Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveArgs {
    pub worktree_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_branch: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_external: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored_digest: Option<String>,
    /// Feature `worktree_cleanup`: a removal by the list. It excludes the three above.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<ListedFolder>,
}

/// The folder's branch and commit as the list showed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListedFolder {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
}

// `Squashed` comes only with `cleanup`: a merge receipt names this very commit.
wire_enum!(EvidenceKind {
    Merged,
    Pushed,
    Unborn,
    Squashed
});
wire_enum!(BranchDisposition {
    NotRequested,
    Deleted,
    Kept,
    NotFound
});
wire_enum!(KeepReason {
    NotTried,
    Interrupted,
    Moved,
    CheckedOut,
    NotMerged,
    GitFailed
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub kind: EvidenceKind,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub r#ref: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchOutcome {
    pub outcome: BranchDisposition,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<KeepReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveResult {
    pub removed_path: String,
    pub evidence: Evidence,
    pub branch: BranchOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinArgs {
    pub worktree_id: Uuid7,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinResult {
    pub worktree: Worktree,
}

wire_enum!(CleanupMode {
    Off,
    Suggest,
    Automatic
});
wire_enum!(CleanupProjectMode {
    Inherit,
    Off,
    Suggest,
    Automatic
});

wire_enum!(FolderReason {
    MainFolder,
    Pinned,
    External,
    Busy,
    Missing,
    InUse,
    MayBeInUse,
    OutsideProgram,
    WillResume,
    TaskOpen,
    RunFolder,
    Locked,
    Submodules,
    Uncommitted,
    ChangedSinceClose,
    NotInMain,
    IgnoredFiles,
    NotByAde,
    NoClosedTask,
    PushedOnly,
    RemovalFailed,
    Waiting,
    NotChecked,
    // The answers to a removal only: a plan has nothing to compare with.
    ChangedSincePlan,
    // Only the automatic pass gets it.
    ModeChanged
});

// Whom a reason stops: everybody who removes by the list, or only the automatic pass.
wire_enum!(FolderHold { All, Automatic });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanupPlanArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_ids: Option<Vec<Uuid7>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupFolder {
    pub worktree_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
    pub task_ids: Vec<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reason: Option<FolderReason>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub holds: Option<FolderHold>,
    pub details: JsonObject,
    pub partly_removed: bool,
    /// With `ignored_files`: the `ignored_digest` that `worktree.remove` takes for these files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored_digest: Option<String>,
}

/// The stored result of a project's pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupPass {
    pub at: Timestamp,
    pub mode: CleanupMode,
    pub removed: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub freed_bytes: Option<u64>,
    pub removable: u64,
    pub kept: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupPlanResult {
    pub mode: CleanupMode,
    pub project_mode: CleanupProjectMode,
    pub days: u32,
    pub automatic_available: bool,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub default_branch: Option<String>,
    pub folders: Vec<CleanupFolder>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub next: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub last_pass: Option<CleanupPass>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanupLogArgs {
    pub project_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Who asked for a removal. `Automatic` is the core's own pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemovedBy {
    Automatic,
    Owner,
    Phone,
    Role {
        #[serde(deserialize_with = "Deserialize::deserialize")]
        key: Option<String>,
    },
    Cli {
        #[serde(deserialize_with = "Deserialize::deserialize")]
        session: Option<String>,
    },
}

wire_enum!(RemovalOutcome {
    Removed,
    Leftover,
    Failed
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupLogEntry {
    pub op_id: Uuid7,
    pub at: Timestamp,
    pub path: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    pub task_ids: Vec<Uuid7>,
    pub by: RemovedBy,
    pub outcome: RemovalOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leftover_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub freed_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupLogResult {
    pub entries: Vec<CleanupLogEntry>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub next: Option<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangesArgs {
    pub worktree_id: Uuid7,
}

// Why a changed file has no content in the answer.
wire_enum!(Omitted {
    KeyName,
    Outside,
    Repository,
    Folder,
    Unreadable
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeChange {
    #[serde(flatten)]
    pub file: TaskDiffFile,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub omitted: Option<Omitted>,
    /// The files of a new folder shown as one row, when they could be counted.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesResult {
    pub worktree_id: Uuid7,
    pub project_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
    pub merging: bool,
    pub read_at: Timestamp,
    pub files: Vec<WorktreeChange>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub total: Option<u64>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitsArgs {
    pub worktree_id: Uuid7,
}

// What the commit is that the comparison starts from.
wire_enum!(CommitsSince {
    Branch,
    HandedIn,
    LastCommit
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitsResult {
    pub worktree_id: Uuid7,
    pub project_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub head: Option<String>,
    pub target: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub base: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub since: Option<CommitsSince>,
    pub includes_handed_in: bool,
    pub commits: u64,
    pub read_at: Timestamp,
    pub files: Vec<WorktreeChange>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub total: Option<u64>,
    pub truncated: bool,
}

pub type ListResponse = Success<ListResult>;
pub type CreateResponse = Success<CreateResult>;
pub type RemoveResponse = Success<RemoveResult>;
pub type PinResponse = Success<PinResult>;
pub type CleanupPlanResponse = Success<CleanupPlanResult>;
pub type CleanupLogResponse = Success<CleanupLogResult>;
pub type ChangesResponse = Success<ChangesResult>;
pub type CommitsResponse = Success<CommitsResult>;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::wire::common::Operation;

    /// A receipt of a removal is read again later (`operation.get`), also by a connection that
    /// does not know the pin.
    #[test]
    fn a_receipt_names_the_pin_in_a_code_the_connection_knows() {
        let mut operation: Operation = serde_json::from_value(json!({
            "op_id": "01a254bc-f780-7003-8003-5eed00000003", "op": "worktree.remove",
            "state": "failed", "phase": null,
            "error": {
                "code": "worktree_kept", "message": "The person pinned this folder",
                "retryable": false, "admitted": true, "details": {"reason": "pinned"},
            },
            "created_at": "2026-01-02T03:04:05.000Z", "updated_at": "2026-01-02T03:04:05.000Z",
        }))
        .unwrap();
        hide_cleanup(&mut operation);
        let shown = serde_json::to_value(&operation).unwrap();
        assert_eq!(shown["error"]["code"], "worktree_locked");
        assert_eq!(shown["error"]["details"], json!({"reason": "pinned"}));

        operation.outcome = OperationOutcome::Succeeded {
            result: json!({"worktree": {"id": "one", "pinned_at": null}})
                .as_object()
                .cloned()
                .unwrap(),
        };
        hide_cleanup(&mut operation);
        let shown = serde_json::to_value(&operation).unwrap();
        assert_eq!(shown["result"], json!({"worktree": {"id": "one"}}));
    }

    #[test]
    fn a_receipt_of_a_squash_merge_says_merged_to_a_connection_without_the_feature() {
        let merge = json!({"kind": "squashed", "ref": "refs/heads/main", "commit": "1"});
        let mut operation: Operation = serde_json::from_value(json!({
            "op_id": "01a254bc-f780-7003-8003-5eed00000003", "op": "worktree.remove",
            "state": "succeeded", "phase": null, "result": {"evidence": merge},
            "created_at": "2026-01-02T03:04:05.000Z", "updated_at": "2026-01-02T03:04:05.000Z",
        }))
        .unwrap();
        hide_cleanup(&mut operation);
        let shown = serde_json::to_value(&operation).unwrap();
        assert_eq!(
            shown["result"]["evidence"],
            json!({"kind": "merged", "ref": "refs/heads/main", "commit": "1"})
        );
    }
}
