//! S11-j: catalogue MCP servers in a launch (homes.md 2.5), at the level of the launch plan: what
//! `claude-mcp.json`, the Qwen defaults file and a Codex launch's environment carry for a project's
//! switches, and the hash of the launch set. No vendor client is started; the files are the
//! entries each client reads.

use std::{collections::BTreeMap, path::Path};

#[path = "fixtures/orchard_mcp.rs"]
mod orchard_mcp;

use ade_core::{
    claude::{LaunchAccount, LaunchPlan, LaunchRequest},
    homes::{
        Reason,
        mcp_record::McpCatalogue,
        source::{Change, SourceGit, SourceRepo},
    },
    mcp::{
        HASH_KEY, HomeFacts, HomeKind, McpAttach, ON_VARIABLE, Variables, attach_for_project,
        catalogue_at_head, hash_of, launch_set, load_switches, on_value, save_switch,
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
const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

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

const EVERYWHERE: &str = r#"{"mcpServers": {
  "wiki": {"command": "wiki-mcp", "env": {"WIKI_TOKEN": "${WIKI_TOKEN}"}}
}}"#;

fn catalogue() -> McpCatalogue {
    McpCatalogue::parse(Some(SERVERS.as_bytes()), None, None)
}

fn full_catalogue() -> McpCatalogue {
    McpCatalogue::parse(Some(SERVERS.as_bytes()), Some(EVERYWHERE.as_bytes()), None)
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
    let mut set = launch_set(
        &catalogue(),
        &switches(&[("search", Switch::On)]),
        AccountClient::Codex,
        HomeKind::WrittenByAde,
        &[],
        None,
    );
    let without_revision = set.clone();
    set.revision = Some(REVISION.to_owned());
    let mut plan = codex(root.path());
    plan.attach_catalogue(&set, &values(), &dir, None);
    let on = plan
        .spec
        .env
        .get(ON_VARIABLE.as_ref())
        .and_then(|v| v.to_str());
    // The committed revision rides in the one variable Codex passes the wrapper.
    assert_eq!(on, Some(on_value(REVISION, &["docs", "search"]).as_str()));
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
    let mut off = off;
    off.revision = Some(REVISION.to_owned());
    plan.attach_catalogue(&off, &values(), &dir, None);
    assert!(plan.spec.env.get(ON_VARIABLE.as_ref()).is_none());
    // No committed revision, nothing the wrapper could read: no variable and no claim in the hash.
    let mut plan = codex(root.path());
    plan.attach_catalogue(&without_revision, &values(), &dir, None);
    assert!(plan.spec.env.get(ON_VARIABLE.as_ref()).is_none());
    assert_eq!(plan.recorded[HASH_KEY], hash_of([], None));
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

fn homes(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let owner = root.join("owner");
    let data = root.join("data");
    std::fs::create_dir_all(&owner).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    (owner, data)
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn facts<'a>(root: &'a Path, owner: &'a Path, account: Option<&'a Path>) -> HomeFacts<'a> {
    HomeFacts {
        cwd: root,
        owner_home: owner,
        account_home: account,
    }
}

#[test]
fn a_qwen_launch_skips_the_name_any_settings_layer_has_and_never_replaces_a_defaults_entry() {
    let root = tempfile::tempdir().unwrap();
    let (owner, data) = homes(root.path());
    // The user settings are JSON with comments, as Qwen reads them; the workspace file and the
    // system defaults each have another name.
    write(
        &owner.join(".qwen/settings.json"),
        "{\n  // my docs server\n  \"mcpServers\": {\"docs\": {\"command\": \"mine\"}}\n}\n",
    );
    write(
        &root.path().join(".qwen/settings.json"),
        r#"{"mcpServers": {"wiki": {"command": "workspace"}}}"#,
    );
    let defaults = root.path().join("defaults.json");
    write(
        &defaults,
        r#"{"ui": {"theme": "dark"}, "mcpServers": {"search": {"command": "kept"}}}"#,
    );
    let account = account(root.path(), "qwen", "0.29.8");
    let mut env = Environment::new();
    env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", defaults.as_os_str());
    let mut plan = LaunchPlan::build_qwen(
        request(root.path(), &account, None, &root.path().join("generation")),
        env,
        NOW,
    )
    .unwrap();
    save_switch(&data, "p1", "search", Switch::On).unwrap();
    let attached = attach_for_project(
        &mut plan,
        &data,
        "p1",
        &full_catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, None),
        &[],
        &root.path().join("generation"),
        &values(),
    );
    // `docs` is his (user settings), `wiki` is his (workspace), `search` is already in the
    // defaults: nothing is added and nothing is replaced.
    assert_eq!(attached, McpAttach::Nothing);
    assert!(
        plan.files.is_empty(),
        "no overlay is needed: {:?}",
        plan.files
    );
    assert_eq!(plan.recorded[HASH_KEY], hash_of([], None));
}

#[test]
fn a_codex_launch_skips_a_name_in_his_config_toml_but_not_adess_own_wrapper_keys() {
    let root = tempfile::tempdir().unwrap();
    let (owner, data) = homes(root.path());
    write(
        &owner.join(".codex/config.toml"),
        "[mcp_servers.docs]\ncommand = \"mine\"\n\n[mcp_servers.search]\ncommand = \"/d/bin/ade-mcp\"\nargs = [\"search\"]\n",
    );
    save_switch(&data, "p1", "search", Switch::On).unwrap();
    let mut plan = codex(root.path());
    attach_for_project(
        &mut plan,
        &data,
        "p1",
        &catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, None),
        &[],
        &root.path().join("generation"),
        &values(),
    );
    let on = plan
        .spec
        .env
        .get(ON_VARIABLE.as_ref())
        .and_then(|v| v.to_str());
    // `docs` is his own server, so it is left out; `search` is ADE's wrapper key and stays on.
    assert_eq!(on, Some(on_value(REVISION, &["search"]).as_str()));
}

