//! The tool calls of an agent, for the warnings about one that runs (tasks.md 2.4): from the
//! client's own record of the session, and for Antigravity CLI from its report before each use.
//! Of a call's input only a digest leaves this file.

use std::{io, path::PathBuf};

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::page;
use crate::{
    agents::turn_end::only_event_wait,
    supervisor::now,
    wire::{
        accounts::parse_limit_timestamp,
        agents::{AccountClient, AdapterReportSource, ReportArgs},
    },
};

pub(crate) type Digest = [u8; 32];

/// Read of a record at one look. What is left waits for the next one.
const LOOK_BYTES: u64 = 4 * 1024 * 1024;

/// The tools that run a command, by every client's name for them.
const COMMANDS: [&str; 7] = [
    "Bash",
    "PowerShell",
    "run_shell_command",
    "run_command",
    "exec_command",
    "shell",
    "shell_command",
];
/// Codex's tools that only wait: for a command, for another agent, or for a time.
const WAITS: [&str; 3] = ["wait", "wait_agent", "sleep"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// A turn began or ended.
    Turn,
    Call(Call),
    /// The call with this id has its result.
    Result(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) id: Option<String>,
    /// Of the tool and its input. `None`: the call only waits, and waiting again is no repeating.
    pub(crate) digest: Option<Digest>,
    /// It runs a command of the agent's own.
    pub(crate) command: bool,
    pub(crate) at: i64,
}

impl Call {
    fn new(id: &Value, tool: &str, mut input: Value, at: i64) -> Self {
        let command = COMMANDS.contains(&tool);
        let waits = WAITS.contains(&tool)
            || tool == "write_stdin" && input["chars"].as_str().unwrap_or("").is_empty()
            || command && line(&input).is_some_and(only_event_wait);
        if let Some(fields) = input.as_object_mut() {
            // The caption is worded anew each time, also for the same call.
            fields.remove("toolSummary");
            if command {
                fields.remove("description");
                fields.remove("justification");
            }
        }
        let digest = || Sha256::digest(format!("{tool}\n{input}").as_bytes()).into();
        Self {
            id: id.as_str().map(str::to_owned),
            digest: (!waits).then(digest),
            command: command && !waits,
            at,
        }
    }
}

/// The command line of a call, without the shell that Codex may name before it.
fn line(input: &Value) -> Option<&str> {
    let named = ["command", "cmd", "CommandLine"].map(|key| &input[key]);
    named.into_iter().find_map(|value| {
        let words = value.as_array().and_then(|words| words.last());
        words.unwrap_or(value).as_str()
    })
}

/// Where the calls of one record are read on from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) client: AccountClient,
    pub(crate) path: PathBuf,
    pub(crate) from: u64,
}

/// What the whole lines after `place` say, where the next line begins, and whether more is there.
pub(crate) fn read(place: &Place) -> io::Result<(Vec<Step>, u64, bool)> {
    let steps_of: fn(&Value, i64, &mut Vec<Step>) = match place.client {
        AccountClient::ClaudeCode => claude,
        AccountClient::Codex => codex,
        AccountClient::QwenCode => qwen,
        // Antigravity CLI reports each use, and OpenCode's calls cannot be read.
        AccountClient::Antigravity | AccountClient::OpenCode2 => {
            return Ok((Vec::new(), place.from, false));
        }
    };
    let mut steps = Vec::new();
    let (next, more) = page::lines(&place.path, place.from, LOOK_BYTES, |line| {
        if let Ok(row) = serde_json::from_slice::<Value>(line) {
            let at = row["timestamp"].as_str().and_then(parse_limit_timestamp);
            // A clock that is ahead would put the case into the future.
            let now = now();
            steps_of(&row, at.unwrap_or(now).min(now), &mut steps);
        }
    })?;
    Ok((steps, next, more))
}

fn result(id: &Value, steps: &mut Vec<Step>) {
    steps.extend(id.as_str().map(|id| Step::Result(id.into())));
}

