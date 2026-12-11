//! The core's side of the projector (1.8 to 1.10): a projector for one account, built from the
//! core's parts, with the pinned Rulesync found through [`RulesyncFinder`]. Reading the state, the
//! drift check and journal recovery need no Rulesync; a generation does.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use ade_platform::{Paths, Platform};

use super::{
    Client, Feature, ProjectionError, Reason, Roots, StdFs,
    activate::Seam,
    catalogue::CatalogueRecord,
    generate::{EngineGenerator, SkillImporter},
    journal::JournalStore,
    manifest::{Manifest, ManifestStore},
    project::{Approvals, Engine, Projection},
    projector::{Choice, Generate, Inputs, ProjectionState, Projector, Resolved, StateStore},
    rows::{HomeClass, HomeSpec},
    rulesync::{PINNED_VERSION, Runtime},
    running::{ClientHome, ProcessTable},
    source::{SourceGit, SourceRepo},
};

/// Finds ADE's own Node and pinned Rulesync (1.11). The installer provides the real one.
pub trait RulesyncFinder: Send + Sync {
    fn find(&self) -> Result<Runtime, ProjectionError>;
}

/// The item of `projection_failed` (reason `rulesync`) while ADE's runtime is not provisioned.
pub const NOT_PROVISIONED: &str = "not provisioned";

/// Until the installer provides the runtime: every generation fails with `not provisioned`.
pub struct NotProvisioned;

impl RulesyncFinder for NotProvisioned {
    fn find(&self) -> Result<Runtime, ProjectionError> {
        Err(ProjectionError::new(Reason::Rulesync, NOT_PROVISIONED))
    }
}

/// A finder with a known runtime (the fixtures', or a provisioned one).
pub struct Found(pub Runtime);

impl RulesyncFinder for Found {
    fn find(&self) -> Result<Runtime, ProjectionError> {
        Ok(self.0.clone())
    }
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
    let runtime = ctx.finder.find();
    let engine = runtime.as_ref().ok().map(|runtime| Engine {
        platform: ctx.platform,
        fs: &fs,
        runtime,
        source: &repo,
    });
    let production = engine.as_ref().map(|engine| EngineGenerator {
        engine,
        account_id: &account.account_id,
        client: account.client,
        features: &Feature::ALL,
        owner_trees: &[],
        home: &spec,
        approvals: &approvals,
        data: &data,
        canonical_home: &account.home,
        catalogue: ctx.catalogue,
        memory: ctx.memory,
    });
    let missing = Unprovisioned(
        runtime
            .as_ref()
            .err()
            .cloned()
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
