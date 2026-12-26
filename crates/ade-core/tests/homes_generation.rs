//! S11-a acceptance that needs the real tools: the pinned Rulesync run by Node, and Git for the
//! source repository. These run on Linux only, as the other fixtures that supervise real processes do.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_core::{
    git::{GitRunner, refresh_git},
    homes::{
        Client, Feature, ProjectionError, Reason, Scope, StdFs,
        hashing::tree_digest,
        hooks::{HookApproval, hook_hash},
        project::{Approvals, Engine, Generated, Handover, OwnerRoot, ProjectRequest},
        rows::{HomeClass, HomeSpec},
        rulesync::Runtime,
        source::{
            CONFIG, Change, RefusedWhy, ReviseError, RunnerGit, SourceGit, SourceRepo, is_revision,
        },
    },
    store::UnitKind,
};
use ade_platform::{Environment, Paths, Platform, PlatformConfig, fake::test_paths};
use tempfile::TempDir;
use uuid::Uuid;

/// An account id as ADE makes it: a UUID.
const ACCOUNT: &str = "0193f0e8-1111-7222-8333-444455556666";

struct Tools {
    _dir: TempDir,
    root: PathBuf,
    paths: Arc<dyn Paths>,
    platform: Arc<Platform>,
    runner: GitRunner,
    node: PathBuf,
}

fn on_path(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("a PATH");
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        // Windows names a program file with its extension, `git.exe`.
        .map(|dir| dir.join(format!("{program}{}", std::env::consts::EXE_SUFFIX)))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{program} on the runner's PATH"))
}

fn package_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../node_modules/rulesync")
        .canonicalize()
        .expect("the locked dependencies are installed")
}

impl Tools {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let suffix = format!("g{}", &Uuid::now_v7().simple().to_string()[20..]);
        let paths = test_paths(&root, &suffix).unwrap();
        fs::create_dir_all(paths.home()).unwrap();
        let platform = Arc::new(
            ade_platform::native(PlatformConfig {
                root_override: Some(root.clone()),
                instance_suffix: Some(suffix),
                paths_override: Some(Arc::clone(&paths)),
                ..PlatformConfig::default()
            })
            .unwrap(),
        );
        let runner = GitRunner::new(
            Arc::clone(&platform),
            Arc::new(Mutex::new(UnitKind::Unknown)),
        );
        let mut env = Environment::new();
        env.set("PATH", std::env::var_os("PATH").unwrap());
        env.set("HOME", paths.home());
        refresh_git(&runner, paths.home(), Some(on_path("git")), env).unwrap();
        Tools {
            _dir: dir,
            root,
            paths,
            platform,
            runner,
            node: on_path("node"),
        }
    }
}

fn change() -> Change {
    let rule = |root: bool, name: &str| {
        format!(
            "---\nroot: {root}\ntargets: [\"*\"]\ndescription: {name}\nglobs: [\"**/*\"]\n---\n{name} rule body\n"
        )
    };
    Change {
        put: vec![
            (".rulesync/rules/overview.md".into(), rule(true, "Root").into_bytes()),
            (".rulesync/rules/second.md".into(), rule(false, "Second").into_bytes()),
            (
                ".rulesync/skills/demo/SKILL.md".into(),
                b"---\nname: demo\ndescription: Demo skill\n---\nDemo skill body\n".to_vec(),
            ),
            (".rulesync/skills/demo/helper.sh".into(), b"echo x\n".to_vec()),
            (
                ".rulesync/mcp.jsonc".into(),
                br#"{ "mcpServers": {
                    "alpha": { "command": "npx", "args": ["-y", "alpha"], "env": { "TOKEN": "${ALPHA_TOKEN}" } },
                    "beta": { "type": "http", "url": "https://example.com/mcp",
                              "headers": { "Authorization": "Bearer ${BETA_TOKEN}" } }
                } }"#
                .to_vec(),
            ),
            (
                ".rulesync/hooks.jsonc".into(),
                br#"{ "version": 1, "hooks": { "sessionStart": [
                    { "type": "command", "command": "echo hi" },
                    { "type": "command", "command": "echo unreviewed" } ] } }"#
                    .to_vec(),
            ),
        ],
        remove: vec![],
        message: "First revision".into(),
    }
}

/// The hook of the source's `hooks.jsonc` the owner reviewed, for every client.
fn reviewed_hooks() -> Vec<HookApproval> {
    let hook = serde_json::json!({"type": "command", "command": "echo hi"});
    Client::ALL
        .into_iter()
        .map(|client| HookApproval {
            client,
            event: "sessionStart".to_owned(),
            hook: hook_hash(&hook),
        })
        .collect()
}