#[test]
fn a_hooks_off_qwen_launch_whose_defaults_hold_a_literal_credential_gets_no_overlay() {
    let root = tempfile::tempdir().unwrap();
    let (owner, data) = homes(root.path());
    let defaults = root.path().join("defaults.json");
    write(
        &defaults,
        r#"{"mcpServers": {"mine": {"url": "https://x.example.com/mcp", "headers": {"Authorization": "Bearer fake-literal-token"}}}}"#,
    );
    let account = account(root.path(), "qwen", "0.29.8");
    let mut env = Environment::new();
    env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", defaults.as_os_str());
    let build = |env: Environment| {
        LaunchPlan::build_qwen(
            request(root.path(), &account, None, &root.path().join("generation")),
            env,
            NOW,
        )
        .unwrap()
    };
    let mut plan = build(env.clone());
    let attached = attach_for_project(
        &mut plan,
        &data,
        "p1",
        &catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, None),
        &[],
        &root.path().join("generation"),
        &values(),
    );
    assert_eq!(attached, McpAttach::OwnerDefaultsCredential);
    // His file is as it was, and no generation file carries the credential or points at one.
    assert!(plan.files.is_empty());
    assert_eq!(
        plan.spec.env.get("QWEN_CODE_SYSTEM_DEFAULTS_PATH".as_ref()),
        Some(defaults.as_os_str())
    );
    assert!(!format!("{:?}", plan.files).contains("fake-literal-token"));
    // The hash is of what was attached: nothing, whatever the project's switches.
    let before = plan.recorded[HASH_KEY].clone();
    save_switch(&data, "p1", "search", Switch::On).unwrap();
    let mut other = build(env);
    attach_for_project(
        &mut other,
        &data,
        "p1",
        &catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, None),
        &[],
        &root.path().join("generation"),
        &values(),
    );
    assert_eq!(before, other.recorded[HASH_KEY]);
    assert_eq!(before, hash_of([], None));
}

#[test]
fn a_stored_secret_reaches_the_launch_of_a_created_home_whose_everywhere_server_is_generated() {
    let root = tempfile::tempdir().unwrap();
    let (owner, data) = homes(root.path());
    let created = data.join("accounts/claude-code/0193f0e8-1111-7222-8333-444455556666");
    std::fs::create_dir_all(&created).unwrap();
    let mut plan = claude(root.path(), None);
    let attached = attach_for_project(
        &mut plan,
        &data,
        "p1",
        &full_catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, Some(&created)),
        &[],
        &root.path().join("generation"),
        &Values(BTreeMap::from([(
            "WIKI_TOKEN".to_owned(),
            "wiki-secret-value".to_owned(),
        )])),
    );
    // `wiki` is not in the per-launch file: the created home's generated files have it.
    assert!(
        !plan
            .files
            .iter()
            .any(|(_, file)| file.to_string().contains("wiki"))
    );
    // But its variable is in the launch environment, taken from the store.
    assert_eq!(
        plan.spec
            .env
            .get("WIKI_TOKEN".as_ref())
            .and_then(|v| v.to_str()),
        Some("wiki-secret-value")
    );
    assert!(
        matches!(attached, McpAttach::Attached { ref names, .. } if names == &["docs".to_owned()])
    );
    assert!(!plan.recorded.to_string().contains("wiki-secret-value"));
    // A kept home has no generated file: there `wiki` is in the per-launch file.
    let mut plan = claude(root.path(), None);
    attach_for_project(
        &mut plan,
        &data,
        "p1",
        &full_catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, None),
        &[],
        &root.path().join("generation"),
        &values(),
    );
    assert!(plan.files[0].1["mcpServers"].get("wiki").is_some());
}

struct StdGit;

impl SourceGit for StdGit {
    fn run(&self, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, ade_core::homes::ProjectionError> {
        let output = std::process::Command::new("git")
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", cwd.join(".no-gitconfig"))
            .args(args)
            .output()
            .map_err(|_| ade_core::homes::ProjectionError::new(Reason::Source, "git"))?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(ade_core::homes::ProjectionError::new(Reason::Source, "git"))
        }
    }
}

#[test]
fn the_catalogue_is_read_at_the_committed_revision_and_a_working_tree_edit_is_not_seen() {
    let root = tempfile::tempdir().unwrap();
    let paths =
        ade_platform::fake::test_paths(&root.path().canonicalize().unwrap(), "mcp1").unwrap();
    let data = paths.dirs().data.clone();
    // No repository yet: nothing, and nothing is created.
    assert!(catalogue_at_head(&*paths, &StdGit).unwrap().is_none());
    assert!(!data.join("source").exists());

    let repo = SourceRepo::open(&*paths, &StdGit).unwrap();
    let first = repo
        .revise(&Change {
            put: vec![
                ("catalogue/mcp.jsonc".into(), SERVERS.as_bytes().to_vec()),
                (".rulesync/mcp.jsonc".into(), EVERYWHERE.as_bytes().to_vec()),
                (
                    "catalogue/record.json".into(),
                    br#"{"servers": {"search": {"oauth": true}}}"#.to_vec(),
                ),
            ],
            remove: vec![],
            message: "Servers".into(),
        })
        .unwrap();
    let (revision, catalogue) = catalogue_at_head(&*paths, &StdGit).unwrap().unwrap();
    assert_eq!(revision, first);
    let names: Vec<&str> = catalogue.servers.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["docs", "search", "wiki"]);
    assert!(catalogue.get("search").unwrap().oauth);
    // The reader of ADE-108's adapter: the same catalogue at a named revision.
    let at = ade_core::homes::mcp_record::McpCatalogue::at_revision(&repo, &first).unwrap();
    assert_eq!(at, catalogue);

    // A half-written change on disk (an edit not committed) is not the revision.
    write(
        &data.join("source/catalogue/mcp.jsonc"),
        r#"{"mcpServers": {"docs": {"command": "changed"}}}"#,
    );
    let (again, same) = catalogue_at_head(&*paths, &StdGit).unwrap().unwrap();
    assert_eq!(again, first);
    assert_eq!(same, catalogue);
    // The revision's snapshot is kept for the wrapper, and is the committed content.
    let snapshot = ade_core::homes::mcp_record::Snapshot::load(&data, &first).unwrap();
    assert_eq!(snapshot.servers.len(), 3);
}

