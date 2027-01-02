//! S11-a acceptance (docs/contracts/homes.md section 7): the generation engine reads only. Fixtures
//! are synthetic; nothing here reads an owner's home or Rulesync source.

use std::{
    collections::BTreeSet,
    fs,
    path::{MAIN_SEPARATOR_STR, Path, PathBuf},
    sync::Arc,
};

use ade_core::homes::{
    Approval, Client, Feature, HomeFs, Owner, ProjectionError, Reason, RecordingFs, Roots, Scope,
    StdFs, TargetId, TargetKind,
    detect::{self, DetectInput},
    drift::{self, DriftKind, State},
    hashing::{self, parse_document},
    manifest::{HandedTarget, Manifest, ManifestStore, adopted},
    plan::{self, Plan},
    project::{Approvals, Handover, Payload, Projection, TranslateRequest, translate},
    rows::{HomeClass, HomeSpec},
    snapshot,
    source::RefusedWhy,
};
use ade_platform::{HostOs, Paths, fake::test_paths, fixture_fs, host_os};
use serde_json::{Value, json};
use tempfile::TempDir;

/// An account id as ADE makes it: a UUID.
const ACCOUNT: &str = "0193f0e8-1111-7222-8333-444455556666";

/// The folders a manifest's scopes are read under: the home itself and the fake user's home.
fn roots_of(machine: &Machine, home: &HomeSpec) -> Roots {
    Roots {
        home: home.root.clone(),
        user_home: machine.home(),
    }
}

struct Machine {
    _dir: TempDir,
    root: PathBuf,
    paths: Arc<dyn Paths>,
    fs: StdFs,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = test_paths(&root, "homes1").unwrap();
        fs::create_dir_all(paths.home()).unwrap();
        let fs = StdFs::new(Arc::clone(&paths));
        Machine {
            _dir: dir,
            root,
            paths,
            fs,
        }
    }

    /// The fake OS user's home.
    fn home(&self) -> PathBuf {
        self.paths.home().to_owned()
    }

    fn created(&self, client: Client) -> HomeSpec {
        let root = self
            .paths
            .dirs()
            .data
            .join("accounts")
            .join(client.slug())
            .join(ACCOUNT);
        fs::create_dir_all(&root).unwrap();
        HomeSpec {
            client,
            class: HomeClass::Created,
            root,
            user_home: self.home(),
        }
    }

    fn plain(&self, client: Client) -> HomeSpec {
        HomeSpec {
            client,
            class: HomeClass::AdoptedPlain,
            root: self.home().join(client.plain_home()),
            user_home: self.home(),
        }
    }
}

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn plan_of(files: &[(&str, &str)], extra: Vec<Value>) -> Plan {
    let mut operations: Vec<Value> = files
        .iter()
        .map(|(path, feature)| {
            json!({"action": "write", "kind": "file", "feature": feature, "path": path})
        })
        .collect();
    operations.extend(extra);
    plan::read_document(
        &serde_json::to_vec(&json!({
            "success": true,
            "data": {"plan": {"version": 4, "operations": operations}}
        }))
        .unwrap(),
    )
    .unwrap()
}

const CLAUDE_JSON: &str = r#"{"mcpServers":{"alpha":{"command":"npx","args":["-y","alpha"],"env":{"TOKEN":"${ALPHA_TOKEN}"}},"beta":{"type":"http","url":"https://example.com/mcp","headers":{"Authorization":"Bearer ${BETA_TOKEN}"}}}}"#;
const CLAUDE_SETTINGS: &str = r#"{"$schema":"https://json.schemastore.org/claude-code-settings.json","hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo hi"}]}]}}"#;

const CLAUDE_FILES: [(&str, &str); 6] = [
    (".claude.json", "mcp"),
    (".claude/skills/demo/SKILL.md", "skills"),
    (".claude/skills/demo/helper.sh", "skills"),
    (".claude/settings.json", "hooks"),
    (".claude/CLAUDE.md", "rules"),
    (".claude/rules/second.md", "rules"),
];

fn claude_scratch(root: &Path) -> Plan {
    put(root, ".claude/CLAUDE.md", "Root rule body\n");
    put(root, ".claude/rules/second.md", "Second rule\n");
    put(
        root,
        ".claude/skills/demo/SKILL.md",
        "---\nname: demo\n---\nbody\n",
    );
    put(root, ".claude/skills/demo/helper.sh", "echo x\n");
    put(root, ".claude.json", CLAUDE_JSON);
    put(root, ".claude/settings.json", CLAUDE_SETTINGS);
    plan_of(&CLAUDE_FILES, vec![])
}

fn consent() -> Approvals {
    Approvals {
        created_home_consent: true,
        handovers: Vec::new(),
        hooks: Vec::new(),
    }
}

fn run(
    machine: &Machine,
    client: Client,
    scratch: &Path,
    plan: &Plan,
    home: &HomeSpec,
    approvals: &Approvals,
) -> Result<Projection, ProjectionError> {
    translate(
        &machine.fs,
        &TranslateRequest {
            account_id: ACCOUNT,
            client,
            features: &Feature::ALL,
            revision: "r1",
            scratch,
            plan,
            home,
            approvals,
            active: None,
        },
    )
}

/// The canonical form of `path` the engine names its targets by: on Windows without the `\\?\`
/// prefix that `std::fs::canonicalize` gives the test's folders.
fn canonical_text(machine: &Machine, path: &Path) -> String {
    machine
        .fs
        .canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// The targets as the root-relative text of their canonical identity, in the platform's own
/// separators; compare them with `native_set`.
fn shown(machine: &Machine, projection: &Projection, root: &Path) -> BTreeSet<String> {
    let root = canonical_text(machine, root);
    projection
        .targets
        .iter()
        .map(|target| {
            let id = target.id.to_string();
            id.strip_prefix(&root)
                .unwrap_or_else(|| panic!("{id} is not under {root}"))
                .to_owned()
        })
        .collect()
}

/// A path written with `/`, in the platform's own separator. A key path after ` [` stays as
/// written. A label that mixes separators never equals the result on Windows.
fn native(label: &str) -> String {
    match label.split_once(" [") {
        Some((path, key)) => format!("{} [{key}", path.replace('/', MAIN_SEPARATOR_STR)),
        None => label.replace('/', MAIN_SEPARATOR_STR),
    }
}

fn native_set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| native(item)).collect()
}

#[test]
fn a_claude_created_home_gets_exactly_the_rows_of_2_1() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let home = machine.created(Client::ClaudeCode);
    let projection = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();

    assert_eq!(
        shown(&machine, &projection, &home.root),
        native_set(&[
            "/CLAUDE.md",
            "/rules/second.md",
            "/skills/demo",
            "/.claude.json [mcpServers.alpha]",
            "/.claude.json [mcpServers.beta]",
            "/settings.json [hooks]",
        ])
    );
    for target in &projection.targets {
        assert_eq!(target.scope, Scope::CreatedHome);
        assert_eq!(target.approval, Approval::CreatedHomeConsent);
        assert!(target.listed.starts_with(&home.root));
    }
    let skill = projection
        .targets
        .iter()
        .find(|target| target.kind == TargetKind::Dir)
        .unwrap();
    // The files are written with the default mode; Windows files have no permission bits, so
    // the platform reads 0 there (`ade_platform::permission_bits`).
    let mode = if host_os() == HostOs::Windows {
        0
    } else {
        0o644
    };
    assert_eq!(
        skill.hash,
        hashing::dir_hash(&[
            hashing::FileDigest {
                path: "SKILL.md".into(),
                mode,
                sha256: hashing::sha256_hex(b"---\nname: demo\n---\nbody\n"),
            },
            hashing::FileDigest {
                path: "helper.sh".into(),
                mode,
                sha256: hashing::sha256_hex(b"echo x\n"),
            },
        ])
    );
    assert!(projection.left_to_writer.is_empty() && projection.deletions.is_empty());
}

#[test]
fn opencode2_projects_skills_and_rules_into_the_accounts_config() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    put(&scratch, ".config/opencode/AGENTS.md", "Root rule\n");
    put(
        &scratch,
        ".config/opencode/memories/style.md",
        "Style rule\n",
    );
    put(
        &scratch,
        ".config/opencode/skills/demo/SKILL.md",
        "---\nname: demo\n---\nSkill body\n",
    );
    put(
        &scratch,
        ".config/opencode/opencode.jsonc",
        r#"{"instructions":["~/.config/opencode/memories/style.md"]}"#,
    );
    let plan = plan_of(
        &[
            (".config/opencode/AGENTS.md", "rules"),
            (".config/opencode/memories/style.md", "rules"),
            (".config/opencode/skills/demo/SKILL.md", "skills"),
            (".config/opencode/opencode.jsonc", "rules"),
        ],
        vec![json!({
            "action": "write", "kind": "key", "feature": "rules",
            "path": ".config/opencode/opencode.jsonc", "keyPath": ["instructions"]
        })],
    );
    let home = machine.created(Client::OpenCode2);
    let projection = run(
        &machine,
        Client::OpenCode2,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();
    assert_eq!(
        shown(&machine, &projection, &home.root),
        native_set(&[
            "/config/opencode/AGENTS.md",
            "/config/opencode/memories/style.md",
            "/config/opencode/skills/demo",
            "/config/opencode/opencode.jsonc [instructions]",
        ])
    );
    assert!(projection.targets.iter().all(|target| {
        target.scope == Scope::CreatedHome && target.approval == Approval::CreatedHomeConsent
    }));
    let config = home.root.join("config/opencode");
    let instructions = projection
        .targets
        .iter()
        .find(|target| target.kind == TargetKind::Key)
        .unwrap();
    assert_eq!(
        instructions.payload,
        Payload::Key(json!([config.join("memories/style.md")]))
    );
    assert!(!machine.home().join(".config/opencode").exists());
}

