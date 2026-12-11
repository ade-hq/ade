//! The catalogue's MCP servers as ADE's record holds them (homes.md 1.6, 2.5; card S11-j).
//!
//! Three files of the source repository's working tree make the record of one revision:
//!
//! - `catalogue/mcp.jsonc`: the servers set to «По проектам», outside every Rulesync input root,
//!   so Rulesync never generates them;
//! - `.rulesync/mcp.jsonc`, shared `mcpServers` map: the servers set to «Везде», which reach the
//!   homes ADE writes through Rulesync;
//! - `catalogue/record.json`: what ADE keeps beyond a server's definition (`oauth`).
//!
//! A server's definition is Rulesync's shape: `command`, `args`, `env` for a local one, `url` and
//! `headers` for a remote one, and `disabled: true` for a server the catalogue has switched off.
//! Every `env` and `headers` value is a reference by name, `${NAME}`, never a secret (section 5).
//!
//! This is the real catalogue record the S11-b fixture interface (`CatalogueRecord`, with
//! `CatalogueServer`: name, place, transport, `oauth`, variable names) stands for. The fields and
//! their meaning are the same, so [`McpServer::variables`] and [`McpServer::oauth`] are what that
//! interface reads.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use ade_memory::entry::SERVER_NAME as MEMORY_NAME;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    ProjectionError, jsonc, secrets,
    source::{CATALOGUE_MCP, CATALOGUE_RECORD, RefusedItem, RefusedWhy, SourceRepo, TEXT_LIMIT},
};

/// The shared server map of the owner-facing source tree.
pub const SHARED_MCP: &str = ".rulesync/mcp.jsonc";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// «По проектам»: attached per launch, with a project switch.
    PerProject,
    /// «Везде»: every project, no project switch.
    Everywhere,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Stdio { command: String, args: Vec<String> },
    Url { url: String },
}

/// One catalogue server: names and references only, never a secret value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    pub name: String,
    pub place: Place,
    pub transport: Transport,
    /// Variable name to its reference (`${NAME}` or `Bearer ${NAME}`).
    pub env: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    /// The server needs the client's own sign-in (a remote one).
    pub oauth: bool,
    /// The catalogue's on or off. For «По проектам» it is the default of every project.
    pub on: bool,
}

/// Why a server of the record is not usable. Never carries a value from the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub server: String,
    pub what: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpCatalogue {
    /// By name.
    pub servers: Vec<McpServer>,
    /// Servers left out, with the reason. One bad server does not take the others with it.
    pub problems: Vec<Problem>,
}

/// What Codex gets for a server at its current place (2.5 "Codex").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexReach {
    /// Through `ade-mcp`, switched per project.
    Relay,
    /// A plain URL entry in the Codex homes ADE writes («Везде», OAuth).
    PlainUrl,
    /// A «Везде» server without OAuth: Rulesync generates it.
    Generated,
    /// An OAuth server «По проектам»: no Codex session gets it.
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexLimit {
    /// A remote server that needs Codex's own sign-in cannot pass the relay.
    OAuthNeedsEverywhere,
}

impl CodexLimit {
    /// The reason the catalogue shows beside the server.
    pub fn reason(self) -> &'static str {
        match self {
            CodexLimit::OAuthNeedsEverywhere => {
                "needs Codex's own sign-in (OAuth), which cannot pass the per-project relay: Codex gets it only as «Везде»"
            }
        }
    }
}

/// What the catalogue screen needs about one server beyond its definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueEntry {
    pub name: String,
    pub place: Place,
    pub on: bool,
    pub codex: CodexReach,
    pub codex_limit: Option<CodexLimit>,
    /// The places Codex can be served from, for the place selector.
    pub codex_places: Vec<Place>,
}

impl McpServer {
    /// The variable names the definition references, sorted and unique.
    pub fn variables(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        let mut texts: Vec<&str> = self
            .env
            .values()
            .chain(self.headers.values())
            .map(String::as_str)
            .collect();
        match &self.transport {
            Transport::Stdio { command, args } => {
                texts.push(command);
                texts.extend(args.iter().map(String::as_str));
            }
            Transport::Url { url } => texts.push(url),
        }
        for text in texts {
            references(text, |name| {
                names.insert(name.to_owned());
            });
        }
        names.into_iter().collect()
    }