/// Commit files into the source repository as they are, without the check a revision made through
/// `revise` passes: the way a literal credential could still be in a committed catalogue.
fn commit_raw(data: &Path, files: &[(&str, &str)]) -> String {
    let source = data.join("source");
    for (rel, text) in files {
        write(&source.join(rel), text);
    }
    let git = |args: &[&str]| StdGit.run(&source, args).unwrap();
    git(&["add", "--", "."]);
    git(&[
        "-c",
        "user.name=ADE",
        "-c",
        "user.email=ade@example.invalid",
        "commit",
        "-q",
        "-m",
        "Raw",
    ]);
    String::from_utf8(git(&["rev-parse", "HEAD"]))
        .unwrap()
        .trim()
        .to_owned()
}

#[test]
fn the_revision_cache_holds_no_literal_credential_a_committed_file_had() {
    let root = tempfile::tempdir().unwrap();
    let paths =
        ade_platform::fake::test_paths(&root.path().canonicalize().unwrap(), "mcp3").unwrap();
    let data = paths.dirs().data.clone();
    SourceRepo::open(&*paths, &StdGit).unwrap();
    let revision = commit_raw(
        &data,
        &[(
            "catalogue/mcp.jsonc",
            r#"{"mcpServers": {
              "leaky": {"url": "https://x.example.com/mcp", "headers": {"Authorization": "Bearer fake-literal-token"}},
              "clean": {"command": "clean-mcp", "env": {"TOKEN": "${CLEAN_TOKEN}"}}
            }}"#,
        )],
    );
    let (head, catalogue) = catalogue_at_head(&*paths, &StdGit).unwrap().unwrap();
    assert_eq!(head, revision);
    let names: Vec<&str> = catalogue.servers.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["clean"]);
    // The file on disk has the validated definition and the reference name, and no literal.
    let kept = std::fs::read_to_string(data.join("mcp-revisions").join(format!("{revision}.json")))
        .unwrap();
    assert!(!kept.contains("fake-literal-token"), "{kept}");
    assert!(!kept.contains("leaky"));
    assert!(kept.contains("${CLEAN_TOKEN}"));
}

#[test]
fn a_hooks_enabled_qwen_launch_never_copies_a_literal_credential_from_his_defaults() {
    let root = tempfile::tempdir().unwrap();
    let (owner, data) = homes(root.path());
    let defaults = root.path().join("defaults.json");
    write(
        &defaults,
        r#"{"mcpServers": {"mine": {"url": "https://x.example.com/mcp", "headers": {"Authorization": "Bearer fake-literal-token"}}}}"#,
    );
    // 0.29.9 is the first version with hooks, so the launch would build ADE's own defaults file.
    let account = account(root.path(), "qwen", "0.29.9");
    let mut env = Environment::new();
    env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", defaults.as_os_str());
    let mut plan = LaunchPlan::build_qwen(
        request(root.path(), &account, None, &root.path().join("generation")),
        env,
        NOW,
    )
    .unwrap();
    // No settings object was built from his file, so no writer can serialize his credential.
    assert!(plan.settings.is_none());
    assert!(plan.files.is_empty());
    assert_eq!(
        plan.spec.env.get("QWEN_CODE_SYSTEM_DEFAULTS_PATH".as_ref()),
        Some(defaults.as_os_str())
    );
    assert_eq!(plan.recorded["owner_defaults_credential"], true);
    let attached = attach_for_project(
        &mut plan,
        &data,
        "p1",
        &catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, None),
        &[],
        &root.path().join("generation"),
        &values(),
    );
    assert_eq!(attached, McpAttach::OwnerDefaultsCredential);
    assert!(plan.files.is_empty());
    assert!(!format!("{:?}{}", plan.files, plan.recorded).contains("fake-literal-token"));

    // Without a literal in his file the same launch builds ADE's defaults, as before.
    write(&defaults, r#"{"mcpServers": {"mine": {"command": "m"}}}"#);
    let mut env = Environment::new();
    env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", defaults.as_os_str());
    let plan = LaunchPlan::build_qwen(
        request(root.path(), &account, None, &root.path().join("generation")),
        env,
        NOW,
    )
    .unwrap();
    assert!(plan.settings.is_some());
    assert!(plan.recorded.get("owner_defaults_credential").is_none());
}

