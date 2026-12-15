//! Requests and results for the desktop owner's local meeting imports.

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub project_id: String,
    pub meeting_id: String,
    pub change: Change,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Speaker { track: usize, name: String },
    Segment { index: usize, text: String },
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

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Importing,
    Processing,
    Failed,
    Ready,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Mixed,
    ParticipantTracks,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    InvalidAudio,
    Storage,
    Download,
    Engine,
    Timeout,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Speaker {
    pub member_id: String,
    pub name: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Segment {
    pub track: usize,
    pub speaker: Option<Speaker>,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ReviewedSegment {
    #[serde(flatten)]
    pub original: Segment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited_text: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    pub date: String,
    pub source: Source,
    pub track_count: usize,
    pub status: Status,
    pub keep_audio: bool,
    pub audio_present: bool,
    pub transcript_present: bool,
    pub segment_count: usize,
    pub failure: Option<Failure>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ListResult {
    pub meetings: Vec<Meeting>,
    pub roster: Vec<Speaker>,
    pub supported: bool,
    pub importing: bool,
    pub download_bytes: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ImportResult {
    pub meeting: Meeting,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct GetResult {
    pub meeting: Meeting,
    pub segments: Vec<ReviewedSegment>,
    pub next_offset: Option<usize>,
}
