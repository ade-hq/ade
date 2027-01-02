//! S11-b acceptance with fake created homes (docs/contracts/homes.md section 7): activation,
//! waiting for the client, re-checks, recovery, pause and resolve, rollback and the Codex
//! targets, run with the pinned Rulesync and Git. Linux only, as the S11-a fixtures.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use ade_core::{
    git::{GitRunner, refresh_git},
    homes::{
        Client, Feature, Owner, ProjectionError, Reason, Roots, Scope, StdFs, TargetId,
        activate::{Interrupt, NoSeam, Seam, interrupted},
        approved,
        catalogue::{CatalogueServer, Fixed, Place, Transport},
        codex_trust::with_trust,
        generate::{EngineGenerator, NO_SNAPSHOT, SkillImporter},
        hashing::value_hash,
        journal::JournalStore,
        manifest::{Manifest, ManifestEntry, ManifestStore},
        project::{Approvals, Engine, OwnerRoot, Projection},
        projector::{
            CLIENT_RUNNING, Choice, Generate, Inputs, Projector, Resolved, StateName, StateStore,
        },
        rows::{HomeClass, HomeSpec},
        rulesync::Runtime,
        running::{ClientHome, ProcTable, ProcessTable, Unreadable, processes_in_home},
        service::{self, AccountHome, Action, Context, RulesyncFinder},
        source::{Change, RunnerGit, SourceRepo},
    },
    store::UnitKind,
};
use ade_platform::{Environment, Paths, Platform, PlatformConfig, fake::test_paths};
use tempfile::TempDir;
use uuid::Uuid;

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
        let suffix = format!("a{}", &Uuid::now_v7().simple().to_string()[20..]);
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

fn rule(root: bool, name: &str, body: &str) -> Vec<u8> {
    format!(
        "---\nroot: {root}\ntargets: [\"*\"]\ndescription: {name}\nglobs: [\"**/*\"]\n---\n{body}\n"
    )
    .into_bytes()
}

fn first() -> Change {
    Change {
        put: vec![
            (".rulesync/rules/overview.md".into(), rule(true, "Root", "Root v1")),
            (".rulesync/rules/second.md".into(), rule(false, "Second", "Second v1")),
            (
                ".rulesync/skills/demo/SKILL.md".into(),
                b"---\nname: demo\ndescription: Demo skill\n---\nDemo skill body\n".to_vec(),
            ),
            (".rulesync/skills/demo/helper.sh".into(), b"echo x\n".to_vec()),
            (
                ".rulesync/mcp.jsonc".into(),
                br#"{ "mcpServers": {
                    "alpha": { "command": "npx", "args": ["-y", "alpha"], "env": { "TOKEN": "${ALPHA_TOKEN}" } }
                } }"#
                .to_vec(),
            ),
        ],
        remove: vec![],
        message: "First revision".into(),
    }
}

fn second() -> Change {
    Change {
        put: vec![
            (
                ".rulesync/rules/overview.md".into(),
                rule(true, "Root", "Root v2"),
            ),
            (
                ".rulesync/rules/second.md".into(),
                rule(false, "Second", "Second v2"),
            ),
        ],
        remove: vec![],
        message: "Second revision".into(),
    }
}

/// No process of any client runs.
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

/// Edits a target, or stops the core, right before the last re-check of the target whose path
/// ends with `suffix`.
struct EditBefore {
    suffix: &'static str,
    crash: bool,
}

impl Seam for EditBefore {
    fn before_recheck(&self, id: &TargetId) -> Interrupt {
        if !id.path.ends_with(self.suffix) {
            return Interrupt::Continue;
        }
        if self.crash {
            return Interrupt::Crash;
        }
        fs::write(&id.path, "the owner's edit\n").unwrap();
        Interrupt::Continue
    }
}

struct Ctx<'a> {
    projector: Projector<'a>,
    repo: &'a SourceRepo<'a>,
    home: &'a Path,
    user_home: &'a Path,
    manifests: &'a ManifestStore,
    journal: &'a JournalStore,
}

struct Options<'a> {
    client: Client,
    table: &'a dyn ProcessTable,
    programs: Vec<PathBuf>,
    seam: &'a dyn Seam,
    owner_trees: Vec<OwnerRoot>,
    live: &'a dyn Fn() -> usize,
    /// Runs while the projection is generated, before activation.
    during_generate: &'a dyn Fn(),
    memory: bool,
}

fn no_generations() -> usize {
    0
}

fn nothing() {}

fn options<'a>(client: Client) -> Options<'a> {
    Options {
        client,
        table: &NoProcesses,
        programs: Vec::new(),
        seam: &NoSeam,
        owner_trees: Vec::new(),
        live: &no_generations,
        during_generate: &nothing,
        memory: false,
    }
}

/// The production generator with a hook inside the generation.
struct Hooked<'a> {
    inner: &'a dyn Generate,
    hook: &'a dyn Fn(),
}