fn claude(row: &Value, at: i64, steps: &mut Vec<Step>) {
    // A helper's own calls, what the client adds by itself, and its summary inside a turn.
    if ["isSidechain", "isMeta", "isCompactSummary"]
        .iter()
        .any(|key| row[*key] == true)
    {
        return;
    }
    let content = &row["message"]["content"];
    let blocks = content.as_array().into_iter().flatten();
    match row["type"].as_str() {
        Some("assistant") => {
            for block in blocks.filter(|block| block["type"] == "tool_use") {
                let tool = block["name"].as_str().unwrap_or("");
                let input = block["input"].clone();
                steps.push(Step::Call(Call::new(&block["id"], tool, input, at)));
            }
        }
        Some("user") => {
            let mut said = content.is_string();
            for block in blocks {
                match block["type"].as_str() {
                    Some("tool_result") => result(&block["tool_use_id"], steps),
                    Some("text") => said = true,
                    _ => {}
                }
            }
            if said {
                steps.push(Step::Turn);
            }
        }
        _ => {}
    }
}

fn codex(row: &Value, at: i64, steps: &mut Vec<Step>) {
    let payload = &row["payload"];
    let id = &payload["call_id"];
    let tool = payload["name"].as_str().unwrap_or("");
    let input = match (row["type"].as_str(), payload["type"].as_str()) {
        (Some("event_msg"), Some("task_started" | "task_complete" | "turn_aborted")) => {
            return steps.push(Step::Turn);
        }
        (Some("response_item"), Some("function_call_output" | "custom_tool_call_output")) => {
            return result(id, steps);
        }
        (Some("response_item"), Some("function_call")) => {
            let input = &payload["arguments"];
            let read = input
                .as_str()
                .and_then(|text| serde_json::from_str(text).ok());
            read.unwrap_or_else(|| input.clone())
        }
        (Some("response_item"), Some("custom_tool_call")) => payload["input"].clone(),
        (Some("response_item"), Some("local_shell_call")) => {
            let input = payload["action"].clone();
            return steps.push(Step::Call(Call::new(id, "shell", input, at)));
        }
        _ => return,
    };
    steps.push(Step::Call(Call::new(id, tool, input, at)));
}

fn qwen(row: &Value, at: i64, steps: &mut Vec<Step>) {
    let parts = row["message"]["parts"].as_array().into_iter().flatten();
    match row["type"].as_str() {
        Some("user") if matches!(row["provenance"].as_str(), None | Some("real_user")) => {
            steps.push(Step::Turn);
        }
        Some("assistant") => {
            for call in parts.map(|part| &part["functionCall"]) {
                if let Some(tool) = call["name"].as_str() {
                    let input = call["args"].clone();
                    steps.push(Step::Call(Call::new(&call["id"], tool, input, at)));
                }
            }
        }
        Some("tool_result") => {
            for part in parts {
                result(&part["functionResponse"]["id"], steps);
            }
        }
        _ => {}
    }
}

/// What a report of Antigravity CLI says about a call of the session itself, not of a helper.
pub(crate) fn reported(report: &ReportArgs, at: i64) -> Option<Step> {
    if report.source != AdapterReportSource::AntigravityHook || report.truncated {
        return None;
    }
    let field = |key: &str| report.payload.get(key).unwrap_or(&Value::Null);
    let root = field("rootConversationId");
    if !root.is_null() && root != field("conversationId") {
        return None;
    }
    let call = field("toolCall");
    match report.event.as_deref()? {
        "PreToolUse" => {
            let input = call["args"].clone();
            Some(Step::Call(Call::new(
                &call["id"],
                call["name"].as_str()?,
                input,
                at,
            )))
        }
        "PostToolUse" => Some(Step::Result(call["id"].as_str()?.into())),
        "Stop" => Some(Step::Turn),
        _ => None,
    }
}

#[cfg(test)]
#[path = "calls_tests.rs"]
mod tests;
