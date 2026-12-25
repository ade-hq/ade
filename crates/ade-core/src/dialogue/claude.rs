//! Claude Code's transcript: `<home>/projects/<project>/<session-id>.jsonl`, one JSON
//! object per line (adapters.md 13.1). The path is the one usage reads.

use serde_json::Value;

use super::{Items, Located, Source, at, locate_transcript};
use crate::{
    agents::only_notices,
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
                let by_person = row["origin"]["kind"] == "human";
                user(&row["message"]["content"], by_person, &mut items);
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

fn user(content: &Value, by_person: bool, items: &mut Items) {
    match content {
        Value::String(text) => said(text, by_person, items),
        Value::Array(blocks) => {
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => {
                        said(block["text"].as_str().unwrap_or(""), by_person, items);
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

/// What Claude Code writes under the person's role when the person stops a turn.
const INTERRUPTED: [&str; 2] = [
    "[Request interrupted by user]",
    "[Request interrupted by user for tool use]",
];

/// One text under the person's role: their words, unless the whole of it is one of the texts the
/// client writes of its own (adapters.md 13.1). What the client marks as the person's stays so.
fn said(text: &str, by_person: bool, items: &mut Items) {
    // A command's row is the person's own words, whatever its origin says, and none is lost.
    if let Some(typed) = typed_command(text.trim()) {
        return items.message(DialogueRole::User, &typed);
    }
    if !by_person {
        if let Some(blocks) = only_notices(text) {
            for block in blocks {
                items.notice(task_notice(block));
            }
            return;
        }
        let whole = text.trim();
        if INTERRUPTED.contains(&whole) {
            return items.notice(DialogueNotice::Interrupted);
        }
        if let Some(output) = command_output(whole) {
            if !output.trim().is_empty() {
                items.notice(DialogueNotice::CommandAnswer);
            }
            return;
        }
    }
    items.message(DialogueRole::User, text);
}

/// A notification without a status is a word from a task that still runs.
fn task_notice(block: &str) -> DialogueNotice {
    // What a monitor saw comes last and is the program's own text.
    let head = block.split_once("<event>").map_or(block, |(head, _)| head);
    let of_a_command = head
        .split_once("<summary>")
        .is_some_and(|(_, summary)| summary.starts_with("Background command "));
    match head.contains("<status>") {
        false => DialogueNotice::TaskUpdate,
        true if of_a_command => DialogueNotice::CommandEnded,
        true => DialogueNotice::TaskEnded,
    }
}

/// What a command of the client's printed, when the text is that and nothing else.
fn command_output(text: &str) -> Option<&str> {
    let (output, after) = text
        .strip_prefix("<local-command-stdout>")?
        .split_once("</local-command-stdout>")?;
    after.is_empty().then_some(output)
}

/// A command as the person typed it, from the row Claude Code writes for it.
fn typed_command(text: &str) -> Option<String> {
    // The message block stands before the name for a command that calls a skill, else after it.
    let named = past_message(text)?;
    let (name, rest) = named
        .strip_prefix("<command-name>")?
        .split_once("</command-name>")?;
    let mut rest = rest.trim_start();
    if named.len() == text.len() {
        rest = past_message(rest)?;
    }
    let mut words = "";
    if let Some(block) = rest.strip_prefix("<command-args>") {
        (words, rest) = block.rsplit_once("</command-args>")?;
    }
    (name.starts_with('/') && rest.is_empty())
        .then(|| format!("{name} {}", words.trim()).trim_end().into())
}

/// What follows the `<command-message>` block that `text` begins with, or `text` without one.
fn past_message(text: &str) -> Option<&str> {
    match text.strip_prefix("<command-message>") {
        Some(block) => Some(block.split_once("</command-message>")?.1.trim_start()),
        None => Some(text),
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
