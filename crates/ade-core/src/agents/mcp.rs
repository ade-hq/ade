//! Catalogue MCP servers in a launch (homes.md 2.5; card S11-j).
//!
//! The catalogue record (`homes::mcp_record`) says which servers there are; the project's switches
//! say which are on for it. At each launch the core builds the launch set, passes it as the table of
//! 2.5 says, and records the set's hash with the generation (`launch_set_hash`, which S11-k compares):
//!
//! - Claude Code: entries of the one per-launch file `claude-mcp.json` that memory already uses,
//!   passed with `--mcp-config`;
//! - Qwen Code: `mcpServers.<name>` of the per-launch defaults file;
//! - Codex: the variable `ADE_MCP_ON` with the names of the servers on, plus the variables those
//!   servers reference; the home's `mcp_servers.<name>` keys (S11-b) run `ade-mcp`, which reads it;
//! - Antigravity CLI: after S11-c.
//!
//! No secret value is written into a file. An entry references a variable by name (`${NAME}`), and
//! the launch environment carries the value.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

use ade_memory::{
    bundled::write_atomic,
    entry::suppressed_by,
    project::{Switch, effective, launch_for_project},
};
use ade_platform::{Interaction, SecretKey, SecretStore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    claude::LaunchPlan,
    memory::{HomeFacts, owner_names, qwen_owner_defaults},
};
use crate::{
    homes::{
        hashing::value_hash,
        mcp_record::{CodexReach, McpCatalogue, McpServer, Place, Transport},
    },
    wire::agents::AccountClient,
};

/// The launch variable that names the servers on for the role's project (read by `ade-mcp`).
pub const ON_VARIABLE: &str = "ADE_MCP_ON";
/// The key of the launch set's hash in the generation's recorded launch.
pub const HASH_KEY: &str = "launch_set_hash";

/// A project id: a single safe path segment.
fn valid_segment(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn switches_file(data_dir: &Path, project_id: &str) -> Option<PathBuf> {
    valid_segment(project_id).then(|| data_dir.join("mcp").join(project_id).join("switches.json"))
}

#[derive(Default, Serialize, Deserialize)]
struct SwitchFile {
    #[serde(default)]
    servers: BTreeMap<String, Switch>,
}

/// The project's «Как в каталоге / Вкл / Выкл» of each catalogue server, kept in
/// `<data>/mcp/<project id>/switches.json`. A server with no entry is «Как в каталоге».
pub fn load_switches(data_dir: &Path, project_id: &str) -> BTreeMap<String, Switch> {
    let Some(path) = switches_file(data_dir, project_id) else {
        return BTreeMap::new();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return BTreeMap::new();
    };
    if bytes.len() > 1 << 20 {
        return BTreeMap::new();
    }
    serde_json::from_slice::<SwitchFile>(&bytes)
        .map(|file| file.servers)
        .unwrap_or_default()
}

/// Keep one server's switch for a project. The settings screen (S11-f) calls it.
pub fn save_switch(
    data_dir: &Path,
    project_id: &str,
    server: &str,
    switch: Switch,
) -> io::Result<()> {
    let path = switches_file(data_dir, project_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid project id"))?;
    if !crate::homes::mcp_record::valid_name(server) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid server name",
        ));
    }
    let mut servers = load_switches(data_dir, project_id);
    if switch == Switch::AsCatalogue {
        servers.remove(server);
    } else {
        servers.insert(server.to_owned(), switch);
    }
    std::fs::create_dir_all(path.parent().unwrap_or(data_dir))?;
    let bytes = serde_json::to_vec_pretty(&SwitchFile { servers }).map_err(io::Error::other)?;
    write_atomic(&path, &bytes)
}

/// Whether ADE writes the launch's home. A «Везде» server reaches such a home through its
/// generated files, so it is in no per-launch file there; in any other home it is in every launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeKind {
    WrittenByAde,
    Kept,
}

impl HomeKind {
    /// A created home lies under `<data>/accounts/`; a home of the owner's is kept.
    pub fn of(data_dir: &Path, account_home: Option<&Path>) -> Self {
        match account_home {
            Some(home) if home.starts_with(data_dir.join("accounts")) => HomeKind::WrittenByAde,
            _ => HomeKind::Kept,
        }
    }
}