    pub fn codex_reach(&self) -> CodexReach {
        match (self.place, self.oauth) {
            (Place::PerProject, false) => CodexReach::Relay,
            (Place::PerProject, true) => CodexReach::Nothing,
            (Place::Everywhere, true) => CodexReach::PlainUrl,
            (Place::Everywhere, false) => CodexReach::Generated,
        }
    }

    /// The canonical form the launch set's hash covers.
    pub fn canonical(&self) -> Value {
        let transport = match &self.transport {
            Transport::Stdio { command, args } => {
                serde_json::json!({"command": command, "args": args})
            }
            Transport::Url { url } => serde_json::json!({"url": url}),
        };
        serde_json::json!({
            "name": self.name,
            "transport": transport,
            "env": self.env,
            "headers": self.headers,
            "oauth": self.oauth,
        })
    }
}

impl McpCatalogue {
    pub fn get(&self, name: &str) -> Option<&McpServer> {
        self.servers.iter().find(|server| server.name == name)
    }

    /// The catalogue at one committed revision of the source repository (`revision` is a full
    /// commit id, `SourceRepo::head()` for a new launch). The files are read from the object
    /// database, never from the working tree. This is the reader the ADE-108 `CatalogueRecord`
    /// adapter calls with the revision it projects.
    pub fn at_revision(source: &SourceRepo<'_>, revision: &str) -> Result<Self, ProjectionError> {
        Ok(Snapshot::of(source, revision)?.catalogue())
    }

    pub fn parse(
        per_project: Option<&[u8]>,
        everywhere: Option<&[u8]>,
        record: Option<&[u8]>,
    ) -> Self {
        let mut catalogue = McpCatalogue::default();
        let oauth = match record {
            None => BTreeSet::new(),
            Some(bytes) => match oauth_names(bytes) {
                Some(names) => names,
                None => {
                    catalogue.problems.push(Problem {
                        server: CATALOGUE_RECORD.to_owned(),
                        what: "the record file does not parse",
                    });
                    BTreeSet::new()
                }
            },
        };
        for (bytes, place, file) in [
            (per_project, Place::PerProject, CATALOGUE_MCP),
            (everywhere, Place::Everywhere, SHARED_MCP),
        ] {
            let Some(bytes) = bytes else { continue };
            let Some(Value::Object(document)) = jsonc::parse(bytes) else {
                catalogue.problems.push(Problem {
                    server: file.to_owned(),
                    what: "the file does not parse",
                });
                continue;
            };
            let Some(servers) = document.get("mcpServers").and_then(Value::as_object) else {
                continue;
            };
            for (name, definition) in servers {
                match server_from(name, definition, place, oauth.contains(name)) {
                    Ok(server) => catalogue.servers.push(server),
                    Err(what) => catalogue.problems.push(Problem {
                        server: name.clone(),
                        what,
                    }),
                }
            }
        }
        // A name in both places is ambiguous: neither is used.
        let mut seen = BTreeSet::new();
        let duplicated: BTreeSet<String> = catalogue
            .servers
            .iter()
            .filter(|server| !seen.insert(server.name.clone()))
            .map(|server| server.name.clone())
            .collect();
        for name in &duplicated {
            catalogue.servers.retain(|server| &server.name != name);
            catalogue.problems.push(Problem {
                server: name.clone(),
                what: "the name is in both places",
            });
        }
        catalogue
            .servers
            .sort_by(|left, right| left.name.cmp(&right.name));
        catalogue
    }

    /// The catalogue screen's rows (2.5): each server with what Codex can have of it and why not.
    pub fn entries(&self) -> Vec<CatalogueEntry> {
        self.servers
            .iter()
            .map(|server| CatalogueEntry {
                name: server.name.clone(),
                place: server.place,
                on: server.on,
                codex: server.codex_reach(),
                codex_limit: server.oauth.then_some(CodexLimit::OAuthNeedsEverywhere),
                codex_places: if server.oauth {
                    vec![Place::Everywhere]
                } else {
                    vec![Place::PerProject, Place::Everywhere]
                },
            })
            .collect()
    }
}

/// The reference syntax of section 5: `${NAME}`. Calls `found` for each name in a text.
pub fn references(text: &str, mut found: impl FnMut(&str)) {
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else { break };
        let name = &after[..end];
        if is_variable_name(name) {
            found(name);
        }
        rest = &after[end + 1..];
    }
}

pub fn is_variable_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|next| next.is_ascii_alphanumeric() || next == '_')
}

