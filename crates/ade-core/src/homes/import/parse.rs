//! The bounded parser of section 5. Each function takes the bytes of one allowlisted file and
//! returns only the typed fields the contract keeps. The subtrees `env`, `headers`,
//! `http_headers`, `env_http_headers`, `bearer_token_env_var`, `env_vars` and `auth` are removed
//! from the parsed document in memory before anything is read from a server; everything else, raw
//! server names, commands, arguments, URLs and hooks included, is never copied out. A failure
//! returns a code and nothing of the input: the parsers' own error values quote text, so they are
//! dropped where they arise.

use std::collections::BTreeSet;

use serde_json::Value;

use super::Code;
use crate::homes::jsonc;

/// The subtrees dropped from every server before it is looked at.
const DROPPED: [&str; 7] = [
    "env",
    "headers",
    "http_headers",
    "env_http_headers",
    "bearer_token_env_var",
    "env_vars",
    "auth",
];

const SUMMARIES: [&str; 4] = ["auto", "concise", "detailed", "none"];

/// The allowlisted transport of an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Stdio,
    Http,
    Sse,
    Unknown,
}

impl Transport {
    pub fn name(self) -> &'static str {
        match self {
            Transport::Stdio => "stdio",
            Transport::Http => "http",
            Transport::Sse => "sse",
            Transport::Unknown => "unknown",
        }
    }
}

/// One server as parsed: its name lives only until the entries are labelled. No `Debug`.
pub(super) struct Server {
    name: String,
    transport: Transport,
}

/// What the importer keeps of a server: a label the interface can show, its transport, and the
/// catalogue entry it matched. The raw server id is not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpEntry {
    /// The catalogue id of a matched server, else a generated name (`Imported server 1`).
    pub label: String,
    pub transport: Transport,
    pub catalogue_id: Option<String>,
    /// The file the entry came from: `.claude.json`, `.mcp.json` or `config.toml`.
    pub file: &'static str,
}

/// The retained settings (section 5, "What it keeps"), after the owner's approval of the servers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub show_turn_duration: Option<bool>,
    pub model_reasoning_effort: Option<String>,
    pub model_reasoning_summary: Option<String>,
    pub mcp: Vec<McpEntry>,
}

fn json_servers(document: &mut Value) -> Vec<Server> {
    let Some(Value::Object(servers)) = document.get_mut("mcpServers") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, server) in servers.iter_mut() {
        let transport = match server {
            Value::Object(map) => {
                for key in DROPPED {
                    map.remove(key);
                }
                match map.get("type").and_then(Value::as_str) {
                    Some("stdio") => Transport::Stdio,
                    Some("http") => Transport::Http,
                    Some("sse") => Transport::Sse,
                    Some(_) => Transport::Unknown,
                    None if map.contains_key("command") => Transport::Stdio,
                    None => Transport::Unknown,
                }
            }
            _ => Transport::Unknown,
        };
        out.push(Server {
            name: name.clone(),
            transport,
        });
    }
    out
}

fn json_document(bytes: &[u8]) -> Result<Value, Code> {
    match jsonc::parse(bytes) {
        Some(document @ Value::Object(_)) => Ok(document),
        _ => Err(Code::Invalid),
    }
}

/// `settings.json`: `showTurnDuration` alone.
pub(super) fn claude_settings(bytes: &[u8]) -> Result<Option<bool>, Code> {
    let document = json_document(bytes)?;
    Ok(document.get("showTurnDuration").and_then(Value::as_bool))
}

/// `.claude.json`: `showTurnDuration` and the top-level `mcpServers`. The account and UI state
/// the file also holds is not read.
pub(super) fn claude_json(bytes: &[u8]) -> Result<(Option<bool>, Vec<Server>), Code> {
    let mut document = json_document(bytes)?;
    let flag = document.get("showTurnDuration").and_then(Value::as_bool);
    let servers = json_servers(&mut document);
    drop(document);
    Ok((flag, servers))
}

/// A workspace `.mcp.json`: its `mcpServers`.
pub(super) fn mcp_json(bytes: &[u8]) -> Result<Vec<Server>, Code> {
    let mut document = json_document(bytes)?;
    let servers = json_servers(&mut document);
    drop(document);
    Ok(servers)
}

pub(super) struct CodexKept {
    pub effort: Option<String>,
    pub summary: Option<String>,
    pub servers: Vec<Server>,
}

/// `config.toml`. `efforts` returns the reasoning efforts the selected model advertises, given
/// the model the file names (the name itself is not kept).
pub(super) fn codex_config(
    bytes: &[u8],
    efforts: &dyn Fn(Option<&str>) -> Vec<String>,
) -> Result<CodexKept, Code> {
    let text = std::str::from_utf8(bytes).map_err(|_| Code::Invalid)?;
    let mut table = toml::from_str::<toml::Table>(text).map_err(|_| Code::Invalid)?;
    let model = table.get("model").and_then(toml::Value::as_str);
    let advertised = efforts(model);
    let effort = table
        .get("model_reasoning_effort")
        .and_then(toml::Value::as_str)
        .filter(|effort| advertised.iter().any(|known| known == effort))
        .map(str::to_owned);
    let summary = table
        .get("model_reasoning_summary")
        .and_then(toml::Value::as_str)
        .filter(|summary| SUMMARIES.contains(summary))
        .map(str::to_owned);
    let mut servers = Vec::new();
    if let Some(toml::Value::Table(entries)) = table.get_mut("mcp_servers") {
        for (name, server) in entries.iter_mut() {
            let transport = match server {
                toml::Value::Table(map) => {
                    for key in DROPPED {
                        map.remove(key);
                    }
                    match (map.contains_key("command"), map.contains_key("url")) {
                        (true, false) => Transport::Stdio,
                        (false, true) => Transport::Http,
                        _ => Transport::Unknown,
                    }
                }
                _ => Transport::Unknown,
            };
            servers.push(Server {
                name: name.clone(),
                transport,
            });
        }
    }
    drop(table);
    Ok(CodexKept {
        effort,
        summary,
        servers,
    })
}