/// The servers a launch carries, and the hash of the set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSet {
    pub servers: Vec<McpServer>,
    pub hash: String,
}

impl LaunchSet {
    pub fn names(&self) -> Vec<&str> {
        self.servers
            .iter()
            .map(|server| server.name.as_str())
            .collect()
    }
}

/// The effective value of one catalogue server for a project: its choice, else the catalogue's
/// (2.5 "Project «Настройки» tab"). A «Везде» server has no project switch.
pub fn effective_on(server: &McpServer, switches: &BTreeMap<String, Switch>) -> bool {
    match server.place {
        Place::PerProject => effective(
            switches.get(&server.name).copied().unwrap_or_default(),
            server.on,
        ),
        Place::Everywhere => server.on,
    }
}

/// Build the launch set of a project for one client.
///
/// `owner_names` are the names in the home's own MCP map: his server wins (2.5 "Names"), so ADE
/// leaves its entry out. `memory_env` is the memory entry's variables when memory is attached: the
/// memory entry is part of the launch set, so the hash changes when it does.
pub fn launch_set(
    catalogue: &McpCatalogue,
    switches: &BTreeMap<String, Switch>,
    client: AccountClient,
    home: HomeKind,
    owner_names: &[String],
    memory_env: Option<&[(String, String)]>,
) -> LaunchSet {
    let servers: Vec<McpServer> = catalogue
        .servers
        .iter()
        .filter(|server| !owner_names.contains(&server.name))
        .filter(|server| match client {
            AccountClient::ClaudeCode | AccountClient::QwenCode => match server.place {
                Place::PerProject => effective_on(server, switches),
                Place::Everywhere => home == HomeKind::Kept && server.on,
            },
            // Codex has no per-launch entry: the home's keys run `ade-mcp`, and a «Везде»
            // server reaches a created home through its generated files (and a kept one only as
            // a proposal, O-5).
            AccountClient::Codex => {
                server.place == Place::PerProject
                    && server.codex_reach() == CodexReach::Relay
                    && effective_on(server, switches)
            }
            AccountClient::Antigravity => false,
        })
        .cloned()
        .collect();
    let mut memory: Vec<&(String, String)> = memory_env.iter().flat_map(|env| env.iter()).collect();
    memory.sort();
    let document = json!({
        "servers": servers.iter().map(McpServer::canonical).collect::<Vec<_>>(),
        "memory": memory_env.map(|_| memory.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>()),
    });
    LaunchSet {
        hash: value_hash(&document),
        servers,
    }
}