#[test]
fn a_whole_mcp_servers_key_in_the_plan_becomes_one_target_per_server() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    put(&scratch, ".codex/AGENTS.md", "Root\n\nSecond\n");
    put(&scratch, ".agents/skills/demo/SKILL.md", "skill\n");
    put(
        &scratch,
        ".codex/config.toml",
        "[mcp_servers.alpha]\ncommand = \"npx\"\n\n[mcp_servers.alpha.env]\nTOKEN = \"${ALPHA_TOKEN}\"\n\n[mcp_servers.beta]\nurl = \"https://example.com/mcp\"\nbearer_token_env_var = \"BETA_TOKEN\"\n",
    );
    put(&scratch, ".codex/hooks.json", "{\"hooks\":{}}");
    let plan = plan_of(
        &[
            (".codex/config.toml", "mcp"),
            (".agents/skills/demo/SKILL.md", "skills"),
            (".codex/hooks.json", "hooks"),
            (".codex/AGENTS.md", "rules"),
        ],
        vec![json!({
            "action": "write", "kind": "key", "feature": "mcp",
            "path": ".codex/config.toml", "key": "mcp_servers", "keyPath": ["mcp_servers"]
        })],
    );
    let home = machine.created(Client::Codex);
    let projection = run(&machine, Client::Codex, &scratch, &plan, &home, &consent()).unwrap();

    assert_eq!(
        shown(&machine, &projection, &home.root),
        native_set(&[
            "/AGENTS.md",
            "/skills/demo",
            "/config.toml [mcp_servers.alpha]",
            "/config.toml [mcp_servers.beta]",
            "/hooks.json",
        ])
    );
    let alpha = projection
        .targets
        .iter()
        .find(|target| target.id.to_string().ends_with("[mcp_servers.alpha]"))
        .unwrap();
    assert_eq!(
        alpha.payload,
        Payload::Key(json!({"command": "npx", "env": {"TOKEN": "${ALPHA_TOKEN}"}}))
    );
}

#[test]
fn whole_file_outputs_yield_exactly_the_keys_of_their_rows() {
    let machine = Machine::new();

    // Qwen: `$schema` dropped, `mcpServers` per server, `hooks` whole.
    let scratch = machine.root.join("qwen");
    put(&scratch, ".qwen/QWEN.md", "root\n");
    put(
        &scratch,
        ".qwen/settings.json",
        r#"{"$schema":"x","mcpServers":{"alpha":{"command":"a"}},"hooks":{"SessionStart":[]}}"#,
    );
    let plan = plan_of(
        &[(".qwen/QWEN.md", "rules"), (".qwen/settings.json", "mcp")],
        vec![],
    );
    let home = machine.created(Client::QwenCode);
    let projection = run(
        &machine,
        Client::QwenCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();
    assert_eq!(
        shown(&machine, &projection, &home.root),
        native_set(&[
            "/QWEN.md",
            "/settings.json [mcpServers.alpha]",
            "/settings.json [hooks]"
        ])
    );

    // Antigravity: `mcp_config.json` per server and the `rulesync` key of `hooks.json`, in the
    // adopted plain home, where every row is user-shared except the skills.
    let scratch = machine.root.join("agy");
    put(&scratch, ".gemini/GEMINI.md", "root\n");
    put(&scratch, ".gemini/config/rules/second.md", "second\n");
    put(
        &scratch,
        ".gemini/antigravity-cli/skills/demo/SKILL.md",
        "s\n",
    );
    put(
        &scratch,
        ".gemini/config/mcp_config.json",
        r#"{"mcpServers":{"alpha":{"command":"a"},"beta":{"serverUrl":"https://example.com/mcp"}}}"#,
    );
    put(
        &scratch,
        ".gemini/config/hooks.json",
        r#"{"rulesync":{"SessionStart":[{"type":"command","command":"echo hi"}]}}"#,
    );
    let plan = plan_of(
        &[
            (".gemini/GEMINI.md", "rules"),
            (".gemini/config/rules/second.md", "rules"),
            (".gemini/antigravity-cli/skills/demo/SKILL.md", "skills"),
            (".gemini/config/mcp_config.json", "mcp"),
            (".gemini/config/hooks.json", "hooks"),
        ],
        vec![],
    );
    let plain = machine.plain(Client::Antigravity);
    // Nothing is handed over yet: everything is left to its writer, with the scope it would have.
    let preview = run(
        &machine,
        Client::Antigravity,
        &scratch,
        &plan,
        &plain,
        &Approvals::default(),
    )
    .unwrap();
    assert!(preview.targets.is_empty());
    let handovers: Vec<Handover> = preview
        .left_to_writer
        .iter()
        .map(|candidate| Handover {
            target: candidate.id.clone(),
            scope: candidate.scope,
        })
        .collect();
    let projection = run(
        &machine,
        Client::Antigravity,
        &scratch,
        &plan,
        &plain,
        &Approvals {
            created_home_consent: false,
            handovers,
            hooks: Vec::new(),
        },
    )
    .unwrap();
    let home = canonical_text(&machine, &machine.home());
    let scopes: BTreeSet<String> = projection
        .targets
        .iter()
        .map(|target| {
            let id = target.id.to_string();
            let below = id
                .strip_prefix(&home)
                .unwrap_or_else(|| panic!("{id} is not under {home}"));
            format!("{below} {}", target.scope.name())
        })
        .collect();
    assert_eq!(
        scopes,
        native_set(&[
            "/.gemini/GEMINI.md user_shared",
            "/.gemini/config/rules/second.md user_shared",
            "/.gemini/antigravity-cli/skills/demo adopted_home",
            "/.gemini/config/mcp_config.json [mcpServers.alpha] user_shared",
            "/.gemini/config/mcp_config.json [mcpServers.beta] user_shared",
            "/.gemini/config/hooks.json [rulesync] user_shared",
        ])
    );
    assert!(
        projection
            .targets
            .iter()
            .all(|target| target.approval == Approval::Handover)
    );

    // There is no created Antigravity home: no row has a place there.
    let created = machine.created(Client::Antigravity);
    let error = run(
        &machine,
        Client::Antigravity,
        &scratch,
        &plan,
        &created,
        &consent(),
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::NotApproved);
}

#[test]
fn an_adopted_home_keeps_the_one_server_handed_over_and_reports_the_other() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let plain = machine.plain(Client::ClaudeCode);
    let sidecar = PathBuf::from(canonical_text(&machine, &machine.home()))
        .join(".claude.json")
        .to_string_lossy()
        .into_owned();
    let alpha = TargetId::key(sidecar.clone(), &["mcpServers", "alpha"]);
    let beta = TargetId::key(sidecar.clone(), &["mcpServers", "beta"]);

    let handed = Approvals {
        created_home_consent: false,
        hooks: Vec::new(),
        handovers: vec![Handover {
            target: alpha.clone(),
            scope: Scope::PlainHomeSidecar,
        }],
    };
    let projection = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &handed,
    )
    .unwrap();
    assert_eq!(
        projection
            .targets
            .iter()
            .map(|target| (target.id.clone(), target.scope, target.approval))
            .collect::<Vec<_>>(),
        vec![(alpha.clone(), Scope::PlainHomeSidecar, Approval::Handover)]
    );
    let left: BTreeSet<TargetId> = projection
        .left_to_writer
        .iter()
        .map(|candidate| candidate.id.clone())
        .collect();
    assert!(left.contains(&beta));
    assert!(!left.contains(&alpha));
    // Every other generated target stays with its writer too.
    assert_eq!(left.len(), 5);

    // A handover that names another scope than the row's covers nothing.
    let wrong = Approvals {
        created_home_consent: false,
        hooks: Vec::new(),
        handovers: vec![Handover {
            target: alpha,
            scope: Scope::AdoptedHome,
        }],
    };
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &wrong,
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::NotApproved);
}

#[test]
fn a_created_home_needs_the_consent_for_created_homes() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let home = machine.created(Client::ClaudeCode);
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &Approvals::default(),
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::NotApproved);
}

#[test]
fn outputs_s11_does_not_project_stop_with_the_source_item_named() {
    let machine = Machine::new();
    let home = machine.created(Client::ClaudeCode);
    for (rel, item) in [
        (".claude/loop.md", "claudecode.channel: loop"),
        (".claude/output-styles/review.md", "rules/review.md"),
        (".claude/scheduled-tasks/nightly/SKILL.md", "skills/nightly"),
    ] {
        let scratch = machine.root.join(format!("scratch-{}", rel.len()));
        let mut files = CLAUDE_FILES.to_vec();
        claude_scratch(&scratch);
        put(&scratch, rel, "x\n");
        files.push((rel, "rules"));
        let error = run(
            &machine,
            Client::ClaudeCode,
            &scratch,
            &plan_of(&files, vec![]),
            &home,
            &consent(),
        )
        .unwrap_err();
        assert_eq!(error.reason, Reason::UnsupportedSource, "{rel}");
        assert!(error.item.unwrap().contains(item), "{rel}");
    }

    let scratch = machine.root.join("qwen");
    put(
        &scratch,
        ".qwen/settings.json",
        r#"{"mcp":{"allowed":["a"]}}"#,
    );
    let qwen = machine.created(Client::QwenCode);
    let error = run(
        &machine,
        Client::QwenCode,
        &scratch,
        &plan_of(&[(".qwen/settings.json", "mcp")], vec![]),
        &qwen,
        &consent(),
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::UnsupportedSource);
}