#[test]
fn an_entry_ade_generated_into_a_populated_created_home_is_not_the_owners_and_keeps_its_variable() {
    use ade_core::homes::{
        Approval, Owner, Scope, TargetKind,
        manifest::{Manifest, ManifestEntry, ManifestStore},
    };
    let root = tempfile::tempdir().unwrap();
    let paths =
        ade_platform::fake::test_paths(&root.path().canonicalize().unwrap(), "mcp4").unwrap();
    let data = paths.dirs().data.clone();
    let account_id = "0193f0e8-1111-7222-8333-444455556666";
    let created = data.join("accounts/claude-code").join(account_id);
    // The created home's map: `wiki` was generated by ADE, `docs` is the owner's own addition.
    write(
        &created.join(".claude.json"),
        r#"{"mcpServers": {"wiki": {"command": "wiki-mcp", "env": {"WIKI_TOKEN": "${WIKI_TOKEN}"}}, "docs": {"command": "mine"}}}"#,
    );
    let entry = ManifestEntry {
        path: created.join(".claude.json").to_string_lossy().into_owned(),
        kind: TargetKind::Key,
        key_path: Some(vec!["mcpServers".into(), "wiki".into()]),
        hash: "0".repeat(64),
        mode: None,
        scope: Scope::CreatedHome,
        approval: Approval::CreatedHomeConsent,
        revision: "r1".into(),
        owner: Owner::Ade,
    };
    ManifestStore::new(data.join("projection"), paths.clone())
        .write(&Manifest {
            account_id: account_id.into(),
            n: 1,
            revision: "r1".into(),
            generator: "rulesync@46.0.0".into(),
            entries: vec![entry],
        })
        .unwrap();
    let projected = ade_core::mcp::projected_names(paths.clone(), account_id);
    assert_eq!(projected, ["wiki"]);

    let owner = root.path().join("owner");
    std::fs::create_dir_all(&owner).unwrap();
    save_switch(&data, "p1", "search", Switch::On).unwrap();
    let wiki_only = Values(BTreeMap::from([
        ("WIKI_TOKEN".to_owned(), "wiki-secret-value".to_owned()),
        ("SEARCH_TOKEN".to_owned(), "search-secret-value".to_owned()),
    ]));
    let mut plan = claude(root.path(), None);
    attach_for_project(
        &mut plan,
        &data,
        "p1",
        &full_catalogue(),
        Some(REVISION),
        None,
        &facts(root.path(), &owner, Some(&created)),
        &projected,
        &root.path().join("generation"),
        &wiki_only,
    );
    // The generated entry gets its stored variable and is not in the per-launch file; the file has
    // the per-project server that is on, and the owner's `docs` is left to him.
    assert_eq!(
        plan.spec
            .env
            .get("WIKI_TOKEN".as_ref())
            .and_then(|v| v.to_str()),
        Some("wiki-secret-value")
    );
    let servers = servers_of(&plan.files[0].1);
    assert_eq!(servers, ["search"]);
    assert!(plan.spec.env.get("DOCS_TOKEN".as_ref()).is_none());
}

#[test]
#[ignore = "launched with a disposable home by the ORCH-7 test"]
fn orchard_fake_client() {
    orchard_mcp::fake_client();
}