/// Where a variable's value comes from at launch: the owner's environment, else ADE's secret
/// store. Never a file.
pub trait Variables {
    fn get(&self, name: &str) -> Option<String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpAttach {
    /// The set was passed. `missing` are referenced variables with no value (names only).
    Attached {
        names: Vec<String>,
        missing: Vec<String>,
    },
    /// No server is on for this launch: nothing was written.
    Nothing,
    /// A Qwen launch with no defaults file to carry the entries.
    NoDefaultsFile,
    /// Antigravity: after S11-c.
    NotYet,
}

/// A server as Claude Code's `--mcp-config` file holds it: values stay `${NAME}` references, which
/// the client expands from the launch environment.
fn claude_entry(server: &McpServer) -> Value {
    match &server.transport {
        Transport::Stdio { command, args } => {
            json!({"command": command, "args": args, "env": server.env})
        }
        Transport::Url { url } => {
            json!({"type": "http", "url": url, "headers": server.headers})
        }
    }
}

/// A server as Qwen Code's `mcpServers.<name>` holds it (`httpUrl` is the streamable HTTP form).
fn qwen_entry(server: &McpServer) -> Value {
    match &server.transport {
        Transport::Stdio { command, args } => {
            json!({"command": command, "args": args, "env": server.env})
        }
        Transport::Url { url } => json!({"httpUrl": url, "headers": server.headers}),
    }
}

impl LaunchPlan {
    /// Pass the launch set and record its hash. `qwen_defaults` is the owner's own Qwen defaults
    /// file, as for memory (`attach_memory`).
    pub fn attach_catalogue(
        &mut self,
        set: &LaunchSet,
        variables: &dyn Variables,
        generation_dir: &Path,
        qwen_defaults: Option<Value>,
    ) -> McpAttach {
        self.recorded[HASH_KEY] = Value::String(set.hash.clone());
        let client = self.generation.binding.client;
        if client == AccountClient::Antigravity {
            return McpAttach::NotYet;
        }
        if set.servers.is_empty() {
            return McpAttach::Nothing;
        }
        match client {
            AccountClient::ClaudeCode => {
                let servers = self.claude_servers(generation_dir);
                for server in &set.servers {
                    servers.insert(server.name.clone(), claude_entry(server));
                }
            }
            AccountClient::QwenCode => {
                let Some(servers) = self.qwen_servers(generation_dir, qwen_defaults) else {
                    return McpAttach::NoDefaultsFile;
                };
                for server in &set.servers {
                    servers.insert(server.name.clone(), qwen_entry(server));
                }
            }
            AccountClient::Codex => {
                self.spec.env.set(ON_VARIABLE, set.names().join(","));
                self.note_env_name(ON_VARIABLE);
            }
            AccountClient::Antigravity => return McpAttach::NotYet,
        }
        let missing = self.pass_variables(set, variables);
        McpAttach::Attached {
            names: set.names().into_iter().map(str::to_owned).collect(),
            missing,
        }
    }

    fn note_env_name(&mut self, name: &str) {
        if let Some(recorded) = self.recorded["env_names"].as_array_mut()
            && !recorded.iter().any(|known| known == name)
        {
            recorded.push(Value::String(name.to_owned()));
        }
    }

    /// Put the referenced variables into the launch environment, so the client (Claude Code,
    /// Qwen Code) or `ade-mcp` (Codex's `env_vars`) can expand them. A variable the launch
    /// environment already has is left as it is, and so is an `ADE_` name, which is ADE's own.
    /// Returns the names that have no value anywhere.
    fn pass_variables(&mut self, set: &LaunchSet, variables: &dyn Variables) -> Vec<String> {
        let names: BTreeSet<String> = set.servers.iter().flat_map(McpServer::variables).collect();
        let mut missing = Vec::new();
        for name in names {
            if name.to_ascii_uppercase().starts_with("ADE_") {
                missing.push(name);
                continue;
            }
            if self.spec.env.get(std::ffi::OsStr::new(&name)).is_some() {
                continue;
            }
            match variables.get(&name) {
                Some(value) => {
                    self.spec.env.set(&name, value);
                    self.note_env_name(&name);
                }
                None => missing.push(name),
            }
        }
        missing
    }
}

/// The variables of a launch from the owner's environment and ADE's secret store: the secret of
/// a variable `NAME` is the store entry `mcp:NAME`. It never prompts (`NotAllowed`).
pub struct StoreVariables<'a>(pub &'a dyn SecretStore);

impl Variables for StoreVariables<'_> {
    fn get(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().or_else(|| {
            let key = SecretKey {
                account: format!("mcp:{name}"),
            };
            let value = self.0.get(&key, Interaction::NotAllowed).ok().flatten()?;
            String::from_utf8(value.expose().to_vec()).ok()
        })
    }
}

