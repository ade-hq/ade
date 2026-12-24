//! How strictly agents work (strictness.md).

use serde::{Deserialize, Serialize};

use super::{common::Timestamp, tasks::TaskActor};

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