impl Generate for Hooked<'_> {
    fn generate(
        &self,
        revision: &str,
        n: u64,
        active: Option<&Manifest>,
        inputs: Option<&Inputs>,
    ) -> Result<(Projection, Inputs), ProjectionError> {
        let generated = self.inner.generate(revision, n, active, inputs);
        (self.hook)();
        generated
    }
}

fn created_home(tools: &Tools, client: Client) -> PathBuf {
    let home = tools
        .paths
        .dirs()
        .data
        .join("accounts")
        .join(client.slug())
        .join(ACCOUNT);
    fs::create_dir_all(&home).unwrap();
    home.canonicalize().unwrap()
}

fn with<R>(tools: &Tools, options: Options<'_>, body: impl FnOnce(&Ctx<'_>) -> R) -> R {
    let git = RunnerGit(&tools.runner);
    let repo = SourceRepo::open(&*tools.paths, &git).unwrap();
    let fs = StdFs::new(Arc::clone(&tools.paths));
    let runtime = Runtime::new(tools.node.clone(), package_dir());
    let engine = Engine {
        platform: &tools.platform,
        fs: &fs,
        runtime: &runtime,
        source: &repo,
    };
    let data = tools.paths.dirs().data.canonicalize().unwrap();
    let home = created_home(tools, options.client);
    let user_home = tools.paths.home().canonicalize().unwrap();
    let spec = HomeSpec {
        client: options.client,
        class: HomeClass::Created,
        root: home.clone(),
        user_home: user_home.clone(),
    };
    let approvals = Approvals {
        created_home_consent: true,
        ..Approvals::default()
    };
    let server = |name: &str, place, oauth| CatalogueServer {
        name: name.into(),
        place,
        transport: if oauth {
            Transport::Url("https://mcp.example.com/mcp".into())
        } else {
            Transport::Stdio
        },
        oauth,
        variables: vec!["DOCS_TOKEN".into()],
    };
    let catalogue = Fixed(vec![
        server("docs", Place::PerProject, false),
        server("search", Place::PerProject, false),
        server("signin", Place::PerProject, true),
        server("remote", Place::Everywhere, true),
    ]);
    let features = [Feature::Rules, Feature::Skills, Feature::Mcp];
    let generator = EngineGenerator {
        engine: &engine,
        account_id: ACCOUNT,
        client: options.client,
        features: &features,
        owner_trees: &options.owner_trees,
        home: &spec,
        approvals: &approvals,
        data: &data,
        canonical_home: &home,
        catalogue: &catalogue,
        memory: options.memory,
    };
    let hooked = Hooked {
        inner: &generator,
        hook: options.during_generate,
    };
    let lock = Mutex::new(());
    let importer = SkillImporter {
        fs: &fs,
        source: &repo,
        home: &home,
    };
    let store_root = data.join("projection");
    let manifests = ManifestStore::new(store_root.clone(), Arc::clone(&tools.paths));
    let journal = JournalStore::new(store_root.clone(), Arc::clone(&tools.paths));
    let states = StateStore::new(store_root, Arc::clone(&tools.paths));
    let roots = Roots {
        home: home.clone(),
        user_home: user_home.clone(),
    };
    let client_home = ClientHome {
        client: options.client,
        home: home.clone(),
        plain: user_home.join(options.client.plain_home()),
        programs: options.programs,
    };
    let projector = Projector {
        account_id: ACCOUNT,
        generator_name: "rulesync@46.0.0",
        fs: &fs,
        paths: &*tools.paths,
        roots: &roots,
        manifests: &manifests,
        journal: &journal,
        states: &states,
        table: options.table,
        home: &client_home,
        live_generations: options.live,
        lock: &lock,
        generator: &hooked,
        importer: &importer,
        seam: options.seam,
    };
    body(&Ctx {
        projector,
        repo: &repo,
        home: &home,
        user_home: &user_home,
        manifests: &manifests,
        journal: &journal,
    })
}

/// Every regular file below `root`, relative, with `/` separators.
fn files(root: &Path) -> BTreeSet<String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn linux() -> bool {
    std::env::consts::OS == "linux"
}

#[test]
fn a_created_claude_code_home_gets_exactly_its_rows_and_no_user_path() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let before = ade_core::homes::hashing::tree_digest(tools.paths.home()).unwrap();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert_eq!(
            files(ctx.home),
            set(&[
                ".claude.json",
                "CLAUDE.md",
                "rules/second.md",
                "skills/demo/SKILL.md",
                "skills/demo/helper.sh"
            ])
        );
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v1"));
        let document: serde_json::Value =
            serde_json::from_str(&text(&ctx.home.join(".claude.json"))).unwrap();
        assert_eq!(
            document["mcpServers"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["alpha"]
        );
        let manifest = ctx.manifests.active(ACCOUNT).unwrap().unwrap();
        assert!(manifest.entries.iter().all(|entry| {
            entry.scope == Scope::CreatedHome && Path::new(&entry.path).starts_with(ctx.home)
        }));
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
        // Nothing reached the OS user's home: no sidecar, no shared skills.
        assert!(!ctx.user_home.join(".claude.json").exists());
        assert!(!ctx.user_home.join(".agents").exists());
    });
    assert_eq!(
        ade_core::homes::hashing::tree_digest(tools.paths.home()).unwrap(),
        before
    );
}