/// The ordinary role launch's step: read the catalogue record of the source repository and the
/// project's switches, build the launch set, pass it and record its hash. A problem with the
/// catalogue never stops the role: the launch goes on without the catalogue servers.
pub fn attach_for_project(
    plan: &mut LaunchPlan,
    data_dir: &Path,
    project_id: &str,
    home: &HomeFacts<'_>,
    generation_dir: &Path,
    variables: &dyn Variables,
) -> McpAttach {
    let client = plan.generation.binding.client;
    let catalogue = McpCatalogue::read(&data_dir.join("source"));
    let switches = load_switches(data_dir, project_id);
    let names = owner_names(client, home);
    let memory_env = launch_for_project(data_dir, project_id)
        .filter(|_| client != AccountClient::Antigravity && !suppressed_by(&names))
        .map(|memory| memory.env());
    let set = launch_set(
        &catalogue,
        &switches,
        client,
        HomeKind::of(data_dir, home.account_home),
        &names,
        memory_env.as_deref(),
    );
    let defaults = qwen_owner_defaults(plan, home);
    plan.attach_catalogue(&set, variables, generation_dir, defaults)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalogue() -> McpCatalogue {
        McpCatalogue::parse(
            Some(
                br#"{"mcpServers": {
                  "docs": {"command": "docs-mcp", "args": ["--stdio"], "env": {"DOCS_TOKEN": "${DOCS_TOKEN}"}},
                  "search": {"url": "https://mcp.example.com/mcp", "headers": {"Authorization": "Bearer ${SEARCH_TOKEN}"}, "disabled": true},
                  "remote": {"url": "https://oauth.example.com/mcp"}
                }}"#,
            ),
            Some(br#"{"mcpServers": {"wiki": {"command": "wiki-mcp"}}}"#),
            Some(br#"{"servers": {"remote": {"oauth": true}}}"#),
        )
    }

    fn names(set: &LaunchSet) -> Vec<&str> {
        set.names()
    }

    fn set_for(
        client: AccountClient,
        home: HomeKind,
        switches: &BTreeMap<String, Switch>,
        owner: &[String],
    ) -> LaunchSet {
        launch_set(&catalogue(), switches, client, home, owner, None)
    }

    #[test]
    fn a_server_off_for_the_project_is_not_in_the_set_and_on_it_is() {
        let none = BTreeMap::new();
        let set = set_for(
            AccountClient::ClaudeCode,
            HomeKind::WrittenByAde,
            &none,
            &[],
        );
        // «Как в каталоге»: `search` is disabled in the catalogue.
        assert_eq!(names(&set), ["docs", "remote"]);
        let mut switches = BTreeMap::new();
        switches.insert("search".to_owned(), Switch::On);
        switches.insert("docs".to_owned(), Switch::Off);
        let set = set_for(
            AccountClient::QwenCode,
            HomeKind::WrittenByAde,
            &switches,
            &[],
        );
        assert_eq!(names(&set), ["remote", "search"]);
    }

    #[test]
    fn as_catalogue_follows_the_catalogue() {
        let mut switches = BTreeMap::new();
        switches.insert("docs".to_owned(), Switch::AsCatalogue);
        let on = catalogue();
        assert!(effective_on(on.get("docs").unwrap(), &switches));
        assert!(!effective_on(on.get("search").unwrap(), &switches));
        // The catalogue turns `docs` off: «Как в каталоге» follows it, «Вкл» does not.
        let off = McpCatalogue::parse(
            Some(br#"{"mcpServers": {"docs": {"command": "d", "disabled": true}}}"#),
            None,
            None,
        );
        assert!(!effective_on(off.get("docs").unwrap(), &switches));
        switches.insert("docs".to_owned(), Switch::On);
        assert!(effective_on(off.get("docs").unwrap(), &switches));
    }

    #[test]
    fn an_everywhere_server_is_in_every_launch_of_a_kept_home_and_in_none_of_a_created_one() {
        let none = BTreeMap::new();
        for client in [AccountClient::ClaudeCode, AccountClient::QwenCode] {
            assert!(names(&set_for(client, HomeKind::Kept, &none, &[])).contains(&"wiki"));
            assert!(!names(&set_for(client, HomeKind::WrittenByAde, &none, &[])).contains(&"wiki"));
        }
        // Codex never gets a per-launch entry for it.
        assert!(
            !names(&set_for(AccountClient::Codex, HomeKind::Kept, &none, &[])).contains(&"wiki")
        );
    }

    #[test]
    fn the_home_that_already_has_the_name_keeps_its_own_server() {
        let none = BTreeMap::new();
        let owner = ["docs".to_owned()];
        let set = set_for(AccountClient::ClaudeCode, HomeKind::Kept, &none, &owner);
        assert_eq!(names(&set), ["remote", "wiki"]);
    }

    #[test]
    fn codex_carries_the_relay_servers_on_and_never_an_oauth_one() {
        let none = BTreeMap::new();
        let set = set_for(AccountClient::Codex, HomeKind::WrittenByAde, &none, &[]);
        assert_eq!(names(&set), ["docs"]);
    }

    #[test]
    fn the_hash_changes_exactly_when_the_projects_set_changes() {
        let none = BTreeMap::new();
        let base = set_for(AccountClient::ClaudeCode, HomeKind::Kept, &none, &[]);
        assert_eq!(
            base.hash,
            set_for(AccountClient::ClaudeCode, HomeKind::Kept, &none, &[]).hash
        );
        let mut on = BTreeMap::new();
        on.insert("search".to_owned(), Switch::On);
        let more = set_for(AccountClient::ClaudeCode, HomeKind::Kept, &on, &[]);
        assert_ne!(base.hash, more.hash);
        // Switching it off again, or saying «Как в каталоге» for a server the catalogue has off,
        // is the base set again.
        let mut back = BTreeMap::new();
        back.insert("search".to_owned(), Switch::AsCatalogue);
        assert_eq!(
            base.hash,
            set_for(AccountClient::ClaudeCode, HomeKind::Kept, &back, &[]).hash
        );
        // A switch that changes nothing in effect does not move it.
        let mut same = BTreeMap::new();
        same.insert("docs".to_owned(), Switch::On);
        assert_eq!(
            base.hash,
            set_for(AccountClient::ClaudeCode, HomeKind::Kept, &same, &[]).hash
        );
        // Memory is part of the set.
        let memory = [("ADE_MEMORY_PROJECT".to_owned(), "ade-x".to_owned())];
        let with_memory = launch_set(
            &catalogue(),
            &none,
            AccountClient::ClaudeCode,
            HomeKind::Kept,
            &[],
            Some(&memory),
        );
        assert_ne!(base.hash, with_memory.hash);
    }

    #[test]
    fn the_entries_reference_variables_by_name_and_hold_no_value() {
        let catalogue = catalogue();
        let docs = claude_entry(catalogue.get("docs").unwrap());
        assert_eq!(
            docs,
            json!({"command": "docs-mcp", "args": ["--stdio"], "env": {"DOCS_TOKEN": "${DOCS_TOKEN}"}})
        );
        let search = qwen_entry(catalogue.get("search").unwrap());
        assert_eq!(
            search,
            json!({"httpUrl": "https://mcp.example.com/mcp", "headers": {"Authorization": "Bearer ${SEARCH_TOKEN}"}})
        );
        assert_eq!(
            claude_entry(catalogue.get("search").unwrap())["type"],
            "http"
        );
    }

    #[test]
    fn the_switches_are_kept_per_project_and_as_catalogue_removes_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_switches(dir.path(), "p1").is_empty());
        save_switch(dir.path(), "p1", "docs", Switch::Off).unwrap();
        save_switch(dir.path(), "p1", "search", Switch::On).unwrap();
        assert_eq!(load_switches(dir.path(), "p1").len(), 2);
        assert!(load_switches(dir.path(), "p2").is_empty());
        save_switch(dir.path(), "p1", "docs", Switch::AsCatalogue).unwrap();
        assert_eq!(
            load_switches(dir.path(), "p1").get("search"),
            Some(&Switch::On)
        );
        assert_eq!(load_switches(dir.path(), "p1").len(), 1);
        assert!(save_switch(dir.path(), "../x", "docs", Switch::On).is_err());
        assert!(save_switch(dir.path(), "p1", "ade-memory", Switch::On).is_err());
    }

    #[test]
    fn a_created_home_is_one_under_the_accounts_folder() {
        let data = Path::new("/d");
        assert_eq!(
            HomeKind::of(data, Some(Path::new("/d/accounts/codex/x"))),
            HomeKind::WrittenByAde
        );
        assert_eq!(
            HomeKind::of(data, Some(Path::new("/u/.claude"))),
            HomeKind::Kept
        );
        assert_eq!(HomeKind::of(data, None), HomeKind::Kept);
    }
}