#[test]
fn orchard_project_selection_reaches_the_generated_entry_and_off_runs_stay_empty() {
    use std::{collections::BTreeSet, ffi::OsStr, fs, io::Write};

    use ade_core::homes::{
        Approval, Client, Owner, Scope, TargetId,
        catalogue::{self, CatalogueRecord, Fixed, SourceCatalogue},
        manifest::{Manifest, ManifestStore},
        project::{Approvals, Handover, Payload, Projection},
        rows::{HomeClass, HomeSpec},
    };
    use orchard_mcp::{ADDRESS_VAR, CASE, MARKER, OrchardServer, SERVER, TOOL, call};

    let temp = tempfile::tempdir().unwrap();
    let paths = ade_platform::fake::test_paths(temp.path(), "orchard").unwrap();
    let root = paths
        .canonicalize(temp.path())
        .unwrap()
        .as_path()
        .to_owned();
    let paths = ade_platform::fake::test_paths(&root, "orchard").unwrap();
    let data = paths.dirs().data.clone();
    let owner = paths.home().to_owned();
    fs::create_dir_all(&owner).unwrap();
    let launcher = ade_core::ade_mcp::install_launcher(&data, Path::new(CORE)).unwrap();
    let source = SourceRepo::open(&*paths, &StdGit).unwrap();
    let committed = source
        .revise(&Change {
            put: vec![(
                "catalogue/mcp.jsonc".into(),
                json!({"mcpServers": {SERVER: {"url": format!("http://${{{ADDRESS_VAR}}}/mcp")}}})
                    .to_string()
                    .into_bytes(),
            )],
            remove: vec![],
            message: "ORCH-7 catalogue".into(),
        })
        .unwrap();
    let (revision, catalogue) = catalogue_at_head(&*paths, &StdGit).unwrap().unwrap();
    assert_eq!(revision, committed);
    assert_eq!(catalogue.servers.len(), 1);
    assert_eq!(catalogue.servers[0].name, SERVER);
    assert!(
        catalogue.servers[0].on,
        "grove explicitly overrides an on default"
    );
    let record = Fixed(
        SourceCatalogue {
            paths: &*paths,
            git: &StdGit,
        }
        .servers(&revision)
        .unwrap(),
    );
    let manifests = ManifestStore::new(data.join("projection"), paths.clone());

    let generate =
        |root: &Path, account_id: &str, class: HomeClass, approvals: Approvals, scope| {
            let mut projection = Projection {
                client: Client::Codex,
                revision: revision.clone(),
                targets: vec![],
                deletions: vec![],
                left_to_writer: vec![],
            };
            fs::create_dir_all(root).unwrap();
            catalogue::extend(
                &mut projection,
                &HomeSpec {
                    client: Client::Codex,
                    class,
                    root: root.to_owned(),
                    user_home: owner.clone(),
                },
                &data,
                &approvals,
                root,
                &record,
                &BTreeSet::new(),
            )
            .unwrap();
            let [target] = projection.targets.as_slice() else {
                panic!("one generated catalogue target");
            };
            let Payload::Key(value) = &target.payload else {
                panic!("the generated entry is a config key");
            };
            assert_eq!(
                target.id,
                TargetId::key(
                    root.join("config.toml").to_string_lossy().into_owned(),
                    &["mcp_servers", SERVER]
                )
            );
            write(
                &root.join("config.toml"),
                &toml::to_string(&json!({"mcp_servers": {SERVER: value}})).unwrap(),
            );
            manifests
                .write(&Manifest::from_projection(
                    account_id,
                    1,
                    "orch-7",
                    &projection,
                ))
                .unwrap();
            let manifest = manifests.active(account_id).unwrap().unwrap();
            assert_eq!(manifest.revision, revision);
            let [entry] = manifest.entries.as_slice() else {
                panic!("one active manifest entry");
            };
            assert_eq!(entry.id(), target.id);
            assert_eq!(entry.scope, scope);
            assert_eq!(entry.owner, Owner::Ade);
            assert_eq!(
                entry.approval,
                if scope == Scope::CreatedHome {
                    Approval::CreatedHomeConsent
                } else {
                    Approval::Handover
                }
            );
            let entry = orchard_mcp::configured_entry(root).unwrap();
            // The generated command is extensionless. On Windows the executable installer and process
            // resolver use the native suffix. Pass the generated command verbatim to Command.
            let configured = Path::new(entry["command"].as_str().unwrap());
            assert_eq!(
                configured.with_extension(std::env::consts::EXE_EXTENSION),
                launcher
            );
        };

    let created_id = "0193f0e8-1111-7222-8333-444455556666";
    let adopted_id = "0193f0e8-1111-7222-8333-444455556667";
    let kept_id = "0193f0e8-1111-7222-8333-444455556668";
    let created = data.join("accounts/codex").join(created_id);
    let adopted = owner.join(".codex");
    let kept = owner.join("kept");
    generate(
        &created,
        created_id,
        HomeClass::Created,
        Approvals {
            created_home_consent: true,
            ..Approvals::default()
        },
        Scope::CreatedHome,
    );
    generate(
        &adopted,
        adopted_id,
        HomeClass::AdoptedPlain,
        Approvals {
            handovers: vec![Handover {
                target: TargetId::key(
                    adopted.join("config.toml").to_string_lossy().into_owned(),
                    &["mcp_servers", SERVER],
                ),
                scope: Scope::AdoptedHome,
            }],
            ..Approvals::default()
        },
        Scope::AdoptedHome,
    );
    write(&kept.join("config.toml"), "");
    assert_eq!(HomeKind::of(&data, Some(&created)), HomeKind::WrittenByAde);
    assert_eq!(HomeKind::of(&data, Some(&adopted)), HomeKind::Kept);
    assert_eq!(HomeKind::of(&data, Some(&kept)), HomeKind::Kept);

    let server = OrchardServer::bind();
    let address = server.address().to_string();
    let vars = Values(BTreeMap::from([(ADDRESS_VAR.to_owned(), address.clone())]));
    let attach = |project: &str, generation, home: &Path, account_id: &str, has_projection| {
        let mut account = account(&root, "orchard-fake-client", "sample-model");
        account.account_id = account_id.into();
        account.program = std::env::current_exe().unwrap();
        account.home = Some(home.to_owned());
        let dir = root.join(format!("{project}-{generation}"));
        let mut request = request(&root, &account, None, &dir);
        request.generation = generation;
        request.model = Some("sample-model");
        request.effort = Some("high");
        let mut plan = LaunchPlan::build_codex(request, Environment::new(), NOW).unwrap();
        let projected = ade_core::mcp::projected_names(paths.clone(), account_id);
        assert_eq!(
            projected,
            if has_projection { vec![SERVER] } else { vec![] }
        );
        assert_eq!(
            plan.spec.env.get(OsStr::new("CODEX_HOME")),
            Some(home.as_os_str())
        );
        let result = attach_for_project(
            &mut plan,
            &data,
            project,
            &catalogue,
            Some(&revision),
            None,
            &facts(&root, &owner, Some(home)),
            &projected,
            &dir,
            &vars,
        );
        (plan, result)
    };
    let enabled = McpAttach::Attached {
        names: vec![SERVER.to_owned()],
        missing: vec![],
    };
    let run = |project, mode, generation, home: &Path, account_id, on| {
        let (plan, attached) = attach(project, generation, home, account_id, true);
        if on {
            assert_eq!(attached, enabled);
            assert_eq!(plan.recorded[HASH_KEY], hash_of(&catalogue.servers, None));
            assert_eq!(
                plan.spec.env.get(OsStr::new(ON_VARIABLE)),
                Some(OsStr::new(&on_value(&revision, &[SERVER]))),
            );
            assert_eq!(
                plan.spec.env.get(OsStr::new(ADDRESS_VAR)),
                Some(OsStr::new(&address))
            );
        } else {
            assert_eq!(attached, McpAttach::Nothing);
            assert_eq!(plan.spec.env.get(OsStr::new(ON_VARIABLE)), None);
            assert_eq!(plan.spec.env.get(OsStr::new(ADDRESS_VAR)), None);
            assert_eq!(plan.recorded[HASH_KEY], hash_of([], None));
        }
        let (observed, requests) = server.observe(|| orchard_mcp::run_client(&plan.spec));
        let count = requests
            .iter()
            .filter(|req| req["method"] == "tools/call")
            .count();
        if on {
            assert_eq!(observed.tools[0]["name"], TOOL);
            assert_eq!(observed.tools.as_array().unwrap().len(), 1);
            assert_eq!(
                observed.result.unwrap(),
                json!({
                    "content": [{"type": "text", "text": MARKER}],
                    "structuredContent": {"marker": MARKER, "case": CASE},
                })
            );
            assert!(observed.stderr.is_empty(), "{}", observed.stderr);
            let methods: Vec<_> = requests
                .iter()
                .map(|req| req["method"].as_str().unwrap())
                .collect();
            assert_eq!(
                methods,
                [
                    "initialize",
                    "notifications/initialized",
                    "tools/list",
                    "tools/call"
                ]
            );
            assert_eq!(count, 1);
            assert_eq!(requests.last(), Some(&call()));
        } else {
            assert_eq!(observed.tools, json!([]));
            assert!(observed.result.is_none());
            assert_eq!(
                observed.stderr.trim(),
                format!("ade-mcp: {SERVER}: no tools: the server is not on for this launch")
            );
            assert!(
                requests.is_empty(),
                "unselected relay contacted the server: {requests:?}"
            );
        }
        writeln!(
            std::io::stdout().lock(),
            "ORCH-7 os={} client=orchard-fake-client/1 entry=ade-mcp mode={mode} project={project} role=reader generation={generation} case={CASE} home_revision={revision} catalogue_revision={revision} launch_set_hash={} calls={count} selected={on} shutdown=complete",
            std::env::consts::OS,
            plan.recorded[HASH_KEY],
        ).unwrap();
    };

    save_switch(&data, "orchard", SERVER, Switch::On).unwrap();
    save_switch(&data, "grove", SERVER, Switch::Off).unwrap();
    run("orchard", "created", 7, &created, created_id, true);
    // Orchard is still on here, so grove cannot pass by sharing orchard's latest setting.
    run("grove", "created", 7, &created, created_id, false);
    run("orchard", "adopted", 7, &adopted, adopted_id, true);
    save_switch(&data, "orchard", SERVER, Switch::Off).unwrap();
    run("orchard", "created", 8, &created, created_id, false);

    save_switch(&data, "orchard", SERVER, Switch::On).unwrap();
    assert!(manifests.active(kept_id).unwrap().is_none());
    assert!(orchard_mcp::configured_entry(&kept).is_none());
    let (missing, selected) = attach("orchard", 7, &kept, kept_id, false);
    assert_eq!(selected, enabled);
    assert!(missing.spec.env.get(OsStr::new(ON_VARIABLE)).is_some());

    let owner_config = r#"[mcp_servers.orchard-tools]
command = "owner-orchard-tools"
"#;
    write(&kept.join("config.toml"), owner_config);
    let (collision, selected) = attach("orchard", 7, &kept, kept_id, false);
    assert_eq!(selected, McpAttach::Nothing);
    assert!(collision.spec.env.get(OsStr::new(ON_VARIABLE)).is_none());
    assert_eq!(
        fs::read_to_string(kept.join("config.toml")).unwrap(),
        owner_config
    );
}

