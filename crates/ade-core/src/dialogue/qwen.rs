//! Qwen Code's chat recording, under `<runtime>/projects/<project>/chats/`.

use serde_json::Value;

use super::{Items, Located, ReadOptions, Source, at, locate_transcript};
use crate::{
    claude::Generation,
    wire::agents::{DialogueItem, DialogueRole},
};

pub(super) struct Qwen;

impl Source for Qwen {
    fn locate(&self, generation: &Generation) -> Located {
        locate_transcript(generation)
    }

    fn decode_with(&self, line: &[u8], offset: u64, options: ReadOptions) -> Vec<DialogueItem> {
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return Vec::new();
        };
        let mut items = Items::new(offset, at(&row["timestamp"]), options);
        let parts = row["message"]["parts"].as_array();
        let parts = parts.into_iter().flatten();
        match row["type"].as_str() {
            Some("user")
                if matches!(row["provenance"].as_str(), None | Some("real_user"))
                    && row["subtype"] != "cron" =>
            {
                if let Some(text) = row["systemPayload"]["displayText"].as_str() {
                    items.message(DialogueRole::User, text);
                } else {
                    let text = parts
                        .filter_map(visible_text)
                        .collect::<Vec<_>>()
                        .join("\n");
                    items.message(DialogueRole::User, &text);
                }
            }
            Some("assistant") => {
                for part in parts {
                    if let Some(text) = visible_text(part) {
                        items.message(DialogueRole::Assistant, text);
                    }
                    let call = &part["functionCall"];
                    if let Some(name) = call["name"].as_str() {
                        items.tool_call(
                            call["id"].as_str().unwrap_or(""),
                            name,
                            summary(&call["args"]),
                        );
                    }
                }
            }
            Some("tool_result") => {
                for part in parts.filter(|part| part["functionResponse"].is_object()) {
                    tool_result(
                        &part["functionResponse"],
                        &row["toolCallResult"],
                        &mut items,
                    );
                }
            }
            Some("system") if row["subtype"] == "ui_telemetry" => {
                let event = &row["systemPayload"]["uiEvent"];
                if event["event.name"] == "qwen-code.api_error" {
                    items.error(event["error_message"].as_str().unwrap_or("API error"));
                }
            }
            _ => {}
        }
        items.finish()
    }
}

fn visible_text(part: &Value) -> Option<&str> {
    if part["thought"] == true {
        return None;
    }
    part["text"].as_str()
}

fn summary(args: &Value) -> &str {
    [
        "command",
        "file_path",
        "path",
        "pattern",
        "query",
        "url",
        "description",
    ]
    .iter()
    .find_map(|key| args[*key].as_str())
    .or_else(|| args.as_object()?.values().find_map(Value::as_str))
    .unwrap_or("")
}

fn tool_result(function: &Value, metadata: &Value, items: &mut Items) {
    let call_id = function["id"]
        .as_str()
        .or_else(|| metadata["callId"].as_str())
        .unwrap_or("");
    let response = &function["response"];
    let failed = matches!(metadata["status"].as_str(), Some("error" | "cancelled"))
        || matches!(
            metadata["executionStatus"].as_str(),
            Some("error" | "cancelled")
        )
        || !response["error"].is_null();
    let fallback;
    let text = match response["error"]
        .as_str()
        .or_else(|| response["output"].as_str())
        .or_else(|| response.as_str())
    {
        Some(text) => text,
        None if response.is_null() => "",
        None => {
            fallback = response.to_string();
            &fallback
        }
    };
    items.tool_result(call_id, text, failed);
}
