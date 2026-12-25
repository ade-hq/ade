//! Claude Code's transcript: `<home>/projects/<project>/<session-id>.jsonl`, one JSON
//! object per line (adapters.md 13.1). The path is the one usage reads.

use serde_json::Value;

use super::{Items, Located, Source, at, locate_transcript};
use crate::{
    claude::Generation,
    wire::agents::{DialogueItem, DialogueNotice, DialogueRole},
};

pub(super) struct Claude;

impl Source for Claude {
    fn locate(&self, generation: &Generation) -> Located {
        locate_transcript(generation)
    }

    fn decode_with(
        &self,
        line: &[u8],
        offset: u64,
        options: super::ReadOptions,
    ) -> Vec<DialogueItem> {
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return Vec::new();
        };
        if row["isSidechain"] == true || row["isMeta"] == true {
            return Vec::new();
        }
        let mut items = Items::new(offset, at(&row["timestamp"]), options);
        match row["type"].as_str() {
            // Claude's own summary, recorded under the person's role.
            Some("user") if row["isCompactSummary"] == true => {
                items.compaction(&result_text(&row["message"]["content"]));
            }
            // The output of a finished `/compact`: the hooks' commands and answers.
            Some("user") if row["repeatsCompactSummary"] == true => {}
            Some("user") => {
                items.record(&row["uuid"]);
                match compact_command(&row["message"]["content"]) {
                    Some(typed) => items.message(DialogueRole::User, &typed),
                    None => user(&row["message"]["content"], &mut items),
                }
            }
            Some("assistant") => assistant(&row, &mut items),
            Some("system") => {
                let failed = row["subtype"] == "api_error" || row["level"] == "error";
                if failed {
                    let text = ["content", "message"]
                        .iter()
                        .find_map(|key| row[*key].as_str())
                        .or_else(|| row["error"]["message"].as_str())
                        .or_else(|| row["subtype"].as_str())
                        .unwrap_or("error");
                    items.error(text);
                }
            }
            _ => {}
        }
        items.finish()
    }
}

/// `/compact` as the person typed it, from the row Claude Code writes for the command.
fn compact_command(content: &Value) -> Option<String> {
    let row = content
        .as_str()?
        .strip_prefix("<command-name>/compact</command-name>")?;
    let words = row
        .split_once("<command-args>")
        .and_then(|(_, rest)| rest.rsplit_once("</command-args>"))
        .map_or("", |(words, _)| words);
    Some(format!("/compact {}", words.trim()).trim_end().into())
}

fn user(content: &Value, items: &mut Items) {
    match content {
        Value::String(text) if text.contains("<task-notification>") => {
            items.notice(DialogueNotice::TaskEnded)
        }
        Value::String(text) => items.message(DialogueRole::User, text),
        Value::Array(blocks) => {
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => {
                        let text = block["text"].as_str().unwrap_or("");
                        if text.contains("<task-notification>") {
                            items.notice(DialogueNotice::TaskEnded);
                        } else {
                            items.message(DialogueRole::User, text);
                        }
                    }
                    Some("tool_result") => {
                        items.tool_result(
                            block["tool_use_id"].as_str().unwrap_or(""),
                            &result_text(&block["content"]),
                            block["is_error"] == true,
                        );
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn assistant(row: &Value, items: &mut Items) {
    let message = &row["message"];
    if message["model"] == "<synthetic>" && row["isApiErrorMessage"] != true {
        return;
    }
    let Some(blocks) = message["content"].as_array() else {
        return;
    };
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or("");
                if row["isApiErrorMessage"] == true {
                    items.error(text);
                } else {
                    items.message(DialogueRole::Assistant, text);
                }
            }
            Some("tool_use") => items.tool_call(
                block["id"].as_str().unwrap_or(""),
                block["name"].as_str().unwrap_or(""),
                &argument(&block["input"]),
            ),
            _ => {}
        }
    }
}

/// The main argument of a tool call, as text.
fn argument(input: &Value) -> String {
    const KEYS: [&str; 9] = [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "description",
        "prompt",
        "skill",
    ];
    let Some(object) = input.as_object() else {
        return input.as_str().unwrap_or("").to_owned();
    };
    KEYS.iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .or_else(|| object.values().find_map(Value::as_str))
        .unwrap_or("")
        .to_owned()
}

/// A tool result's content: a string or text blocks.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}
