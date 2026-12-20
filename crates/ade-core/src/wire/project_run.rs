use serde::{Deserialize, Serialize};

use super::{agents::AccountClient, common::Uuid7};

pub(crate) const FEATURE: &str = "project_run";
pub(crate) const OPS: &[&str] = &[
    "project.run.show",
    "project.run.set",
    "project.run.clear",
    "project.run.start",
    "project.run.stop",
];

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectArgs {
    pub project_id: Uuid7,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Checkout {
    Main,
    CallerWorktree,
    Worktree { worktree_id: Uuid7 },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetArgs {
    pub project_id: Uuid7,
    pub label: String,
    pub command: String,
    pub checkout: Checkout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    pub role_id: Uuid7,
    pub title: String,
    pub client: AccountClient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    pub cwd: String,
    pub shell: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartArgs {
    pub project_id: Uuid7,
    pub revision: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Terms>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopArgs {
    pub project_id: Uuid7,
    pub run_id: Uuid7,
}