#[test]
fn a_literal_secret_a_link_and_a_stray_output_fail_with_their_reasons() {
    let machine = Machine::new();
    let home = machine.created(Client::ClaudeCode);

    // A literal value in an MCP env field: named by server, never logged.
    let scratch = machine.root.join("secret");
    let plan = claude_scratch(&scratch);
    put(
        &scratch,
        ".claude.json",
        r#"{"mcpServers":{"alpha":{"command":"a","env":{"TOKEN":"not-a-reference"}}}}"#,
    );
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap_err();
    assert_eq!(error, ProjectionError::new(Reason::LiteralSecret, "alpha"));
    assert!(!format!("{error:?} {error}").contains("not-a-reference"));

    // A symbolic link anywhere in the scratch tree.
    let scratch = machine.root.join("link");
    let plan = claude_scratch(&scratch);
    fs::write(machine.root.join("elsewhere.md"), "x").unwrap();
    fixture_fs::link_file(
        &machine.root.join("elsewhere.md"),
        &scratch.join(".claude/rules/linked.md"),
    )
    .unwrap();
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::Link);
    assert_eq!(error.item.as_deref(), Some(".claude/rules/linked.md"));

    // Outputs that are neither projected nor bookkeeping.
    let stray = |name: &str, setup: &dyn Fn(&Path), files: &[(&str, &str)]| {
        let scratch = machine.root.join(name);
        claude_scratch(&scratch);
        setup(&scratch);
        run(
            &machine,
            Client::ClaudeCode,
            &scratch,
            &plan_of(files, vec![]),
            &home,
            &consent(),
        )
        .unwrap_err()
    };
    let mut with_notes = CLAUDE_FILES.to_vec();
    with_notes.push((".claude/notes.md", "rules"));
    let error = stray(
        "notes",
        &|root| put(root, ".claude/notes.md", "n"),
        &with_notes,
    );
    assert_eq!(
        error,
        ProjectionError::new(Reason::UnexpectedOutput, ".claude/notes.md")
    );
    let error = stray(
        "unplanned",
        &|root| put(root, ".claude/rules/extra.md", "n"),
        &CLAUDE_FILES,
    );
    assert_eq!(error.reason, Reason::UnexpectedOutput);
    let error = stray(
        "missing",
        &|root| fs::remove_file(root.join(".claude/rules/second.md")).unwrap(),
        &CLAUDE_FILES,
    );
    assert_eq!(error.reason, Reason::UnexpectedOutput);
    let error = stray(
        "extra-key",
        &|root| put(root, ".claude.json", r#"{"mcpServers":{},"projects":{}}"#),
        &CLAUDE_FILES,
    );
    assert_eq!(error.reason, Reason::UnexpectedOutput);

    // The hooks lock file is bookkeeping: it stops nothing and is never projected.
    let scratch = machine.root.join("lock");
    let plan = claude_scratch(&scratch);
    put(&scratch, ".claude/.rulesync-hooks-lock.json", "{}");
    let projection = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();
    assert!(
        projection
            .targets
            .iter()
            .all(|target| !target.id.path.contains("rulesync-hooks-lock"))
    );
}

#[test]
fn a_target_behind_a_link_is_never_written_through() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let home = machine.created(Client::ClaudeCode);
    fs::create_dir_all(machine.root.join("shared-skills")).unwrap();
    fixture_fs::link_directory(
        &machine.root.join("shared-skills"),
        &home.root.join("skills"),
    )
    .unwrap();
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::Link);
}

#[test]
fn an_unknown_plan_version_stops_before_anything_is_read() {
    let error = plan::read_document(
        &serde_json::to_vec(&json!({
            "success": true,
            "data": {"plan": {"version": 5, "operations": []}}
        }))
        .unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::PlanVersion);
}

#[test]
fn a_target_the_active_manifest_lists_but_the_output_lacks_becomes_a_deletion() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let home = machine.created(Client::ClaudeCode);
    let first = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();
    let mut manifest = Manifest::from_projection(ACCOUNT, 1, "rulesync@46.0.0", &first);
    let gone = manifest.entries[0].clone();
    manifest
        .entries
        .push(ade_core::homes::manifest::ManifestEntry {
            path: home
                .root
                .join("rules/retired.md")
                .to_string_lossy()
                .into_owned(),
            kind: TargetKind::File,
            key_path: None,
            ..gone
        });
    let second = translate(
        &machine.fs,
        &TranslateRequest {
            account_id: ACCOUNT,
            client: Client::ClaudeCode,
            features: &Feature::ALL,
            revision: "r2",
            scratch: &scratch,
            plan: &plan,
            home: &home,
            approvals: &consent(),
            active: Some(&manifest),
        },
    )
    .unwrap();
    assert_eq!(second.deletions.len(), 1);
    assert!(
        second.deletions[0]
            .path
            .ends_with(&native("rules/retired.md"))
    );
}

/// Writes a projection into a fake created home the way S11-b will, to give the drift check live
/// targets that equal their manifest.
fn materialize(projection: &Projection) {
    for target in &projection.targets {
        match &target.payload {
            Payload::File { bytes, .. } => {
                fs::create_dir_all(target.listed.parent().unwrap()).unwrap();
                fs::write(&target.listed, bytes).unwrap();
            }
            Payload::Dir(files) => {
                for file in files {
                    let path = target.listed.join(&file.path);
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(path, &file.bytes).unwrap();
                }
            }
            Payload::Key(value) => {
                let mut document = fs::read(&target.listed)
                    .ok()
                    .and_then(|bytes| parse_document(&target.listed, &bytes))
                    .unwrap_or_else(|| json!({}));
                let key_path = target.id.key_path.as_ref().unwrap();
                let mut cursor = &mut document;
                for segment in &key_path[..key_path.len() - 1] {
                    cursor = cursor
                        .as_object_mut()
                        .unwrap()
                        .entry(segment.clone())
                        .or_insert_with(|| json!({}));
                }
                cursor
                    .as_object_mut()
                    .unwrap()
                    .insert(key_path.last().unwrap().clone(), value.clone());
                let text = if target.listed.extension().is_some_and(|ext| ext == "toml") {
                    toml::to_string(&document).unwrap()
                } else {
                    serde_json::to_string_pretty(&document).unwrap()
                };
                fs::write(&target.listed, text).unwrap();
            }
        }
    }
}

