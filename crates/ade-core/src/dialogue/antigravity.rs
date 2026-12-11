//! Antigravity CLI's main conversation mirror, `brain/<id>/.../transcript.jsonl`.

use serde_json::Value;

use super::{Items, Located, ReadOptions, Source, at, locate_transcript};
use crate::{
    claude::Generation,
    wire::agents::{DialogueItem, DialogueRole},
};

pub(super) struct Antigravity;

const CLIENT_CUT: &str = "[text cut by the client]";

impl Source for Antigravity {
    fn locate(&self, generation: &Generation) -> Located {
        locate_transcript(generation)
    }

    fn decode_with(&self, line: &[u8], offset: u64, options: ReadOptions) -> Vec<DialogueItem> {
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return Vec::new();
        };
        let mut items = Items::new(offset, at(&row["created_at"]), options);
        let filtered = options.filter.is_some();
        let content = text_field(&row, "content", filtered);
        let error = text_field(&row, "error", filtered).filter(|(text, _)| !text.is_empty());
        match row["type"].as_str() {
            Some("USER_INPUT") if row["source"] == "USER_EXPLICIT" => {
                if let Some((text, cut)) = content
                    && let Some(request) = user_text(text).or(cut.then_some(CLIENT_CUT))
                {
                    items.message_with_truncation(DialogueRole::User, request, cut);
                }
            }
            Some("PLANNER_RESPONSE") if row["status"] != "ERROR" => {
                if let Some((text, cut)) = content {
                    items.message_with_truncation(DialogueRole::Assistant, text, cut);
                }
                if field_was_cut(&row, "tool_calls") {
                    // The partial list cannot identify which steps belong to each call.
                    items.message(DialogueRole::Assistant, CLIENT_CUT);
                } else {
                    tool_calls(&row, &mut items);
                }
            }
            Some("GENERIC") if row["source"] == "MODEL" => {
                if let Some(step) = row["step_index"].as_u64()
                    && let Some((text, cut)) = error.or(content)
                {
                    let failed =
                        row["status"] == "ERROR" || error.is_some() || command_failed(text);
                    items.tool_result_with_truncation(&step.to_string(), text, failed, cut);
                }
            }
            Some("ERROR_MESSAGE" | "PLANNER_RESPONSE") => {
                let (text, cut) = error.or(content).unwrap_or(("error", false));
                if cut && !filtered && text != CLIENT_CUT {
                    // Error items have no wire truncation flag. Put the marker before the text.
                    items.error(&format!("{CLIENT_CUT}\n{text}"));
                } else {
                    items.error(text);
                }
            }
            _ => {}
        }
        items.finish()
    }
}

fn field_was_cut(row: &Value, name: &str) -> bool {
    row["truncated_fields"]
        .as_array()
        .is_some_and(|fields| fields.iter().any(|field| field == name))
}

fn text_field<'a>(row: &'a Value, name: &str, filtered: bool) -> Option<(&'a str, bool)> {
    let cut = field_was_cut(row, name);
    // A fragment can end inside a secret the pack's filter recognizes only in full.
    let text = if cut && filtered {
        CLIENT_CUT
    } else {
        row[name].as_str().or(cut.then_some(CLIENT_CUT))?
    };
    Some((text, cut))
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