struct OrchardInput {
    case: &'static str,
    script: &'static str,
    marker: &'static str,
}

impl OrchardInput {
    const RULE_PREFIX: &str = "ORCH-7 case: ";

    fn rule(case: &str) -> String {
        format!(
            "---\nroot: true\ntargets: [\"*\"]\ndescription: Orchard rule\nglobs: [\"**/*\"]\n---\n{}{case}\n",
            Self::RULE_PREFIX
        )
    }

    fn skill(&self) -> String {
        format!(
            "---\nname: marker\ndescription: Orchard marker\n---\n{}\n",
            self.case
        )
    }

    fn write_source(&self, tree: &Path) {
        write(&tree.join("rules/fruit.md"), &Self::rule(self.case));
        write(&tree.join("skills/marker/SKILL.md"), &self.skill());
        let helper = tree.join("skills/marker/helper.sh");
        write(&helper, self.script);
        ade_platform::set_permission_bits(&helper, 0o755).unwrap();
    }

    fn observe_installed(
        &self,
        paths: &dyn ade_platform::Paths,
        tree: &Path,
        home: &Path,
    ) -> Value {
        use std::{fs, process::Command};

        let rule = home.join("AGENTS.md");
        let skill = home.join("skills/marker");
        let installed = skill.join("helper.sh");
        let source = tree.join("skills/marker/helper.sh");
        for path in [&rule, &skill.join("SKILL.md"), &source, &installed] {
            assert!(
                path.canonicalize().unwrap() == *path,
                "synthetic file identity"
            );
            assert!(fs::symlink_metadata(path).unwrap().is_file());
        }
        assert!(paths.file_id(&source).unwrap() != paths.file_id(&installed).unwrap());
        assert!(fs::read(skill.join("SKILL.md")).unwrap() == self.skill().as_bytes());

        let rules = fs::read_to_string(rule).unwrap();
        let cases: Vec<_> = rules
            .lines()
            .filter_map(|line| line.strip_prefix(Self::RULE_PREFIX))
            .collect();
        let [case] = cases.as_slice() else {
            panic!("expected exactly one active orchard case");
        };
        assert!(*case == self.case, "active orchard case mismatch");

        for helper in [&source, &installed] {
            assert!(
                fs::read(helper).unwrap() == self.script.as_bytes(),
                "synthetic helper bytes mismatch"
            );
            assert_eq!(
                ade_platform::permission_bits(&fs::symlink_metadata(helper).unwrap()),
                0o755
            );
        }
        let output = Command::new(&installed)
            .current_dir(&skill)
            .env_clear()
            .output()
            .expect("run installed synthetic orchard helper");
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "synthetic helper failed"
        );
        let stdout = std::str::from_utf8(&output.stdout).unwrap();
        let marker = stdout
            .strip_suffix('\n')
            .expect("one newline-terminated marker");
        assert!(
            marker == self.marker,
            "installed orchard helper result mismatch"
        );
        json!({"case": case, "marker": marker})
    }
}

fn orchard_hosted_linux() -> bool {
    use std::{env, ffi::OsStr};

    // Replacing a live skill directory requires the platform's atomic exchange.
    if env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the native Rulesync and atomic exchange fixture needs Linux",
        );
        return false;
    }
    let actions = env::var_os("GITHUB_ACTIONS");
    let runner = env::var_os("RUNNER_ENVIRONMENT");
    let github_actions = actions.as_deref() == Some(OsStr::new("true"));
    let ci = env::var_os("CI").as_deref() == Some(OsStr::new("true"));
    if !(github_actions
        || env::var_os("GITHUB_RUN_ID").is_some()
        || (ci && (runner.is_some() || env::var_os("RUNNER_OS").is_some())))
    {
        ade_platform::fixture_fs::left_out(
            "the native Rulesync fixture needs a GitHub-hosted runner",
        );
        return false;
    }
    assert!(
        github_actions,
        "ORCH-7 MCP projection requires GITHUB_ACTIONS=true"
    );
    assert!(
        runner.as_deref() == Some(OsStr::new("github-hosted")),
        "ORCH-7 MCP projection requires a GitHub-hosted runner"
    );
    true
}