fn projected_home(machine: &Machine) -> (HomeSpec, Manifest) {
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let home = machine.created(Client::ClaudeCode);
    let projection = run(
        machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();
    materialize(&projection);
    let manifest = Manifest::from_projection(ACCOUNT, 1, "rulesync@46.0.0", &projection);
    (home, manifest)
}

#[test]
fn drift_check_100_skills_timing() {
    use std::io::Write;
    use std::time::Instant;

    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let home = machine.created(Client::ClaudeCode);
    let mut operations = Vec::new();
    for index in 0..100 {
        let path = format!(".claude/skills/skill-{index:03}/SKILL.md");
        put(
            &scratch,
            &path,
            "---\nname: synthetic\ndescription: synthetic\n---\nFixture skill body\n",
        );
        operations
            .push(json!({"action": "write", "kind": "file", "feature": "skills", "path": path}));
    }
    let plan = plan::read_document(
        &serde_json::to_vec(&json!({
            "success": true, "data": {"plan": {"version": 4, "operations": operations}}
        }))
        .unwrap(),
    )
    .unwrap();
    let projection = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();
    materialize(&projection);
    let manifest = Manifest::from_projection(ACCOUNT, 1, "rulesync@46.0.0", &projection);
    assert_eq!(manifest.entries.len(), 100);
    let roots = roots_of(&machine, &home);
    let started = std::env::var_os("CI").map(|_| Instant::now());
    let report = drift::check(&machine.fs, &roots, &manifest);
    let elapsed = started.map(|started| started.elapsed());
    assert_eq!(report.state, State::Ok);
    assert!(report.findings.is_empty());
    if let Some(elapsed) = elapsed {
        writeln!(
            std::io::stdout(),
            "ADE-198 drift_check_100_skills_timing: {} microseconds",
            elapsed.as_micros()
        )
        .unwrap();
    }
}

#[test]
fn drift_check_agrees_with_the_manifest_and_reports_what_changed() {
    let machine = Machine::new();
    let (home, manifest) = projected_home(&machine);
    let report = drift::check(&machine.fs, &roots_of(&machine, &home), &manifest);
    assert_eq!(report.findings, vec![]);
    assert_eq!(report.state, State::Ok);

    // A changed rule, a removed key, a removed skill file and a target replaced by a link.
    fs::write(home.root.join("rules/second.md"), "edited by someone\n").unwrap();
    fs::remove_file(home.root.join("CLAUDE.md")).unwrap();
    let mut settings: Value =
        serde_json::from_slice(&fs::read(home.root.join("settings.json")).unwrap()).unwrap();
    settings.as_object_mut().unwrap().remove("hooks");
    fs::write(home.root.join("settings.json"), settings.to_string()).unwrap();
    fs::remove_file(home.root.join("skills/demo/helper.sh")).unwrap();
    let report = drift::check(&machine.fs, &roots_of(&machine, &home), &manifest);
    assert_eq!(report.state, State::Paused);
    let by_path = |suffix: &str| {
        report
            .findings
            .iter()
            .find(|finding| finding.target.to_string().contains(&native(suffix)))
            .unwrap_or_else(|| panic!("no finding for {suffix}"))
    };
    assert_eq!(by_path("rules/second.md").drift, DriftKind::Changed);
    assert!(by_path("rules/second.md").found.is_some());
    assert_eq!(by_path("CLAUDE.md").drift, DriftKind::Removed);
    assert_eq!(by_path("[hooks]").drift, DriftKind::Removed);
    assert_eq!(by_path("skills/demo").drift, DriftKind::Changed);
    assert_eq!(report.findings.len(), 4);

    // The target itself becomes a link: treated as removed, and never followed.
    fs::remove_file(home.root.join("rules/second.md")).unwrap();
    fs::write(machine.root.join("elsewhere.md"), "other\n").unwrap();
    fixture_fs::link_file(
        &machine.root.join("elsewhere.md"),
        &home.root.join("rules/second.md"),
    )
    .unwrap();
    let report = drift::check(&machine.fs, &roots_of(&machine, &home), &manifest);
    let finding = report
        .findings
        .iter()
        .find(|finding| finding.target.path.ends_with(&native("rules/second.md")))
        .unwrap();
    assert_eq!(finding.drift, DriftKind::Removed);
    assert_eq!(finding.links.len(), 1);
}

#[test]
fn an_env_file_and_a_link_in_a_skill_directory_pause_it_by_name_and_are_never_opened() {
    let machine = Machine::new();
    let (home, manifest) = projected_home(&machine);
    let skill = home.root.join("skills/demo");
    fs::write(skill.join(".env"), "TOKEN=hunter2\n").unwrap();
    fs::write(machine.root.join("outside-secret.txt"), "hunter3\n").unwrap();
    fixture_fs::link_file(
        &machine.root.join("outside-secret.txt"),
        &skill.join("notes.md"),
    )
    .unwrap();

    let traced = RecordingFs::new(StdFs::new(Arc::clone(&machine.paths)));
    let report = drift::check(&traced, &roots_of(&machine, &home), &manifest);

    assert_eq!(report.state, State::Paused);
    assert_eq!(report.findings.len(), 1);
    let finding = &report.findings[0];
    assert!(finding.target.path.ends_with(&native("skills/demo")));
    assert_eq!(finding.drift, DriftKind::Blocked);
    assert_eq!(
        finding
            .refused
            .iter()
            .map(|refusal| refusal.name.as_str())
            .collect::<Vec<_>>(),
        vec![".env"]
    );
    assert_eq!(finding.links, vec!["notes.md".to_owned()]);
    assert_eq!(finding.found, None);

    // The file-access trace: neither entry, nor the link's target, was opened.
    let opened = traced.opened();
    assert!(!opened.is_empty(), "the other targets were read");
    for path in &opened {
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(
            name != ".env" && name != "notes.md" && name != "outside-secret.txt",
            "opened {path:?}"
        );
    }
}

#[test]
fn the_credential_guard_runs_before_every_hash() {
    let machine = Machine::new();
    let home = machine.home();
    for name in [
        ".credentials.json",
        "auth.json",
        ".env.local",
        "id_rsa",
        "x.pem",
    ] {
        fs::write(home.join(name), "secret").unwrap();
    }
    let traced = RecordingFs::new(StdFs::new(Arc::clone(&machine.paths)));
    for name in [
        ".credentials.json",
        "auth.json",
        ".env.local",
        "id_rsa",
        "x.pem",
    ] {
        let probe = hashing::probe_file(&traced, &home, &home.join(name));
        assert!(
            matches!(probe, hashing::Probe::Blocked { .. }),
            "{name} was not refused"
        );
    }
    assert!(traced.opened().is_empty());

    // An ordinary name whose resolved target is a credential file: the link is refused as a link,
    // and a path whose parent resolves to a credential name is refused by the resolved name.
    fs::write(home.join("ok.json"), "{}").unwrap();
    assert!(matches!(
        hashing::probe_file(&traced, &home, &home.join("ok.json")),
        hashing::Probe::Present { .. }
    ));
    fixture_fs::link_file(&home.join("auth.json"), &home.join("innocent.md")).unwrap();
    assert_eq!(
        hashing::probe_file(&traced, &home, &home.join("innocent.md")),
        hashing::Probe::Link
    );
    assert!(
        traced
            .opened()
            .iter()
            .all(|path| path.file_name().unwrap() == "ok.json")
    );
}

#[test]
fn the_adopted_manifest_records_live_hashes_of_the_handed_over_targets() {
    let machine = Machine::new();
    let plain = machine.plain(Client::ClaudeCode);
    put(&plain.root, "CLAUDE.md", "mine\n");
    put(&machine.home(), ".claude.json", CLAUDE_JSON);
    let home = PathBuf::from(canonical_text(&machine, &machine.home()));
    let adopted_home = PathBuf::from(canonical_text(&machine, &plain.root));
    let handed = vec![
        HandedTarget {
            id: TargetId::file(adopted_home.join("CLAUDE.md").to_string_lossy()),
            kind: TargetKind::File,
            scope: Scope::AdoptedHome,
        },
        HandedTarget {
            id: TargetId::key(
                home.join(".claude.json").to_string_lossy(),
                &["mcpServers", "alpha"],
            ),
            kind: TargetKind::Key,
            scope: Scope::PlainHomeSidecar,
        },
    ];
    let manifest = adopted(
        &machine.fs,
        &roots_of(&machine, &plain),
        "a2",
        "abc",
        "rulesync@46.0.0",
        &handed,
    )
    .unwrap();
    assert_eq!(manifest.n, 0);
    assert_eq!(manifest.entries[0].hash, hashing::sha256_hex(b"mine\n"));
    assert_eq!(
        manifest.entries[1].hash,
        hashing::value_hash(
            &serde_json::from_str::<Value>(CLAUDE_JSON).unwrap()["mcpServers"]["alpha"]
        )
    );
    assert!(
        manifest
            .entries
            .iter()
            .all(|entry| entry.owner == Owner::Ade && entry.approval == Approval::Handover)
    );

    // A target that is not there cannot be recorded.
    let missing = vec![HandedTarget {
        id: TargetId::file(adopted_home.join("rules").join("none.md").to_string_lossy()),
        kind: TargetKind::File,
        scope: Scope::AdoptedHome,
    }];
    assert!(
        adopted(
            &machine.fs,
            &roots_of(&machine, &plain),
            "a2",
            "abc",
            "rulesync@46.0.0",
            &missing
        )
        .is_err()
    );
}

#[test]
fn manifests_are_stored_atomically_and_pruned_to_five() {
    let machine = Machine::new();
    let (_, manifest) = projected_home(&machine);
    let store = ManifestStore::new(
        machine.paths.dirs().data.join("projection"),
        Arc::clone(&machine.paths),
    );
    for n in 0..8 {
        store
            .write(&Manifest {
                n,
                ..manifest.clone()
            })
            .unwrap();
    }
    assert_eq!(store.list(ACCOUNT).unwrap(), (0..8).collect::<Vec<_>>());
    assert_eq!(store.active(ACCOUNT).unwrap().unwrap().n, 7);
    assert_eq!(store.read(ACCOUNT, 2).unwrap().n, 2);
    // Rewriting an existing manifest is refused: the commit point is written once.
    assert!(
        store
            .write(&Manifest {
                n: 3,
                ..manifest.clone()
            })
            .is_err()
    );
    // A rollback names manifest 1; the last five are kept besides.
    assert_eq!(store.prune(ACCOUNT, &[1]).unwrap(), vec![0, 2]);
    assert_eq!(store.list(ACCOUNT).unwrap(), vec![1, 3, 4, 5, 6, 7]);
    let text = fs::read_to_string(
        machine
            .paths
            .dirs()
            .data
            .join("projection")
            .join(ACCOUNT)
            .join("7.json"),
    )
    .unwrap();
    assert!(
        !text.contains("Root rule body"),
        "a manifest holds hashes, never content"
    );
}

// Detection (1.3) fixtures.

fn link_dir(target: &Path, link: &Path) {
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    fixture_fs::link_directory(target, link).unwrap();
}

struct Reference {
    machine: Machine,
}

impl Reference {
    /// A synthetic version of the setup of section 6: a central Rulesync folder whose
    /// configuration has no `global` key, the plain homes, and homes made by another manager that
    /// link into them.
    fn new() -> Self {
        let machine = Machine::new();
        let home = machine.home();
        put(
            &home,
            ".config/rulesync/rulesync.jsonc",
            r#"{
              // the owner's wrapper chooses global mode on its command line
              "targets": ["claudecode", "codexcli", "qwencode", "opencode", "antigravity-cli"],
              "features": ["rules", "skills", "mcp"],
              "delete": false,
              "preserveUnownedHooks": true,
            }"#,
        );
        put(
            &home,
            ".config/rulesync/.rulesync/rules/overview.md",
            "private rule text\n",
        );
        put(&home, ".claude/CLAUDE.md", "plain rules\n");
        put(&home, ".claude/rules/a.md", "a\n");
        put(&home, ".claude/skills/s1/SKILL.md", "s1\n");
        put(&home, ".claude/settings.json", "{}");
        put(&home, ".claude.json", "{}");
        put(&home, ".codex/AGENTS.md", "codex rules\n");
        put(&home, ".codex/config.toml", "");
        put(&home, ".codex/hooks.json", "{}");
        put(&home, ".agents/skills/s2/SKILL.md", "s2\n");
        put(&home, ".qwen/QWEN.md", "qwen\n");
        put(&home, ".qwen/settings.json", "{}");
        put(&home, ".qwen/skills/s3/SKILL.md", "s3\n");
        put(&home, ".gemini/GEMINI.md", "gemini\n");
        put(&home, ".gemini/config/mcp_config.json", "{}");
        put(&home, ".gemini/config/rules/r.md", "r\n");
        put(&home, ".gemini/antigravity-cli/skills/s4/SKILL.md", "s4\n");
        // A Claude Code profile of another manager: links into the plain home, its own files.
        let profile = home.join("manager/claude1");
        link_dir(&home.join(".claude/skills"), &profile.join("skills"));
        link_dir(&home.join(".claude/rules"), &profile.join("rules"));
        put(&profile, "CLAUDE.md", "own\n");
        put(&profile, "settings.json", "{}");
        put(&profile, ".claude.json", "{}");
        // A Codex account home: `AGENTS.md` links into the plain home, the rest is its own.
        let codex = home.join("manager/codex1");
        fs::create_dir_all(&codex).unwrap();
        fixture_fs::link_file(&home.join(".codex/AGENTS.md"), &codex.join("AGENTS.md")).unwrap();
        put(&codex, "config.toml", "");
        put(&codex, "hooks.json", "{}");
        put(&codex, "skills/s9/SKILL.md", "s9\n");
        Reference { machine }
    }

    fn homes(&self) -> Vec<HomeSpec> {
        let m = &self.machine;
        let home = m.home();
        let other = |client, rel: &str| HomeSpec {
            client,
            class: HomeClass::AdoptedOther,
            root: home.join(rel),
            user_home: home.clone(),
        };
        vec![
            m.plain(Client::ClaudeCode),
            m.plain(Client::Codex),
            m.plain(Client::QwenCode),
            m.plain(Client::Antigravity),
            other(Client::ClaudeCode, "manager/claude1"),
            other(Client::Codex, "manager/codex1"),
        ]
    }
}

fn detection(
    machine: &Machine,
    fs: &dyn HomeFs,
    homes: &[HomeSpec],
    extra: &[PathBuf],
) -> detect::Detection {
    let home = machine.home();
    detect::detect(&DetectInput {
        fs,
        user_home: &home,
        xdg_config_home: None,
        extra_source_dirs: extra,
        homes,
        manifests: &[],
    })
}

fn find<'a>(
    detection: &'a detect::Detection,
    home: &Path,
    suffix: &str,
) -> &'a detect::Attribution {
    detection
        .home(home)
        .unwrap()
        .targets
        .iter()
        .find(|target| target.id.to_string().ends_with(&native(suffix)))
        .unwrap_or_else(|| panic!("no target {suffix} in {home:?}"))
}

