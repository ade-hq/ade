//! `search.query` (docs/contracts/search.md): projects, agents, tasks and mail across projects.

use serde::{Deserialize, Serialize};

use super::common::Timestamp;

#[cfg(test)]
#[path = "schema.rs"]
mod schema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(rename = "kind"))]
pub enum SearchKind {
    Project,
    Role,
    Task,
    Mail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(inline))]
pub enum Matched {
    Key,
    Title,
    Body,
}

/// Why a kind gave no hits: the connection did not negotiate its feature, or
/// the principal may not call its list read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(inline))]
pub enum SkipReason {
    Feature,
    Grant,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(rename = "query_args"))]
pub struct QueryArgs {
    #[cfg_attr(test, schemars(length(min = 1, max = 120), regex(pattern = r"\S")))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(length(min = 1, max = 4), extend("uniqueItems" = true)))]
    pub kinds: Option<Vec<SearchKind>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(length(min = 1)))]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(range(min = 1, max = 20)))]
    pub limit: Option<u8>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(rename = "hit"))]
pub struct Hit {
    pub kind: SearchKind,
    pub project_id: String,
    pub id: String,
    /// The project's or role's name, the task's title, a message's first line.
    pub title: String,
    /// The project's path, the role's or task's key, the sending role's title.
    pub detail: Option<String>,
    /// The project's or role's state; `open`, `closed` or `archived` for a
    /// task; the message's kind for mail.
    pub state: Option<String>,
    /// The task a message belongs to, and that task's key.
    pub task_id: Option<String>,
    pub task_key: Option<String>,
    /// The role that sent a message, or else the one it went to.
    pub role_id: Option<String>,
    pub matched: Matched,
    #[cfg_attr(test, schemars(schema_with = "schema::timestamp"))]
    pub at: Timestamp,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(rename = "skipped"))]
pub struct Skipped {
    pub kind: SearchKind,
    pub reason: SkipReason,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(rename = "query_result"))]
pub struct QueryResult {
    pub hits: Vec<Hit>,
    /// Kinds with more hits than `limit`.
    pub truncated: Vec<SearchKind>,
    pub skipped: Vec<Skipped>,
}

#[test]
fn committed_schema_matches_the_types() {
    schema::Family::new("search", "Search across projects")
        .call::<QueryArgs, QueryResult>("query", "search.query")
        .check();
}
