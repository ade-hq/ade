//! The core's side of the projector (1.8 to 1.10): a projector for one account, built from the
//! core's parts, with the pinned Rulesync found through [`RulesyncFinder`]. Reading the state, the
//! drift check and journal recovery need no Rulesync; a generation does.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{Paths, Platform};

use super::{
    Client, ProjectionError, Reason, Roots, StdFs,
    activate::Seam,
    catalogue::CatalogueRecord,
    generate::{AdoptionGenerator, EngineGenerator, SkillImporter},
    journal::JournalStore,
    manifest::{Manifest, ManifestStore},
    project::{Approvals, Engine, Projection},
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
pub(crate) fn ensure_stable_launcher(data: &Path, core: &Path, name: &str) -> std::io::Result<()> {
    static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _install = INSTALL
        .lock()
        .expect("stable launcher install lock poisoned");
    if data.join("bin").join(name).is_file() {
        return Ok(());
    }
    ade_memory::launcher::install_link(data, core, name).map(|_| ())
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
        generator: EngineGenerator {
            engine,
            account_id: &account.account_id,
            client: account.client,
            features: projection_features(account.client),
            owner_trees: &[],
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
            let revision = repo.head()?;
            projector.apply(&revision).map(Outcome::State)
        }
        Action::Rollback(n) => projector.rollback(n).map(Outcome::State),
        Action::Resolve(pause, choice) => projector.resolve(pause, choice).map(Outcome::Resolved),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