#[test]
fn a_created_codex_home_gets_its_rows_hooks_and_catalogue_keys() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    // The owner's tree defines `docs` in its Codex map only: his server is the one generated, and
    // ADE adds no `ade-mcp` entry of that name.
    let owner = tools.root.join("owner");
    fs::create_dir_all(owner.join(".rulesync")).unwrap();
    fs::write(
        owner.join(".rulesync/mcp.jsonc"),
        r#"{ "mcpServers": {}, "codexcli": { "mcpServers": { "docs": { "command": "own-docs" } } } }"#,
    )
    .unwrap();
    let mut options = options(Client::Codex);
    options.owner_trees = vec![OwnerRoot {
        tree: owner.join(".rulesync"),
        approved: owner.clone(),
    }];
    with(&tools, options, |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert_eq!(
            files(ctx.home),
            set(&[
                "AGENTS.md",
                "config.toml",
                "hooks.json",
                "skills/demo/SKILL.md",
                "skills/demo/helper.sh"
            ])
        );
        let hooks: serde_json::Value =
            serde_json::from_str(&text(&ctx.home.join("hooks.json"))).unwrap();
        let data = tools.paths.dirs().data.canonicalize().unwrap();
        assert_eq!(
            hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"],
            format!(
                "exec '{}' --ade-hook codex_hook SessionStart",
                data.join("bin/ade-hook").display()
            )
        );
        let config: toml::Table = toml::from_str(&text(&ctx.home.join("config.toml"))).unwrap();
        let servers = config["mcp_servers"].as_table().unwrap();
        let names: BTreeSet<&str> = servers.keys().map(String::as_str).collect();
        // alpha from the source, docs from the owner's tree, search through ade-mcp, remote as a
        // plain URL entry; signin (OAuth by project) gets no Codex entry.
        assert_eq!(names, BTreeSet::from(["alpha", "docs", "remote", "search"]));
        assert_eq!(servers["docs"]["command"].as_str(), Some("own-docs"));
        assert_eq!(
            servers["search"]["command"].as_str(),
            Some(data.join("bin/ade-mcp").to_str().unwrap())
        );
        assert_eq!(
            servers["search"]["env_vars"].as_array().unwrap()[0].as_str(),
            Some("ADE_MCP_ON")
        );
        assert_eq!(
            servers["remote"]
                .as_table()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["url"]
        );
        assert!(!ctx.user_home.join(".agents").exists());
        assert!(!ctx.user_home.join(".codex").exists());
    });
}

#[test]
fn a_running_client_makes_the_projection_wait_and_it_runs_after_the_exit() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let home = created_home(&tools, Client::Codex);
    // A fake Codex of this home: it waits on its input and exits when that closes.
    let program = tools.root.join("bin/codex");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    ade_platform::fixture_fs::write_script(&program, "#!/bin/sh\nread line\n", 0o755).unwrap();
    ade_platform::set_permission_bits(&program, 0o755).unwrap();
    let mut child = Command::new(&program)
        .env("CODEX_HOME", &home)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut options = options(Client::Codex);
    options.table = &ProcTable;
    options.programs = vec![program.canonicalize().unwrap()];
    with(&tools, options, |ctx| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while processes_in_home(&ProcTable, ctx.projector.home).is_empty() {
            assert!(Instant::now() < deadline, "the fake client never showed up");
            std::thread::sleep(Duration::from_millis(20));
        }
        let revision = ctx.repo.revise(&first()).unwrap();
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Waiting);
        assert_eq!(state.reason.as_deref(), Some(CLIENT_RUNNING));
        assert!(
            files(ctx.home).is_empty(),
            "nothing is written while it runs"
        );

        drop(child.stdin.take());
        child.wait().unwrap();
        let state = ctx.projector.retry().unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(files(ctx.home).contains("AGENTS.md"));
    });
}

#[test]
fn an_edit_between_the_check_and_a_rename_stops_survives_and_the_renamed_go_back() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let revision = with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        ctx.repo.revise(&second()).unwrap()
    });
    let seam = EditBefore {
        suffix: "rules/second.md",
        crash: false,
    };
    let mut options = options(Client::ClaudeCode);
    options.seam = &seam;
    with(&tools, options, |ctx| {
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Paused, "{state:?}");
        assert_eq!(state.paths.len(), 1);
        assert!(state.paths[0].ends_with("rules/second.md"));
        // The renamed root rule went back; the edit survived.
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v1"));
        assert_eq!(
            text(&ctx.home.join("rules/second.md")),
            "the owner's edit\n"
        );
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
        assert_eq!(ctx.manifests.list(ACCOUNT).unwrap(), [1]);
    });
}

