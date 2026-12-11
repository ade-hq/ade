//! S11-j: catalogue MCP servers in a launch (homes.md 2.5), at the level of the launch plan: what
//! `claude-mcp.json`, the Qwen defaults file and a Codex launch's environment carry for a project's
//! switches, and the hash of the launch set. No vendor client is started; the files are the
//! entries each client reads.

use std::{collections::BTreeMap, path::Path};

use ade_core::{
    claude::{LaunchAccount, LaunchPlan, LaunchRequest},
    homes::mcp_record::McpCatalogue,
    mcp::{
        HASH_KEY, HomeKind, McpAttach, ON_VARIABLE, Variables, launch_set, load_switches,
        save_switch,
    },
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::AccountClient,
    },
};
use ade_memory::{
    entry::{MemoryLaunch, Mode},
    project::Switch,
};
use ade_platform::Environment;
use serde_json::{Value, json};

const TERMINAL: &str = "01a254bc-f780-7001-8001-5eed00000001";
const ROLE: &str = "01a254bc-f780-7002-8002-5eed00000002";
const NOW: i64 = 1_796_855_000_000;
const CORE: &str = env!("CARGO_BIN_EXE_ade-core");

const SERVERS: &str = r#"{"mcpServers": {
  "docs": {"command": "docs-mcp", "args": ["--stdio"], "env": {"DOCS_TOKEN": "${DOCS_TOKEN}"}},
  "search": {"url": "https://mcp.example.com/mcp", "headers": {"Authorization": "Bearer ${SEARCH_TOKEN}"}, "disabled": true}
}}"#;

struct Values(BTreeMap<String, String>);

impl Variables for Values {
    fn get(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}

fn values() -> Values {
    Values(BTreeMap::from([
        ("DOCS_TOKEN".to_owned(), "docs-secret-value".to_owned()),
        ("SEARCH_TOKEN".to_owned(), "search-secret-value".to_owned()),
    ]))
}

fn account(root: &Path, program: &str, version: &str) -> LaunchAccount {
    LaunchAccount {
        account_id: "01a254bc-f780-7003-8003-5eed00000003".into(),
        resolved_by: ResolvedBy::ClientDefault,
        kind: AccountKind::Subscription,
        program: root.join(program),
        home: None,
        client_version: Some(version.to_owned()),
    }
}

fn request<'a>(
    root: &'a Path,
    account: &'a LaunchAccount,
    prompt: Option<&'a str>,
    dir: &'a Path,
) -> LaunchRequest<'a> {
    LaunchRequest {
        terminal_id: TERMINAL,
        role_id: ROLE,
        generation: 1,
        cwd: root,
        owner_home: root,
        account,
        resume: None,
        model: None,
        effort: None,
        prompt,
        title: "Agent",
        forwarder: Path::new(CORE),
        generation_dir: dir,
    }
}

fn claude(root: &Path, prompt: Option<&str>) -> LaunchPlan {
    let account = account(root, "claude", "2.1.341 (Claude Code)");
    LaunchPlan::build(
        request(root, &account, prompt, &root.join("generation")),
        Environment::new(),
        NOW,
    )
    .unwrap()
}

fn qwen(root: &Path, version: &str) -> LaunchPlan {
    let account = account(root, "qwen", version);
    let mut env = Environment::new();
    env.set("QWEN_HOME", "inherited");
    LaunchPlan::build_qwen(
        request(root, &account, None, &root.join("generation")),
        env,
        NOW,
    )
    .unwrap()
}

fn codex(root: &Path) -> LaunchPlan {
    let account = account(root, "codex", "0.140.0");
    LaunchPlan::build_codex(
        request(root, &account, None, &root.join("generation")),
        Environment::new(),
        NOW,
    )
    .unwrap()
}

fn catalogue() -> McpCatalogue {
    McpCatalogue::parse(Some(SERVERS.as_bytes()), None, None)
}

fn switches(pairs: &[(&str, Switch)]) -> BTreeMap<String, Switch> {
    pairs
        .iter()
        .map(|(name, switch)| ((*name).to_owned(), *switch))
        .collect()
}

fn memory() -> MemoryLaunch {
    MemoryLaunch {
        mode: Mode::Owner {
            project: "ade-shop".into(),
        },
        launcher: "/d/bin/ade-memory".into(),
        model_network: Default::default(),
    }
}

