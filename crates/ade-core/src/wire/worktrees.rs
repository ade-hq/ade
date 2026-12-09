use serde::{Deserialize, Serialize};

use super::{
    common::{Error, Timestamp, Uuid7},
    envelope::Success,
};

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
}

wire_enum!(EvidenceKind {
    Merged,
    Pushed,
    Unborn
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

pub type ListResponse = Success<ListResult>;
pub type CreateResponse = Success<CreateResult>;
pub type RemoveResponse = Success<RemoveResult>;