#[test]
fn after_a_crash_and_a_later_owner_edit_recovery_pauses_instead_of_restoring() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let revision = with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        ctx.repo.revise(&second()).unwrap()
    });
    let seam = EditBefore {
        suffix: "rules/second.md",
        crash: true,
    };
    let mut crashing = options(Client::ClaudeCode);
    crashing.seam = &seam;
    with(&tools, crashing, |ctx| {
        assert_eq!(ctx.projector.apply(&revision), Err(interrupted()));
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_some());
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v2"));
        fs::write(ctx.home.join("CLAUDE.md"), "edited after the crash\n").unwrap();
    });
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Paused, "{state:?}");
        assert!(state.paths[0].ends_with("CLAUDE.md"));
        assert_eq!(
            text(&ctx.home.join("CLAUDE.md")),
            "edited after the crash\n"
        );
        assert!(text(&ctx.home.join("rules/second.md")).contains("Second v1"));
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
    });
}

#[test]
fn a_resolution_is_refused_when_the_paused_content_changed_after_review() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        fs::write(ctx.home.join("CLAUDE.md"), "first edit\n").unwrap();
        let paused = ctx.projector.check().unwrap();
        assert_eq!(paused.state, StateName::Paused);
        let reviewed = paused.pause.unwrap().id;
        fs::write(ctx.home.join("CLAUDE.md"), "second edit\n").unwrap();
        let Resolved::Refused(state) = ctx.projector.resolve(&reviewed, Choice::Restore).unwrap()
        else {
            panic!("the resolution ran on content the owner did not review");
        };
        assert_eq!(state.state, StateName::Paused);
        assert_ne!(state.pause.unwrap().id, reviewed);
        assert_eq!(text(&ctx.home.join("CLAUDE.md")), "second edit\n");
    });
}

#[test]
fn a_paused_edit_that_stayed_as_reviewed_resolves_with_either_choice() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        let notes = ctx.home.join("skills/demo/notes.md");

        // «Вернуть версию adehq».
        fs::write(&notes, "the owner's notes\n").unwrap();
        let pause = ctx.projector.check().unwrap().pause.unwrap();
        let Resolved::Done(state) = ctx.projector.resolve(&pause.id, Choice::Restore).unwrap()
        else {
            panic!("refused");
        };
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(!notes.exists());

        // «Взять изменения в источник».
        fs::write(&notes, "the owner's notes\n").unwrap();
        let pause = ctx.projector.check().unwrap().pause.unwrap();
        let Resolved::Done(state) = ctx
            .projector
            .resolve(&pause.id, Choice::TakeChanges)
            .unwrap()
        else {
            panic!("refused");
        };
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert_eq!(text(&notes), "the owner's notes\n");
        assert!(
            ctx.repo
                .dir()
                .join(".rulesync/skills/demo/notes.md")
                .is_file()
        );
        assert_eq!(ctx.projector.check().unwrap().state, StateName::Ok);
    });
}

#[test]
fn a_rollback_writes_the_earlier_revision_and_keeps_its_manifest() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let first = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&first).unwrap().state, StateName::Ok);
        let second = ctx.repo.revise(&second()).unwrap();
        assert_eq!(ctx.projector.apply(&second).unwrap().state, StateName::Ok);
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v2"));

        let state = ctx.projector.rollback(1).unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert_eq!(state.pinned, [1]);
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v1"));
        assert!(text(&ctx.home.join("rules/second.md")).contains("Second v1"));
        assert_eq!(ctx.manifests.list(ACCOUNT).unwrap(), [1, 2, 3]);

        // A paused account is resolved first.
        fs::write(ctx.home.join("CLAUDE.md"), "edit\n").unwrap();
        assert_eq!(ctx.projector.check().unwrap().state, StateName::Paused);
        assert!(ctx.projector.rollback(2).is_err());
    });
}

/// Moves the home away and leaves a link to it under the old name, right before the re-check of
/// the target whose path ends with `suffix`.
struct SwapHome {
    suffix: &'static str,
    home: PathBuf,
    moved: PathBuf,
}

impl Seam for SwapHome {
    fn before_recheck(&self, id: &TargetId) -> Interrupt {
        if id.path.ends_with(self.suffix) && !self.moved.exists() {
            fs::rename(&self.home, &self.moved).unwrap();
            let linked = Command::new("ln")
                .arg("-s")
                .arg(&self.moved)
                .arg(&self.home)
                .status()
                .unwrap();
            assert!(linked.success());
        }
        Interrupt::Continue
    }
}

/// Stops the core right after the manifest is written, before the journal is deleted.
struct CrashAfterCommit;

impl Seam for CrashAfterCommit {
    fn after_commit(&self) -> Interrupt {
        Interrupt::Crash
    }
}