fn servers_of(file: &Value) -> Vec<String> {
    file["mcpServers"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn claude_gets_a_server_only_when_it_is_on_for_the_project_and_one_file_carries_memory_too() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("generation");
    let none = BTreeMap::new();
    // «Как в каталоге»: `docs` is on in the catalogue and `search` is off.
    let mut plan = claude(root.path(), Some("go"));
    plan.attach_memory(&memory(), &[], &dir, None).unwrap();
    let set = launch_set(
        &catalogue(),
        &none,
        AccountClient::ClaudeCode,
        HomeKind::WrittenByAde,
        &[],
        None,
    );
    let attached = plan.attach_catalogue(&set, &values(), &dir, None);
    assert_eq!(
        attached,
        McpAttach::Attached {
            names: vec!["docs".into()],
            missing: vec![],
        }
    );
    assert_eq!(plan.files.len(), 1, "one per-launch file, not a second");
    let (name, file) = &plan.files[0];
    assert_eq!(name, Path::new("claude-mcp.json"));
    assert_eq!(servers_of(file), ["ade-memory", "docs"]);
    assert_eq!(
        file["mcpServers"]["docs"]["env"]["DOCS_TOKEN"],
        "${DOCS_TOKEN}"
    );
    // The option is passed once, before the prompt separator.
    let args: Vec<String> = plan
        .spec
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args.iter().filter(|arg| *arg == "--mcp-config").count(), 1);
    assert_eq!(args[args.len() - 2..], ["--", "go"]);
    // The value reaches the client through the launch environment, never through the file.
    assert_eq!(
        plan.spec
            .env
            .get("DOCS_TOKEN".as_ref())
            .and_then(|v| v.to_str()),
        Some("docs-secret-value")
    );
    assert!(!file.to_string().contains("secret-value"));
    assert_eq!(plan.recorded[HASH_KEY], set.hash);

    // The project turns `docs` off and `search` on.
    let mut plan = claude(root.path(), None);
    let set = launch_set(
        &catalogue(),
        &switches(&[("docs", Switch::Off), ("search", Switch::On)]),
        AccountClient::ClaudeCode,
        HomeKind::WrittenByAde,
        &[],
        None,
    );
    plan.attach_catalogue(&set, &values(), &dir, None);
    let (_, file) = &plan.files[0];
    assert_eq!(servers_of(file), ["search"]);
    assert_eq!(file["mcpServers"]["search"]["type"], "http");
    assert_eq!(
        file["mcpServers"]["search"]["headers"]["Authorization"],
        "Bearer ${SEARCH_TOKEN}"
    );

    // Everything off: no file and no option.
    let mut plan = claude(root.path(), None);
    let set = launch_set(
        &catalogue(),
        &switches(&[("docs", Switch::Off)]),
        AccountClient::ClaudeCode,
        HomeKind::WrittenByAde,
        &[],
        None,
    );
    assert_eq!(
        plan.attach_catalogue(&set, &values(), &dir, None),
        McpAttach::Nothing
    );
    assert!(plan.files.is_empty());
    assert!(!plan.spec.args.iter().any(|arg| arg == "--mcp-config"));
    assert_eq!(plan.recorded[HASH_KEY], set.hash);
}

#[test]
fn a_home_whose_mcp_map_has_the_name_gets_no_entry_for_it() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("generation");
    let mut plan = claude(root.path(), None);
    let set = launch_set(
        &catalogue(),
        &BTreeMap::new(),
        AccountClient::ClaudeCode,
        HomeKind::Kept,
        &["docs".to_owned()],
        None,
    );
    assert_eq!(
        plan.attach_catalogue(&set, &values(), &dir, None),
        McpAttach::Nothing
    );
    assert!(plan.files.is_empty());
}

#[test]
fn qwen_gets_the_entries_in_its_defaults_file_with_hooks_on_and_off() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("generation");
    let on = switches(&[("search", Switch::On)]);
    let set = launch_set(
        &catalogue(),
        &on,
        AccountClient::QwenCode,
        HomeKind::WrittenByAde,
        &[],
        None,
    );

    // Hooks on: the file is ADE's settings, with the hooks.
    let mut plan = qwen(root.path(), "0.29.9");
    plan.attach_memory(&memory(), &[], &dir, None).unwrap();
    plan.attach_catalogue(&set, &values(), &dir, None);
    let settings = plan.settings.as_ref().unwrap();
    assert!(settings["hooks"].is_object());
    assert_eq!(servers_of(settings), ["ade-memory", "docs", "search"]);
    assert_eq!(
        settings["mcpServers"]["search"]["httpUrl"],
        "https://mcp.example.com/mcp"
    );
    assert!(plan.files.is_empty());

    // The server off for the project: no entry.
    let off = launch_set(
        &catalogue(),
        &switches(&[("docs", Switch::Off)]),
        AccountClient::QwenCode,
        HomeKind::WrittenByAde,
        &[],
        None,
    );
    let mut plan = qwen(root.path(), "0.29.9");
    plan.attach_catalogue(&off, &values(), &dir, None);
    assert!(plan.settings.as_ref().unwrap().get("mcpServers").is_none());

    // Hooks off: a defaults file of the generation that carries the owner's own content, the
    // memory entry and the catalogue servers, once.
    let mut plan = qwen(root.path(), "0.29.8");
    let owner = json!({"ui": {"theme": "dark"}, "mcpServers": {"mine": {"command": "m"}}});
    plan.attach_memory(&memory(), &[], &dir, Some(owner.clone()))
        .unwrap();
    plan.attach_catalogue(&set, &values(), &dir, Some(owner));
    assert_eq!(plan.files.len(), 1);
    let (name, file) = &plan.files[0];
    assert_eq!(name, Path::new("qwen-defaults.json"));
    assert_eq!(file["ui"]["theme"], "dark");
    assert_eq!(servers_of(file), ["ade-memory", "docs", "mine", "search"]);
    assert!(file.get("hooks").is_none());

    // No defaults file to carry them.
    let mut plan = qwen(root.path(), "0.29.8");
    assert_eq!(
        plan.attach_catalogue(&set, &values(), &dir, None),
        McpAttach::NoDefaultsFile
    );
}