#[test]
fn a_rulesync_source_without_global_attributes_the_plain_homes_and_the_linked_profiles() {
    let reference = Reference::new();
    let machine = &reference.machine;
    let home = machine.home();
    let traced = RecordingFs::new(StdFs::new(Arc::clone(&machine.paths)));
    let homes = reference.homes();
    let found = detection(machine, &traced, &homes, &[]);

    // The source: the configuration's listed keys only.
    assert_eq!(found.sources.len(), 1);
    let source = &found.sources[0];
    assert_eq!(source.global, None);
    assert_eq!(source.delete, Some(false));
    assert_eq!(source.preserve_unowned_hooks, Some(true));
    assert_eq!(
        source.features,
        vec![Feature::Rules, Feature::Skills, Feature::Mcp]
    );
    assert_eq!(
        source.targets,
        vec![
            Client::ClaudeCode,
            Client::Codex,
            Client::QwenCode,
            Client::OpenCode2,
            Client::Antigravity,
        ]
    );

    let claude = home.join(".claude");
    for (suffix, scope) in [
        ("/.claude/CLAUDE.md", Scope::AdoptedHome),
        ("/.claude/rules/a.md", Scope::AdoptedHome),
        ("/.claude/skills/s1", Scope::AdoptedHome),
        ("/.claude.json [mcpServers]", Scope::PlainHomeSidecar),
    ] {
        let target = find(&found, &claude, suffix);
        assert_eq!(target.owner, Owner::External, "{suffix}");
        assert_eq!(target.scope, scope, "{suffix}");
        assert!(target.evidence[0].contains("Rulesync source"), "{suffix}");
    }
    // `hooks` is not in the source's features: nobody claims it.
    assert_eq!(
        find(&found, &claude, "/.claude/settings.json [hooks]").owner,
        Owner::Unknown
    );

    let codex = home.join(".codex");
    assert_eq!(
        find(&found, &codex, "/.codex/AGENTS.md").owner,
        Owner::External
    );
    assert_eq!(
        find(&found, &codex, "/.codex/config.toml [mcp_servers]").owner,
        Owner::External
    );
    let shared = find(&found, &codex, "/.agents/skills/s2");
    assert_eq!(
        (shared.owner, shared.scope),
        (Owner::External, Scope::UserShared)
    );
    assert_eq!(
        find(&found, &codex, "/.codex/hooks.json").owner,
        Owner::Unknown
    );

    let qwen = home.join(".qwen");
    assert_eq!(
        find(&found, &qwen, "/.qwen/skills/s3").owner,
        Owner::External
    );
    let agy = home.join(".gemini/antigravity-cli");
    for (suffix, scope) in [
        ("/.gemini/GEMINI.md", Scope::UserShared),
        ("/.gemini/config/rules/r.md", Scope::UserShared),
        (
            "/.gemini/config/mcp_config.json [mcpServers]",
            Scope::UserShared,
        ),
        ("/.gemini/antigravity-cli/skills/s4", Scope::AdoptedHome),
    ] {
        let target = find(&found, &agy, suffix);
        assert_eq!(
            (target.owner, target.scope),
            (Owner::External, scope),
            "{suffix}"
        );
    }

    // The profile: linked targets are the plain home's, external; its own files are unclaimed.
    let profile = home.join("manager/claude1");
    for suffix in ["/.claude/skills/s1", "/.claude/rules/a.md"] {
        let target = find(&found, &profile, suffix);
        assert_eq!(target.owner, Owner::External, "{suffix}");
        assert!(
            target
                .evidence
                .iter()
                .any(|line| line.starts_with("link into the home")),
            "{suffix}"
        );
    }
    for suffix in [
        "/claude1/CLAUDE.md",
        "/claude1/settings.json [hooks]",
        "/claude1/.claude.json [mcpServers]",
    ] {
        assert_eq!(
            find(&found, &profile, suffix).owner,
            Owner::Unknown,
            "{suffix}"
        );
    }
    let account = home.join("manager/codex1");
    assert_eq!(
        find(&found, &account, "/.codex/AGENTS.md").owner,
        Owner::External
    );
    for suffix in [
        "/codex1/config.toml [mcp_servers]",
        "/codex1/hooks.json",
        "/codex1/skills/s9",
    ] {
        assert_eq!(
            find(&found, &account, suffix).owner,
            Owner::Unknown,
            "{suffix}"
        );
    }

    // The trace: the input tree and every skill file stayed closed. Only the configuration, the
    // root rules files (one fixed line) and the MCP maps of the homes (server names) were opened.
    for path in traced.opened() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            [
                "rulesync.jsonc",
                "CLAUDE.md",
                "AGENTS.md",
                "QWEN.md",
                "GEMINI.md",
                // The names of the servers in the user-scope MCP maps (1.3).
                ".claude.json",
                "config.toml",
                "settings.json",
                "mcp_config.json"
            ]
            .contains(&name.as_str()),
            "opened {path:?}"
        );
        assert!(
            !path
                .components()
                .any(|part| part.as_os_str() == ".rulesync")
        );
    }
}

#[test]
fn a_project_mode_source_whose_output_root_is_the_home_attributes_the_paths_in_client_homes() {
    let machine = Machine::new();
    let home = machine.home();
    put(
        &home,
        "tools/rulesync.jsonc",
        r#"{"global": false, "targets": ["codexcli"], "features": ["skills", "hooks", "mcp", "rules"], "outputRoots": [".."]}"#,
    );
    fs::create_dir_all(home.join("tools/.rulesync")).unwrap();
    put(&home, ".codex/config.toml", "");
    put(&home, ".codex/hooks.json", "{}");
    put(&home, ".codex/AGENTS.md", "own\n");
    put(&home, ".agents/skills/s2/SKILL.md", "s2\n");
    let homes = [machine.plain(Client::Codex)];
    let found = detection(&machine, &machine.fs, &homes, &[home.join("tools")]);

    assert_eq!(found.sources.len(), 1);
    assert_eq!(found.sources[0].output_roots, vec![home.clone()]);
    let codex = home.join(".codex");
    assert_eq!(
        find(&found, &codex, "/.codex/config.toml [mcp_servers]").owner,
        Owner::External
    );
    assert_eq!(
        find(&found, &codex, "/.codex/hooks.json").owner,
        Owner::External
    );
    assert_eq!(
        find(&found, &codex, "/.agents/skills/s2").owner,
        Owner::External
    );
    // Project mode writes `AGENTS.md` at the root, not into the client home.
    assert_eq!(
        find(&found, &codex, "/.codex/AGENTS.md").owner,
        Owner::Unknown
    );
}

#[test]
fn a_fence_line_and_a_hooks_lock_file_attribute_their_files() {
    let machine = Machine::new();
    let home = machine.home();
    put(
        &home,
        ".claude/CLAUDE.md",
        "<!-- Generated by Rulesync -->\nbody\n",
    );
    put(&home, ".claude/settings.json", "{}");
    put(&home, ".claude/.rulesync-hooks-lock.json", "{}");
    put(
        &home,
        ".codex/AGENTS.md",
        "plain text that names Rulesync\n",
    );
    put(&home, ".codex/hooks.json", "{}");
    let homes = [
        machine.plain(Client::ClaudeCode),
        machine.plain(Client::Codex),
    ];
    let traced = RecordingFs::new(StdFs::new(Arc::clone(&machine.paths)));
    let found = detection(&machine, &traced, &homes, &[]);

    let claude = home.join(".claude");
    let fenced = find(&found, &claude, "/.claude/CLAUDE.md");
    assert_eq!(fenced.owner, Owner::External);
    assert!(fenced.evidence[0].contains("fence"));
    let hooks = find(&found, &claude, "/.claude/settings.json [hooks]");
    assert_eq!(hooks.owner, Owner::External);
    assert!(hooks.evidence[0].contains(".rulesync-hooks-lock.json"));
    let codex = home.join(".codex");
    assert_eq!(
        find(&found, &codex, "/.codex/AGENTS.md").owner,
        Owner::Unknown
    );
    assert_eq!(
        find(&found, &codex, "/.codex/hooks.json").owner,
        Owner::Unknown
    );
    // The lock file is looked up by name and never opened.
    assert!(
        traced
            .opened()
            .iter()
            .all(|path| path.file_name().unwrap() != ".rulesync-hooks-lock.json")
    );
}

#[test]
fn what_ade_already_owns_is_reported_as_ours() {
    let machine = Machine::new();
    let (home, manifest) = projected_home(&machine);
    let homes = [home.clone()];
    let found = detect::detect(&DetectInput {
        fs: &machine.fs,
        user_home: &machine.home(),
        xdg_config_home: None,
        extra_source_dirs: &[],
        homes: &homes,
        manifests: &[&manifest],
    });
    let report = found.home(&home.root).unwrap();
    // Every target the manifest lists is ADE's, one by one.
    for entry in &manifest.entries {
        let id = entry.id();
        let target = report
            .targets
            .iter()
            .find(|target| target.id == id)
            .unwrap_or_else(|| panic!("no attribution for {id}"));
        assert_eq!(target.owner, Owner::Ade, "{id}");
    }
    // A map the manifest lists server by server is not ADE's as a whole: the owner's other
    // servers in it stay theirs.
    let map = report
        .targets
        .iter()
        .find(|target| {
            target
                .id
                .to_string()
                .ends_with(&native("/.claude.json [mcpServers]"))
        })
        .expect("the server map");
    assert_ne!(map.owner, Owner::Ade);
    assert!(report.targets.iter().any(
        |target| target.id.to_string().ends_with("[mcpServers.alpha]")
            && target.owner == Owner::Ade
    ));
}

#[test]
fn a_foreign_profile_linked_to_an_ade_target_is_external_whatever_the_manifest_says() {
    let machine = Machine::new();
    let (home, manifest) = projected_home(&machine);
    // Another manager's profile: its rules directory is a link into ADE's created home.
    let foreign = machine.home().join("manager/claude9");
    fs::create_dir_all(&foreign).unwrap();
    link_dir(&home.root.join("rules"), &foreign.join("rules"));
    let other = HomeSpec {
        client: Client::ClaudeCode,
        class: HomeClass::AdoptedOther,
        root: foreign.clone(),
        user_home: machine.home(),
    };
    let homes = [home.clone(), other];
    let found = detect::detect(&DetectInput {
        fs: &machine.fs,
        user_home: &machine.home(),
        xdg_config_home: None,
        extra_source_dirs: &[],
        homes: &homes,
        manifests: &[&manifest],
    });
    let target = find(&found, &foreign, "/rules/second.md");
    assert_eq!(target.owner, Owner::External);
    assert!(
        target
            .evidence
            .iter()
            .any(|line| line.starts_with("link into the home"))
    );
}

