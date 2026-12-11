//! Antigravity CLI's main conversation mirror, `brain/<id>/.../transcript.jsonl`.

use serde_json::Value;

use super::{Items, Located, ReadOptions, Source, at, locate_transcript};
use crate::{
    claude::Generation,
    wire::agents::{DialogueItem, DialogueRole},
};

pub(super) struct Antigravity;

impl Source for Antigravity {
    fn locate(&self, generation: &Generation) -> Located {
        locate_transcript(generation)
    }

    fn decode_with(&self, line: &[u8], offset: u64, options: ReadOptions) -> Vec<DialogueItem> {
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return Vec::new();
        };
        let mut items = Items::new(offset, at(&row["created_at"]), options);
        let content = row["content"].as_str();
        let error = row["error"].as_str().filter(|error| !error.is_empty());
        match row["type"].as_str() {
            Some("USER_INPUT") if row["source"] == "USER_EXPLICIT" => {
                if let Some(text) = content.and_then(user_text) {
                    items.message(DialogueRole::User, text);
                }
            }
            Some("PLANNER_RESPONSE") if row["status"] != "ERROR" => {
                if let Some(text) = content {
                    items.message(DialogueRole::Assistant, text);
                }
                tool_calls(&row, &mut items);
            }
            Some("GENERIC") if row["source"] == "MODEL" => {
                if let Some(step) = row["step_index"].as_u64()
                    && let Some(text) = error.or(content)
                {
                    let failed =
                        row["status"] == "ERROR" || error.is_some() || command_failed(text);
                    items.tool_result(&step.to_string(), text, failed);
                }
            }
            Some("ERROR_MESSAGE" | "PLANNER_RESPONSE") => {
                items.error(error.or(content).unwrap_or("error"));
            }
            _ => {}
        }
        items.finish()
    }
}

fn user_text(content: &str) -> Option<&str> {
    let Some(wrapped) = content.strip_prefix("<USER_REQUEST>") else {
        return Some(content);
    };
    // The CLI appends time, settings and other context after the user request.
    let (text, _) = wrapped.rsplit_once("</USER_REQUEST>")?;
    let text = text.strip_prefix('\n').unwrap_or(text);
    Some(text.strip_suffix('\n').unwrap_or(text))
}

fn tool_calls(row: &Value, items: &mut Items) {
    let (Some(step), Some(calls)) = (row["step_index"].as_u64(), row["tool_calls"].as_array())
    else {
        return;
    };
    // The next steps are the tool results in call order. The mirror has no call ids.
    for (index, call) in calls.iter().take(super::LINE_ITEMS).enumerate() {
        if let Some(name) = call["name"].as_str()
            && let Some(result_step) = step.checked_add(index as u64 + 1)
        {
            let args = &call["args"];
            let summary = ["CommandLine", "AbsolutePath", "Query", "toolSummary"]
                .iter()
                .find_map(|key| args[*key].as_str())
                .or_else(|| args.as_object()?.values().find_map(Value::as_str))
                .unwrap_or("");
            // The compact mirror stores string arguments as JSON-encoded strings.
            let decoded = serde_json::from_str::<String>(summary).ok();
            items.tool_call(
                &result_step.to_string(),
                name,
                decoded.as_deref().unwrap_or(summary),
            );
        }
    }
}

fn command_failed(text: &str) -> bool {
    text.lines()
        .find(|line| !line.starts_with("Created At:") && !line.starts_with("Completed At:"))
        .and_then(|line| line.strip_prefix("Command exited with code "))
        .and_then(|code| code.trim_end_matches('.').parse::<i64>().ok())
        .is_some_and(|code| code != 0)
}