/// A server name a client can carry as a key and ADE can put on a command line. `ade-memory` is
/// ADE's own entry.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != MEMORY_NAME
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The validated catalogue of one revision, as it is kept for the `ade-mcp` wrapper: the servers
/// that passed the reference guard, with their definitions and references by name. The raw files
/// are never kept, so a server whose file held a literal credential leaves no copy of it here.
/// Written once per revision under `<data>/mcp-revisions/<revision>.json` and never changed, so a
/// process that is handed the revision (the wrapper of a Codex entry) reads the same catalogue the
/// core launched with, without Git.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub revision: String,
    pub servers: Vec<McpServer>,
}

impl Snapshot {
    /// The snapshot of the three files of a revision (`catalogue/mcp.jsonc`, the shared map of
    /// `.rulesync/mcp.jsonc`, `catalogue/record.json`), parsed and guarded.
    pub fn from_files(
        revision: &str,
        per_project: Option<&str>,
        everywhere: Option<&str>,
        record: Option<&str>,
    ) -> Self {
        let catalogue = McpCatalogue::parse(
            per_project.map(str::as_bytes),
            everywhere.map(str::as_bytes),
            record.map(str::as_bytes),
        );
        Snapshot {
            revision: revision.to_owned(),
            servers: catalogue.servers,
        }
    }

    pub fn of(source: &SourceRepo<'_>, revision: &str) -> Result<Self, ProjectionError> {
        let text = |rel: &str| -> Result<Option<String>, ProjectionError> {
            Ok(source
                .read_at(revision, rel)?
                .and_then(|bytes| String::from_utf8(bytes).ok()))
        };
        Ok(Self::from_files(
            revision,
            text(CATALOGUE_MCP)?.as_deref(),
            text(SHARED_MCP)?.as_deref(),
            text(CATALOGUE_RECORD)?.as_deref(),
        ))
    }

    pub fn catalogue(&self) -> McpCatalogue {
        McpCatalogue {
            servers: self.servers.clone(),
            problems: Vec::new(),
        }
    }

    pub fn path(data_dir: &Path, revision: &str) -> Option<PathBuf> {
        super::source::is_revision(revision).then(|| {
            data_dir
                .join("mcp-revisions")
                .join(format!("{revision}.json"))
        })
    }

    /// Keep the snapshot of its revision: one write, and an existing file is left as it is.
    pub fn keep(&self, data_dir: &Path) -> io::Result<()> {
        let path = Self::path(data_dir, &self.revision)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "revision"))?;
        if path.exists() {
            return Ok(());
        }
        fs::create_dir_all(path.parent().unwrap_or(data_dir))?;
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        ade_memory::bundled::write_atomic(&path, &bytes)
    }

    /// The snapshot of a revision, when it was kept and is the one it says.
    pub fn load(data_dir: &Path, revision: &str) -> Option<Self> {
        let mut bytes = Vec::new();
        fs::File::open(Self::path(data_dir, revision)?)
            .ok()?
            .take(3 * TEXT_LIMIT as u64 + 4096)
            .read_to_end(&mut bytes)
            .ok()?;
        let snapshot: Snapshot = serde_json::from_slice(&bytes).ok()?;
        (snapshot.revision == revision).then_some(snapshot)
    }
}

fn string_map(value: Option<&Value>) -> Result<BTreeMap<String, String>, &'static str> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let Some(map) = value.as_object() else {
        return Err("env and headers are maps");
    };
    map.iter()
        .map(|(key, value)| {
            value
                .as_str()
                .map(|text| (key.clone(), text.to_owned()))
                .ok_or("env and headers hold text")
        })
        .collect()
}

fn server_from(
    name: &str,
    definition: &Value,
    place: Place,
    oauth: bool,
) -> Result<McpServer, &'static str> {
    if !valid_name(name) {
        return Err("the name is not usable");
    }
    let Some(map) = definition.as_object() else {
        return Err("the definition is not an object");
    };
    // Every record a launch reads passes the reference guard of section 5, not only a revision
    // being made: a literal credential is never carried into a file or an argument.
    if secrets::literal_field(map).is_some() {
        return Err("a field holds a literal credential, not a reference");
    }
    let text = |key: &str| map.get(key).and_then(Value::as_str);
    let transport = match (text("command"), text("url")) {
        (Some(command), None) if !command.is_empty() => Transport::Stdio {
            command: command.to_owned(),
            args: match map.get("args") {
                None => Vec::new(),
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|item| item.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("args hold text")?,
                Some(_) => return Err("args is a list"),
            },
        },
        (None, Some(url)) if url.starts_with("http://") || url.starts_with("https://") => {
            Transport::Url {
                url: url.to_owned(),
            }
        }
        _ => return Err("one of command and an http url"),
    };
    if oauth && matches!(transport, Transport::Stdio { .. }) {
        return Err("OAuth belongs to a remote server");
    }
    let headers = string_map(map.get("headers"))?;
    if !headers.is_empty() && matches!(transport, Transport::Stdio { .. }) {
        return Err("headers belong to a remote server");
    }
    Ok(McpServer {
        name: name.to_owned(),
        place,
        transport,
        env: string_map(map.get("env"))?,
        headers,
        oauth,
        on: map.get("disabled").and_then(Value::as_bool) != Some(true),
    })
}

