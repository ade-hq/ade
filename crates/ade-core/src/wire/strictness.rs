//! How strictly agents work (strictness.md).

use serde::{Deserialize, Serialize};

use super::{
    common::{Timestamp, Uuid7},
    tasks::{TaskActor, TaskVendor},
};

pub const FEATURE: &str = "strictness";
pub const GET_OP: &str = "strictness.get";
pub const SET_OP: &str = "strictness.set";
pub const OPS: &[&str] = &[GET_OP, SET_OP];

wire_enum!(StrictnessStep {
    Draft,
    Fast,
    Usual,
    Careful,
    Maximum,
    Own
});

// Each runs from loose to strict, so the greater of two values is the stricter one.
wire_enum!(StrictnessTests {
    None,
    Write,
    OwnChange,
    All,
    First
});
wire_enum!(StrictnessReview {
    None,
    Session,
    Vendor,
    Several
});
wire_enum!(StrictnessCare {
    Go,
    Look,
    Ask,
    Plan,
    Full
});
wire_enum!(StrictnessCi { Skip, Project, All });

/// What a step asks for (strictness.md 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrictnessValues {
    pub tests: StrictnessTests,
    pub review: StrictnessReview,
    /// The most reviews per opening of a task, 1 to 10.
    pub rounds: u64,
    pub care: StrictnessCare,
    pub ci: StrictnessCi,
}

/// The step a project, a branch or a task was given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Strictness {
    pub step: StrictnessStep,
    /// The values of `own`. A named step stores only its name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<StrictnessValues>,
    pub by: TaskActor,
    pub at: Timestamp,
}

wire_enum!(StrictnessSource {
    Task,
    Parent,
    Branch,
    Project,
    Mixed
});

// Why a project cannot hold a step now (strictness.md 2).
wire_enum!(StrictnessUnavailable { OneMaker });

/// The step that counts for a task (strictness.md 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrictnessInForce {
    pub step: StrictnessStep,
    /// `mixed`: some values are the parent's and some those of the place it is merged into.
    pub source: StrictnessSource,
    pub values: StrictnessValues,
    /// Who chose it and when; of a mixed step, the later choice.
    pub by: TaskActor,
    pub at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrictnessGetArgs {
    pub project_id: Uuid7,
}

/// A step that a project or one of its branches holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrictnessPlace {
    /// `null`: the project itself.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub branch: Option<String>,
    pub strictness: Strictness,
    /// The step asks for a review by another maker and the project has none, so nothing merges.
    pub one_maker: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrictnessGetResult {
    /// The project's own first, then the branches by name.
    pub places: Vec<StrictnessPlace>,
    pub makers: Vec<TaskVendor>,
    /// The roles at work that have not read the newest change of their step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<Uuid7>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrictnessSetArgs {
    pub project_id: Uuid7,
    /// Without it the step is the project's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The open task of this project whose own step it is. Never together with `branch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid7>,
    /// `null` takes the step away.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub step: Option<StrictnessStep>,
    /// The values of `own`, and only of `own`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<StrictnessValues>,
    /// What the person said about the branch or the task, from a PM that proposes a step.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrictnessSetResult {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub strictness: Option<Strictness>,
}