#[test]
fn global_and_output_roots_are_read_as_rulesync_resolves_them() {
    let machine = Machine::new();
    let home = machine.home();
    put(&home, ".claude/CLAUDE.md", "plain\n");
    put(&home, ".claude/skills/s1/SKILL.md", "s1\n");
    put(&home, ".codex/AGENTS.md", "plain\n");
    put(&home, ".codex/config.toml", "");
    put(&home, ".agents/skills/s2/SKILL.md", "s2\n");
    let homes = [
        machine.plain(Client::ClaudeCode),
        machine.plain(Client::Codex),
    ];
    let claude = home.join(".claude");
    let codex = home.join(".codex");

    // `global: true` with output roots: the roots do not apply, the plain homes are written.
    put(
        &home,
        "global/rulesync.jsonc",
        r#"{"global": true, "targets": ["claudecode"], "features": ["rules"], "outputRoots": ["../elsewhere"]}"#,
    );
    fs::create_dir_all(home.join("global/.rulesync")).unwrap();
    let found = detection(&machine, &machine.fs, &homes, &[home.join("global")]);
    assert_eq!(
        find(&found, &claude, "/.claude/CLAUDE.md").owner,
        Owner::External
    );

    // A map of roots by target: each target is read under its own roots only. Codex's root is
    // the home; Claude Code's is a folder that holds neither client home.
    fs::remove_dir_all(home.join("global")).unwrap();
    put(
        &home,
        "map/rulesync.jsonc",
        r#"{"global": false, "targets": ["claudecode", "codexcli"], "features": ["skills"],
            "outputRoots": {"codexcli": [".."], "claudecode": ["../elsewhere"]}}"#,
    );
    fs::create_dir_all(home.join("map/.rulesync")).unwrap();
    let found = detection(&machine, &machine.fs, &homes, &[home.join("map")]);
    assert_eq!(
        find(&found, &codex, "/.agents/skills/s2").owner,
        Owner::External
    );
    assert_eq!(
        find(&found, &claude, "/.claude/skills/s1").owner,
        Owner::Unknown
    );

    // A plain list of roots applies to every target.
    fs::remove_dir_all(home.join("map")).unwrap();
    put(
        &home,
        "list/rulesync.jsonc",
        r#"{"global": false, "targets": ["claudecode", "codexcli"], "features": ["skills"],
            "outputRoots": [".."]}"#,
    );
    fs::create_dir_all(home.join("list/.rulesync")).unwrap();
    let found = detection(&machine, &machine.fs, &homes, &[home.join("list")]);
    assert_eq!(
        find(&found, &claude, "/.claude/skills/s1").owner,
        Owner::External
    );
    assert_eq!(
        find(&found, &codex, "/.agents/skills/s2").owner,
        Owner::External
    );
}

#[test]
fn antigravity_project_rows_are_attributed_where_they_land_in_a_home() {
    let machine = Machine::new();
    let home = machine.home();
    put(&home, ".agents/skills/s2/SKILL.md", "s2\n");
    put(&home, ".codex/config.toml", "");
    put(
        &home,
        "tools/rulesync.jsonc",
        r#"{"global": false, "targets": ["antigravity-cli"], "features": ["skills"], "outputRoots": [".."]}"#,
    );
    fs::create_dir_all(home.join("tools/.rulesync")).unwrap();
    let homes = [
        machine.plain(Client::Antigravity),
        machine.plain(Client::Codex),
    ];
    let found = detection(&machine, &machine.fs, &homes, &[home.join("tools")]);
    // Antigravity's project layout puts its skills in `.agents/skills`, the folder the plain
    // Codex home shares: the row is attributed there, with the target named in the evidence.
    let shared = find(&found, &home.join(".codex"), "/.agents/skills/s2");
    assert_eq!(shared.owner, Owner::External);
    assert!(shared.evidence[0].contains("antigravity-cli"));
}

// The owner's-tree snapshot (1.6).

fn owner_fixture(machine: &Machine) -> PathBuf {
    let tree = machine.home().join(".config/rulesync/.rulesync");
    put(&tree, "rules/overview.md", "---\nroot: true\n---\nrules\n");
    put(
        &tree,
        "rules/loop.md",
        "---\nclaudecode:\n  channel: loop\n---\nx\n",
    );
    put(&tree, "rules/notes.txt", "not a rule\n");
    put(
        &tree,
        "skills/demo/SKILL.md",
        "---\nname: demo\n---\nbody\n",
    );
    put(&tree, "skills/demo/run.sh", "echo\n");
    // A skill that holds credential files is left out whole, listed by its name.
    put(
        &tree,
        "skills/keys/SKILL.md",
        "---\nname: keys\n---\nbody\n",
    );
    put(&tree, "skills/keys/.env", "TOKEN=hunter2\n");
    put(&tree, "skills/keys/id_rsa", "key\n");
    put(
        &tree,
        "skills/nightly/SKILL.md",
        "---\nname: nightly\nclaudecode:\n  scheduled-task: true\n---\nx\n",
    );
    put(
        &tree,
        "mcp.jsonc",
        r#"{ "mcpServers": { "ok": {"command": "a", "env": {"T": "${OK_TOKEN}"}},
                             "leaky": {"command": "b", "headers": {"Authorization": "Bearer abc"}} },
             "qwencode": { "allowed": ["ok"] } }"#,
    );
    put(&tree, "hooks.jsonc", "{}");
    put(&tree, "antigravity/extra.txt", "x");
    put(&tree, "projects/p.md", "x");
    put(&tree, "gemini.jsonc", "{}");
    fs::write(machine.root.join("outside-secret.txt"), "hunter3\n").unwrap();
    fixture_fs::link_file(
        &machine.root.join("outside-secret.txt"),
        &tree.join("skills/demo/linked.md"),
    )
    .unwrap();
    tree
}

#[test]
fn the_snapshot_copies_what_rulesync_defines_through_the_guard_and_lists_what_it_leaves_out() {
    let machine = Machine::new();
    let tree = owner_fixture(&machine);
    let traced = RecordingFs::new(StdFs::new(Arc::clone(&machine.paths)));
    let dest = machine.root.join("scratch/owner-tree");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let taken = snapshot::take(&traced, &tree, &tree, &dest).unwrap();

    let copied: BTreeSet<String> = {
        let mut out = BTreeSet::new();
        let mut stack = vec![dest.clone()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.insert(
                        path.strip_prefix(&dest)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        out
    };
    assert_eq!(
        copied,
        native_set(&[
            "mcp.jsonc",
            "rules/overview.md",
            "skills/demo/SKILL.md",
            "skills/demo/run.sh"
        ])
    );
    let mcp: Value = serde_json::from_slice(&fs::read(dest.join("mcp.jsonc")).unwrap()).unwrap();
    assert_eq!(
        mcp["mcpServers"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["ok"]
    );
    assert!(mcp.get("qwencode").is_none());

    let listed: Vec<(String, String)> = taken
        .left_out
        .iter()
        .map(|item| (item.item.clone(), item.why.describe().to_owned()))
        .collect();
    let names: BTreeSet<&str> = taken
        .left_out
        .iter()
        .map(|item| item.item.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "antigravity",
            "gemini.jsonc",
            "mcp.jsonc",
            "projects",
            "rules/loop.md",
            "skills/demo/linked.md",
            "skills/keys",
            "skills/nightly"
        ]
        .into_iter()
        .collect()
    );
    assert!(
        taken
            .left_out
            .iter()
            .any(|item| item.item == "skills/demo/linked.md" && item.why == RefusedWhy::Link)
    );
    assert!(taken.left_out.iter().any(
        |item| item.item == "skills/keys" && matches!(item.why, RefusedWhy::Credential(_))
    ));
    assert!(
        taken
            .left_out
            .iter()
            .any(|item| item.item == "antigravity" && item.why == RefusedWhy::OutsideSource)
    );
    assert!(taken.left_out.iter().any(
        |item| matches!(&item.why, RefusedWhy::LiteralSecret { server, .. } if server == "leaky")
    ));
    // Every server name of the owner's file is protected, the left-out one too.
    assert_eq!(
        taken.protected,
        ["leaky", "ok"].map(str::to_owned).into_iter().collect()
    );
    assert!(
        taken
            .left_out
            .iter()
            .any(|item| item.why == RefusedWhy::QwenMcpBlock)
    );
    assert!(!format!("{listed:?}").contains("hunter") && !format!("{listed:?}").contains("Bearer"));

    // The file-access trace: no credential file, no link, no folder Rulesync does not define and
    // not his hooks file was opened.
    // The snapshot reads through the canonical form of the tree (1.6).
    let root = canonical_text(&machine, &tree);
    let opened: BTreeSet<String> = traced
        .opened()
        .iter()
        .map(|path| {
            let text = path.to_string_lossy();
            text.strip_prefix(&root)
                .and_then(|below| below.strip_prefix(MAIN_SEPARATOR_STR))
                .unwrap_or_else(|| panic!("{text} is not under {root}"))
                .to_owned()
        })
        .collect();
    assert_eq!(
        opened,
        native_set(&[
            "mcp.jsonc",
            "rules/loop.md",
            "rules/overview.md",
            "skills/demo/SKILL.md",
            "skills/demo/run.sh",
            "skills/nightly/SKILL.md",
        ])
    );
    assert!(
        !traced
            .opened()
            .iter()
            .any(|path| path.ends_with("outside-secret.txt"))
    );

    // The hash is of the copy: the same tree gives the same hash, and an edit changes it.
    let again = machine.root.join("scratch2/owner-tree");
    fs::create_dir_all(again.parent().unwrap()).unwrap();
    assert_eq!(
        snapshot::take(&machine.fs, &tree, &tree, &again)
            .unwrap()
            .hash,
        taken.hash
    );
    put(&tree, "rules/overview.md", "---\nroot: true\n---\nedited\n");
    let third = machine.root.join("scratch3/owner-tree");
    fs::create_dir_all(third.parent().unwrap()).unwrap();
    let edited = snapshot::take(&machine.fs, &tree, &tree, &third).unwrap();
    assert_ne!(edited.hash, taken.hash);
    assert_eq!(
        snapshot::revision("c0", std::slice::from_ref(&edited)),
        format!("c0+{}", edited.hash)
    );
    assert_eq!(snapshot::revision("c0", &[]), "c0");
}

#[test]
fn a_snapshot_folder_in_scratch_is_an_input_and_not_an_output() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    put(&scratch, "owner-tree/skills/demo/SKILL.md", "owner\n");
    let home = machine.created(Client::ClaudeCode);
    let projection = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap();
    assert_eq!(projection.targets.len(), 6);
}

#[test]
fn a_tree_that_is_not_a_directory_or_is_a_credential_folder_is_refused() {
    let machine = Machine::new();
    let file = machine.root.join("not-a-dir");
    fs::write(&file, "x").unwrap();
    let dest = machine.root.join("dest");
    assert_eq!(
        snapshot::take(&machine.fs, &file, &file, &dest)
            .unwrap_err()
            .reason,
        Reason::Source
    );
    let keyring = machine.root.join(".gnupg/.rulesync");
    fs::create_dir_all(&keyring).unwrap();
    assert_eq!(
        snapshot::take(&machine.fs, &keyring, &keyring, &dest)
            .unwrap_err()
            .reason,
        Reason::Guard
    );
    assert!(!dest.exists());
}

// Fix round 1: links, deletions, permission bits and plan classification.

#[test]
fn an_unselected_linked_target_is_reported_and_never_stops_the_projection() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let plain = machine.plain(Client::ClaudeCode);
    // The owner's profiles use links: the whole skills folder of the plain home is one.
    fs::create_dir_all(machine.root.join("shared-skills")).unwrap();
    fs::create_dir_all(&plain.root).unwrap();
    fixture_fs::link_directory(
        &machine.root.join("shared-skills"),
        &plain.root.join("skills"),
    )
    .unwrap();
    let preview = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &Approvals::default(),
    )
    .unwrap();
    assert!(preview.targets.is_empty());
    let linked: Vec<_> = preview
        .left_to_writer
        .iter()
        .filter(|candidate| candidate.link)
        .collect();
    assert_eq!(linked.len(), 1);
    assert!(linked[0].id.path.ends_with(&native("/shared-skills/demo")));
    assert!(preview.left_to_writer.len() > 1);

    // The owner hands over the other targets: they go ahead, the linked one stays reported.
    let handovers = preview
        .left_to_writer
        .iter()
        .filter(|candidate| !candidate.link)
        .map(|candidate| Handover {
            target: candidate.id.clone(),
            scope: candidate.scope,
        })
        .collect();
    let partial = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &Approvals {
            created_home_consent: false,
            handovers,
            hooks: Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(partial.targets.len(), preview.left_to_writer.len() - 1);
    assert_eq!(partial.left_to_writer.len(), 1);

    // Handing over the linked target itself is what stops the run.
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &Approvals {
            created_home_consent: false,
            handovers: vec![Handover {
                target: linked[0].id.clone(),
                scope: linked[0].scope,
            }],
            hooks: Vec::new(),
        },
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::Link);
}