/// The sync after the rename of the target whose path ends with `suffix` fails.
struct FailAfterRename(&'static str);

impl Seam for FailAfterRename {
    fn after_rename(&self, id: &TargetId) -> Interrupt {
        if id.path.ends_with(self.0) {
            Interrupt::Fail
        } else {
            Interrupt::Continue
        }
    }
}

#[test]
fn a_crash_after_the_commit_never_reverts_the_committed_projection() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let revision = with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        ctx.repo.revise(&second()).unwrap()
    });
    let mut crashing = options(Client::ClaudeCode);
    crashing.seam = &CrashAfterCommit;
    with(&tools, crashing, |ctx| {
        assert_eq!(ctx.projector.apply(&revision), Err(interrupted()));
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_some());
        assert_eq!(ctx.manifests.list(ACCOUNT).unwrap(), [1, 2]);
    });
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let state = ctx.projector.check().unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v2"));
        assert!(text(&ctx.home.join("rules/second.md")).contains("Second v2"));
        assert_eq!(ctx.manifests.list(ACCOUNT).unwrap(), [1, 2]);
    });
}

#[test]
fn a_failed_sync_after_a_rename_puts_that_target_back() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let revision = with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        ctx.repo.revise(&second()).unwrap()
    });
    let seam = FailAfterRename("CLAUDE.md");
    let mut failing = options(Client::ClaudeCode);
    failing.seam = &seam;
    with(&tools, failing, |ctx| {
        assert!(ctx.projector.apply(&revision).is_err());
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v1"));
        assert!(text(&ctx.home.join("rules/second.md")).contains("Second v1"));
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
        assert_eq!(ctx.manifests.list(ACCOUNT).unwrap(), [1]);
    });
}

#[test]
fn a_home_swapped_for_a_link_before_a_rename_is_never_written_through() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let revision = with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        ctx.repo.revise(&second()).unwrap()
    });
    let home = created_home(&tools, Client::ClaudeCode);
    let seam = SwapHome {
        suffix: "CLAUDE.md",
        moved: home.with_file_name("moved"),
        home,
    };
    let mut swapping = options(Client::ClaudeCode);
    swapping.seam = &seam;
    with(&tools, swapping, |ctx| {
        let result = ctx.projector.apply(&revision);
        assert!(
            !matches!(&result, Ok(state) if state.state == StateName::Ok),
            "{result:?}"
        );
        assert!(text(&seam.moved.join("CLAUDE.md")).contains("Root v1"));
    });
}

#[test]
fn a_launch_during_generation_makes_the_projection_wait_and_writes_nothing() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let live = AtomicUsize::new(0);
    let count = || live.load(Ordering::SeqCst);
    let launch = || live.store(1, Ordering::SeqCst);
    let mut launching = options(Client::ClaudeCode);
    launching.live = &count;
    launching.during_generate = &launch;
    with(&tools, launching, |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Waiting, "{state:?}");
        assert_eq!(state.reason.as_deref(), Some(CLIENT_RUNNING));
        assert!(files(ctx.home).is_empty());
        assert!(ctx.manifests.list(ACCOUNT).unwrap().is_empty());
    });
}

#[test]
fn ade_trust_keys_survive_a_later_projection_and_read_as_no_drift() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    with(&tools, options(Client::Codex), |ctx| {
        let first = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&first).unwrap().state, StateName::Ok);
        // Codex wrote the trust key through its app-server; ADE recorded it (3.2).
        let config = ctx.home.join("config.toml");
        let mut document: toml_edit::DocumentMut = text(&config).parse().unwrap();
        document["hooks"]["state"]["k1"]["trusted_hash"] = toml_edit::value("sha256:c");
        fs::write(&config, document.to_string()).unwrap();
        let active = ctx.manifests.active(ACCOUNT).unwrap().unwrap();
        let entry = ManifestEntry {
            path: config.to_string_lossy().into_owned(),
            kind: ade_core::homes::TargetKind::Key,
            key_path: Some(vec![
                "hooks".into(),
                "state".into(),
                "k1".into(),
                "trusted_hash".into(),
            ]),
            hash: value_hash(&serde_json::Value::String("sha256:c".into())),
            mode: None,
            scope: Scope::CodexTrustKeys,
            approval: ade_core::homes::Approval::HookDialog,
            revision: active.revision.clone(),
            owner: Owner::Ade,
        };
        ctx.manifests
            .write(&with_trust(&active, 2, vec![entry]))
            .unwrap();
        assert_eq!(ctx.projector.check().unwrap().state, StateName::Ok);

        let second = ctx.repo.revise(&second()).unwrap();
        let state = ctx.projector.apply(&second).unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        let config: toml::Table = toml::from_str(&text(&config)).unwrap();
        assert_eq!(
            config["hooks"]["state"]["k1"]["trusted_hash"].as_str(),
            Some("sha256:c")
        );
        let active = ctx.manifests.active(ACCOUNT).unwrap().unwrap();
        assert!(
            active
                .entries
                .iter()
                .any(|entry| entry.scope == Scope::CodexTrustKeys)
        );
        assert_eq!(ctx.projector.check().unwrap().state, StateName::Ok);
    });
}