/// What a target would write, as text, for assertions about content.
fn payload_text(target: &ade_core::homes::project::Target) -> String {
    use ade_core::homes::project::Payload;
    match &target.payload {
        Payload::File { bytes, .. } => String::from_utf8_lossy(bytes).into_owned(),
        Payload::Key(value) => value.to_string(),
        Payload::Dir(files) => files
            .iter()
            .map(|file| String::from_utf8_lossy(&file.bytes).into_owned())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn shown(generated: &Generated, root: &Path) -> BTreeSet<String> {
    let root = root.to_string_lossy().into_owned();
    generated
        .projection
        .targets
        .iter()
        .map(|target| target.id.to_string().replace(&root, ""))
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn the_pinned_rulesync_gives_byte_identical_scratch_output_and_the_rows_of_section_2() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let revision = repo.revise(&change()).unwrap();
    assert!(is_revision(&revision));
    assert_eq!(repo.head().unwrap(), revision);

    let fs = StdFs::new(Arc::clone(&tools.paths));
    let runtime = Runtime::new(tools.node.clone(), package_dir());
    let state = tools.paths.dirs().state.clone();
    let engine = Engine {
        platform: &tools.platform,
        fs: &fs,
        runtime: &runtime,
        source: &repo,
    };

    // The fake OS user's home already holds client files: nothing in it may change.
    let home = tools.paths.home().to_owned();
    for (rel, text) in [
        (".agents/skills/own/SKILL.md", "own\n"),
        (".gemini/config/mcp_config.json", "{}"),
        (".codex/config.toml", ""),
        (".claude.json", "{ }"),
        (".claude/settings.json", "{\n}"),
    ] {
        let path = home.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let home_before = tree_digest(&home).unwrap();
    let accounts = tools.paths.dirs().data.join("accounts");

    let created = |client: Client| {
        let root = accounts.join(client.slug()).join(ACCOUNT);
        fs::create_dir_all(&root).unwrap();
        HomeSpec {
            client,
            class: HomeClass::Created,
            root,
            user_home: home.clone(),
        }
    };
    let consent = Approvals {
        created_home_consent: true,
        handovers: vec![],
        hooks: reviewed_hooks(),
    };
    let project = |client: Client, n: u64, home: &HomeSpec, approvals: &Approvals| {
        engine
            .project(&ProjectRequest {
                account_id: ACCOUNT,
                n,
                client,
                features: &Feature::ALL,
                revision: &revision,
                owner_trees: &[],
                home,
                approvals,
                active: None,
            })
            .unwrap()
    };

    for (client, expected) in [
        (
            Client::ClaudeCode,
            set(&[
                "/CLAUDE.md",
                "/rules/second.md",
                "/skills/demo",
                "/.claude.json [mcpServers.alpha]",
                "/.claude.json [mcpServers.beta]",
                "/settings.json [hooks]",
            ]),
        ),
        (
            Client::Codex,
            set(&[
                "/AGENTS.md",
                "/skills/demo",
                "/config.toml [mcp_servers.alpha]",
                "/config.toml [mcp_servers.beta]",
                "/hooks.json",
            ]),
        ),
        (
            Client::QwenCode,
            set(&[
                "/QWEN.md",
                "/rules/second.md",
                "/skills/demo",
                "/settings.json [mcpServers.alpha]",
                "/settings.json [mcpServers.beta]",
                "/settings.json [hooks]",
            ]),
        ),
    ] {
        let spec = created(client);
        let first = project(client, 1, &spec, &consent);
        let second = project(client, 2, &spec, &consent);
        assert_eq!(first.scratch_digest, second.scratch_digest, "{client:?}");
        assert_eq!(first.projection, second.projection, "{client:?}");
        assert_eq!(shown(&first, &spec.root), expected, "{client:?}");
        // Of the two hooks of the source only the reviewed one reached generation (3.4).
        let hooks = first
            .projection
            .targets
            .iter()
            .find(|target| target.feature == Feature::Hooks)
            .map(payload_text)
            .expect("a hooks target");
        assert!(
            hooks.contains("echo hi") && !hooks.contains("unreviewed"),
            "{client:?}"
        );
        // Created homes are never given a shared path: no skill went to `.agents`.
        assert!(
            first
                .projection
                .targets
                .iter()
                .all(|target| target.listed.starts_with(&spec.root))
        );
        // Nothing was written into the created home either: this card only reads.
        assert_eq!(fs::read_dir(&spec.root).unwrap().count(), 0, "{client:?}");
    }

    // Antigravity has no created home. In the adopted plain home nothing is handed over until
    // the owner chooses: the first run lists every target as left to its writer.
    let plain = HomeSpec {
        client: Client::Antigravity,
        class: HomeClass::AdoptedPlain,
        root: home.join(Client::Antigravity.plain_home()),
        user_home: home.clone(),
    };
    let none = Approvals {
        hooks: reviewed_hooks(),
        ..Approvals::default()
    };
    let preview = project(Client::Antigravity, 1, &plain, &none);
    assert!(preview.projection.targets.is_empty());
    let handovers: Vec<Handover> = preview
        .projection
        .left_to_writer
        .iter()
        .map(|candidate| Handover {
            target: candidate.id.clone(),
            scope: candidate.scope,
        })
        .collect();
    assert_eq!(handovers.len(), 6);
    let chosen = Approvals {
        created_home_consent: false,
        handovers,
        hooks: reviewed_hooks(),
    };
    let adopted = project(Client::Antigravity, 2, &plain, &chosen);
    assert_eq!(adopted.projection.targets.len(), 6);
    assert!(adopted.projection.left_to_writer.is_empty());
    assert!(adopted.projection.targets.iter().any(|target| {
        target.scope == Scope::UserShared && target.id.to_string().ends_with("[rulesync]")
    }));

    // Nothing outside the scratch directory changed, and the scratch directories are gone.
    assert_eq!(tree_digest(&home).unwrap(), home_before);
    assert_eq!(
        fs::read_dir(state.join("projection-scratch/0193f0e8-1111-7222-8333-444455556666"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn a_revision_that_asks_for_an_unsupported_output_is_refused_and_nothing_is_committed() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let first = repo.revise(&change()).unwrap();

    let refused = |path: &str, text: &str| {
        let result = repo.revise(&Change {
            put: vec![(path.to_owned(), text.as_bytes().to_vec())],
            remove: vec![],
            message: "Refused".into(),
        });
        match result {
            Err(ReviseError::Refused(items)) => items,
            other => panic!("expected a refusal for {path}, got {other:?}"),
        }
    };
    let items = refused(
        ".rulesync/rules/loop.md",
        "---\nroot: false\nclaudecode:\n  channel: loop\n---\nb\n",
    );
    assert_eq!(
        (items[0].item.as_str(), &items[0].why),
        ("rules/loop.md", &RefusedWhy::ClaudeChannel)
    );
    let items = refused(
        ".rulesync/rules/style.md",
        "---\nroot: false\nclaudecode:\n  channel: output-style\n---\nb\n",
    );
    assert_eq!(items[0].item, "rules/style.md");
    let items = refused(
        ".rulesync/skills/nightly/SKILL.md",
        "---\nname: nightly\nclaudecode:\n  scheduled-task: true\n---\nb\n",
    );
    assert_eq!(
        (items[0].item.as_str(), &items[0].why),
        ("skills/nightly", &RefusedWhy::ScheduledTask)
    );
    let items = refused(
        ".rulesync/mcp.jsonc",
        r#"{"mcpServers": {}, "qwencode": {"allowed": ["alpha"]}}"#,
    );
    assert_eq!(items[0].why, RefusedWhy::QwenMcpBlock);
    let items = refused(
        ".rulesync/mcp.jsonc",
        r#"{"mcpServers": {"bad": {"env": {"TOKEN": "not-a-reference"}}}}"#,
    );
    assert!(matches!(&items[0].why, RefusedWhy::LiteralSecret { server, .. } if server == "bad"));

    // Nothing was committed or left in the working tree.
    assert_eq!(repo.head().unwrap(), first);
    for leftover in ["rules/loop.md", "rules/style.md", "skills/nightly"] {
        assert!(!repo.dir().join(".rulesync").join(leftover).exists());
    }
    assert_eq!(
        fs::read_to_string(repo.dir().join(".rulesync/mcp.jsonc")).unwrap(),
        String::from_utf8(change().put[4].1.clone()).unwrap()
    );
}

#[test]
fn revisions_check_out_with_ades_own_configuration_and_the_same_content_is_no_new_revision() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let first = repo.revise(&change()).unwrap();
    assert_eq!(repo.revise(&change()).unwrap(), first);

    let removal = Change {
        put: vec![],
        remove: vec![".rulesync/skills/demo".into()],
        message: "Remove the skill".into(),
    };
    let second = repo.revise(&removal).unwrap();
    assert_ne!(second, first);

    let old = tools.root.join("checkout-old");
    repo.checkout(&first, &old).unwrap();
    assert!(old.join(".rulesync/skills/demo/SKILL.md").is_file());
    assert_eq!(
        fs::read_to_string(old.join("rulesync.jsonc")).unwrap(),
        CONFIG
    );
    repo.release(&old).unwrap();
    assert!(!old.exists());

    let new = tools.root.join("checkout-new");
    repo.checkout(&second, &new).unwrap();
    assert!(!new.join(".rulesync/skills/demo").exists());
    repo.release(&new).unwrap();

    // A revision name that is not an object name never reaches Git.
    assert_eq!(
        repo.checkout("--upload-pack=x", &tools.root.join("never"))
            .unwrap_err(),
        ProjectionError::new(Reason::Source, "revision")
    );
}

#[test]
fn a_package_that_is_not_the_pinned_one_is_never_run() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let revision = repo.revise(&change()).unwrap();
    let fake = tools.root.join("other-rulesync");
    fs::create_dir_all(fake.join("dist/cli")).unwrap();
    fs::write(fake.join("dist/cli/index.js"), "process.exit(0)\n").unwrap();
    fs::write(
        fake.join("package.json"),
        r#"{"name":"rulesync","version":"46.0.1","license":"MIT"}"#,
    )
    .unwrap();
    let fs_ = StdFs::new(Arc::clone(&tools.paths));
    let runtime = Runtime::new(tools.node.clone(), fake);
    let state = tools.paths.dirs().state.clone();
    let engine = Engine {
        platform: &tools.platform,
        fs: &fs_,
        runtime: &runtime,
        source: &repo,
    };
    let home = HomeSpec {
        client: Client::Codex,
        class: HomeClass::Created,
        root: tools.root.join("home-x"),
        user_home: tools.paths.home().to_owned(),
    };
    let error = engine
        .project(&ProjectRequest {
            account_id: ACCOUNT,
            n: 1,
            client: Client::Codex,
            features: &Feature::ALL,
            revision: &revision,
            owner_trees: &[],
            home: &home,
            approvals: &Approvals::default(),
            active: None,
        })
        .unwrap_err();
    assert_eq!(error.reason, Reason::Rulesync);
    assert!(!state.join("projection-scratch").exists());

    // A package that claims the pinned name, version and licence but holds other files is not
    // the locked artifact either.
    fs::write(
        runtime.package_dir.join("package.json"),
        r#"{"name":"rulesync","version":"46.0.0","license":"MIT"}"#,
    )
    .unwrap();
    let error = runtime.verify(&fs_).unwrap_err();
    assert_eq!(error.reason, Reason::Rulesync);
    assert!(error.item.unwrap().contains("not the pinned ones"));
    // The installed package of this checkout is the pinned one.
    Runtime::new(tools.node.clone(), package_dir())
        .verify(&fs_)
        .unwrap();
}

/// A synthetic owner's tree: what the reference setup holds, with the items 1.6 leaves out.
fn owner_tree(tree: &Path, body: &str) -> PathBuf {
    let put = |rel: &str, text: &str| {
        let path = tree.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    put(
        "skills/demo/SKILL.md",
        &format!("---\nname: demo\ndescription: Owner demo\n---\n{body}\n"),
    );
    put("skills/demo/notes/keep.md", "kept\n");
    // A skill that holds a credential file is omitted whole and listed by name.
    put(
        "skills/keys/SKILL.md",
        "---\nname: keys\ndescription: Keys\n---\nkeys body\n",
    );
    put("skills/keys/.env", "TOKEN=owner-only\n");
    put(
        "skills/own/SKILL.md",
        "---\nname: own\ndescription: Own\n---\nown body\n",
    );
    put(
        "rules/mine.md",
        "---\nroot: false\ntargets: [\"*\"]\ndescription: mine\nglobs: [\"**/*\"]\n---\nmine\n",
    );
    put(
        "rules/loop.md",
        "---\nroot: false\nclaudecode:\n  channel: loop\n---\nloop\n",
    );
    put(
        "mcp.jsonc",
        r#"{ "mcpServers": {
            "kept": { "command": "npx", "env": { "TOKEN": "${KEPT_TOKEN}" } },
            "leaky": { "command": "npx", "env": { "TOKEN": "not-a-reference" } },
            "crushy": { "command": "npx", "crushOauthClientSecret": "plain" }
          },
          "codexcli": { "mcpServers": { "alpha": { "command": "owner-alpha" } } } }"#,
    );
    put("hooks.jsonc", r#"{ "hooks": {} }"#);
    put("antigravity/extra.txt", "not defined by Rulesync\n");
    put("gemini.jsonc", "{}");
    tree.to_owned()
}

#[test]
fn the_owners_trees_are_input_roots_in_order_and_join_the_revision() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let mut first = change();
    // A catalogue server «По проектам» sits beside `.rulesync/`, outside every input root.
    first.put.push((
        "catalogue/mcp.jsonc".into(),
        br#"{ "mcpServers": { "per-project": { "command": "npx", "args": ["-y", "pp"] } } }"#
            .to_vec(),
    ));
    let revision = repo.revise(&first).unwrap();

    let fs = StdFs::new(Arc::clone(&tools.paths));
    let runtime = Runtime::new(tools.node.clone(), package_dir());
    let state = tools.paths.dirs().state.clone();
    let engine = Engine {
        platform: &tools.platform,
        fs: &fs,
        runtime: &runtime,
        source: &repo,
    };
    let home = tools.paths.home().to_owned();
    let tree = owner_tree(&home.join(".config/rulesync/.rulesync"), "OWNER body");
    let second = home.join("other/.rulesync");
    fs::create_dir_all(second.join("skills/demo")).unwrap();
    fs::write(
        second.join("skills/demo/SKILL.md"),
        "---\nname: demo\ndescription: Second\n---\nSECOND body\n",
    )
    .unwrap();
    fs::create_dir_all(second.join("skills/second-only")).unwrap();
    fs::write(
        second.join("skills/second-only/SKILL.md"),
        "---\nname: second-only\ndescription: S\n---\ns\n",
    )
    .unwrap();
    fs::write(second.join("gemini.jsonc"), "{}").unwrap();
    let spec_for = |client: Client| {
        let root = tools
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
            user_home: home.clone(),
        }
    };
    let spec = spec_for(Client::ClaudeCode);
    let consent = Approvals {
        created_home_consent: true,
        handovers: vec![],
        hooks: reviewed_hooks(),
    };
    let project = |n: u64, client: Client, spec: &HomeSpec, owner: &[PathBuf]| {
        engine
            .project(&ProjectRequest {
                account_id: ACCOUNT,
                n,
                client,
                features: &Feature::ALL,
                revision: &revision,
                owner_trees: &owner
                    .iter()
                    .map(|tree| OwnerRoot {
                        tree: tree.clone(),
                        approved: tree.clone(),
                    })
                    .collect::<Vec<_>>(),
                home: spec,
                approvals: &consent,
                active: None,
            })
            .unwrap()
    };
    let without = project(1, Client::ClaudeCode, &spec, &[]);
    let with = project(2, Client::ClaudeCode, &spec, std::slice::from_ref(&tree));
    let again = project(3, Client::ClaudeCode, &spec, std::slice::from_ref(&tree));

    // An owner skill named like an ADE skill wins in the scratch output.
    let demo = |generated: &Generated| {
        generated
            .projection
            .targets
            .iter()
            .find(|target| target.id.to_string().ends_with("/skills/demo"))
            .map(payload_text)
            .unwrap()
    };
    assert!(demo(&without).contains("Demo skill body"));
    assert!(demo(&with).contains("OWNER body") && !demo(&with).contains("Demo skill body"));
    assert_eq!(demo(&with), demo(&again));
    let shown_with = shown(&with, &spec.root);
    assert!(shown_with.contains("/skills/own"));
    assert!(shown_with.contains("/rules/mine.md"));
    assert!(shown_with.contains("/.claude.json [mcpServers.kept]"));

    // What 1.6 leaves out is listed by name, and none of it reached the output: a skill with a
    // credential file, a rule asking for a channel, MCP servers with a literal in any credential
    // field, and the folders and files Rulesync does not define.
    let listed: BTreeSet<String> = with.left_out.iter().map(|item| item.item.clone()).collect();
    assert_eq!(
        listed,
        set(&[
            "skills/keys",
            "rules/loop.md",
            "mcp.jsonc",
            "antigravity",
            "gemini.jsonc"
        ])
    );
    for server in ["leaky", "crushy"] {
        assert!(with.left_out.iter().any(|item| matches!(
            &item.why,
            RefusedWhy::LiteralSecret { server: found, .. } if found == server
        )));
    }
    assert!(!shown_with.contains("/skills/keys"));
    assert!(
        !shown_with
            .iter()
            .any(|target| target.contains("leaky") || target.contains("crushy"))
    );
    // The owner's `codexcli` entry named `alpha` hides ADE's `alpha` for the other clients too.
    assert!(
        !shown_with
            .iter()
            .any(|target| target.ends_with("[mcpServers.alpha]"))
    );
    assert!(shown(&without, &spec.root).contains("/.claude.json [mcpServers.alpha]"));
    // The catalogue server is in no home target, with or without the owner's tree.
    for generated in [&without, &with] {
        assert!(
            !shown(generated, &spec.root)
                .iter()
                .any(|target| target.contains("per-project"))
        );
    }
    // Codex gets the owner's entry, and ADE's entry of that name is gone.
    let codex_spec = spec_for(Client::Codex);
    let codex = project(4, Client::Codex, &codex_spec, std::slice::from_ref(&tree));
    let alpha = codex
        .projection
        .targets
        .iter()
        .find(|target| target.id.to_string().ends_with("[mcp_servers.alpha]"))
        .map(payload_text)
        .expect("the owner's alpha for Codex");
    assert!(alpha.contains("owner-alpha"), "{alpha}");

    // The revision is the source commit plus the snapshot hash; the same tree gives the same
    // revision and the same scratch bytes; a change in the owner's tree changes the revision.
    assert_eq!(without.projection.revision, revision);
    let hash = with.snapshot_hashes[0].clone();
    assert_eq!(with.projection.revision, format!("{revision}+{hash}"));
    assert_eq!(with.projection.revision, again.projection.revision);
    assert_eq!(with.scratch_digest, again.scratch_digest);
    owner_tree(&tree, "OWNER body, edited");
    let edited = project(5, Client::ClaudeCode, &spec, std::slice::from_ref(&tree));
    assert_ne!(edited.snapshot_hashes[0], hash);
    assert_ne!(edited.projection.revision, with.projection.revision);

    // Several roots keep their order: the later one wins, every hash joins the revision, and the
    // items of the later roots are listed under their root.
    let both = project(
        6,
        Client::ClaudeCode,
        &spec,
        &[tree.clone(), second.clone()],
    );
    assert!(demo(&both).contains("SECOND body"));
    assert!(shown(&both, &spec.root).contains("/skills/second-only"));
    assert_eq!(both.snapshot_hashes.len(), 2);
    assert_eq!(
        both.projection.revision,
        format!(
            "{revision}+{}+{}",
            both.snapshot_hashes[0], both.snapshot_hashes[1]
        )
    );
    assert!(
        both.left_out
            .iter()
            .any(|item| item.item == "root1/gemini.jsonc")
    );
    let reversed = project(7, Client::ClaudeCode, &spec, &[second, tree.clone()]);
    assert!(demo(&reversed).contains("OWNER body, edited"));
    assert_ne!(reversed.projection.revision, both.projection.revision);

    // Reads only: after one more run the owner's folder and the rest of the fake home are as
    // they were, and the snapshot went with its scratch directory.
    let home_before = tree_digest(&home).unwrap();
    project(8, Client::ClaudeCode, &spec, std::slice::from_ref(&tree));
    assert_eq!(tree_digest(&home).unwrap(), home_before);
    assert!(
        !state
            .join("projection-scratch")
            .join(ACCOUNT)
            .join("8")
            .exists()
    );
}

#[test]
fn the_catalogue_file_is_checked_like_mcp_and_kept_out_of_every_input_root() {
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let refused = repo.revise(&Change {
        put: vec![(
            "catalogue/mcp.jsonc".into(),
            br#"{"mcpServers": {"bad": {"env": {"TOKEN": "not-a-reference"}}}}"#.to_vec(),
        )],
        remove: vec![],
        message: "Refused".into(),
    });
    assert!(matches!(refused, Err(ReviseError::Refused(items))
        if matches!(&items[0].why, RefusedWhy::LiteralSecret { server, .. } if server == "bad")));
    let accepted = repo
        .revise(&Change {
            put: vec![(
                "catalogue/mcp.jsonc".into(),
                br#"{"mcpServers": {"fine": {"command": "npx"}}}"#.to_vec(),
            )],
            remove: vec![],
            message: "Catalogue".into(),
        })
        .unwrap();
    assert_eq!(repo.head().unwrap(), accepted);
    // Other files beside `.rulesync/` stay refused.
    assert!(matches!(
        repo.revise(&Change {
            put: vec![("catalogue/other.jsonc".into(), b"{}".to_vec())],
            remove: vec![],
            message: "No".into(),
        }),
        Err(ReviseError::Refused(_))
    ));
}

#[test]
fn only_an_account_id_as_ade_makes_it_names_a_scratch_folder() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let revision = repo.revise(&change()).unwrap();
    let fs_ = StdFs::new(Arc::clone(&tools.paths));
    let runtime = Runtime::new(tools.node.clone(), package_dir());
    let engine = Engine {
        platform: &tools.platform,
        fs: &fs_,
        runtime: &runtime,
        source: &repo,
    };
    let home = HomeSpec {
        client: Client::Codex,
        class: HomeClass::Created,
        root: tools.root.join("home-x"),
        user_home: tools.paths.home().to_owned(),
    };
    let outside = tools.root.join("outside");
    let outside_text = outside.to_string_lossy().into_owned();
    for id in [
        "../outside",
        outside_text.as_str(),
        "a1",
        "",
        "0193F0E8-1111-7222-8333-444455556666",
    ] {
        let error = engine
            .project(&ProjectRequest {
                account_id: id,
                n: 1,
                client: Client::Codex,
                features: &Feature::ALL,
                revision: &revision,
                owner_trees: &[],
                home: &home,
                approvals: &Approvals::default(),
                active: None,
            })
            .unwrap_err();
        assert_eq!(error.reason, Reason::Io, "{id}");
    }
    // Nothing was made for any of them.
    assert!(!outside.exists());
    assert!(!tools.paths.dirs().state.join("projection-scratch").exists());
}

#[test]
fn a_revision_starts_from_the_last_one_and_commits_exactly_its_change() {
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let first = repo.revise(&change()).unwrap();

    // Leftovers of an interrupted update: an unchecked file, and an edit of a tracked one.
    let rules = repo.dir().join(".rulesync/rules");
    fs::write(
        rules.join("leftover.md"),
        "---\nroot: false\nclaudecode:\n  channel: loop\n---\nx\n",
    )
    .unwrap();
    fs::write(
        rules.join("second.md"),
        "edited behind the repository's back\n",
    )
    .unwrap();
    let second = repo
        .revise(&Change {
            put: vec![(
                ".rulesync/rules/third.md".into(),
                b"---\nroot: false\ntargets: [\"*\"]\ndescription: t\nglobs: [\"**/*\"]\n---\nthird\n".to_vec(),
            )],
            remove: vec![],
            message: "Third".into(),
        })
        .unwrap();
    assert_ne!(second, first);
    assert!(!rules.join("leftover.md").exists());
    let kept = fs::read_to_string(rules.join("second.md")).unwrap();
    assert!(kept.contains("Second rule body"), "{kept}");
    // The commit holds the one new file and nothing else.
    let git_dir = repo.dir().to_owned();
    let output = std::process::Command::new("git")
        .args(["-C"])
        .arg(&git_dir)
        .args(["show", "--name-only", "--format=", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        ".rulesync/rules/third.md"
    );

    // A refused revision leaves the same state, and an empty change is no new revision.
    assert!(matches!(
        repo.revise(&Change {
            put: vec![(
                ".rulesync/rules/loop.md".into(),
                b"---\nclaudecode:\n  channel: loop\n---\n".to_vec()
            )],
            remove: vec![],
            message: "No".into(),
        }),
        Err(ReviseError::Refused(_))
    ));
    assert_eq!(repo.head().unwrap(), second);
}

#[test]
fn an_interrupted_initialization_is_made_again() {
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    // A repository folder that was never completed: `.git` without a commit.
    let dir = tools.paths.dirs().data.join("source");
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::write(dir.join("rulesync.jsonc"), "{ stale }").unwrap();
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    assert!(is_revision(&repo.head().unwrap()));
    assert_eq!(
        fs::read_to_string(dir.join("rulesync.jsonc")).unwrap(),
        CONFIG
    );
    // And a completed one is left alone.
    let head = repo.head().unwrap();
    let again = SourceRepo::open(&*tools.paths, &git).unwrap();
    assert_eq!(again.head().unwrap(), head);
}

/// A Git that cannot be started: every call fails, as a launch failure or a timeout does.
struct BrokenGit;

impl SourceGit for BrokenGit {
    fn run(
        &self,
        _cwd: &Path,
        _args: &[&str],
    ) -> Result<Vec<u8>, ade_core::homes::ProjectionError> {
        Err(ade_core::homes::ProjectionError::new(Reason::Source, "git"))
    }
}

#[test]
fn a_git_that_fails_never_leads_to_the_source_being_deleted() {
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let head = repo.revise(&change()).unwrap();
    let dir = tools.paths.dirs().data.join("source");
    // A Git that times out or fails to start is an error; nothing of the repository is touched.
    assert!(SourceRepo::open(&*tools.paths, &BrokenGit).is_err());
    assert!(dir.join(".git").exists());
    assert_eq!(repo.head().unwrap(), head);
    assert!(dir.join(".rulesync/rules/overview.md").exists());

    // A repository with refs but a HEAD that does not resolve is not an unborn one either.
    fs::write(dir.join(".git/HEAD"), "ref: refs/heads/missing\n").unwrap();
    assert!(SourceRepo::open(&*tools.paths, &git).is_err());
    assert!(dir.join(".git/refs").exists());

    // A repository positively without any commit is made again.
    fs::remove_dir_all(dir.join(".git")).unwrap();
    git.run(&dir, &["init", "--template=", "-b", "main"])
        .unwrap();
    let again = SourceRepo::open(&*tools.paths, &git).unwrap();
    assert!(is_revision(&again.head().unwrap()));
}

#[test]
fn a_name_with_wildcard_characters_is_never_a_pattern_for_other_files() {
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    repo.revise(&change()).unwrap();
    // `*.md` is a legal name under `rules/`, and a pattern if Git reads it as one. Windows allows
    // no `*` in a file name, so there the new file carries only the brackets.
    let name = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ".rulesync/rules/[a].md"
    } else {
        ".rulesync/rules/[a]*.md"
    };
    let head = repo
        .revise(&Change {
            put: vec![(
                name.into(),
                b"---\nroot: false\ntargets: [\"*\"]\ndescription: w\nglobs: [\"**/*\"]\n---\nw\n"
                    .to_vec(),
            )],
            remove: vec![".rulesync/rules/*.md".into()],
            message: "Wildcard".into(),
        })
        .unwrap();
    assert_eq!(repo.head().unwrap(), head);
    let rules = repo.dir().join(".rulesync/rules");
    assert!(rules.join("overview.md").exists());
    assert!(rules.join("second.md").exists());
    assert!(repo.dir().join(name).exists());
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo.dir())
        .args(["show", "--name-only", "--format=", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), name);
}

