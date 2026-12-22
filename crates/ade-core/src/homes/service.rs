//! The core's side of the projector (1.8 to 1.10): a projector for one account, built from the
//! core's parts, with the pinned Rulesync found through [`RulesyncFinder`]. Reading the state, the
//! drift check and journal recovery need no Rulesync; a generation does.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{HostOs, Paths, Platform, host_os};

use super::{
    Client, ProjectionError, Reason, Roots, StdFs,
    activate::Seam,
    approved,
    catalogue::CatalogueRecord,
    generate::{AdoptionGenerator, EngineGenerator, SkillImporter},
    journal::JournalStore,
    manifest::{Manifest, ManifestStore},
    project::{Approvals, Engine, OwnerRoot, Projection},
    projector::{Choice, Generate, Inputs, ProjectionState, Projector, Resolved, StateStore},
    rows::{HomeClass, HomeSpec, projection_features},
    rulesync::{PINNED_VERSION, Runtime},
    running::{ClientHome, ProcessTable},
    source::{SourceGit, SourceRepo},
};

/// Finds ADE's own Node and pinned Rulesync (1.11): [`Provisioned`] in the core.
pub trait RulesyncFinder: Send + Sync {
    fn find(&self) -> Result<Runtime, ProjectionError>;
}

/// The item of `projection_failed` (reason `rulesync`) when no runtime could be had.
pub const NOT_PROVISIONED: &str = "not provisioned";

/// ADE's runtime (1.11, S10's provisioning): the installed one when it verifies, else installed
/// now from upstream by `ensure_runtime`. Kept after the first success, which hashed the package.
pub struct Provisioned {
    platform: Arc<Platform>,
    kept: Mutex<Option<Runtime>>,
}

impl Provisioned {
    pub fn new(platform: Arc<Platform>) -> Self {
        Self {
            platform,
            kept: Mutex::new(None),
        }
    }
}

impl RulesyncFinder for Provisioned {
    fn find(&self) -> Result<Runtime, ProjectionError> {
        let mut kept = self
            .kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(runtime) = kept.as_ref() {
            return Ok(runtime.clone());
        }
        let runtime = match super::provision::find_runtime(&self.platform) {
            Ok(runtime) => runtime,
            Err(_) => install(&self.platform)?,
        };
        *kept = Some(runtime.clone());
        Ok(runtime)
    }
}

/// `ensure_runtime` on a thread of its own, so any caller can wait for it.
fn install(platform: &Arc<Platform>) -> Result<Runtime, ProjectionError> {
    let platform = Arc::clone(platform);
    let installed = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map(|runtime| runtime.block_on(super::provision::ensure_runtime(&platform)))
    })
    .join();
    match installed {
        Ok(Ok(Ok(runtime))) => Ok(runtime),
        Ok(Ok(Err(error))) => Err(ProjectionError::new(Reason::Rulesync, error.detail)),
        _ => Err(ProjectionError::new(Reason::Rulesync, NOT_PROVISIONED)),
    }
}

/// A finder with a known runtime (the fixtures', or a provisioned one).
pub struct Found(pub Runtime);

impl RulesyncFinder for Found {
    fn find(&self) -> Result<Runtime, ProjectionError> {
        Ok(self.0.clone())
    }
}

/// The launchers ADE's Codex entries name besides `ade-memory`: `hooks.json` runs `ade-hook`
/// (3.2), a catalogue key `ade-mcp` (2.5).
pub const LAUNCHERS: [&str; 2] = ["ade-hook", "ade-mcp"];

/// Leave live launchers in place and repair dangling links. A role launch and a projection may
/// both ask for the same launcher, so keep the existence check and repair together.
///
/// One exception, on Windows only, where a launcher is a copy of the core and not a link to it: a
/// copy that is not the current core (see [`same_program`]) is replaced, so an update of ADE does
/// not leave the old program behind for ever. A running hook may hold the copy open; then the old
/// one stays for this launch, nothing fails, and the next launch tries again. The first copy, when
/// none is there, is made the same way (`copy_executable`), without removing anything first.
pub(crate) fn ensure_stable_launcher(data: &Path, core: &Path, name: &str) -> std::io::Result<()> {
    ensure_launcher(host_os(), data, core, name, ade_platform::copy_executable)
}

