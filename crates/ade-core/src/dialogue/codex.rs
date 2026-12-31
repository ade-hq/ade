//! Codex's rollout: `<CODEX_HOME>/sessions/YYYY/MM/DD/rollout-*.jsonl`, one
//! `{timestamp, type, payload}` object per line (adapters.md 13.1). The file is the
//! one whose `session_meta` id is the bound thread id (5.1).

use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use ade_platform::{CanonicalPath, Paths, is_link, open_regular_canonical};
use serde_json::Value;

use super::{Items, Located, Source, at};
use crate::{
    claude::Generation,
    wire::agents::{DialogueItem, DialogueRole, DialogueUnavailable},
};

pub(super) struct Codex;

/// Folders and files the search looks at before it gives up.
const SEARCH_ENTRIES: usize = 20_000;
const META_BYTES: u64 = 64 * 1024;
/// Files whose name lacks the id that the search opens (a rollout can carry another
/// id in its name, adapters.md 5.1).
const UNNAMED_CHECKS: usize = 2_000;

/// What Codex adds to the conversation that the owner did not type.
const INJECTED: [&str; 3] = [
    "<environment_context>",
    "<user_instructions>",
    "# AGENTS.md instructions",
];

impl Source for Codex {
    fn locate(&self, generation: &Generation) -> Located {
        let Some(id) = generation.binding.session.id.as_deref() else {
            return Located::Unavailable(DialogueUnavailable::SessionPending);
        };
        match find(&generation.home.join("sessions"), id) {
            Ok(Some(path)) => Located::Found(path),
            Ok(None) => Located::Unavailable(DialogueUnavailable::FileMissing),
            Err(_) => Located::Unavailable(DialogueUnavailable::FileUnreadable),
        }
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
        let payload = &row["payload"];
        let mut items = Items::new(offset, at(&row["timestamp"]), options);
        match (row["type"].as_str(), payload["type"].as_str()) {
            (Some("response_item"), Some("message")) => message(payload, &mut items),
            (Some("response_item"), Some("function_call")) => {
                let arguments = payload["arguments"].as_str().unwrap_or("");
                let parsed = serde_json::from_str::<Value>(arguments).unwrap_or(Value::Null);
                let summary = argument(&parsed).unwrap_or_else(|| arguments.to_owned());
                items.tool_call(
                    payload["call_id"].as_str().unwrap_or(""),
                    payload["name"].as_str().unwrap_or(""),
                    &summary,
                );
            }
            (Some("response_item"), Some("custom_tool_call")) => {
                let input = options.text(payload["input"].as_str().unwrap_or(""));
                items.tool_call(
                    payload["call_id"].as_str().unwrap_or(""),
                    payload["name"].as_str().unwrap_or(""),
                    input
                        .lines()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or(""),
                );
            }
            (Some("response_item"), Some("local_shell_call")) => {
                let command = payload["action"]["command"]
                    .as_array()
                    .map(|words| join(words))
                    .unwrap_or_default();
                items.tool_call(
                    payload["call_id"]
                        .as_str()
                        .or_else(|| payload["id"].as_str())
                        .unwrap_or(""),
                    "shell",
                    &command,
                );
            }
            (Some("response_item"), Some("function_call_output" | "custom_tool_call_output")) => {
                output(payload, &mut items)
            }
            (Some("event_msg"), Some("error" | "stream_error")) => {
                items.error(&error_text(payload["message"].as_str().unwrap_or("error")));
            }
            (Some("event_msg"), Some("task_complete")) => {
                let error = &payload["error"];
                if !error.is_null() {
                    items.error(&error_text(
                        error["message"]
                            .as_str()
                            .or_else(|| error.as_str())
                            .unwrap_or("error"),
                    ));
                }
            }
            (Some("event_msg"), Some("turn_aborted")) => {
                let reason = payload["reason"].as_str().unwrap_or("aborted");
                items.error(&format!("Turn aborted: {reason}"));
            }
            _ => {}
        }
        items.finish()
    }
}