/// Turns the parsed servers of the files, in the order given, into entries without raw ids: a
/// server whose name is a catalogue id carries that id, any other gets a generated name.
pub(super) fn label(
    files: Vec<(&'static str, Vec<Server>)>,
    catalogue: &BTreeSet<String>,
) -> Vec<McpEntry> {
    let mut entries: Vec<McpEntry> = Vec::new();
    let mut generated = 0;
    for (file, mut servers) in files {
        servers.sort_by(|left, right| left.name.cmp(&right.name));
        for server in servers {
            let matched = catalogue.contains(&server.name).then_some(server.name);
            let label = match &matched {
                Some(id) => {
                    let same = entries
                        .iter()
                        .filter(|entry| entry.catalogue_id.as_deref() == Some(id))
                        .count();
                    if same == 0 {
                        id.clone()
                    } else {
                        format!("{id} ({})", same + 1)
                    }
                }
                None => {
                    generated += 1;
                    format!("Imported server {generated}")
                }
            };
            entries.push(McpEntry {
                label,
                transport: server.transport,
                catalogue_id: matched,
                file,
            });
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn efforts(_model: Option<&str>) -> Vec<String> {
        ["low", "medium", "high"].map(str::to_owned).to_vec()
    }

    #[test]
    fn claude_keeps_the_flag_and_the_transport_and_nothing_else() {
        let bytes = br#"{
          "showTurnDuration": true,
          "oauthAccount": {"emailAddress": "x"},
          "mcpServers": {
            "alpha": {"type": "http", "url": "https://example.test", "headers": {"A": "canary1111"}},
            "beta": {"command": "npx", "args": ["canary2222"], "env": {"K": "canary3333"}},
            "gamma": {"type": "websocket", "auth": {"token": "canary4444"}}
          }
        }"#;
        let (flag, servers) = claude_json(bytes).unwrap();
        assert_eq!(flag, Some(true));
        let entries = label(
            vec![(".claude.json", servers)],
            &BTreeSet::from(["alpha".to_owned()]),
        );
        let shown = format!("{entries:?}");
        assert!(!shown.contains("canary") && !shown.contains("beta") && !shown.contains("gamma"));
        assert_eq!(entries[0].label, "alpha");
        assert_eq!(entries[0].transport, Transport::Http);
        assert_eq!(entries[1].label, "Imported server 1");
        assert_eq!(entries[1].transport, Transport::Stdio);
        assert_eq!(entries[2].transport, Transport::Unknown);
    }

    #[test]
    fn codex_keeps_enumerated_values_and_the_transport_class() {
        let text = r#"
model = "gpt-test"
model_reasoning_effort = "high"
model_reasoning_summary = "detailed"
[mcp_servers.a]
command = "run"
env = { KEY = "canary1111" }
[mcp_servers.b]
url = "https://example.test"
bearer_token_env_var = "canary_two"
[mcp_servers.c]
url = "https://example.test"
command = "run"
"#;
        let kept = codex_config(text.as_bytes(), &efforts).unwrap();
        assert_eq!(kept.effort.as_deref(), Some("high"));
        assert_eq!(kept.summary.as_deref(), Some("detailed"));
        let entries = label(vec![("config.toml", kept.servers)], &BTreeSet::new());
        let kinds: Vec<_> = entries.iter().map(|entry| entry.transport).collect();
        assert_eq!(
            kinds,
            [Transport::Stdio, Transport::Http, Transport::Unknown]
        );

        let other = "model_reasoning_effort = \"ultra\"\nmodel_reasoning_summary = \"x\"\n";
        let kept = codex_config(other.as_bytes(), &efforts).unwrap();
        assert_eq!((kept.effort, kept.summary), (None, None));
    }

    #[test]
    fn a_malformed_file_gives_a_code_and_no_text() {
        let canary = "canary0000";
        for bytes in [
            format!("{{\"env\": {{\"K\": \"{canary}\"\n  broken line {canary}\n}}").into_bytes(),
            format!("{canary} = \n").into_bytes(),
            vec![0xff, 0xfe, 0x00],
        ] {
            assert_eq!(claude_json(&bytes).err(), Some(Code::Invalid));
            assert_eq!(codex_config(&bytes, &efforts).err(), Some(Code::Invalid));
        }
    }

    #[test]
    fn duplicate_catalogue_matches_get_distinct_labels() {
        let servers = |name: &str| {
            vec![Server {
                name: name.to_owned(),
                transport: Transport::Stdio,
            }]
        };
        let entries = label(
            vec![(".claude.json", servers("a")), (".mcp.json", servers("a"))],
            &BTreeSet::from(["a".to_owned()]),
        );
        assert_eq!(entries[0].label, "a");
        assert_eq!(entries[1].label, "a (2)");
    }
}
