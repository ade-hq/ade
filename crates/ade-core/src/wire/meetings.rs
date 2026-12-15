//! Requests for the desktop owner's local meeting imports.

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectArgs {
    pub project_id: String,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub path: String,
    pub member_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub project_id: String,
    pub meeting_id: String,
    pub title: String,
    pub date: String,
    pub consent: bool,
    pub keep_audio: bool,
    pub tracks: Vec<Input>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub project_id: String,
    pub meeting_id: String,
    #[serde(default)]
    pub offset: usize,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Remove {
    pub project_id: String,
    pub meeting_id: String,
    pub target: RemoveTarget,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoveTarget {
    Audio,
    Transcript,
    Meeting,
}