#[test]
fn a_pause_at_the_first_projection_resolves_without_an_active_manifest() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let home = created_home(&tools, Client::ClaudeCode);
    fs::write(home.join("CLAUDE.md"), "the owner's own\n").unwrap();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        assert_eq!(ctx.projector.get().unwrap().state, StateName::Never);
        let revision = ctx.repo.revise(&first()).unwrap();
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Paused, "{state:?}");
        let pause = state.pause.unwrap();
        let Resolved::Done(state) = ctx.projector.resolve(&pause.id, Choice::Restore).unwrap()
        else {
            panic!("refused");
        };
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v1"));
    });
}

#[test]
fn a_pause_whose_edit_was_undone_resolves_from_the_current_content() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        let projected = fs::read(ctx.home.join("CLAUDE.md")).unwrap();
        fs::write(ctx.home.join("CLAUDE.md"), "edit\n").unwrap();
        let pause = ctx.projector.check().unwrap().pause.unwrap();
        fs::write(ctx.home.join("CLAUDE.md"), &projected).unwrap();
        let Resolved::Refused(state) = ctx.projector.resolve(&pause.id, Choice::Restore).unwrap()
        else {
            panic!("the resolution ran on content the owner did not review");
        };
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(state.pause.is_none());
    });
}

#[test]
fn taking_changes_refuses_content_changed_after_review() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        let notes = ctx.home.join("skills/demo/notes.md");
        fs::write(&notes, "reviewed\n").unwrap();
        let pause = ctx.projector.check().unwrap().pause.unwrap();
        fs::write(&notes, "changed after review\n").unwrap();
        let Resolved::Refused(state) = ctx
            .projector
            .resolve(&pause.id, Choice::TakeChanges)
            .unwrap()
        else {
            panic!("bytes the owner never reviewed reached the source");
        };
        assert_eq!(state.state, StateName::Paused);
        assert!(
            !ctx.repo
                .dir()
                .join(".rulesync/skills/demo/notes.md")
                .exists()
        );
    });
}

#[test]
fn memory_adds_ade_memory_and_a_rollback_uses_the_recorded_inputs() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let servers = |ctx: &Ctx<'_>| -> BTreeSet<String> {
        let config: toml::Table = toml::from_str(&text(&ctx.home.join("config.toml"))).unwrap();
        config["mcp_servers"]
            .as_table()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    };
    let mut remembering = options(Client::Codex);
    remembering.memory = true;
    with(&tools, remembering, |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        assert!(servers(ctx).contains("ade-memory"));
        let config: toml::Table = toml::from_str(&text(&ctx.home.join("config.toml"))).unwrap();
        let entry = &config["mcp_servers"]["ade-memory"];
        assert!(
            entry["command"]
                .as_str()
                .unwrap()
                .ends_with("/bin/ade-memory")
        );
        assert_eq!(entry["env_vars"].as_array().unwrap().len(), 3);
    });
    with(&tools, options(Client::Codex), |ctx| {
        let revision = ctx.repo.revise(&second()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        assert!(!servers(ctx).contains("ade-memory"));

        let state = ctx.projector.rollback(1).unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(servers(ctx).contains("ade-memory"));
        assert!(ctx.projector.rollback(0).is_err());
    });
}

fn third() -> Change {
    Change {
        put: vec![(
            ".rulesync/skills/extra/SKILL.md".into(),
            b"---\nname: extra\ndescription: Extra skill\n---\nExtra body\n".to_vec(),
        )],
        remove: vec![],
        message: "Third revision".into(),
    }
}

#[test]
fn a_failed_sync_after_a_new_folder_lands_puts_it_back() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let revision = with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
        ctx.repo.revise(&third()).unwrap()
    });
    let seam = FailAfterRename("skills/extra");
    let mut failing = options(Client::ClaudeCode);
    failing.seam = &seam;
    with(&tools, failing, |ctx| {
        assert!(ctx.projector.apply(&revision).is_err());
        assert!(!ctx.home.join("skills/extra").exists());
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
        assert_eq!(ctx.manifests.list(ACCOUNT).unwrap(), [1]);
    });
}

#[test]
fn a_first_projection_committed_before_a_stop_reads_as_that_projection() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let mut crashing = options(Client::ClaudeCode);
    crashing.seam = &CrashAfterCommit;
    with(&tools, crashing, |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision), Err(interrupted()));
        assert_eq!(ctx.manifests.list(ACCOUNT).unwrap(), [1]);
    });
    with(&tools, options(Client::ClaudeCode), |ctx| {
        assert_eq!(ctx.projector.get().unwrap().state, StateName::Ok);
        let state = ctx.projector.check().unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v1"));
    });
}