#[test]
fn a_deletion_needs_the_approval_a_write_needs_and_the_same_account() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let plain = machine.plain(Client::ClaudeCode);
    fs::create_dir_all(&plain.root).unwrap();
    let preview = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &Approvals::default(),
    )
    .unwrap();
    let mut handovers: Vec<Handover> = preview
        .left_to_writer
        .iter()
        .map(|candidate| Handover {
            target: candidate.id.clone(),
            scope: candidate.scope,
        })
        .collect();
    let retired_path = plain.root.join("rules/retired.md");
    let retired = TargetId::file(retired_path.to_string_lossy());
    let created = machine.created(Client::ClaudeCode);
    let first = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &created,
        &consent(),
    )
    .unwrap();
    let mut manifest = Manifest::from_projection(ACCOUNT, 1, "rulesync@46.0.0", &first);
    let template = manifest.entries[0].clone();
    manifest.entries = vec![ade_core::homes::manifest::ManifestEntry {
        path: retired.path.clone(),
        kind: TargetKind::File,
        key_path: None,
        scope: Scope::AdoptedHome,
        ..template
    }];
    let project = |approvals: &Approvals, manifest: &Manifest| {
        translate(
            &machine.fs,
            &TranslateRequest {
                account_id: ACCOUNT,
                client: Client::ClaudeCode,
                features: &Feature::ALL,
                revision: "r2",
                scratch: &scratch,
                plan: &plan,
                home: &plain,
                approvals,
                active: Some(manifest),
            },
        )
    };
    let approvals = |handovers: &[Handover]| Approvals {
        created_home_consent: false,
        handovers: handovers.to_vec(),
        hooks: Vec::new(),
    };
    // Every write is handed over; the removal of the retired file is not: nothing is proposed.
    let error = project(&approvals(&handovers), &manifest).unwrap_err();
    assert_eq!(error.reason, Reason::NotApproved);
    assert!(error.item.unwrap().contains("retired.md"));
    // A handover of another scope than the entry's covers nothing.
    handovers.push(Handover {
        target: retired.clone(),
        scope: Scope::PlainHomeSidecar,
    });
    assert_eq!(
        project(&approvals(&handovers), &manifest)
            .unwrap_err()
            .reason,
        Reason::NotApproved
    );
    handovers.pop();
    handovers.push(Handover {
        target: retired.clone(),
        scope: Scope::AdoptedHome,
    });
    let done = project(&approvals(&handovers), &manifest).unwrap();
    assert_eq!(done.deletions, vec![retired]);

    // A manifest of another account is never applied.
    let mut other = manifest.clone();
    other.account_id = "0193f0e8-9999-7222-8333-444455556666".to_owned();
    assert_eq!(
        project(&approvals(&handovers), &other).unwrap_err().reason,
        Reason::NotApproved
    );
}

#[test]
fn a_change_of_permission_bits_alone_changes_the_hash_and_pauses_the_target() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let machine = Machine::new();
    let (home, manifest) = projected_home(&machine);
    let roots = roots_of(&machine, &home);
    assert_eq!(
        drift::check(&machine.fs, &roots, &manifest).state,
        State::Ok
    );

    // A file: the same bytes with one permission bit changed.
    let bits = |path: &Path| ade_platform::permission_bits(&fs::metadata(path).unwrap());
    let rule = home.root.join("rules/second.md");
    let original = bits(&rule);
    let before = hashing::probe_file(&machine.fs, &home.root, &rule);
    ade_platform::set_permission_bits(&rule, original ^ 0o100).unwrap();
    let report = drift::check(&machine.fs, &roots, &manifest);
    assert_eq!(report.state, State::Paused, "{report:?}");
    ade_platform::set_permission_bits(&rule, original).unwrap();
    assert_eq!(hashing::probe_file(&machine.fs, &home.root, &rule), before);
    assert_eq!(
        drift::check(&machine.fs, &roots, &manifest).state,
        State::Ok
    );

    // A skill directory: one file of it differs by a permission bit, then by a special bit.
    let skill = home.root.join("skills/demo");
    let helper = skill.join("helper.sh");
    let original = bits(&helper);
    let dir_before = hashing::probe_dir(&machine.fs, &home.root, &skill);
    ade_platform::set_permission_bits(&helper, original ^ 0o100).unwrap();
    assert_ne!(
        hashing::probe_dir(&machine.fs, &home.root, &skill),
        dir_before
    );
    ade_platform::set_permission_bits(&helper, original | 0o2000).unwrap();
    assert_ne!(
        hashing::probe_dir(&machine.fs, &home.root, &skill),
        dir_before
    );
    ade_platform::set_permission_bits(&helper, original).unwrap();
    assert_eq!(
        hashing::probe_dir(&machine.fs, &home.root, &skill),
        dir_before
    );
}

#[test]
fn a_parent_link_that_leaves_the_approved_folder_is_never_read_through() {
    let machine = Machine::new();
    let (home, manifest) = projected_home(&machine);
    let roots = roots_of(&machine, &home);
    // The home's skills folder becomes a link to a folder outside it, with the same names.
    let outside = machine.root.join("outside");
    fs::create_dir_all(outside.join("demo")).unwrap();
    fs::write(outside.join("demo/SKILL.md"), "outside\n").unwrap();
    fs::remove_dir_all(home.root.join("skills")).unwrap();
    fixture_fs::link_directory(&outside, &home.root.join("skills")).unwrap();

    let traced = RecordingFs::new(StdFs::new(Arc::clone(&machine.paths)));
    let report = drift::check(&traced, &roots, &manifest);
    assert_eq!(report.state, State::Paused);
    assert!(
        traced
            .opened()
            .iter()
            .all(|path| !path.starts_with(&outside)),
        "{:?}",
        traced.opened()
    );
    let probe = hashing::probe_dir(&traced, &home.root, &home.root.join("skills/demo"));
    assert!(
        !matches!(probe, hashing::Probe::Present { .. }),
        "{probe:?}"
    );
    assert!(hashing::digest_tree(&traced, &home.root).is_err());
}

