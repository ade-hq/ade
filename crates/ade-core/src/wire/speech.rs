use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::common::Uuid7;

pub(crate) const FEATURE: &str = "speech";
pub(crate) const PHONE_OPS: &[&str] =
    &["speech.state", "speech.speak", "speech.next", "speech.stop"];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Ru,
    En,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub terminal_id: Uuid7,
    pub generation: u64,
    pub session_id: String,
    pub offset: u64,
    pub n: u32,
    pub reply_id: String,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Voice {
    pub voice: String,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Download {
    pub voice: String,
    pub licence_revision: String,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub voice: String,
    pub language: Language,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Speak {
    Reply {
        reply: Reply,
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<Language>,
    },
    Preview {
        preview: Preview,
    },
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JobArgs {
    pub job_id: Uuid,
}

#[derive(Serialize)]
pub(crate) struct Job {
    pub job_id: Uuid,
    pub stream_id: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Preparing,
    Streaming,
    Done,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JobEvent {
    pub job_id: Uuid,
    pub state: JobState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