fn message(payload: &Value, items: &mut Items) {
    let role = match payload["role"].as_str() {
        Some("user") => DialogueRole::User,
        Some("assistant") => DialogueRole::Assistant,
        _ => return,
    };
    let Some(blocks) = payload["content"].as_array() else {
        return;
    };
    let text = blocks
        .iter()
        .filter(|block| matches!(block["type"].as_str(), Some("input_text" | "output_text")))
        .filter_map(|block| block["text"].as_str())
        .filter(|text| {
            role == DialogueRole::Assistant
                || !INJECTED
                    .iter()
                    .any(|prefix| text.trim_start().starts_with(prefix))
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    items.message(role, &text);
}

/// A tool's output: text, text blocks, or the JSON envelope `{output, metadata}`.
fn output(payload: &Value, items: &mut Items) {
    let call = payload["call_id"].as_str().unwrap_or("");
    let output = &payload["output"];
    let raw = match output {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => output["content"].as_str().unwrap_or("").to_owned(),
        _ => String::new(),
    };
    let mut failed = output["success"] == false;
    let mut text = raw;
    if let Ok(envelope) = serde_json::from_str::<Value>(&text)
        && envelope.is_object()
        && let Some(inner) = envelope["output"].as_str()
    {
        failed |= envelope["metadata"]["exit_code"]
            .as_i64()
            .is_some_and(|code| code != 0);
        text = inner.to_owned();
    }
    // Codex 0.177 writes a command's result as text: a header with the exit code
    // (`Process exited with code N`), then `Output:` and the output.
    if let Some((code, body)) = exec_result(&text) {
        failed |= code != 0;
        text = body;
    }
    items.tool_result(call, &text, failed);
}

/// The exit code and the output of a command result in Codex's text form.
fn exec_result(text: &str) -> Option<(i64, String)> {
    let (header, body) = text.split_once("Output:\n")?;
    let code = header
        .lines()
        .find_map(|line| line.strip_prefix("Process exited with code "))?
        .trim()
        .parse()
        .ok()?;
    Some((code, body.trim_end().to_owned()))
}

/// An error's message: a provider's JSON body (`{"error":{"message"}}`) gives its
/// message, any other text stands as it is.
fn error_text(message: &str) -> String {
    serde_json::from_str::<Value>(message)
        .ok()
        .and_then(|body| body["error"]["message"].as_str().map(str::to_owned))
        .unwrap_or_else(|| message.to_owned())
}

/// The main argument of a function call's JSON arguments.
fn argument(arguments: &Value) -> Option<String> {
    const KEYS: [&str; 5] = ["cmd", "command", "path", "file_path", "query"];
    let object = arguments.as_object()?;
    for key in KEYS {
        match object.get(key) {
            Some(Value::String(text)) => return Some(text.clone()),
            Some(Value::Array(words)) => return Some(join(words)),
            _ => {}
        }
    }
    object.values().find_map(Value::as_str).map(str::to_owned)
}

fn join(words: &[Value]) -> String {
    words
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The rollout whose `session_meta` id is `id`, found by the id in the file name
/// first and by each file's first line after that. A compressed rollout is not read
/// (adapters.md 5.1).
pub(crate) fn find(sessions: &Path, id: &str) -> std::io::Result<Option<PathBuf>> {
    match find_with_meta(sessions, id, None, session_meta)? {
        MetaSearch::Found(path, _) => Ok(Some(path)),
        MetaSearch::Missing | MetaSearch::Incomplete => Ok(None),
    }
}

/// Read the header of the matching rollout for billing. Keep a failed read of a
/// file named for the thread distinct from the absence of its rollout.
pub(crate) fn find_session_meta(
    sessions: &Path,
    id: &str,
    confined: Option<&dyn Paths>,
) -> std::io::Result<Option<Value>> {
    let mut unreadable = false;
    let read = |path: &Path| {
        let result = (|| match confined {
            Some(paths) => {
                let canonical = paths.canonicalize(path).map_err(io::Error::other)?;
                if !matches_confined_path(&canonical, path) {
                    return Err(io::Error::other("The Codex rollout changed location"));
                }
                read_session_meta(open_regular_canonical(&canonical)?)
            }
            None => read_session_meta(File::open(path)?),
        })();
        match result {
            Ok(meta) => {
                unreadable |= meta.is_none() && rollout_named_for(path, id);
                meta
            }
            Err(_) => {
                unreadable |= rollout_named_for(path, id);
                None
            }
        }
    };
    match find_with_meta(sessions, id, confined, read)? {
        MetaSearch::Found(_, meta) => Ok(Some(meta)),
        MetaSearch::Missing if !unreadable => Ok(None),
        MetaSearch::Missing | MetaSearch::Incomplete => {
            Err(std::io::Error::other("Could not verify the Codex rollout"))
        }
    }
}

fn rollout_named_for(path: &Path, id: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains(id))
}

enum MetaSearch {
    Found(PathBuf, Value),
    Missing,
    Incomplete,
}

fn matches_confined_path(canonical: &CanonicalPath, expected: &Path) -> bool {
    // The expected location must keep its directory names. Resolving links again
    // on that side would accept a directory that now redirects outside the tree.
    let expected = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        let Some(path) = expected
            .to_str()
            .and_then(|path| ade_platform::portable::paths::strip_final_path(path).ok())
        else {
            return false;
        };
        Path::new(path)
    } else {
        expected
    };
    canonical.as_path() == expected
}

fn find_with_meta(
    sessions: &Path,
    id: &str,
    confined: Option<&dyn Paths>,
    mut read: impl FnMut(&Path) -> Option<Value>,
) -> std::io::Result<MetaSearch> {
    let mut files = Vec::new();
    let mut budget = SEARCH_ENTRIES;
    collect(sessions, 0, confined, &mut budget, &mut files)?;
    files.sort_by_key(|path| !rollout_named_for(path, id));
    let mut unnamed = 0;
    for path in files {
        if !rollout_named_for(&path, id) {
            unnamed += 1;
            if unnamed > UNNAMED_CHECKS {
                break;
            }
        }
        if let Some(meta) = read(&path).filter(|meta| meta["id"] == id) {
            return Ok(MetaSearch::Found(path, meta));
        }
    }
    if budget == 0 {
        Ok(MetaSearch::Incomplete)
    } else {
        Ok(MetaSearch::Missing)
    }
}

fn collect(
    folder: &Path,
    depth: u32,
    confined: Option<&dyn Paths>,
    budget: &mut usize,
    files: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    if let Some(paths) = confined
        && !(fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir() && !is_link(&meta))
            && paths
                .canonicalize(folder)
                .is_ok_and(|path| matches_confined_path(&path, folder)))
    {
        return Ok(());
    }
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        if *budget == 0 {
            return Ok(());
        }
        *budget -= 1;
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() && depth < 4 {
            collect(&path, depth + 1, confined, budget, files)?;
        } else if kind.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
        {
            files.push(path);
        }
    }
    Ok(())
}

pub(crate) fn session_meta(path: &Path) -> Option<Value> {
    read_session_meta(File::open(path).ok()?).ok().flatten()
}

fn read_session_meta(file: File) -> io::Result<Option<Value>> {
    let mut line = String::new();
    BufReader::new(file.take(META_BYTES)).read_line(&mut line)?;
    let Ok(mut row) = serde_json::from_str::<Value>(&line) else {
        return Ok(None);
    };
    Ok((row["type"] == "session_meta").then(|| row["payload"].take()))
}