#[test]
fn orchard_projected_helper_and_case_reach_mcp_across_rollback() {
    use std::{
        env,
        ffi::{OsStr, OsString},
        fs,
        io::Write,
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    use ade_core::homes::{
        Approval, Client, Feature, Owner, Roots, Scope, StdFs, TargetId,
        activate::NoSeam,
        catalogue::SourceCatalogue,
        generate::{EngineGenerator, SkillImporter},
        journal::JournalStore,
        manifest::{Manifest, ManifestStore},
        project::{Approvals, Engine, OwnerRoot},
        projector::{Projector, StateName, StateStore},
        rows::{HomeClass, HomeSpec},
        rulesync::Runtime,
        running::{ClientHome, ProcessTable, Unreadable},
    };
    use ade_platform::PlatformConfig;
    use orchard_mcp::{ADDRESS_VAR, OrchardServer, SERVER, TOOL};

    // The fixture owns and joins each process before changing the active home.
    struct NoProcesses;
    impl ProcessTable for NoProcesses {
        fn pids(&self) -> Vec<u32> {
            Vec::new()
        }

        fn programs(&self, _pid: u32) -> Vec<PathBuf> {
            Vec::new()
        }

        fn variable(&self, _pid: u32, _name: &str) -> Result<Option<OsString>, Unreadable> {
            Ok(None)
        }
    }

    if !orchard_hosted_linux() {
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let paths = ade_platform::fake::test_paths(&root, "orch7mcp").unwrap();
    let owner = paths.home();
    let data = &paths.dirs().data;
    fs::create_dir_all(owner).unwrap();
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(root.clone()),
        instance_suffix: Some("orch7mcp".into()),
        paths_override: Some(Arc::clone(&paths)),
        ..PlatformConfig::default()
    })
    .unwrap();
    let node = env::split_paths(&env::var_os("PATH").unwrap())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("node"))
        .find(|candidate| candidate.is_file())
        .expect("Node on the hosted runner's PATH");
    let runtime = Runtime::new(
        node,
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../node_modules/rulesync")
            .canonicalize()
            .unwrap(),
    );
    let launcher = ade_core::ade_mcp::install_launcher(data, Path::new(CORE)).unwrap();
    let repo = SourceRepo::open(&*paths, &StdGit).unwrap();
    let source_commit = repo
        .revise(&Change {
            put: vec![
            (".rulesync/rules/fruit.md".into(), OrchardInput::rule("plain").into_bytes()),
            (
                "catalogue/mcp.jsonc".into(),
                json!({"mcpServers": {SERVER: {"url": format!("http://${{{ADDRESS_VAR}}}/mcp")}}})
                    .to_string()
                    .into_bytes(),
            ),
        ],
            remove: vec![],
            message: "Seed orchard projection and catalogue".into(),
        })
        .unwrap();
    let (catalogue_revision, catalogue) = catalogue_at_head(&*paths, &StdGit).unwrap().unwrap();
    assert_eq!(catalogue_revision, source_commit);
    assert_eq!(catalogue.servers.len(), 1);
    assert_eq!(catalogue.servers[0].name, SERVER);
    assert!(catalogue.servers[0].on);

    let account_id = "0193f0e8-1111-7222-8333-444455556666";
    let home = data.join("accounts/codex").join(account_id);
    fs::create_dir_all(&home).unwrap();
    let home_id = paths.file_id(&home).unwrap();
    assert_eq!(HomeKind::of(data, Some(&home)), HomeKind::WrittenByAde);

    let a = OrchardInput {
        case: "orch-7-a",
        script: "#!/bin/sh\nprintf '%s\\n' 'pear-7'\n",
        marker: "pear-7",
    };
    let b = OrchardInput {
        case: "orch-7-b",
        script: "#!/bin/sh\nprintf '%s\\n' 'plum-7'\n",
        marker: "plum-7",
    };
    let approved = root.join("approved");
    let tree = approved.join(".rulesync");
    a.write_source(&tree);
    let tree_id = paths.file_id(&tree).unwrap();
    let fs = StdFs::new(Arc::clone(&paths));
    let generator = EngineGenerator {
        engine: &Engine {
            platform: &platform,
            fs: &fs,
            runtime: &runtime,
            source: &repo,
        },
        account_id,
        client: Client::Codex,
        features: &[Feature::Rules, Feature::Skills, Feature::Mcp],
        owner_trees: &[OwnerRoot {
            tree: tree.clone(),
            approved,
        }],
        home: &HomeSpec {
            client: Client::Codex,
            class: HomeClass::Created,
            root: home.clone(),
            user_home: owner.to_owned(),
        },
        approvals: &Approvals {
            created_home_consent: true,
            ..Approvals::default()
        },
        data,
        canonical_home: &home,
        catalogue: &SourceCatalogue {
            paths: &*paths,
            git: &StdGit,
        },
        memory: false,
    };
    let store = data.join("projection");
    let manifests = ManifestStore::new(store.clone(), Arc::clone(&paths));
    let projector = Projector {
        account_id,
        generator_name: "rulesync@46.0.0",
        fs: &fs,
        paths: &*paths,
        roots: &Roots {
            home: home.clone(),
            user_home: owner.to_owned(),
        },
        manifests: &manifests,
        journal: &JournalStore::new(store.clone(), Arc::clone(&paths)),
        states: &StateStore::new(store, Arc::clone(&paths)),
        table: &NoProcesses,
        home: &ClientHome {
            client: Client::Codex,
            home: home.clone(),
            plain: owner.join(".codex"),
            programs: vec![],
        },
        live_generations: &|| 0,
        lock: &Mutex::new(()),
        generator: &generator,
        importer: &SkillImporter {
            fs: &fs,
            source: &repo,
            home: &home,
        },
        seam: &NoSeam,
    };
    let active = || manifests.active(account_id).unwrap().unwrap();
    let apply = || {
        assert_eq!(
            projector.apply(&source_commit).unwrap().state,
            StateName::Ok
        );
        let manifest = active();
        let (source, snapshot) = manifest.revision.split_once('+').unwrap();
        assert_eq!(source, source_commit);
        assert_eq!(snapshot.len(), 64);
        assert!(snapshot.bytes().all(|byte| byte.is_ascii_hexdigit()));
        manifest
    };

    let server = OrchardServer::bind();
    let address = server.address().to_string();
    let vars = Values(BTreeMap::from([(ADDRESS_VAR.to_owned(), address.clone())]));
    let run = |phase, project, generation, manifest: &Manifest, input: Option<&OrchardInput>| {
        assert_eq!(&active(), manifest);
        assert!(home.canonicalize().unwrap() == home && paths.file_id(&home).unwrap() == home_id);
        assert!(tree.canonicalize().unwrap() == tree && paths.file_id(&tree).unwrap() == tree_id);
        let entry = manifest
            .entry(&TargetId::key(
                home.join("config.toml").to_string_lossy(),
                &["mcp_servers", SERVER],
            ))
            .unwrap();
        assert_eq!(entry.scope, Scope::CreatedHome);
        assert_eq!(entry.approval, Approval::CreatedHomeConsent);
        assert_eq!(entry.owner, Owner::Ade);
        let entry = orchard_mcp::configured_entry(&home).expect("activated orchard entry");
        assert!(Path::new(entry["command"].as_str().unwrap()) == launcher.as_path());
        let projected = ade_core::mcp::projected_names(paths.clone(), account_id);
        assert_eq!(projected, [SERVER]);

        let mut account = account(&root, "orchard-fake-client", "sample-model");
        account.account_id = account_id.into();
        account.program = env::current_exe().unwrap();
        account.home = Some(home.clone());
        let dir = root.join(format!("{project}-{generation}"));
        let mut request = request(&root, &account, None, &dir);
        request.generation = generation;
        request.model = Some("sample-model");
        request.effort = Some("high");
        let mut plan = LaunchPlan::build_codex(request, Environment::new(), NOW).unwrap();
        assert!(plan.spec.env.get(OsStr::new("CODEX_HOME")) == Some(home.as_os_str()));
        assert_eq!(plan.generation.generation, generation);
        let attached = attach_for_project(
            &mut plan,
            data,
            project,
            &catalogue,
            Some(&catalogue_revision),
            None,
            &facts(&root, owner, Some(&home)),
            &projected,
            &dir,
            &vars,
        );
        let arguments = input.map(|input| input.observe_installed(&*paths, &tree, &home));
        let (observed, requests) =
            server.observe(|| orchard_mcp::run_observed_client(&plan.spec, arguments.as_ref()));
        if let Some(input) = input {
            assert_eq!(
                attached,
                McpAttach::Attached {
                    names: vec![SERVER.into()],
                    missing: vec![]
                }
            );
            assert_eq!(
                plan.spec.env.get(OsStr::new(ON_VARIABLE)),
                Some(OsStr::new(&on_value(&catalogue_revision, &[SERVER])))
            );
            assert_eq!(
                plan.spec.env.get(OsStr::new(ADDRESS_VAR)),
                Some(OsStr::new(&address))
            );
            assert_eq!(plan.recorded[HASH_KEY], hash_of(&catalogue.servers, None));
            assert_eq!(
                observed.tools,
                json!([{"name": TOOL, "inputSchema": {"type": "object"}}])
            );
            assert!(observed.stderr.is_empty());
            let expected = json!({"marker": input.marker, "case": input.case});
            assert!(
                observed.result
                    == Some(json!({
                        "content": [{"type": "text", "text": input.marker}],
                        "structuredContent": expected,
                    })),
                "orchard tool response mismatch at {phase}"
            );
            let methods: Vec<_> = requests
                .iter()
                .map(|req| req["method"].as_str().unwrap())
                .collect();
            assert_eq!(
                methods,
                [
                    "initialize",
                    "notifications/initialized",
                    "tools/list",
                    "tools/call"
                ]
            );
            assert!(
                *requests.last().unwrap()
                    == json!({
                        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                        "params": {"name": TOOL, "arguments": expected},
                    }),
                "orchard tool request mismatch at {phase}"
            );
        } else {
            assert_eq!(attached, McpAttach::Nothing);
            assert_eq!(plan.spec.env.get(OsStr::new(ON_VARIABLE)), None);
            assert_eq!(plan.spec.env.get(OsStr::new(ADDRESS_VAR)), None);
            assert_eq!(plan.recorded[HASH_KEY], hash_of([], None));
            assert_eq!(observed.tools, json!([]));
            assert!(observed.result.is_none());
            assert_eq!(
                observed.stderr.trim(),
                format!("ade-mcp: {SERVER}: no tools: the server is not on for this launch")
            );
            assert!(
                requests.is_empty(),
                "off project contacted the server at {phase}"
            );
        }
        writeln!(
            std::io::stdout().lock(),
            "ORCH-7 MCP projection phase={phase} match=true"
        )
        .unwrap();
    };

    save_switch(data, "orchard", SERVER, Switch::On).unwrap();
    save_switch(data, "grove", SERVER, Switch::Off).unwrap();
    let manifest_a = apply();
    run("initial-a", "orchard", 7, &manifest_a, Some(&a));
    run("disabled-project", "grove", 7, &manifest_a, None);

    b.write_source(&tree);
    let manifest_b = apply();
    assert!(manifest_b.n > manifest_a.n);
    assert_ne!(manifest_b.revision, manifest_a.revision);
    run("b", "orchard", 8, &manifest_b, Some(&b));

    let refused = projector.rollback(manifest_a.n).unwrap_err();
    assert_eq!(refused.reason, Reason::Source);
    assert_eq!(
        refused.item.as_deref(),
        Some("the owner's tree changed since this revision")
    );
    assert_eq!(active(), manifest_b);
    a.write_source(&tree);
    let rolled_back = projector.rollback(manifest_a.n).unwrap();
    assert_eq!(rolled_back.state, StateName::Ok);
    assert_eq!(rolled_back.pinned, [manifest_a.n]);
    let restored = active();
    assert!(restored.n > manifest_b.n);
    assert_eq!(restored.revision, manifest_a.revision);
    assert_eq!(restored.entries, manifest_a.entries);
    run("restored-a", "orchard", 9, &restored, Some(&a));

    save_switch(data, "orchard", SERVER, Switch::Off).unwrap();
    run("disabled-relaunch", "orchard", 10, &restored, None);
    assert_eq!(
        catalogue_at_head(&*paths, &StdGit).unwrap().unwrap().0,
        catalogue_revision
    );
}
