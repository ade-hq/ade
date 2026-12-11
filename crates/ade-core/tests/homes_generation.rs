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
        project::{Approvals, Engine, Generated, Handover, ProjectRequest},
        rows::{HomeClass, HomeSpec},
        rulesync::Runtime,
        source::{CONFIG, Change, RefusedWhy, ReviseError, RunnerGit, SourceRepo, is_revision},
    },
    store::UnitKind,
};
use ade_platform::{Environment, Paths, Platform, PlatformConfig, fake::test_paths};
use tempfile::TempDir;
use uuid::Uuid;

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
        .map(|dir| dir.join(program))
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

    fn source_dir(&self) -> PathBuf {
        let dir = self.paths.dirs().data.join("source");
        self.paths.ensure_private_dir(&dir).unwrap();
        dir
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
                br#"{ "version": 1, "hooks": { "sessionStart": [ { "type": "command", "command": "echo hi" } ] } }"#
                    .to_vec(),
            ),
        ],
        remove: vec![],
        message: "First revision".into(),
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
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(tools.source_dir(), &git).unwrap();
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
        state_dir: &state,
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
        let root = accounts.join(client.slug()).join("a1");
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
    };
    let project = |client: Client, n: u64, home: &HomeSpec, approvals: &Approvals| {
        engine
            .project(&ProjectRequest {
                account_id: "a1",
                n,
                client,
                features: &Feature::ALL,
                revision: &revision,
                owner_tree: None,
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
    let none = Approvals::default();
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
        fs::read_dir(state.join("projection-scratch/a1"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn a_revision_that_asks_for_an_unsupported_output_is_refused_and_nothing_is_committed() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(tools.source_dir(), &git).unwrap();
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
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(tools.source_dir(), &git).unwrap();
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
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(tools.source_dir(), &git).unwrap();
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
        state_dir: &state,
    };
    let home = HomeSpec {
        client: Client::Codex,
        class: HomeClass::Created,
        root: tools.root.join("home-x"),
        user_home: tools.paths.home().to_owned(),
    };
    let error = engine
        .project(&ProjectRequest {
            account_id: "a1",
            n: 1,
            client: Client::Codex,
            features: &Feature::ALL,
            revision: &revision,
            owner_tree: None,
            home: &home,
            approvals: &Approvals::default(),
            active: None,
        })
        .unwrap_err();
    assert_eq!(error.reason, Reason::Rulesync);
    assert!(!state.join("projection-scratch").exists());
}

/// A synthetic owner's tree: what the reference setup holds, with the items 1.6 leaves out.
fn owner_tree(home: &Path, body: &str) -> PathBuf {
    let tree = home.join(".config/rulesync/.rulesync");
    let put = |rel: &str, text: &str| {
        let path = tree.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    put(
        "skills/demo/SKILL.md",
        &format!("---\nname: demo\ndescription: Owner demo\n---\n{body}\n"),
    );
    put("skills/demo/.env", "TOKEN=owner-only\n");
    put("skills/demo/notes/keep.md", "kept\n");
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
            "leaky": { "command": "npx", "env": { "TOKEN": "not-a-reference" } }
        } }"#,
    );
    put("hooks.jsonc", r#"{ "hooks": {} }"#);
    put("antigravity/extra.txt", "not defined by Rulesync\n");
    put("gemini.jsonc", "{}");
    tree
}

#[test]
fn the_owners_tree_is_the_second_input_root_and_joins_the_revision() {
    if std::env::consts::OS != "linux" {
        return;
    }
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(tools.source_dir(), &git).unwrap();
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
        state_dir: &state,
    };
    let home = tools.paths.home().to_owned();
    let tree = owner_tree(&home, "OWNER body");
    let spec = {
        let root = tools.paths.dirs().data.join("accounts/claude/a1");
        fs::create_dir_all(&root).unwrap();
        HomeSpec {
            client: Client::ClaudeCode,
            class: HomeClass::Created,
            root,
            user_home: home.clone(),
        }
    };
    let consent = Approvals {
        created_home_consent: true,
        handovers: vec![],
    };
    let project = |n: u64, owner: Option<&Path>| {
        engine
            .project(&ProjectRequest {
                account_id: "a1",
                n,
                client: Client::ClaudeCode,
                features: &Feature::ALL,
                revision: &revision,
                owner_tree: owner,
                home: &spec,
                approvals: &consent,
                active: None,
            })
            .unwrap()
    };
    let without = project(1, None);
    let with = project(2, Some(&tree));
    let again = project(3, Some(&tree));

    // An owner skill named like an ADE skill wins in the scratch output.
    let demo = |generated: &Generated| {
        generated
            .projection
            .targets
            .iter()
            .find(|target| target.id.to_string().ends_with("/skills/demo"))
            .map(|target| format!("{:?}", target.payload))
            .unwrap()
    };
    assert_ne!(demo(&without), demo(&with));
    assert_eq!(demo(&with), demo(&again));
    assert!(shown(&with, &spec.root).contains("/skills/own"));
    assert!(shown(&with, &spec.root).contains("/rules/mine.md"));
    assert!(shown(&with, &spec.root).contains("/.claude.json [mcpServers.kept]"));

    // What 1.6 leaves out is listed by name, and none of it reached the output.
    let listed: BTreeSet<String> = with.left_out.iter().map(|item| item.item.clone()).collect();
    assert_eq!(
        listed,
        set(&["skills/demo/.env", "rules/loop.md", "mcp.jsonc"])
    );
    assert!(with.left_out.iter().any(|item| matches!(
        &item.why,
        RefusedWhy::LiteralSecret { server, .. } if server == "leaky"
    )));
    let shown_with = shown(&with, &spec.root);
    assert!(!shown_with.iter().any(|target| target.contains("leaky")));
    // The catalogue server is in no home target, with or without the owner's tree.
    for generated in [&without, &with] {
        assert!(
            !shown(generated, &spec.root)
                .iter()
                .any(|target| target.contains("per-project"))
        );
    }

    // The revision is the source commit plus the snapshot hash; the same tree gives the same
    // revision and the same scratch bytes; a change in the owner's tree changes the revision.
    assert_eq!(without.projection.revision, revision);
    let hash = with.snapshot_hash.clone().unwrap();
    assert_eq!(with.projection.revision, format!("{revision}+{hash}"));
    assert_eq!(with.projection.revision, again.projection.revision);
    assert_eq!(with.scratch_digest, again.scratch_digest);
    owner_tree(&home, "OWNER body, edited");
    let edited = project(4, Some(&tree));
    assert_ne!(edited.snapshot_hash.unwrap(), hash);
    assert_ne!(edited.projection.revision, with.projection.revision);

    // Reads only: after one more run the owner's folder and the rest of the fake home are as
    // they were, and the snapshot went with its scratch directory.
    let home_before = tree_digest(&home).unwrap();
    project(5, Some(&tree));
    assert_eq!(tree_digest(&home).unwrap(), home_before);
    assert!(!state.join("projection-scratch/a1/5").exists());
}

#[test]
fn the_catalogue_file_is_checked_like_mcp_and_kept_out_of_every_input_root() {
    let tools = Tools::new();
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(tools.source_dir(), &git).unwrap();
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