/// [`ensure_stable_launcher`] for the platform `os`, with the step that puts the current core in
/// place of a copy given as `replace(core, launcher)`, so a test on Linux covers the Windows rule.
fn ensure_launcher(
    os: HostOs,
    data: &Path,
    core: &Path,
    name: &str,
    replace: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _install = INSTALL
        .lock()
        .expect("stable launcher install lock poisoned");
    let launcher = data.join("bin").join(name);
    if !launcher.is_file() {
        if os == HostOs::Windows {
            // The first copy goes in the way a refresh does: staged and renamed in place, with
            // nothing removed first, so no start finds the name gone or half a program.
            std::fs::create_dir_all(data.join("bin"))?;
            return replace(core, &launcher);
        }
        return ade_memory::launcher::install_link(data, core, name).map(|_| ());
    }
    if os == HostOs::Windows && !same_program(&launcher, core) {
        // A refusal (a running hook holds the file) leaves the old copy, which still starts.
        let _ = replace(core, &launcher);
    }
    Ok(())
}

/// Whether the copy `launcher` already is the program `core`: the same size and modification time
/// (`copy_executable` gives the copy the time of its source).
pub(crate) fn same_program(launcher: &Path, core: &Path) -> bool {
    let (Ok(launcher), Ok(core)) = (std::fs::metadata(launcher), std::fs::metadata(core)) else {
        return false;
    };
    let (Ok(launcher_time), Ok(core_time)) = (launcher.modified(), core.modified()) else {
        return false;
    };
    launcher.is_file() && launcher.len() == core.len() && launcher_time == core_time
}

/// Makes every launcher a projected Codex entry names, as links under `<data>/bin` to the core
/// binary, so the entries work when Codex starts outside ADE. A launcher that already leads to a
/// program is left as it is (the installer may point it at a newer core); `ade-memory` follows
/// the core as at a role launch (S11-d).
pub fn install_launchers(data: &Path, core: &Path) -> Result<(), ProjectionError> {
    let failed = |name: &str| ProjectionError::new(Reason::Io, format!("bin/{name}"));
    for name in LAUNCHERS {
        ensure_stable_launcher(data, core, name).map_err(|_| failed(name))?;
    }
    ade_memory::launcher::install_launcher(data, core)
        .map(|_| ())
        .map_err(|_| failed(ade_memory::entry::SERVER_NAME))
}

/// The account whose home ADE projects into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountHome {
    pub account_id: String,
    pub client: Client,
    /// The home, canonical.
    pub home: PathBuf,
    /// A home ADE made itself (accounts.md 2.4), which the owner allowed ADE to write into.
    pub created: bool,
}

pub struct Context<'a> {
    pub platform: &'a Platform,
    pub paths: Arc<dyn Paths>,
    pub git: &'a dyn SourceGit,
    pub finder: &'a dyn RulesyncFinder,
    pub table: &'a dyn ProcessTable,
    pub live_generations: &'a dyn Fn() -> usize,
    /// The account's lock (see [`Projector::lock`]).
    pub lock: &'a Mutex<()>,
    pub catalogue: &'a dyn CatalogueRecord,
    /// A project on the account has its memory on (S11-d).
    pub memory: bool,
    pub seam: &'a dyn Seam,
    /// The core binary the launchers lead to.
    pub core: &'a Path,
}

pub enum Action<'r> {
    Get,
    /// The scheduled check of 1.9, with journal recovery and the retry of waiting work.
    Check,
    /// The drift check and journal recovery alone, never a generation.
    Drift,
    /// The source's current revision.
    Apply,
    Rollback(u64),
    Resolve(&'r str, Choice),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    State(ProjectionState),
    Resolved(Resolved),
}

impl Outcome {
    pub fn state(&self) -> &ProjectionState {
        match self {
            Outcome::State(state)
            | Outcome::Resolved(Resolved::Done(state) | Resolved::Refused(state)) => state,
        }
    }
}