#[test]
fn a_stop_during_the_first_projection_and_an_edit_can_be_restored() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let seam = EditBefore {
        suffix: "rules/second.md",
        crash: true,
    };
    let mut crashing = options(Client::ClaudeCode);
    crashing.seam = &seam;
    with(&tools, crashing, |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision), Err(interrupted()));
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_some());
        assert!(ctx.manifests.list(ACCOUNT).unwrap().is_empty());
        fs::write(ctx.home.join("CLAUDE.md"), "edited after the stop\n").unwrap();
    });
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let state = ctx.projector.check().unwrap();
        assert_eq!(state.state, StateName::Paused, "{state:?}");
        let pause = state.pause.unwrap();
        assert!(pause.revision.is_some(), "the pause can be restored");
        let Resolved::Done(state) = ctx.projector.resolve(&pause.id, Choice::Restore).unwrap()
        else {
            panic!("refused");
        };
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v1"));
        assert!(ctx.journal.read(ACCOUNT).unwrap().is_none());
    });
}

#[test]
fn a_rollback_to_a_revision_that_read_no_owner_tree_is_refused_once_one_is_set() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let owner = tools.root.join("owner");
    fs::create_dir_all(owner.join("rules")).unwrap();
    fs::write(
        owner.join("rules/mine.md"),
        "---\nroot: false\ntargets: [\"*\"]\ndescription: mine\nglobs: [\"**/*\"]\n---\nmine\n",
    )
    .unwrap();
    with(&tools, options(Client::ClaudeCode), |ctx| {
        let revision = ctx.repo.revise(&first()).unwrap();
        assert_eq!(ctx.projector.apply(&revision).unwrap().state, StateName::Ok);
    });
    let mut with_owner = options(Client::ClaudeCode);
    with_owner.owner_trees = vec![OwnerRoot {
        tree: owner.clone(),
        approved: owner.clone(),
    }];
    with(&tools, with_owner, |ctx| {
        let revision = ctx.repo.revise(&second()).unwrap();
        let state = ctx.projector.apply(&revision).unwrap();
        assert_eq!(state.state, StateName::Ok, "{state:?}");
        let refused = ctx.projector.rollback(1).unwrap_err();
        assert_eq!(refused.reason, Reason::Source);
        assert_eq!(refused.item.as_deref(), Some(NO_SNAPSHOT));
        assert!(text(&ctx.home.join("CLAUDE.md")).contains("Root v2"));
    });
}

/// A view must never look for the runtime.
struct NoFinder;

impl RulesyncFinder for NoFinder {
    fn find(&self) -> Result<Runtime, ProjectionError> {
        panic!("a view looked for the runtime");
    }
}

/// The account list's view (homes.md 1.9) while a role launch holds the account's lock: it reads
/// the state without that lock, so it never waits on a launch that waits on the store.
#[test]
fn a_view_reads_the_state_while_a_launch_holds_the_account_lock() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    let tools = Tools::new();
    let home = created_home(&tools, Client::ClaudeCode);
    let lock = Mutex::new(());
    let git = RunnerGit(&tools.runner);
    let catalogue = Fixed(Vec::new());
    let core = tools.root.join("ade-core");
    let ctx = Context {
        platform: &tools.platform,
        paths: Arc::clone(&tools.paths),
        git: &git,
        finder: &NoFinder,
        table: &NoProcesses,
        live_generations: &no_generations,
        lock: &lock,
        catalogue: &catalogue,
        memory: false,
        seam: &NoSeam,
        core: &core,
    };
    let account = AccountHome {
        account_id: ACCOUNT.into(),
        client: Client::ClaudeCode,
        home,
        created: true,
    };
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (taken, is_taken) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        let lock = &lock;
        scope.spawn(move || {
            let _launch = lock.lock().unwrap();
            taken.send(()).unwrap();
            let _ = released.recv_timeout(Duration::from_secs(30));
        });
        is_taken.recv().unwrap();
        let started = Instant::now();
        let outcome = service::run(&ctx, &account, Action::Get).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the view waited for the launch"
        );
        assert_eq!(outcome.state().state, StateName::Never);
        release.send(()).unwrap();
    });
    // With the launch gone, the queued drift check takes the lock and finds nothing to pause.
    let outcome = service::run(&ctx, &account, Action::Drift).unwrap();
    assert_eq!(outcome.state().state, StateName::Never);
}

/// The pinned Rulesync of the locked dependencies.
struct Locked(Runtime);

impl RulesyncFinder for Locked {
    fn find(&self) -> Result<Runtime, ProjectionError> {
        Ok(self.0.clone())
    }
}