/// The names the record file marks as needing the client's own sign-in.
fn oauth_names(bytes: &[u8]) -> Option<BTreeSet<String>> {
    let document: Value = serde_json::from_slice(bytes).ok()?;
    let servers = document.get("servers")?.as_object()?;
    Some(
        servers
            .iter()
            .filter(|(_, entry)| entry.get("oauth").and_then(Value::as_bool) == Some(true))
            .map(|(name, _)| name.clone())
            .collect(),
    )
}

/// The check `Source::revise` runs for `catalogue/record.json`: JSON of `{"servers": {name:
/// {"oauth": bool}}}` with nothing else in an entry.
pub fn check_record(item: &str, bytes: &[u8]) -> Vec<RefusedItem> {
    let refuse = |why| {
        vec![RefusedItem {
            item: item.to_owned(),
            why,
        }]
    };
    if bytes.len() > TEXT_LIMIT {
        return refuse(RefusedWhy::TooLarge);
    }
    let Ok(Value::Object(document)) = serde_json::from_slice::<Value>(bytes) else {
        return refuse(RefusedWhy::Invalid);
    };
    let shaped = document.keys().all(|key| key == "servers")
        && document
            .get("servers")
            .and_then(Value::as_object)
            .is_some_and(|servers| {
                servers.iter().all(|(name, entry)| {
                    valid_name(name)
                        && entry.as_object().is_some_and(|entry: &Map<String, Value>| {
                            entry
                                .iter()
                                .all(|(key, value)| key == "oauth" && value.is_boolean())
                        })
                })
            });
    if shaped {
        Vec::new()
    } else {
        refuse(RefusedWhy::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PER_PROJECT: &str = r#"{
      // «По проектам»
      "mcpServers": {
        "docs": {"command": "docs-mcp", "args": ["--stdio", "${DOCS_ROOT}"], "env": {"DOCS_TOKEN": "${DOCS_TOKEN}"}},
        "search": {"url": "https://mcp.example.com/mcp", "headers": {"Authorization": "Bearer ${SEARCH_TOKEN}"}, "disabled": true},
        "remote": {"url": "https://oauth.example.com/mcp"},
        "ade-memory": {"command": "x"},
        "bad name": {"command": "x"},
      }
    }"#;
    const EVERYWHERE: &str = r#"{"mcpServers": {"wiki": {"command": "wiki-mcp"}}}"#;
    const RECORD: &str = r#"{"servers": {"remote": {"oauth": true}}}"#;

    fn catalogue() -> McpCatalogue {
        McpCatalogue::parse(
            Some(PER_PROJECT.as_bytes()),
            Some(EVERYWHERE.as_bytes()),
            Some(RECORD.as_bytes()),
        )
    }

    #[test]
    fn the_record_holds_both_places_with_each_servers_variables_and_default() {
        let catalogue = catalogue();
        let names: Vec<&str> = catalogue.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["docs", "remote", "search", "wiki"]);
        let docs = catalogue.get("docs").unwrap();
        assert_eq!(docs.place, Place::PerProject);
        assert!(docs.on);
        assert_eq!(docs.variables(), ["DOCS_ROOT", "DOCS_TOKEN"]);
        let search = catalogue.get("search").unwrap();
        assert!(!search.on);
        assert_eq!(search.variables(), ["SEARCH_TOKEN"]);
        assert_eq!(catalogue.get("wiki").unwrap().place, Place::Everywhere);
    }

    #[test]
    fn a_server_with_an_unusable_name_is_left_out_with_its_reason_and_the_rest_stay() {
        let catalogue = catalogue();
        let mut problems: Vec<&str> = catalogue
            .problems
            .iter()
            .map(|p| p.server.as_str())
            .collect();
        problems.sort();
        assert_eq!(problems, ["ade-memory", "bad name"]);
    }

    #[test]
    fn a_name_in_both_places_is_used_in_neither() {
        let both = McpCatalogue::parse(
            Some(br#"{"mcpServers": {"x": {"command": "a"}}}"#),
            Some(br#"{"mcpServers": {"x": {"command": "b"}, "y": {"command": "c"}}}"#),
            None,
        );
        assert_eq!(both.servers.len(), 1);
        assert_eq!(both.servers[0].name, "y");
        assert_eq!(both.problems.len(), 1);
    }

    #[test]
    fn an_oauth_server_shows_the_codex_limit_and_is_offered_to_codex_only_everywhere() {
        let catalogue = catalogue();
        let entries = catalogue.entries();
        let remote = entries.iter().find(|e| e.name == "remote").unwrap();
        assert_eq!(remote.codex, CodexReach::Nothing);
        assert_eq!(remote.codex_limit, Some(CodexLimit::OAuthNeedsEverywhere));
        assert_eq!(remote.codex_places, [Place::Everywhere]);
        assert!(
            CodexLimit::OAuthNeedsEverywhere
                .reason()
                .contains("«Везде»")
        );
        let docs = entries.iter().find(|e| e.name == "docs").unwrap();
        assert_eq!(docs.codex, CodexReach::Relay);
        assert_eq!(docs.codex_limit, None);
        assert_eq!(docs.codex_places, [Place::PerProject, Place::Everywhere]);
        // The same server set to «Везде» is a plain URL entry for Codex.
        let moved = McpCatalogue::parse(
            None,
            Some(br#"{"mcpServers": {"remote": {"url": "https://oauth.example.com/mcp"}}}"#),
            Some(RECORD.as_bytes()),
        );
        assert_eq!(moved.entries()[0].codex, CodexReach::PlainUrl);
    }

    #[test]
    fn oauth_on_a_local_server_and_headers_on_a_local_server_are_refused() {
        let catalogue = McpCatalogue::parse(
            Some(br#"{"mcpServers": {"a": {"command": "a"}, "b": {"command": "b", "headers": {"X": "${X}"}}}}"#),
            None,
            Some(br#"{"servers": {"a": {"oauth": true}}}"#),
        );
        assert!(catalogue.servers.is_empty());
        assert_eq!(catalogue.problems.len(), 2);
    }

    #[test]
    fn a_literal_credential_in_a_record_a_launch_reads_is_refused_by_name_and_never_carried() {
        let catalogue = McpCatalogue::parse(
            Some(
                br#"{"mcpServers": {
                  "env": {"command": "a", "env": {"TOKEN": "fake-literal-value"}},
                  "header": {"url": "https://x.example.com/mcp", "headers": {"Authorization": "Bearer fake-literal-value"}},
                  "query": {"url": "https://x.example.com/mcp?api_key=fake-literal-value"},
                  "clean": {"command": "c", "env": {"TOKEN": "${TOKEN}"}}
                }}"#,
            ),
            None,
            None,
        );
        let names: Vec<&str> = catalogue.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["clean"]);
        let mut refused: Vec<&str> = catalogue
            .problems
            .iter()
            .map(|p| p.server.as_str())
            .collect();
        refused.sort();
        assert_eq!(refused, ["env", "header", "query"]);
        assert!(!format!("{catalogue:?}").contains("fake-literal-value"));
    }

    #[test]
    fn the_record_file_is_checked_when_a_revision_is_made() {
        assert!(check_record("catalogue/record.json", RECORD.as_bytes()).is_empty());
        for bad in [
            "[]",
            r#"{"servers": {"a": {"oauth": "yes"}}}"#,
            r#"{"servers": {"a": {"token": true}}}"#,
            r#"{"servers": {"ade-memory": {"oauth": true}}}"#,
            r#"{"other": 1}"#,
        ] {
            assert_eq!(
                check_record("catalogue/record.json", bad.as_bytes()).len(),
                1,
                "{bad}"
            );
        }
    }

    #[test]
    fn references_are_found_by_name_and_a_half_open_one_is_not() {
        let mut names = Vec::new();
        references("Bearer ${A_1} and ${B} but ${C and ${1x}", |name| {
            names.push(name.to_owned())
        });
        assert_eq!(names, ["A_1", "B"]);
    }
}