/// Generation without a runtime: the finder's error.
struct Unprovisioned(ProjectionError);

impl Generate for Unprovisioned {
    fn generate(
        &self,
        _revision: &str,
        _n: u64,
        _active: Option<&Manifest>,
        _inputs: Option<&Inputs>,
    ) -> Result<(Projection, Inputs), ProjectionError> {
        Err(self.0.clone())
    }
}

pub fn run(
    ctx: &Context<'_>,
    account: &AccountHome,
    action: Action<'_>,
) -> Result<Outcome, ProjectionError> {
    run_with_owner_trees(ctx, account, action, &[])
}

fn run_with_owner_trees(
    ctx: &Context<'_>,
    account: &AccountHome,
    action: Action<'_>,
    owner_trees: &[OwnerRoot],
) -> Result<Outcome, ProjectionError> {
    let io = |item: &str| ProjectionError::new(Reason::Io, item.to_owned());
    let data = ctx
        .paths
        .dirs()
        .data
        .canonicalize()
        .map_err(|_| io("data"))?;
    let user_home = ctx.paths.home().canonicalize().map_err(|_| io("home"))?;
    let fs = StdFs::new(Arc::clone(&ctx.paths));
    let store_root = data.join("projection");
    let manifests = ManifestStore::new(store_root.clone(), Arc::clone(&ctx.paths));
    let journal = JournalStore::new(store_root.clone(), Arc::clone(&ctx.paths));
    let states = StateStore::new(store_root, Arc::clone(&ctx.paths));
    let roots = Roots {
        home: account.home.clone(),
        user_home: user_home.clone(),
    };
    // A created home is always named by its variable, so any process of that home counts.
    let client_home = ClientHome {
        client: account.client,
        home: account.home.clone(),
        plain: user_home.join(account.client.plain_home()),
        programs: Vec::new(),
    };
    let spec = HomeSpec {
        client: account.client,
        class: if account.created {
            HomeClass::Created
        } else {
            HomeClass::AdoptedOther
        },
        root: account.home.clone(),
        user_home,
    };
    let approvals = Approvals {
        created_home_consent: account.created,
        ..Approvals::default()
    };
    let repo = SourceRepo::open(&*ctx.paths, ctx.git)?;
    // A person's own skills and rules (1.6) go into the homes ADE created. Reading the state and the
    // drift check need no approval.
    let own = approved::Store::new(&data, Arc::clone(&ctx.paths));
    let approval = if account.created
        && approved::CLIENTS.contains(&account.client)
        && owner_trees.is_empty()
        && !matches!(action, Action::Get | Action::Drift)
    {
        own.read()?
    } else {
        None
    };
    // Only a generation needs the runtime: reading the state, the drift check and recovery never
    // look for it (nor install it).
    let runtime = (!matches!(action, Action::Get | Action::Drift)).then(|| ctx.finder.find());
    let engine = runtime
        .as_ref()
        .and_then(|found| found.as_ref().ok())
        .map(|runtime| Engine {
            platform: ctx.platform,
            fs: &fs,
            runtime,
            source: &repo,
        });
    let production = engine.as_ref().map(|engine| AdoptionGenerator {
        manifests: &manifests,
        own: approval.is_some().then_some(&own),
        generator: EngineGenerator {
            engine,
            account_id: &account.account_id,
            client: account.client,
            features: projection_features(account.client),
            owner_trees,
            home: &spec,
            approvals: &approvals,
            data: &data,
            canonical_home: &account.home,
            catalogue: ctx.catalogue,
            memory: ctx.memory,
        },
    });
    let missing = Unprovisioned(
        runtime
            .as_ref()
            .and_then(|found| found.as_ref().err().cloned())
            .unwrap_or_else(|| ProjectionError::new(Reason::Rulesync, NOT_PROVISIONED)),
    );
    let generator: &dyn Generate = match &production {
        Some(generator) => generator,
        None => &missing,
    };
    let importer = SkillImporter {
        fs: &fs,
        source: &repo,
        home: &account.home,
    };
    let generator_name = format!("rulesync@{PINNED_VERSION}");
    let projector = Projector {
        account_id: &account.account_id,
        generator_name: &generator_name,
        fs: &fs,
        paths: &*ctx.paths,
        roots: &roots,
        manifests: &manifests,
        journal: &journal,
        states: &states,
        table: ctx.table,
        home: &client_home,
        live_generations: ctx.live_generations,
        lock: ctx.lock,
        generator,
        importer: &importer,
        seam: ctx.seam,
    };
    if account.client == Client::Codex && !matches!(action, Action::Get | Action::Drift) {
        install_launchers(&data, ctx.core)?;
    }
    match action {
        Action::Get => projector.get().map(Outcome::State),
        Action::Check => projector.check().map(Outcome::State),
        Action::Drift => projector.drift_check().map(Outcome::State),
        Action::Apply => {
            let commit = repo.head()?;
            let revision = match &approval {
                Some(approval) => approval.revision(&commit),
                None => commit,
            };
            projector.apply(&revision).map(Outcome::State)
        }
        Action::Rollback(n) => projector.rollback(n).map(Outcome::State),
        Action::Resolve(pause, choice) => projector.resolve(pause, choice).map(Outcome::Resolved),
    }
}