/// A person's own folder (homes.md 1.6): confirmed, copied into a created home, changed, taken back
/// and switched off. The folder has rules without front matter and no root rule, as a person who
/// never used Rulesync writes them.
#[test]
fn a_persons_own_copy_writes_rules_and_skills_only_and_goes_back_without_the_folder() {
    if !linux() {
        ade_platform::fixture_fs::left_out(
            "the pinned Rulesync, shell and Git test setup is qualified only on Linux",
        );
        return;
    }
    for client in approved::CLIENTS {
        let tools = Tools::new();
        let home = created_home(&tools, client);
        fs::write(home.join("own.txt"), "the account's own file\n").unwrap();
        let mut own = vec!["own.txt"];
        // Codex keeps its settings here, and ADE's keys would go into the same file.
        let settings = "model = \"orchard\"\n\n[mcp_servers.own]\ncommand = \"own\"\n";
        if client == Client::Codex {
            fs::write(home.join("config.toml"), settings).unwrap();
            own.push("config.toml");
        }
        // Neither ADE's hooks nor a key of ADE's: Codex gets the hooks at every launch, and the file
        // would register them a second time.
        let codex_left_alone = |when: &str| {
            if client == Client::Codex {
                assert!(!home.join("hooks.json").exists(), "{when}");
                assert_eq!(text(&home.join("config.toml")), settings, "{when}");
            }
        };
        let folder = tools.root.join("orchard");
        let put = |rel: &str, text: &str| {
            let path = folder.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        put("rules/fruit.md", "Wash the fruit.\n");
        put("rules/leaf.md", "Keep the leaf.\n");
        put(
            "skills/marker/SKILL.md",
            "---\nname: marker\ndescription: Marks a ripe fruit\n---\nMark it.\n",
        );
        put("skills/marker/scripts/mark.sh", "echo ripe\n");
        put("hooks.jsonc", "{\"hooks\": {}}");
        put(
            "mcp.jsonc",
            "{\"mcpServers\": {\"a\": {\"command\": \"a\"}}}",
        );

        let std_fs = StdFs::new(Arc::clone(&tools.paths));
        let store = approved::Store::new(&tools.paths.dirs().data, Arc::clone(&tools.paths));
        let approve = || {
            let reading = approved::read(&std_fs, &folder, &[])
                .unwrap_or_else(|why| panic!("refused: {why:?}"));
            store.approve("orchard", &reading, 1).unwrap();
        };
        let git = RunnerGit(&tools.runner);
        let finder = Locked(Runtime::new(tools.node.clone(), package_dir()));
        // The catalogue and the memory would add MCP keys to a Codex home on the ordinary path.
        let catalogue = Fixed(vec![CatalogueServer {
            name: "docs".into(),
            place: Place::PerProject,
            transport: Transport::Stdio,
            oauth: false,
            variables: Vec::new(),
        }]);
        let core = tools.root.join("ade-core");
        fs::write(&core, b"core").unwrap();
        let live = AtomicUsize::new(0);
        let counted = || live.load(Ordering::SeqCst);
        let lock = Mutex::new(());
        let ctx = Context {
            platform: &tools.platform,
            paths: Arc::clone(&tools.paths),
            git: &git,
            finder: &finder,
            table: &NoProcesses,
            live_generations: &counted,
            lock: &lock,
            catalogue: &catalogue,
            memory: true,
            seam: &NoSeam,
            core: &core,
        };
        let account = AccountHome {
            account_id: ACCOUNT.into(),
            client,
            home: home.clone(),
            created: true,
        };
        let run = |action| {
            service::run(&ctx, &account, action)
                .unwrap()
                .state()
                .clone()
        };
        let mut copied = own.clone();
        copied.extend(["skills/marker/SKILL.md", "skills/marker/scripts/mark.sh"]);
        let rules = match client {
            Client::Codex => vec!["AGENTS.md"],
            _ => vec!["rules/fruit.md", "rules/leaf.md"],
        };
        copied.extend(&rules);
        let fruit = home.join(rules[0]);

        approve();
        let state = run(Action::Apply);
        assert_eq!(state.state, StateName::Ok, "{client:?} {state:?}");
        assert_eq!(files(&home), set(&copied), "{client:?}");
        assert!(text(&fruit).contains("Wash the fruit."));
        codex_left_alone("applied");
        if client == Client::ClaudeCode {
            // It always applied, so the copy limits it to no files.
            assert_eq!(text(&fruit).trim(), "Wash the fruit.");
        }

        // A running agent: the change waits, and the home keeps what it had.
        put("rules/fruit.md", "Peel the fruit.\n");
        fs::remove_file(folder.join("skills/marker/scripts/mark.sh")).unwrap();
        approve();
        live.store(1, Ordering::SeqCst);
        let state = run(Action::Apply);
        assert_eq!(state.state, StateName::Waiting);
        assert_eq!(state.reason.as_deref(), Some(CLIENT_RUNNING));
        assert_eq!(files(&home), set(&copied), "{client:?}");
        live.store(0, Ordering::SeqCst);
        assert_eq!(run(Action::Check).state, StateName::Ok);
        assert!(text(&fruit).contains("Peel the fruit."));
        assert!(!home.join("skills/marker/scripts/mark.sh").exists());

        // Back to the version before, with the folder gone.
        fs::remove_dir_all(&folder).unwrap();
        assert!(store.back().unwrap());
        assert_eq!(run(Action::Apply).state, StateName::Ok);
        assert_eq!(files(&home), set(&copied), "{client:?}");
        assert!(text(&fruit).contains("Wash the fruit."));
        codex_left_alone("back");

        // Off removes what was copied and nothing else.
        assert!(store.off().unwrap());
        assert_eq!(run(Action::Apply).state, StateName::Ok);
        assert_eq!(files(&home), set(&own), "{client:?}");
        codex_left_alone("off");
    }
}
