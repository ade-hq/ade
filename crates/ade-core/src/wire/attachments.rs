//! Owner attachment requests (core-ipc.md 4.5.17).

use serde::{Deserialize, Serialize};

use super::{common::Uuid7, terminals::InputResult};

pub(crate) const FEATURE: &str = "attachments";
pub(crate) const OP: &str = "attachment.put";

wire_enum!(Surface { Terminal, Dialogue });

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Args {
    Begin {
        project_id: Uuid7,
        terminal_id: Uuid7,
        expect_generation: u64,
        surface: Surface,
        files: Vec<File>,
    },
    Part {
        upload_id: Uuid7,
        index: usize,
        offset: u64,
        data: String,
    },
    Finish {
        upload_id: Uuid7,
        index: usize,
    },
    Cancel {
        upload_id: Uuid7,
        #[serde(skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    Insert {
        upload_id: Uuid7,
        index: usize,
        stream: u32,
        expect_generation: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        path_only: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        explicit: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum PutResult {
    Begin { upload_id: Uuid7 },
    Part { next_offset: u64 },
    Finish(Receipt),
    Cancel {},
    Insert(InputResult),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub file_id: Uuid7,
    pub name: String,
    pub size: u64,
    pub media_type: String,
    pub path: String,
}
