//! Read only enough of each candidate to establish its identity and first prompt.
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

use ade_platform::{is_link, open_regular_nofollow};
use serde_json::Value;
use uuid::Uuid;

use super::AccountClient;

const PREFIX: u64 = 512 * 1024;
const LIMIT: usize = 20;

pub(super) struct Home {
    pub root: PathBuf,
    pub accounts: Vec<String>,
    pub shared: bool,
}

pub(super) struct Entry {
    pub home: usize,
    pub path: PathBuf,
    pub id: String,
    pub title: String,
    pub modified: SystemTime,
    pub cwd: PathBuf,
}

fn spelling(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    if raw.as_bytes().get(1) == Some(&b':') {
        Some(raw.replace('\\', "/").to_lowercase())
    } else {
        Some(raw.to_owned())
    }
}

fn slug(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    Some(
        raw.strip_prefix(r"\\?\")
            .unwrap_or(raw)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect(),
    )
}

fn text_part(value: &Value, kind: &str) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    value.as_array()?.iter().find_map(|part| {
        (part["type"] == kind)
            .then(|| part["text"].as_str())
            .flatten()
            .map(str::to_owned)
    })
}

fn prompt(client: AccountClient, row: &Value) -> Option<String> {
    let payload = &row["payload"];
    match client {
        AccountClient::ClaudeCode
            if row["type"] == "user" && row["isMeta"] != true && row["isSidechain"] != true =>
        {
            text_part(&row["message"]["content"], "text")
        }
        AccountClient::Codex if row["type"] == "event_msg" && payload["type"] == "user_message" => {
            payload["message"].as_str().map(str::to_owned)
        }
        AccountClient::Codex
            if row["type"] == "response_item"
                && payload["type"] == "message"
                && payload["role"] == "user" =>
        {
            text_part(&payload["content"], "input_text")
                .filter(|s| !s.starts_with('#') && !s.starts_with('<'))
        }
        AccountClient::QwenCode
            if row["type"] == "user"
                && row["subtype"] != "cron"
                && matches!(row["provenance"].as_str(), None | Some("real_user")) =>
        {
            row["systemPayload"]["displayText"]
                .as_str()
                .or_else(|| row["message"]["parts"][0]["text"].as_str())
                .map(str::to_owned)
        }
        _ => None,
    }
}

fn header(
    path: &Path,
    client: AccountClient,
    paths: &HashMap<String, &PathBuf>,
) -> Option<(String, PathBuf, String)> {
    let checkout = |cwd: &str| {
        paths
            .get(&spelling(Path::new(cwd))?)
            .map(|path| path.to_path_buf())
    };
    let file = open_regular_nofollow(path).ok()?;
    let mut lines = BufReader::new(file.take(PREFIX)).split(b'\n');
    let (id, mut cwd) = if client == AccountClient::Codex {
        let meta: Value = serde_json::from_slice(&lines.next()?.ok()?).ok()?;
        if meta["type"] != "session_meta" {
            return None;
        }
        (
            meta["payload"]["id"].as_str()?.to_owned(),
            Some(checkout(meta["payload"]["cwd"].as_str()?)?),
        )
    } else {
        (path.file_stem()?.to_str()?.to_owned(), None)
    };
    if id.len() != 36 || Uuid::parse_str(&id).is_err() {
        return None;
    }
    let mut title = String::new();
    for line in lines {
        let line = line.ok()?;
        let row: Value = serde_json::from_slice(&line).ok()?;
        if client != AccountClient::Codex {
            if row["isSidechain"] == true
                || !matches!(row["type"].as_str(), Some("user" | "assistant"))
            {
                continue;
            }
            if row["sessionId"] != id {
                return None;
            }
            if cwd.is_none() {
                cwd = Some(checkout(row["cwd"].as_str()?)?);
            }
        }
        if let Some(prompt) = prompt(client, &row) {
            title = prompt
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect();
            break;
        }
    }
    Some((id, cwd?, title))
}

fn directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

fn collect(folder: &Path, depth: usize, files: &mut Vec<(SystemTime, PathBuf)>) {
    if !directory(folder) {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if is_link(&meta) {
            continue;
        }
        if meta.is_dir() && depth > 0 {
            collect(&path, depth - 1, files);
        } else if meta.is_file()
            && path.extension().is_some_and(|s| s == "jsonl")
            && let Ok(at) = meta.modified()
        {
            files.push((at, path));
        }
    }
}

pub(super) fn recent(client: AccountClient, homes: &[Home], checkouts: &[PathBuf]) -> Vec<Entry> {
    let paths: HashMap<_, _> = checkouts
        .iter()
        .filter_map(|p| spelling(p).map(|key| (key, p)))
        .collect();
    let mut candidates = Vec::new();
    for (index, home) in homes.iter().enumerate() {
        let mut files = Vec::new();
        let projects = home.root.join("projects");
        match client {
            AccountClient::ClaudeCode if directory(&projects) => {
                for folder in checkouts.iter().filter_map(|p| slug(p)) {
                    collect(&projects.join(folder), 0, &mut files);
                }
            }
            AccountClient::Codex => {
                collect(&home.root.join("sessions"), 3, &mut files);
                files.retain(|(_, p)| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("rollout-"))
                });
            }
            AccountClient::QwenCode if directory(&projects) => {
                if let Ok(dirs) = fs::read_dir(projects) {
                    for dir in dirs.flatten().filter(|d| directory(&d.path())) {
                        collect(&dir.path().join("chats"), 0, &mut files);
                    }
                }
            }
            _ => continue,
        }
        candidates.extend(files.into_iter().map(|(at, path)| (at, path, index)));
    }
    candidates.sort_unstable_by(|a, b| b.cmp(a));
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter_map(|(modified, path, home)| {
            let (id, cwd, title) = header(&path, client, &paths)?;
            if !seen.insert((home, id.clone())) {
                return None;
            }
            Some(Entry {
                home,
                path,
                id,
                title,
                modified,
                cwd,
            })
        })
        .take(LIMIT)
        .collect()
}

#[cfg(test)]
mod tests;