#[test]
fn a_cleanup_that_fails_is_reported_beside_the_original_error() {
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    // A checkout that is already gone is not a failure.
    repo.release(&tools.root.join("never-made")).unwrap();
    // One that cannot be removed is: here a plain file stands where a checkout should be.
    let file = tools.root.join("not-a-checkout");
    fs::write(&file, "x").unwrap();
    assert_eq!(repo.release(&file).unwrap_err().reason, Reason::Io);
    let error = ade_core::homes::ProjectionError::new(Reason::Rulesync, "the run")
        .with_cleanup(&["checkout".to_owned(), "projection-scratch".to_owned()]);
    assert_eq!(error.reason, Reason::Rulesync);
    assert_eq!(
        error.item.as_deref(),
        Some("the run; cleanup failed: checkout, projection-scratch")
    );
    let bare = ade_core::homes::ProjectionError::bare(Reason::Rulesync);
    assert_eq!(bare.clone().with_cleanup(&[]), bare);
}

#[test]
fn generator_handover_only_activates_selected_targets_after_review() {
    use std::cell::RefCell;

    use ade_core::homes::{
        Roots,
        handover::{FirstProjection, Inputs, approve, review},
        manifest::{Manifest, ManifestStore},
        project::Payload,
    };

    struct FakeProjector<'a> {
        engine: &'a Engine<'a>,
        home: &'a HomeSpec,
        writes: RefCell<Vec<PathBuf>>,
    }

    impl FirstProjection for FakeProjector<'_> {
        fn start(&self, baseline: &Manifest, inputs: &Inputs) {
            let generated = self
                .engine
                .project(&ProjectRequest {
                    account_id: &baseline.account_id,
                    n: 1,
                    client: self.home.client,
                    features: &inputs.features(),
                    revision: &inputs.source_revision,
                    owner_trees: &inputs.owner_roots,
                    home: self.home,
                    approvals: &inputs.approvals(baseline),
                    active: Some(baseline),
                })
                .unwrap();
            assert_eq!(generated.projection.revision, baseline.revision);
            assert_eq!(generated.projection.targets.len(), 1);
            for (target, expected) in generated
                .projection
                .targets
                .iter()
                .zip(&inputs.generated_hashes)
            {
                assert_eq!(&target.hash, expected);
                let Payload::File { bytes, .. } = &target.payload else {
                    panic!("expected rule file")
                };
                fs::write(&target.listed, bytes).unwrap();
                self.writes.borrow_mut().push(target.listed.clone());
            }
            assert!(generated.projection.deletions.is_empty());
        }
    }

    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git fixture is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let user_home = tools.paths.home().to_owned();
    let root = user_home.join(".claude");
    fs::create_dir_all(root.join("rules")).unwrap();
    let selected = root.join("rules/second.md");
    let kept = root.join("rules/mine.md");
    fs::write(&selected, "before handover").unwrap();
    fs::write(&kept, "current owner's file").unwrap();
    let owner_config = user_home.join(".aiglobal");
    let owner_root = owner_config.join(".rulesync");
    fs::create_dir_all(owner_root.join("rules")).unwrap();
    fs::write(
        owner_root.join("rules/mine.md"),
        "---\nroot: false\ntargets: [\"*\"]\ndescription: Mine\n---\nNext owner write\n",
    )
    .unwrap();
    let source_before = tree_digest(&owner_config).unwrap();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let fs = StdFs::new(Arc::clone(&tools.paths));
    let revision = repo.revise(&change()).unwrap();
    let runtime = Runtime::new(tools.node.clone(), package_dir());
    let engine = Engine {
        platform: &tools.platform,
        fs: &fs,
        runtime: &runtime,
        source: &repo,
    };
    let home = HomeSpec {
        client: Client::ClaudeCode,
        class: HomeClass::AdoptedPlain,
        root: root.clone(),
        user_home,
    };
    let roots = Roots {
        home: root.clone(),
        user_home: home.user_home.clone(),
    };
    let inputs = Inputs {
        source: owner_config.clone(),
        source_revision: revision.clone(),
        owner_roots: vec![OwnerRoot {
            tree: owner_root,
            approved: owner_config.clone(),
        }],
        features: vec!["rules".to_owned()],
        generated_hashes: Vec::new(),
    };
    let before = tree_digest(&root).unwrap();
    let generated = engine
        .project(&ProjectRequest {
            account_id: ACCOUNT,
            n: 0,
            client: home.client,
            features: &[Feature::Rules],
            revision: &revision,
            owner_trees: &inputs.owner_roots,
            home: &home,
            approvals: &Approvals::default(),
            active: None,
        })
        .unwrap();
    let review = review(&fs, &roots, &[], &[], generated, inputs);
    let id = review
        .targets
        .iter()
        .position(|row| row.target.id.path == selected.to_string_lossy())
        .unwrap();
    assert_ne!(
        review.targets[id].current_hash,
        review.targets[id].generated_hash
    );
    assert_eq!(tree_digest(&root).unwrap(), before);
    assert!(approve(&fs, &roots, ACCOUNT, &review, &[], &[]).is_err());

    fs::write(&selected, "changed since review").unwrap();
    assert!(approve(&fs, &roots, ACCOUNT, &review, &[id], &[]).is_err());
    fs::write(&selected, "before handover").unwrap();
    let (baseline, inputs) = approve(&fs, &roots, ACCOUNT, &review, &[id], &[]).unwrap();
    let store = ManifestStore::new(
        tools.paths.dirs().data.join("projection"),
        Arc::clone(&tools.paths),
    );
    let baseline = store.write_adoption(baseline, &inputs).unwrap();
    assert_eq!(baseline.n, 0);
    assert_eq!(
        store.read_adoption(ACCOUNT).unwrap(),
        Some((baseline.clone(), inputs.clone()))
    );
    assert_eq!(tree_digest(&root).unwrap(), before);
    assert!(
        approve(
            &fs,
            &roots,
            ACCOUNT,
            &review,
            &[id],
            std::slice::from_ref(&baseline)
        )
        .is_err()
    );

    // The former generator has stopped writing second.md. Its next write touches mine.md only.
    let external_writes = [kept.clone()];
    fs::write(&kept, "next external write").unwrap();
    let projector = FakeProjector {
        engine: &engine,
        home: &home,
        writes: RefCell::default(),
    };
    projector.start(&baseline, &inputs);
    assert_eq!(*projector.writes.borrow(), vec![selected.clone()]);
    assert!(!external_writes.contains(&selected));
    assert_eq!(fs::read_to_string(kept).unwrap(), "next external write");
    assert!(
        fs::read_to_string(selected)
            .unwrap()
            .contains("Second rule body")
    );
    assert_eq!(tree_digest(&owner_config).unwrap(), source_before);
    let mut projected = baseline.clone();
    projected.n = 1;
    store.write(&projected).unwrap();
    assert_eq!(store.read_adoption(ACCOUNT).unwrap().unwrap().0.n, 0);
    let adopted_again = store.write_adoption(baseline, &inputs).unwrap();
    assert_eq!(adopted_again.n, 2);
    assert_eq!(
        store.read_adoption(ACCOUNT).unwrap(),
        Some((adopted_again, inputs))
    );
}