#[test]
fn codex_gets_the_names_on_in_its_variable_and_the_variables_the_servers_reference() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("generation");
    let set = launch_set(
        &catalogue(),
        &switches(&[("search", Switch::On)]),
        AccountClient::Codex,
        HomeKind::WrittenByAde,
        &[],
        None,
    );
    let mut plan = codex(root.path());
    plan.attach_catalogue(&set, &values(), &dir, None);
    let on = plan
        .spec
        .env
        .get(ON_VARIABLE.as_ref())
        .and_then(|v| v.to_str());
    assert_eq!(on, Some("docs,search"));
    assert_eq!(
        plan.spec
            .env
            .get("SEARCH_TOKEN".as_ref())
            .and_then(|v| v.to_str()),
        Some("search-secret-value")
    );
    // Names of the variables are recorded, never their values.
    let recorded = plan.recorded["env_names"].to_string();
    assert!(recorded.contains("ADE_MCP_ON") && recorded.contains("DOCS_TOKEN"));
    assert!(!plan.recorded.to_string().contains("secret-value"));

    // All off: the variable is not set, so every `ade-mcp` entry starts empty.
    let mut plan = codex(root.path());
    let off = launch_set(
        &catalogue(),
        &switches(&[("docs", Switch::Off)]),
        AccountClient::Codex,
        HomeKind::WrittenByAde,
        &[],
        None,
    );
    plan.attach_catalogue(&off, &values(), &dir, None);
    assert!(plan.spec.env.get(ON_VARIABLE.as_ref()).is_none());
}

#[test]
fn a_variable_with_no_value_is_named_and_a_variable_the_launch_already_has_is_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("generation");
    let set = launch_set(
        &catalogue(),
        &BTreeMap::new(),
        AccountClient::ClaudeCode,
        HomeKind::Kept,
        &[],
        None,
    );
    let mut plan = claude(root.path(), None);
    let attached = plan.attach_catalogue(&set, &Values(BTreeMap::new()), &dir, None);
    assert_eq!(
        attached,
        McpAttach::Attached {
            names: vec!["docs".into()],
            missing: vec!["DOCS_TOKEN".into()],
        }
    );
    let mut plan = claude(root.path(), None);
    plan.spec.env.set("DOCS_TOKEN", "from the owner");
    plan.attach_catalogue(&set, &values(), &dir, None);
    assert_eq!(
        plan.spec
            .env
            .get("DOCS_TOKEN".as_ref())
            .and_then(|v| v.to_str()),
        Some("from the owner")
    );
}

#[test]
fn the_switches_of_a_project_are_kept_and_change_the_hash_exactly_with_the_set() {
    let data = tempfile::tempdir().unwrap();
    let hash = |project: &str| {
        launch_set(
            &catalogue(),
            &load_switches(data.path(), project),
            AccountClient::ClaudeCode,
            HomeKind::WrittenByAde,
            &[],
            None,
        )
        .hash
    };
    let base = hash("p1");
    assert_eq!(base, hash("p2"));
    save_switch(data.path(), "p1", "search", Switch::On).unwrap();
    assert_ne!(base, hash("p1"));
    assert_eq!(base, hash("p2"), "another project is not affected");
    save_switch(data.path(), "p1", "search", Switch::Off).unwrap();
    assert_eq!(base, hash("p1"), "off is the catalogue's set again");
    save_switch(data.path(), "p1", "docs", Switch::On).unwrap();
    assert_eq!(
        base,
        hash("p1"),
        "on where the catalogue already has it on changes nothing"
    );
}