#[cfg(test)]
mod launcher_tests;

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        ffi::{OsStr, OsString},
        fs,
        io::Write,
        process::Command,
    };

    use ade_platform::{Environment, PlatformConfig, fake::test_paths, permission_bits};

    use super::*;
    use crate::{
        git::{GitRunner, refresh_git},
        homes::{
            Approval, Owner, Scope, TargetId, TargetKind,
            activate::NoSeam,
            catalogue::Fixed,
            generate::NO_SNAPSHOT,
            hashing::{FileDigest, dir_hash, sha256_hex},
            projector::StateName,
            running::Unreadable,
            snapshot::FOLDER,
            source::{Change, RunnerGit},
        },
        store::UnitKind,
    };

    #[test]
    fn the_projection_installs_every_launcher_its_entries_name() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let core = dir.path().join("ade-core");
        std::fs::write(&core, b"core").unwrap();
        install_launchers(&data, &core).unwrap();
        let memory = ade_memory::launcher::launcher_file_name();
        for name in LAUNCHERS.iter().copied().chain([memory.as_str()]) {
            assert_eq!(
                std::fs::read(data.join("bin").join(name)).unwrap(),
                b"core",
                "{name}"
            );
        }
        // Again: nothing to do, nothing fails.
        install_launchers(&data, &core).unwrap();
    }

    struct NoProcesses;

    impl ProcessTable for NoProcesses {
        fn pids(&self) -> Vec<u32> {
            Vec::new()
        }

        fn programs(&self, _pid: u32) -> Vec<PathBuf> {
            unreachable!("the fixture has no client processes")
        }

        fn variable(&self, _pid: u32, _name: &str) -> Result<Option<OsString>, Unreadable> {
            unreachable!("the fixture has no client processes")
        }
    }

    struct NoRuntimeLookup;

    impl RulesyncFinder for NoRuntimeLookup {
        fn find(&self) -> Result<Runtime, ProjectionError> {
            panic!("a seeded read looked for Rulesync")
        }
    }

    fn on_path(path: &OsStr, program: &str) -> PathBuf {
        std::env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(program))
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| panic!("{program} on the runner's PATH"))
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn rule(root: bool, body: &str) -> Vec<u8> {
        format!(
            "---\nroot: {root}\ntargets: [\"*\"]\ndescription: Orchard rule\nglobs: [\"**/*\"]\n---\n{body}\n"
        )
        .into_bytes()
    }

    fn marker_skill(body: &str) -> Vec<u8> {
        format!("---\nname: marker\ndescription: Orchard marker\n---\n{body}\n").into_bytes()
    }

    fn files(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, u32)> {
        let mut snapshot = BTreeMap::new();
        for entry in fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            let name = PathBuf::from(entry.file_name());
            let metadata = entry.metadata().unwrap();
            if metadata.is_dir() {
                for (path, payload) in files(&entry.path()) {
                    snapshot.insert(name.join(path), payload);
                }
            } else {
                assert!(metadata.is_file(), "unexpected entry {:?}", entry.path());
                snapshot.insert(
                    name,
                    (fs::read(entry.path()).unwrap(), permission_bits(&metadata)),
                );
            }
        }
        snapshot
    }

    fn hosted_helper_required() -> bool {
        let actions = std::env::var_os("GITHUB_ACTIONS");
        let runner = std::env::var_os("RUNNER_ENVIRONMENT");
        let github_actions = actions.as_deref() == Some(OsStr::new("true"));
        let ci = std::env::var_os("CI").as_deref() == Some(OsStr::new("true"));
        // Use independent job metadata so a missing indicator cannot turn a hosted proof into
        // an offline run.
        let github_job = github_actions
            || std::env::var_os("GITHUB_RUN_ID").is_some()
            || (ci && (runner.is_some() || std::env::var_os("RUNNER_OS").is_some()));
        if !github_job {
            return false;
        }
        assert!(github_actions, "ORCH-7 requires GITHUB_ACTIONS=true");
        assert!(
            runner.as_deref() == Some(OsStr::new("github-hosted")),
            "ORCH-7 requires RUNNER_ENVIRONMENT=github-hosted"
        );
        true
    }

    struct OrchardSource {
        case: &'static str,
        helper: &'static [u8],
        stdout: &'static [u8],
        b_only: bool,
    }

    impl OrchardSource {
        fn write(&self, tree: &Path) {
            put(tree, "rules/fruit.md", &rule(true, self.case));
            put(tree, "skills/marker/SKILL.md", &marker_skill(self.case));
            put(tree, "skills/marker/helper.sh", self.helper);
            ade_platform::set_permission_bits(&tree.join("skills/marker/helper.sh"), 0o755)
                .unwrap();
            let b_only = "skills/marker/b-only.txt";
            if self.b_only {
                put(tree, b_only, b"only in B\n");
            } else {
                fs::remove_file(tree.join(b_only)).unwrap_or_else(|err| {
                    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
                });
            }
        }

        fn assert_projected(
            &self,
            ctx: &Context<'_>,
            tree: &Path,
            home: &Path,
            manifest: &Manifest,
            phase: &str,
        ) {
            let agents = fs::read_to_string(home.join("AGENTS.md")).unwrap();
            assert_eq!(agents.matches(self.case).count(), 1);
            assert!(
                agents.contains("keep the unrelated orchard rule"),
                "{agents}"
            );
            for absent in [
                "plain",
                "not selected",
                if self.b_only { "orch-7-a" } else { "orch-7-b" },
            ] {
                assert!(!agents.contains(absent), "{agents}");
            }
            assert!(!home.join("fruit.md").exists());

            let skill = home.join("skills/marker");
            let mut expected: BTreeSet<_> = ["SKILL.md", "helper.sh"].map(OsString::from).into();
            if self.b_only {
                expected.insert(OsString::from("b-only.txt"));
                assert_eq!(fs::read(skill.join("b-only.txt")).unwrap(), b"only in B\n");
            }
            let members: BTreeSet<_> = fs::read_dir(&skill)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(members, expected);
            let skill_files = files(&skill);
            assert_eq!(
                skill_files[Path::new("SKILL.md")].0,
                marker_skill(self.case)
            );
            let skill_digests: Vec<_> = skill_files
                .iter()
                .map(|(path, (bytes, mode))| FileDigest {
                    path: path.to_str().unwrap().to_owned(),
                    sha256: sha256_hex(bytes),
                    mode: *mode,
                })
                .collect();
            for (rel, kind, hash) in [
                ("AGENTS.md", TargetKind::File, sha256_hex(agents.as_bytes())),
                ("skills/marker", TargetKind::Dir, dir_hash(&skill_digests)),
            ] {
                let id = TargetId::file(home.join(rel).to_str().unwrap());
                let entry = manifest.entry(&id).unwrap();
                assert_eq!(entry.kind, kind);
                assert_eq!(entry.hash, hash);
                assert_eq!(entry.scope, Scope::CreatedHome);
                assert_eq!(entry.approval, Approval::CreatedHomeConsent);
                assert_eq!(entry.owner, Owner::Ade);
            }

            let source = tree.join("skills/marker/helper.sh");
            let installed = skill.join("helper.sh");
            for path in [&source, &installed] {
                assert_eq!(path.canonicalize().unwrap(), *path);
                let metadata = fs::symlink_metadata(path).unwrap();
                assert!(metadata.is_file());
                assert_eq!(permission_bits(&metadata), 0o755);
                assert_eq!(fs::read(path).unwrap(), self.helper);
            }
            assert_ne!(
                ctx.paths.file_id(&source).unwrap(),
                ctx.paths.file_id(&installed).unwrap()
            );
            if hosted_helper_required() {
                let output = Command::new(installed)
                    .current_dir(skill)
                    .env_clear()
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{}", output.status);
                assert_eq!(output.stdout, self.stdout);
                assert!(output.stderr.is_empty());
                writeln!(std::io::stdout().lock(), "ORCH-7 phase={phase} match=true").unwrap();
            }
        }
    }

    #[test]
    fn created_home_sources_and_rollback_are_guarded() {
        // Replacing a live skill directory requires the platform's atomic exchange.
        if std::env::consts::OS != "linux" {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = test_paths(&root, "orch7").unwrap();
        let user_home = paths.home();
        fs::create_dir_all(user_home).unwrap();
        let platform = Arc::new(
            ade_platform::native(PlatformConfig {
                root_override: Some(root.clone()),
                instance_suffix: Some("orch7".into()),
                paths_override: Some(Arc::clone(&paths)),
                ..PlatformConfig::default()
            })
            .unwrap(),
        );
        let runner = GitRunner::new(
            Arc::clone(&platform),
            Arc::new(Mutex::new(UnitKind::Unknown)),
        );
        let search_path = std::env::var_os("PATH").unwrap();
        let mut env = Environment::new();
        env.set("PATH", &search_path);
        env.set("HOME", user_home);
        refresh_git(&runner, user_home, Some(on_path(&search_path, "git")), env).unwrap();
        let git = RunnerGit(&runner);
        let finder = Found(Runtime::new(
            on_path(&search_path, "node"),
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../node_modules/rulesync")
                .canonicalize()
                .unwrap(),
        ));
        let core = root.join("ade-core");
        fs::write(&core, b"fake core launcher target").unwrap();
        let ctx = Context {
            platform: &platform,
            paths: Arc::clone(&paths),
            git: &git,
            finder: &finder,
            table: &NoProcesses,
            live_generations: &|| 0,
            lock: &Mutex::new(()),
            catalogue: &Fixed(Vec::new()),
            memory: false,
            seam: &NoSeam,
            core: &core,
        };
        let account_id = "0193f0e8-1111-7222-8333-444455556666";
        let data = &paths.dirs().data;
        let accounts = data.join("accounts/codex");
        let home = accounts.join(account_id);
        fs::create_dir_all(&home).unwrap();
        let account = AccountHome {
            account_id: account_id.into(),
            client: Client::Codex,
            home: home.canonicalize().unwrap(),
            created: true,
        };
        let home_id = paths.file_id(&home).unwrap();
        let repo = SourceRepo::open(&*paths, &git).unwrap();
        let commit = repo
            .revise(&Change {
                put: vec![
                    (".rulesync/rules/fruit.md".into(), rule(true, "plain")),
                    (
                        ".rulesync/rules/other.md".into(),
                        rule(false, "keep the unrelated orchard rule"),
                    ),
                    (
                        ".rulesync/skills/marker/SKILL.md".into(),
                        marker_skill("plain"),
                    ),
                    (
                        ".rulesync/skills/marker/ade-only.txt".into(),
                        b"plain\n".to_vec(),
                    ),
                ],
                remove: vec![],
                message: "Seed orchard rules and skill".into(),
            })
            .unwrap();
        let ade_tree = repo.dir().join(".rulesync");
        let ade_files = files(&ade_tree);
        let outside = root.join("outside/.rulesync");
        put(&outside, "rules/fruit.md", &rule(true, "not selected"));
        let external = [
            (
                home.join("skills/sibling"),
                "SKILL.md",
                b"sibling skill".as_slice(),
            ),
            (
                accounts.join("0193f0e8-1111-7222-8333-444455556667"),
                "AGENTS.md",
                b"other account",
            ),
            (user_home.join(".codex"), "AGENTS.md", b"kept home"),
            (
                user_home.join(".agents/skills/marker"),
                "SKILL.md",
                b"shared skill",
            ),
        ];
        put(&home, "notes.txt", b"unrelated home file");
        for (path, rel, bytes) in &external {
            put(path, rel, bytes);
        }
        let unrelated: Vec<_> = external
            .iter()
            .map(|(path, _, _)| (path, files(path)))
            .collect();
        let outside_files = files(&outside);

        let approved = root.join("approved");
        let tree = approved.join(".rulesync");
        let a = OrchardSource {
            case: "orch-7-a",
            helper: b"#!/bin/sh\nprintf '%s\\n' 'pear-7'\n",
            stdout: b"pear-7\n",
            b_only: false,
        };
        let b = OrchardSource {
            case: "orch-7-b",
            helper: b"#!/bin/sh\nprintf '%s\\n' 'plum-7'\n",
            stdout: b"plum-7\n",
            b_only: true,
        };
        a.write(&tree);
        let a_files = files(&tree);
        let tree_id = paths.file_id(&tree).unwrap();
        let roots = [OwnerRoot {
            tree: tree.clone(),
            approved: approved.clone(),
        }];
        let assert_inputs = |expected: &BTreeMap<_, _>| {
            assert_eq!(tree.canonicalize().unwrap(), tree);
            assert_eq!(home.canonicalize().unwrap(), account.home);
            assert_eq!(paths.file_id(&tree).unwrap(), tree_id);
            assert_eq!(paths.file_id(&home).unwrap(), home_id);
            assert_eq!(&files(&tree), expected);
            assert_eq!(repo.head().unwrap(), commit);
            assert_eq!(files(&ade_tree), ade_files);
            assert_eq!(files(&outside), outside_files);
            assert_eq!(
                fs::read(home.join("notes.txt")).unwrap(),
                b"unrelated home file"
            );
            for (path, expected) in &unrelated {
                assert_eq!(&files(path), expected, "{path:?}");
            }
        };

        let store = data.join("projection");
        let manifests = ManifestStore::new(store.clone(), Arc::clone(&paths));
        let journal = JournalStore::new(store.clone(), Arc::clone(&paths));
        let read_ctx = Context {
            finder: &NoRuntimeLookup,
            paths: Arc::clone(&paths),
            ..ctx
        };
        let active = || manifests.active(account_id).unwrap().unwrap();
        let assert_seeded_reads = |before: &ProjectionState, expected: &Manifest| {
            assert!(journal.read(account_id).unwrap().is_none());
            let live = files(&home);
            let projection_records = files(&store);
            for action in [Action::Get, Action::Drift] {
                assert_eq!(run(&read_ctx, &account, action).unwrap().state(), before);
                assert_eq!(&active(), expected);
                assert_eq!(files(&home), live);
                assert_eq!(files(&store), projection_records);
            }
        };

        // The public entry ignores even the valid candidate already beside the ADE source.
        let fallback = run(&ctx, &account, Action::Apply).unwrap();
        assert_eq!(fallback.state().state, StateName::Ok);
        let default = active();
        assert_eq!(default.revision, commit);
        let agents = fs::read_to_string(home.join("AGENTS.md")).unwrap();
        assert!(agents.contains("plain") && !agents.contains(a.case));
        let fallback_skill = files(&home.join("skills/marker"));
        assert_eq!(fallback_skill.len(), 2);
        assert_eq!(
            fallback_skill[Path::new("SKILL.md")].0,
            marker_skill("plain")
        );
        assert_eq!(fallback_skill[Path::new("ade-only.txt")].0, b"plain\n");
        assert_seeded_reads(fallback.state(), &default);
        assert_inputs(&a_files);

        let assert_refused = |action, roots: &[OwnerRoot], reason: Reason, item: &str| {
            let previous = active();
            let retained = manifests.list(account_id).unwrap();
            let live = files(&home);
            let error = run_with_owner_trees(&ctx, &account, action, roots).unwrap_err();
            assert_eq!(error.reason, reason);
            assert_eq!(error.item.as_deref(), Some(item));
            assert_eq!(active(), previous);
            assert_eq!(manifests.list(account_id).unwrap(), retained);
            assert_eq!(files(&home), live);
            let read = run(&read_ctx, &account, Action::Get).unwrap();
            assert_eq!(read.state().state, StateName::Failed);
            assert_eq!(read.state().reason.as_deref(), Some(reason.name()));
        };
        let missing = root.join("missing");
        assert_refused(
            Action::Apply,
            &[OwnerRoot {
                tree: missing.join(".rulesync"),
                approved: missing,
            }],
            Reason::Source,
            FOLDER,
        );
        assert_inputs(&a_files);
        assert_refused(
            Action::Apply,
            &[OwnerRoot {
                tree: outside.clone(),
                approved,
            }],
            Reason::Guard,
            FOLDER,
        );
        assert_inputs(&a_files);

        let project = |action| {
            let outcome = run_with_owner_trees(&ctx, &account, action, &roots).unwrap();
            assert_eq!(outcome.state().state, StateName::Ok, "{outcome:?}");
            let manifest = active();
            let (source, snapshot) = manifest.revision.split_once('+').unwrap();
            assert_eq!(source, commit);
            assert_eq!(snapshot.len(), 64);
            assert!(snapshot.bytes().all(|byte| byte.is_ascii_hexdigit()));
            (outcome, manifest)
        };

        let (applied_a, manifest_a) = project(Action::Apply);
        assert!(manifest_a.n > default.n);
        assert_inputs(&a_files);
        a.assert_projected(&ctx, &tree, &home, &manifest_a, "initial-a");
        let live_a = files(&home);

        b.write(&tree);
        let b_files = files(&tree);
        assert_ne!(a_files, b_files);
        assert_seeded_reads(applied_a.state(), &manifest_a);
        assert_eq!(files(&home), live_a);
        assert_inputs(&b_files);
        let (_, manifest_b) = project(Action::Apply);
        assert!(manifest_b.n > manifest_a.n);
        assert_ne!(manifest_b.revision, manifest_a.revision);
        assert_inputs(&b_files);
        b.assert_projected(&ctx, &tree, &home, &manifest_b, "b");
        let live_b = files(&home);

        assert_refused(
            Action::Rollback(manifest_a.n),
            &roots,
            Reason::Source,
            "the owner's tree changed since this revision",
        );
        assert_inputs(&b_files);
        assert_refused(
            Action::Rollback(default.n),
            &roots,
            Reason::Source,
            NO_SNAPSHOT,
        );
        assert_inputs(&b_files);
        assert_eq!(active(), manifest_b);
        assert_eq!(files(&home), live_b);

        a.write(&tree);
        assert_inputs(&a_files);
        let (rolled_back, restored) = project(Action::Rollback(manifest_a.n));
        assert!(restored.n > manifest_b.n);
        assert_eq!(restored.revision, manifest_a.revision);
        assert_eq!(restored.entries, manifest_a.entries);
        assert_eq!(rolled_back.state().pinned, [manifest_a.n]);
        assert_eq!(
            manifests.read(account_id, manifest_a.n).unwrap(),
            manifest_a
        );
        assert_eq!(files(&home), live_a);
        assert_inputs(&a_files);
        a.assert_projected(&ctx, &tree, &home, &restored, "restored-a");
    }
}