#[test]
fn every_operation_of_a_plan_is_classified_and_an_empty_folder_is_a_stray_output() {
    let machine = Machine::new();
    let home = machine.created(Client::ClaudeCode);

    // A key operation on a file the run did not write, or on a key no row owns.
    let key = |path: &str, key: &str| {
        json!({"action": "write", "kind": "key", "feature": "mcp", "path": path,
               "key": key, "keyPath": [key]})
    };
    for (name, extra) in [
        ("key-elsewhere", key(".claude/notes.md", "mcpServers")),
        ("key-unknown", key(".claude.json", "somethingNew")),
    ] {
        let scratch = machine.root.join(name);
        claude_scratch(&scratch);
        let error = run(
            &machine,
            Client::ClaudeCode,
            &scratch,
            &plan_of(&CLAUDE_FILES, vec![extra]),
            &home,
            &consent(),
        )
        .unwrap_err();
        assert_eq!(error.reason, Reason::UnexpectedOutput, "{name}");
        assert!(error.item.unwrap().contains("key operation"), "{name}");
    }
    // The whole key path must exist in what the run wrote: a server that is not there, or an
    // unsupported key the document does not hold, is unknown even under a known first key.
    let deep = |path: &str, key_path: Value| {
        json!({"action": "write", "kind": "key", "feature": "mcp", "path": path,
               "key": "mcpServers", "keyPath": key_path})
    };
    for (name, extra) in [
        (
            "key-ghost-server",
            deep(".claude.json", json!(["mcpServers", "ghost"])),
        ),
        (
            "key-absent-top",
            deep(".claude/settings.json", json!(["hooks", "ghost"])),
        ),
    ] {
        let scratch = machine.root.join(name);
        claude_scratch(&scratch);
        let error = run(
            &machine,
            Client::ClaudeCode,
            &scratch,
            &plan_of(&CLAUDE_FILES, vec![extra]),
            &home,
            &consent(),
        )
        .unwrap_err();
        assert_eq!(error.reason, Reason::UnexpectedOutput, "{name}");
        assert!(error.item.unwrap().contains("key operation"), "{name}");
    }
    // A server that is there, and the whole map, are fine.
    for key_path in [json!(["mcpServers", "alpha"]), json!(["mcpServers"])] {
        let scratch = machine
            .root
            .join(format!("key-{key_path}").replace(['"', '[', ']', ',', ' '], ""));
        claude_scratch(&scratch);
        assert!(
            run(
                &machine,
                Client::ClaudeCode,
                &scratch,
                &plan_of(&CLAUDE_FILES, vec![deep(".claude.json", key_path)]),
                &home,
                &consent()
            )
            .is_ok()
        );
    }
    // A key operation of a row the file owns is fine.
    let scratch = machine.root.join("key-known");
    let plan = plan_of(&CLAUDE_FILES, vec![key(".claude.json", "mcpServers")]);
    claude_scratch(&scratch);
    assert!(
        run(
            &machine,
            Client::ClaudeCode,
            &scratch,
            &plan,
            &home,
            &consent()
        )
        .is_ok()
    );

    // An empty folder in the output is not bookkeeping: it names the folder.
    let scratch = machine.root.join("empty");
    let plan = claude_scratch(&scratch);
    fs::create_dir_all(scratch.join(".claude/rules/empty-folder")).unwrap();
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &home,
        &consent(),
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::UnexpectedOutput);
    assert!(error.item.unwrap().contains("empty-folder"));
}

#[test]
fn every_server_of_a_user_scope_map_is_attributed_on_its_own() {
    let machine = Machine::new();
    let (home, manifest) = projected_home(&machine);
    // The owner's own server sits in the same file as ADE's two.
    let path = home.root.join(".claude.json");
    let mut document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["mcpServers"]["gamma"] = json!({"command": "mine"});
    fs::write(&path, document.to_string()).unwrap();
    let homes = [home.clone()];
    let found = detect::detect(&DetectInput {
        fs: &machine.fs,
        user_home: &machine.home(),
        xdg_config_home: None,
        extra_source_dirs: &[],
        homes: &homes,
        manifests: &[&manifest],
    });
    let owner_of = |suffix: &str| find(&found, &home.root, suffix).owner;
    assert_eq!(owner_of("[mcpServers.alpha]"), Owner::Ade);
    assert_eq!(owner_of("[mcpServers.beta]"), Owner::Ade);
    assert_eq!(owner_of("[mcpServers.gamma]"), Owner::Unknown);
    assert_ne!(owner_of("/.claude.json [mcpServers]"), Owner::Ade);
}

#[test]
fn a_project_output_inside_a_registered_home_stays_in_the_report() {
    let machine = Machine::new();
    let home = machine.home();
    let profile = home.join("manager/claude1");
    put(&profile, ".claude/CLAUDE.md", "own\n");
    put(
        &profile,
        ".mcp.json",
        r#"{"mcpServers":{"x":{"command":"y"}}}"#,
    );
    let source = |name: &str, extra: &str| {
        put(
            &home,
            &format!("{name}/rulesync.jsonc"),
            &format!(
                r#"{{"global": true, "targets": ["claudecode"], "features": ["mcp"],
                    "outputRoots": ["../manager/claude1"]{extra}}}"#
            ),
        );
        fs::create_dir_all(home.join(name).join(".rulesync")).unwrap();
    };
    source("plain-global", "");
    source("with-input-root", r#", "inputRoot": ".rulesync""#);
    let other = HomeSpec {
        client: Client::ClaudeCode,
        class: HomeClass::AdoptedOther,
        root: profile.join(".claude"),
        user_home: home.clone(),
    };
    let wide = HomeSpec {
        root: profile.clone(),
        ..other.clone()
    };
    let homes = [wide];
    let has_project_file = |found: &detect::Detection| {
        found
            .home(&profile)
            .unwrap()
            .targets
            .iter()
            .find(|target| {
                target
                    .id
                    .to_string()
                    .ends_with(&native("/.mcp.json [mcpServers]"))
            })
            .map(|target| target.owner)
    };
    // A file with `global: true` and no input root is global: its output roots do not apply.
    let found = detection(&machine, &machine.fs, &homes, &[home.join("plain-global")]);
    assert_eq!(has_project_file(&found), None);
    // With an input root Rulesync can choose project mode: the output lands in the home.
    let found = detection(
        &machine,
        &machine.fs,
        &homes,
        &[home.join("with-input-root")],
    );
    assert_eq!(has_project_file(&found), Some(Owner::External));
}

#[test]
fn an_unselected_dangling_link_is_reported_and_the_other_targets_go_ahead() {
    let machine = Machine::new();
    let scratch = machine.root.join("scratch");
    let plan = claude_scratch(&scratch);
    let plain = machine.plain(Client::ClaudeCode);
    fs::create_dir_all(&plain.root).unwrap();
    // The profile's skills folder is a link whose destination was removed.
    fs::create_dir_all(machine.root.join("gone")).unwrap();
    fixture_fs::link_directory(&machine.root.join("gone"), &plain.root.join("skills")).unwrap();
    fs::remove_dir(machine.root.join("gone")).unwrap();

    let preview = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &Approvals::default(),
    )
    .unwrap();
    let dangling: Vec<_> = preview
        .left_to_writer
        .iter()
        .filter(|candidate| candidate.link)
        .collect();
    assert_eq!(dangling.len(), 1);
    assert!(dangling[0].id.path.ends_with(&native("/skills/demo")));

    // The independent targets the owner hands over still project; the linked one stays reported.
    let handovers = preview
        .left_to_writer
        .iter()
        .filter(|candidate| !candidate.link)
        .map(|candidate| Handover {
            target: candidate.id.clone(),
            scope: candidate.scope,
        })
        .collect();
    let partial = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &Approvals {
            created_home_consent: false,
            handovers,
            hooks: Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(partial.targets.len(), preview.left_to_writer.len() - 1);
    // Handing the dangling link itself over stops the run with the link reason.
    let error = run(
        &machine,
        Client::ClaudeCode,
        &scratch,
        &plan,
        &plain,
        &Approvals {
            created_home_consent: false,
            handovers: vec![Handover {
                target: dangling[0].id.clone(),
                scope: dangling[0].scope,
            }],
            hooks: Vec::new(),
        },
    )
    .unwrap_err();
    assert_eq!(error.reason, Reason::Link);
}

#[test]
fn an_owner_input_is_checked_against_the_folder_the_owner_approved() {
    let machine = Machine::new();
    let approved = machine.root.join("approved");
    put(
        &approved,
        "tree/skills/own/SKILL.md",
        "---\nname: own\n---\nown\n",
    );
    let take = |tree: &Path, root: &Path, name: &str| {
        let dest = machine.root.join(name);
        snapshot::take(&machine.fs, tree, root, &dest)
    };
    assert!(take(&approved.join("tree"), &approved, "ok").is_ok());

    // The input is a link the owner approved at one place; it now leads outside.
    let outside = machine.root.join("outside/.rulesync");
    put(
        &outside,
        "skills/stolen/SKILL.md",
        "---\nname: stolen\n---\nx\n",
    );
    fixture_fs::link_directory(&outside, &approved.join("moved")).unwrap();
    assert_eq!(
        take(&approved.join("moved"), &approved, "moved")
            .unwrap_err()
            .reason,
        Reason::Guard
    );
    assert!(!machine.root.join("moved").exists());
    // The listed path must lie under the approved folder as well, whatever it resolves to.
    assert_eq!(
        take(&approved.join("moved"), &outside, "moved-ok")
            .unwrap_err()
            .reason,
        Reason::Guard
    );
    assert_eq!(
        take(
            &approved.join("tree"),
            &machine.root.join("elsewhere"),
            "elsewhere"
        )
        .unwrap_err()
        .reason,
        Reason::Guard
    );
    let other = machine.root.join("other");
    fs::create_dir_all(&other).unwrap();
    assert_eq!(
        take(&approved.join("tree"), &other, "other")
            .unwrap_err()
            .reason,
        Reason::Guard
    );
}

#[test]
fn a_renamed_left_out_server_changes_the_snapshot_hash() {
    let machine = Machine::new();
    let tree = machine.root.join("tree");
    let take = |name: &str, dest: &str| {
        put(
            &tree,
            "mcp.jsonc",
            &format!(
                r#"{{"mcpServers": {{"{name}": {{"command": "x", "env": {{"T": "not-a-reference"}}}}}}}}"#
            ),
        );
        snapshot::take(&machine.fs, &tree, &tree, &machine.root.join(dest)).unwrap()
    };
    // The server is left out either way, so no byte of the copy differs; the name decides which
    // ADE server is hidden, so it is part of what the revision hashes.
    let first = take("alpha", "a");
    let second = take("beta", "b");
    assert!(first.left_out.iter().any(|item| item.item == "mcp.jsonc"));
    assert_ne!(first.hash, second.hash);
    assert_eq!(first.hash, take("alpha", "c").hash);
}
