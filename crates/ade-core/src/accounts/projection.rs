//! The wire of homes.md 1.9 (card S11-b): the projection state on the account record and the
//! `account.projection.*` calls, read from the state the engine of `homes::projector` keeps under
//! `<data>/projection/<account>/`.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, PoisonError, RwLock},
    time::{Duration, Instant},
};

use serde_json::json;

use super::{Result, Service, get, needs_confirm, own_skills};
use crate::{
    claude::ProfileScope,
    homes::{
        ProjectionError, StdFs,
        activate::NoSeam,
        approved,
        catalogue::SourceCatalogue,
        codex_hooks,
        journal::JournalStore,
        projector::{Choice, Pending, ProjectionState, StateName, StateStore},
        running::ProcTable,
        service::{self, AccountHome, Action, Context, Outcome, Provisioned, RulesyncFinder},
        source::RunnerGit,
    },
    ipc::error,
    store::{AccountRecord, Store},
    wire::{
        accounts::{
            Account, AccountClient, AccountPausedTarget, AccountProjectionPause,
            AccountProjectionState, HomeOrigin, Projection, ProjectionChoice,
            ProjectionResolveResult, ProjectionResult, ProjectionStateName, ResolveOutcome,
        },
        common::{Error, ErrorCode},
        events::SubscriptionData,
    },
};

/// The drift check of 1.9 runs at most once a minute per account while the accounts screen reads
/// the list.
const CHECK_EVERY: Duration = Duration::from_secs(60);

/// Lock order: an account's projection lock, then the store's mutex. A role launch and ADE's
/// sign-in spawn hold the account's lock while the spawn takes the store; projection, recovery
/// and the trust write hold it from their first read of a journal or a process to their end.
/// Code that holds the store never waits for an account's lock: a view reads the state file only,
/// and the drift check a list read is due for is queued for the projection pass, which runs it
/// with the store released.
///
/// The core's projection parts: the runtime finder, each account's lock, and the last checks.
pub(crate) struct Projections {
    finder: RwLock<Option<Arc<dyn RulesyncFinder>>>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    checked: Mutex<HashMap<String, Instant>>,
    /// Drift checks a view found due, for the next projection pass.
    queued: Mutex<Vec<AccountHome>>,
    /// A person's own skills and rules (`own_skills`): what they approved, and the one pass that
    /// brings the created homes to it.
    pub(super) own: own_skills::Locks,
}

impl Default for Projections {
    fn default() -> Self {
        Self {
            finder: RwLock::new(None),
            locks: Mutex::default(),
            checked: Mutex::default(),
            queued: Mutex::default(),
            own: own_skills::Locks::default(),
        }
    }
}

impl Projections {
    /// The runtime finder: ADE's provisioned runtime (1.11) unless a test set another.
    pub(super) fn finder(&self, platform: &Arc<ade_platform::Platform>) -> Arc<dyn RulesyncFinder> {
        let mut finder = self.finder.write().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(finder.get_or_insert_with(|| Arc::new(Provisioned::new(Arc::clone(platform)))))
    }

    pub(crate) fn lock(&self, account_id: &str) -> Arc<Mutex<()>> {
        Arc::clone(
            self.locks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(account_id.to_owned())
                .or_default(),
        )
    }

    fn due(&self, account_id: &str) -> bool {
        let mut checked = self.checked.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        match checked.get(account_id) {
            Some(at) if now.duration_since(*at) < CHECK_EVERY => false,
            _ => {
                checked.insert(account_id.to_owned(), now);
                true
            }
        }
    }
}

fn account_home(account: &Account, canonical: &std::path::Path) -> AccountHome {
    AccountHome {
        account_id: account.id.clone(),
        client: account.client,
        home: canonical.to_path_buf(),
        created: account.home.origin == HomeOrigin::Created,
    }
}

pub(super) fn record_home(record: &AccountRecord) -> AccountHome {
    account_home(&record.account, record.canonical.as_path())
}

/// The engine's state as the wire shows it: paths without key paths, each once.
pub(crate) fn wire_state(
    state: &ProjectionState,
    home: &std::path::Path,
) -> AccountProjectionState {
    let mut paths: Vec<String> = Vec::new();
    let mut add = |path: &str| {
        if !paths.iter().any(|known| known == path) {
            paths.push(path.to_owned());
        }
    };
    match &state.pause {
        Some(pause) => pause
            .targets
            .iter()
            .for_each(|target| add(&target.target.path)),
        None => state
            .paths
            .iter()
            .for_each(|path| add(path.split(" [").next().unwrap_or(path))),
    }
    AccountProjectionState {
        state: match state.state {
            StateName::Never => ProjectionStateName::Never,
            StateName::Ok => ProjectionStateName::Ok,
            StateName::Waiting => ProjectionStateName::Waiting,
            StateName::Paused => ProjectionStateName::Paused,
            StateName::Failed => ProjectionStateName::Failed,
        },
        reason: state.reason.clone(),
        paths,
        pause: state.pause.as_ref().map(|pause| AccountProjectionPause {
            pause_id: pause.id.clone(),
            targets: pause
                .targets
                .iter()
                .map(|target| AccountPausedTarget {
                    path: target.target.path.clone(),
                    key_path: target.target.key_path.clone(),
                    hash: target
                        .found
                        .as_ref()
                        .and_then(|found| found.hash())
                        .map(str::to_owned),
                    refused: target.refused.clone(),
                    take_changes: crate::homes::generate::takes_changes(home, target),
                })
                .collect(),
        }),
    }
}

impl Service {
    /// Runs one projection action for the account, under its lock where it writes, and publishes
    /// `account.projection.updated` when the state changed.
    pub(super) fn projection(
        &self,
        home: &AccountHome,
        action: Action<'_>,
    ) -> std::result::Result<Outcome, ProjectionError> {
        let lock = self.accounts.projections.lock(&home.account_id);
        let finder = self.accounts.projections.finder(&self.platform);
        let core = ade_platform::own_exe()
            .map_err(|_| ProjectionError::new(crate::homes::Reason::Io, "core"))?;
        let git = RunnerGit(&self.git);
        // Only a generation reads the projects; the drift check runs under the store's lock.
        let memory = matches!(
            action,
            Action::Check | Action::Apply | Action::Rollback(_) | Action::Resolve(..)
        ) && self.projects_with_memory();
        // A write into a home ADE created waits for ADE's own live terminals on every OS; the process
        // table finds the clients started elsewhere, on Linux only. The drift check before a launch
        // leaves the terminals out: the launch it runs for is one of them.
        let counts = home.created && !matches!(action, Action::Get | Action::Drift);
        let ctx = Context {
            platform: &self.platform,
            paths: Arc::clone(&self.platform.paths),
            git: &git,
            finder: finder.as_ref(),
            table: &ProcTable,
            live_generations: &|| {
                if counts {
                    self.live_terminals(&home.account_id)
                } else {
                    0
                }
            },
            lock: &lock,
            catalogue: &SourceCatalogue {
                paths: &*self.platform.paths,
                git: &git,
            },
            memory,
            seam: &NoSeam,
            core,
        };
        let before = service::run(&ctx, home, Action::Get).ok();
        let outcome = service::run(&ctx, home, action);
        let after = match &outcome {
            Ok(outcome) => Some(outcome.state().clone()),
            Err(_) => service::run(&ctx, home, Action::Get)
                .ok()
                .map(|outcome| outcome.state().clone()),
        };
        if let Some(after) = after
            && before.as_ref().map(Outcome::state) != Some(&after)
        {
            self.hub.publish(
                SubscriptionData::AccountProjectionUpdated {
                    account_id: home.account_id.clone(),
                    projection: wire_state(&after, &home.home),
                },
                None,
            );
        }
        outcome
    }

    /// ADE's live terminals on the account. One that cannot be counted counts as live, so nothing is
    /// written under a client. The caller holds the account's lock, never the store.
    fn live_terminals(&self, account_id: &str) -> usize {
        self.store_handle()
            .and_then(|store| {
                store
                    .lock()
                    .expect("store poisoned")
                    .account_live_terminals(account_id)
                    .ok()
            })
            .map_or(1, |terminals| terminals.len())
    }

    /// Records a projection that failed before the engine could: it shows as failed with its reason,
    /// and the next pass does not run it again by itself. Work that waits with another copy than
    /// the `wanted` one is replaced too, or that copy would still be written, and so is what a
    /// handover queued: it names no reason until the engine has looked for the client.
    pub(super) fn projection_did_not_run(
        &self,
        home: &AccountHome,
        cause: &ProjectionError,
        wanted: Option<&str>,
    ) {
        let lock = self.accounts.projections.lock(&home.account_id);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let states = self.projection_states();
        let Ok(state) = states.read(&home.account_id) else {
            return;
        };
        let replaced = match (state.state, &state.pending) {
            (StateName::Never | StateName::Ok, _) => true,
            (StateName::Waiting, _) if state.reason.is_none() => true,
            (StateName::Waiting, Some(Pending::Apply(revision))) => {
                approved::copy_of(revision) != wanted
            }
            _ => false,
        };
        if !replaced {
            return;
        }
        let failed = ProjectionState {
            state: StateName::Failed,
            reason: Some(cause.reason.name().to_owned()),
            paths: cause.item.iter().cloned().collect(),
            pinned: state.pinned,
            ..ProjectionState::default()
        };
        if states.write(&home.account_id, &failed).is_ok() {
            self.hub.publish(
                SubscriptionData::AccountProjectionUpdated {
                    account_id: home.account_id.clone(),
                    projection: wire_state(&failed, &home.home),
                },
                None,
            );
        }
    }

    pub(super) fn projection_states(&self) -> StateStore {
        let paths = &self.platform.paths;
        StateStore::new(paths.dirs().data.join("projection"), Arc::clone(paths))
    }

    /// A project of the store has its memory on (S11-d): the Codex homes get `ade-memory`.
    fn projects_with_memory(&self) -> bool {
        let data = &self.platform.paths.dirs().data;
        self.store_handle()
            .and_then(|store| store.lock().expect("store poisoned").projects(false).ok())
            .is_some_and(|projects| {
                projects.iter().any(|project| {
                    ade_memory::project::launch_for_project(data, &project.id).is_some()
                })
            })
    }

    /// The state of an account whose home ADE projects into; a state that cannot be read shows as
    /// failed with its reason. While the accounts screen reads the list, the drift check of 1.9
    /// runs at most once a minute per account.
    fn projection_state(&self, home: &AccountHome) -> AccountProjectionState {
        if self.accounts.projections.due(&home.account_id) {
            self.accounts
                .projections
                .queued
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(home.clone());
        }
        match self.projection(home, Action::Get) {
            Ok(outcome) => wire_state(outcome.state(), &home.home),
            Err(failure) => AccountProjectionState {
                state: ProjectionStateName::Failed,
                reason: Some(failure.reason.name().to_owned()),
                paths: Vec::new(),
                pause: None,
            },
        }
    }

    /// Fills the record's projection state (homes.md 1.9) for a home ADE projects into.
    pub(crate) fn with_projection_state(&self, account: &mut Account, canonical: &std::path::Path) {
        account.projection_state = (account.projection == Projection::Ade)
            .then(|| self.projection_state(&account_home(account, canonical)));
    }

    /// The account's lock, which ADE's sign-in spawn holds as a role launch does.
    pub(crate) fn account_lock(&self, account_id: &str) -> Arc<Mutex<()>> {
        self.accounts.projections.lock(account_id)
    }

    /// Before a launch on the account: the drift check of 1.9 (launches continue on a pause), then
    /// the account's lock, which the caller holds while it spawns.
    pub(crate) fn before_launch(&self, account_id: &str) -> Arc<Mutex<()>> {
        let record = self.store_handle().and_then(|store| {
            store
                .lock()
                .expect("store poisoned")
                .account(account_id)
                .ok()
                .flatten()
        });
        if let Some(record) = record
            && record.account.projection == Projection::Ade
            && self.check_account_home(&record).is_ok()
        {
            let _ = self.projection(&record_home(&record), Action::Drift);
        }
        self.accounts.projections.lock(account_id)
    }

    /// The periodic pass: the drift checks views found due; at the first pass after start, every
    /// journal is recovered; waiting work runs once its client has stopped, as after a
    /// generation's exit.
    pub(crate) fn projection_tick(&self) {
        self.settle_homes();
        let queued = std::mem::take(
            &mut *self
                .accounts
                .projections
                .queued
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let records = self
            .store_handle()
            .and_then(|store| store.lock().expect("store poisoned").accounts().ok())
            .unwrap_or_default();
        for record in records.into_iter().filter(|record| {
            record.account.projection == Projection::Ade && self.check_account_home(record).is_ok()
        }) {
            let home = record_home(&record);
            if queued
                .iter()
                .any(|pending| pending.account_id == home.account_id)
            {
                let _ = self.projection(&home, Action::Drift);
            }
            let due = matches!(
                self.projection(&home, Action::Get),
                Ok(Outcome::State(ref state)) if state.state == StateName::Waiting
            ) || self.journal_left(&record.account.id);
            if due {
                let _ = self.projection(&home, Action::Check);
            }
        }
        self.own_skills_pass(false);
    }

    /// A projected Codex home without approval in Codex's own config shows `hooks_pending`.
    /// `launch_hooks` is whether this launch carried ADE's hooks.
    pub(crate) fn codex_trust_pending(&self, account_id: &str, launch_hooks: bool) -> bool {
        let record = self.store_handle().and_then(|store| {
            store
                .lock()
                .expect("store poisoned")
                .account(account_id)
                .ok()
                .flatten()
        });
        let Some(record) = record else {
            return false;
        };
        if record.account.projection != Projection::Ade
            || record.account.client != AccountClient::Codex
            || self.check_account_home(&record).is_err()
        {
            return false;
        }
        !self.codex_hook_approved(&record, || launch_hooks)
    }

    /// Whether Codex has saved approval for ADE's SessionStart hook in this home, in `hooks.json`
    /// or as the hook a launch carries. An older Codex runs no launch hook, whatever its config
    /// says, so the launch approval counts only with `launch_hooks`. An approval saved in another
    /// folder than the registered one is not read.
    pub(crate) fn codex_hook_approved(
        &self,
        record: &AccountRecord,
        launch_hooks: impl FnOnce() -> bool,
    ) -> bool {
        self.codex_account_home(record)
            .is_some_and(|home| self.codex_approval_saved(home, launch_hooks))
    }

    /// The same for a running generation, which knows its account's folder without the record.
    pub(crate) fn codex_home_approved(
        &self,
        profile: &ProfileScope,
        home: &Path,
        launch_hooks: impl FnOnce() -> bool,
    ) -> bool {
        profile.current() && self.codex_approval_saved(home, launch_hooks)
    }

    fn codex_approval_saved(&self, home: &Path, launch_hooks: impl FnOnce() -> bool) -> bool {
        let paths = &self.platform.paths;
        let fs = StdFs::new(paths.clone());
        codex_hooks::session_start_approved(&fs, home, &paths.dirs().data) == Some(true)
            || (codex_hooks::scoped_session_start_approved(&fs, home) && launch_hooks())
    }

    /// The folder of a Codex account, while it is still the registered one.
    fn codex_account_home<'a>(&self, record: &'a AccountRecord) -> Option<&'a Path> {
        let home = record.account.home.canonical_path.as_deref()?;
        (record.account.client == AccountClient::Codex && self.check_account_home(record).is_ok())
            .then(|| Path::new(home))
    }

    /// Whether the next launch on this account opens Codex's question about ADE's hooks. Every
    /// launch carries them, whoever the home's configuration belongs to. In a replaced folder
    /// nothing starts, so no question is announced.
    pub(crate) fn codex_will_ask(&self, record: &AccountRecord) -> bool {
        self.codex_question_ahead(record, true)
    }

    /// `codex_will_ask`, which without `probe` starts no client: a version nobody has read yet
    /// announces no question.
    pub(super) fn codex_question_ahead(&self, record: &AccountRecord, probe: bool) -> bool {
        self.codex_account_home(record).is_some_and(|home| {
            codex_hooks::scoped_review_pending(&StdFs::new(self.platform.paths.clone()), home)
                && self.codex_runs_launch_hooks(probe)
        })
    }

    /// Whether a launch on this account needs a person first: Codex would ask, or the hook that
    /// confirms the session is switched off. Nobody answers at an unattended start. A replaced
    /// folder has its own refusal and is not counted here.
    pub(crate) fn codex_needs_person(&self, record: &AccountRecord) -> bool {
        self.codex_will_ask(record)
            || (self.codex_account_home(record).is_some()
                && !self.codex_hook_approved(record, || true)
                && self.codex_takes_launch_hooks())
    }

    /// Whether the Codex a launch would start takes ADE's hooks on its command line.
    pub(crate) fn codex_takes_launch_hooks(&self) -> bool {
        self.codex_runs_launch_hooks(true)
    }

    fn codex_runs_launch_hooks(&self, probe: bool) -> bool {
        let Ok(base) = self.platform.shells.base_environment(false) else {
            return false;
        };
        let client = AccountClient::Codex;
        self.codex_check_program(&base.env)
            .and_then(|program| {
                if !probe {
                    let paths = self.platform.paths.as_ref();
                    return self.accounts.versions.observed(paths, client, &program);
                }
                super::versions::verified_program(
                    self,
                    client,
                    program,
                    &base.env,
                    super::model_catalog::CODEX_VERSION_BUDGET,
                )
            })
            .is_some_and(|version| crate::agents::codex::supports_scoped_hooks(&version))
    }

    fn journal_left(&self, account_id: &str) -> bool {
        let paths = &self.platform.paths;
        JournalStore::new(paths.dirs().data.join("projection"), Arc::clone(paths))
            .path(account_id)
            .is_ok_and(|journal| journal.exists())
    }

    pub(crate) fn projection_get(
        &self,
        store: &Store,
        account_id: &str,
    ) -> Result<ProjectionResult> {
        let record = projected(store, account_id)?;
        self.require_account_home(&record)?;
        let home = record_home(&record);
        let outcome = self
            .projection(&home, Action::Get)
            .map_err(|failure| projection_failed(account_id, &failure))?;
        Ok(ProjectionResult {
            account_id: account_id.to_owned(),
            projection: wire_state(outcome.state(), &home.home),
        })
    }

    pub(super) fn record(&self, store: &Mutex<Store>, account_id: &str) -> Result<AccountRecord> {
        let record = projected(&store.lock().expect("store poisoned"), account_id)?;
        self.require_account_home(&record)?;
        Ok(record)
    }

    pub(crate) fn projection_apply(
        &self,
        store: &Mutex<Store>,
        account_id: &str,
    ) -> Result<ProjectionResult> {
        let record = self.record(store, account_id)?;
        let home = record_home(&record);
        let outcome = self
            .projection(&home, Action::Apply)
            .map_err(|failure| projection_failed(account_id, &failure))?;
        Ok(ProjectionResult {
            account_id: account_id.to_owned(),
            projection: wire_state(outcome.state(), &home.home),
        })
    }

    pub(crate) fn projection_rollback(
        &self,
        store: &Mutex<Store>,
        account_id: &str,
        manifest: u64,
    ) -> Result<ProjectionResult> {
        let record = self.record(store, account_id)?;
        let home = record_home(&record);
        let outcome = self
            .projection(&home, Action::Rollback(manifest))
            .map_err(|failure| projection_failed(account_id, &failure))?;
        Ok(ProjectionResult {
            account_id: account_id.to_owned(),
            projection: wire_state(outcome.state(), &home.home),
        })
    }

    pub(crate) fn projection_resolve(
        &self,
        store: &Mutex<Store>,
        account_id: &str,
        pause_id: &str,
        choice: ProjectionChoice,
    ) -> Result<ProjectionResolveResult> {
        let record = self.record(store, account_id)?;
        let choice = match choice {
            ProjectionChoice::TakeChanges => Choice::TakeChanges,
            ProjectionChoice::Restore => Choice::Restore,
        };
        let home = record_home(&record);
        let outcome = self
            .projection(&home, Action::Resolve(pause_id, choice))
            .map_err(|failure| projection_failed(account_id, &failure))?;
        Ok(ProjectionResolveResult {
            account_id: account_id.to_owned(),
            projection: wire_state(outcome.state(), &home.home),
            outcome: match outcome {
                Outcome::Resolved(crate::homes::projector::Resolved::Done(_)) => {
                    ResolveOutcome::Resolved
                }
                _ => ResolveOutcome::Refused,
            },
        })
    }
}

/// A home ADE projects into: any other answers as an account that needs the owner's confirmation
/// that ADE is its sole writer.
fn projected(store: &Store, account_id: &str) -> Result<AccountRecord> {
    let record = get(store, account_id)?;
    if record.account.projection != Projection::Ade {
        return Err(needs_confirm(json!({ "account_id": account_id })));
    }
    Ok(record)
}

fn projection_failed(account_id: &str, failure: &ProjectionError) -> Error<ErrorCode> {
    let mut details = json!({ "account_id": account_id, "reason": failure.reason.name() });
    if let Some(item) = failure.item.as_deref().filter(|item| item.starts_with('/')) {
        details["path"] = json!(item);
    }
    error(
        ErrorCode::ProjectionFailed,
        &match failure.item.as_deref() {
            Some(item) if !item.starts_with('/') => {
                format!("The projection into the account's home did not run: {item}")
            }
            _ => "The projection into the account's home did not run".to_owned(),
        },
        false,
        details,
    )
}

/// A core with accounts it created, whose homes are real folders. No Rulesync is there, and Git
/// answers with one revision, so a generation fails with `rulesync` and downloads nothing.
#[cfg(test)]
pub(super) mod fixture {
    use ade_platform::{
        Environment, PlatformConfig,
        fake::{FakeConfig, FakeHandle, platform},
    };
    use tempfile::TempDir;

    use super::*;
    use crate::{
        git::refresh_git,
        homes::{Reason, rulesync::Runtime},
        ipc,
        pty::Manager,
        store::Change,
        supervisor::timestamp,
        wire::accounts::{
            AccountHome as WireHome, AccountKind, AccountOverage, AccountSignIn, HomeLocation,
            HomeState,
        },
    };

    const AT: i64 = 1_796_855_000_000;

    struct NoRuntime;

    impl RulesyncFinder for NoRuntime {
        fn find(&self) -> std::result::Result<Runtime, ProjectionError> {
            Err(ProjectionError::new(Reason::Rulesync, "no runtime"))
        }
    }

    pub(in crate::accounts) struct Created {
        pub service: Service,
        pub records: Vec<AccountRecord>,
        pub scratch: TempDir,
        pub world: FakeHandle,
    }

    impl Created {
        pub(in crate::accounts) fn set_runtime_finder(
            &self,
            finder: impl RulesyncFinder + 'static,
        ) {
            *self.service.accounts.projections.finder.write().unwrap() = Some(Arc::new(finder));
        }
    }

    pub(in crate::accounts) fn created(ids: &[&str]) -> Created {
        let scratch = tempfile::tempdir().unwrap();
        let (platform, world) = platform(FakeConfig::new(scratch.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let paths = Arc::clone(&platform.paths);
        std::fs::create_dir_all(paths.home()).unwrap();
        let root = paths.canonicalize(scratch.path()).unwrap();
        let records: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let label = format!("Orchard {index}");
                let home = scratch.path().join(&label);
                std::fs::create_dir(&home).unwrap();
                let canonical = paths.canonicalize(&home).unwrap();
                AccountRecord {
                    account: Account {
                        key: None,
                        payer_ref: None,
                        spending: None,
                        id: (*id).to_owned(),
                        client: AccountClient::ClaudeCode,
                        label,
                        kind: AccountKind::Subscription,
                        limit_ceiling_percent: None,
                        overage: AccountOverage::None,
                        extra_charges: None,
                        antigravity_google_cloud: false,
                        home: WireHome {
                            path: canonical.as_str().into(),
                            canonical_path: Some(canonical.as_str().into()),
                            location: HomeLocation::Ade,
                            origin: HomeOrigin::Created,
                            state: HomeState::Ok,
                            changed: false,
                            signed_in_as: None,
                        },
                        is_default: false,
                        sign_in: AccountSignIn::default(),
                        limits: None,
                        ceiling: None,
                        projection: Projection::Ade,
                        projection_state: None,
                        created_at: timestamp(AT),
                        updated_at: timestamp(AT),
                    },
                    limit_failure: None,
                    charges: Default::default(),
                    profile_retired: false,
                    file_id: paths.file_id(&home).unwrap(),
                    canonical,
                    sole_writer_confirmed_at: None,
                    created_at: AT,
                    updated_at: AT,
                    removed_at: None,
                }
            })
            .collect();
        for record in &records {
            store
                .change_accounts(&[Change::PutAccount(record)])
                .unwrap();
        }

        let service = Service::new(
            platform,
            guard,
            root,
            ipc::default_limits(),
            Manager::new(2_097_152, 1000, Duration::from_secs(3)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
        *service.accounts.projections.finder.write().unwrap() = Some(Arc::new(NoRuntime));
        let source = paths.dirs().data.join("source");
        paths.ensure_private_dir(&source).unwrap();
        std::fs::create_dir(source.join(".git")).unwrap();
        let git = scratch.path().join("git");
        world.register_program(
            &git,
            Arc::new(|ctx, _| {
                ctx.write_out("a".repeat(40).as_bytes()).unwrap();
                ctx.exit(0);
            }),
        );
        refresh_git(&service.git, scratch.path(), Some(git), Environment::new()).unwrap();
        Created {
            service,
            records,
            scratch,
            world,
        }
    }

    /// A core without accounts that runs Git, Node and the locked Rulesync for real. Linux only, as
    /// the fixtures of S11-b.
    pub(in crate::accounts) fn real() -> (Service, TempDir) {
        let search = std::env::var_os("PATH").expect("a PATH");
        let on_path = |program: &str| {
            std::env::split_paths(&search)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(program))
                .find(|file| file.is_file())
                .unwrap_or_else(|| panic!("{program} on the runner's PATH"))
        };
        let scratch = tempfile::tempdir().unwrap();
        let base = scratch.path().canonicalize().unwrap();
        let (mut platform, _) = platform(FakeConfig::new(&base)).unwrap();
        let paths = Arc::clone(&platform.paths);
        platform.processes = ade_platform::native(PlatformConfig {
            root_override: Some(base.clone()),
            instance_suffix: Some(uuid::Uuid::now_v7().simple().to_string()[16..].into()),
            paths_override: Some(Arc::clone(&paths)),
            ..PlatformConfig::default()
        })
        .unwrap()
        .processes;
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths.as_ref(), &guard).unwrap();
        std::fs::create_dir_all(paths.home()).unwrap();
        paths.ensure_private_dir(&paths.dirs().data).unwrap();
        let service = Service::new(
            platform,
            guard,
            paths.canonicalize(&base).unwrap(),
            ipc::default_limits(),
            Manager::new(2_097_152, 1000, Duration::from_secs(3)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
        let runtime = Runtime::new(
            on_path("node"),
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../node_modules/rulesync")
                .canonicalize()
                .expect("the locked dependencies are installed"),
        );
        *service.accounts.projections.finder.write().unwrap() =
            Some(Arc::new(service::Found(runtime)));
        let mut env = Environment::new();
        env.set("PATH", &search);
        env.set("HOME", paths.home());
        refresh_git(&service.git, paths.home(), Some(on_path("git")), env).unwrap();
        (service, scratch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::homes::{
        Scope, TargetId, TargetKind,
        hashing::sha256_hex,
        journal::{Content, Image, Journal, JournalEntry},
    };

    const ACCOUNT: &str = "01a254bc-f780-7004-8004-448000000003";

    #[test]
    fn the_periodic_pass_recovers_a_write_that_was_cut_off() {
        let created = fixture::created(&[ACCOUNT]);
        let service = &created.service;
        // The core stopped after it replaced the file and before it committed the manifest.
        let file = created.records[0].canonical.as_path().join("CLAUDE.md");
        std::fs::write(&file, "pears\n").unwrap();
        let content = |bytes: &[u8]| Content::Present {
            hash: sha256_hex(bytes),
            mode: None,
        };
        let paths = &service.platform.paths;
        let journals = JournalStore::new(paths.dirs().data.join("projection"), Arc::clone(paths));
        journals
            .write(&Journal {
                account_id: ACCOUNT.into(),
                n: 1,
                entries: vec![JournalEntry {
                    id: TargetId::file(file.to_str().unwrap()),
                    kind: TargetKind::File,
                    scope: Scope::CreatedHome,
                    pre: content(b"apples\n"),
                    pre_image: Some(Image::File {
                        bytes: b"apples\n".to_vec(),
                        mode: 0o644,
                    }),
                    post: content(b"pears\n"),
                }],
            })
            .unwrap();

        service.projection_tick();

        assert_eq!(std::fs::read_to_string(&file).unwrap(), "apples\n");
        assert_eq!(journals.read(ACCOUNT).unwrap(), None);
    }

    const LAUNCH_HOOKS: &[&str] = &["session_start", "permission_request", "user_prompt_submit"];

    struct HookCase {
        version: &'static str,
        saved: &'static [&'static str],
        switched_off: &'static [&'static str],
        hooks_file: bool,
        approved: bool,
        asks: bool,
        needs_person: bool,
    }

    const NOTHING_SAVED: HookCase = HookCase {
        version: "codex-cli 0.178.0",
        saved: &[],
        switched_off: &[],
        hooks_file: false,
        approved: false,
        asks: true,
        needs_person: true,
    };

    #[test]
    fn codex_version_and_saved_approvals_decide_who_needs_a_person() {
        // Without LOCALAPPDATA the fake Windows has no default Codex location to find.
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            ade_platform::fixture_fs::left_out(
                "the test needs POSIX fixture semantics, a launcher, or file permissions",
            );
            return;
        }
        let quiet = HookCase {
            asks: false,
            needs_person: false,
            ..NOTHING_SAVED
        };
        for case in [
            NOTHING_SAVED,
            // An older Codex has no launch hooks, so what its config says of them counts for nothing.
            HookCase {
                version: "codex-cli 0.177.0",
                saved: LAUNCH_HOOKS,
                ..quiet
            },
            HookCase {
                version: "no version here",
                saved: LAUNCH_HOOKS,
                ..quiet
            },
            HookCase {
                version: "codex-cli 0.177.0",
                hooks_file: true,
                approved: true,
                ..quiet
            },
            HookCase {
                saved: LAUNCH_HOOKS,
                approved: true,
                ..quiet
            },
            HookCase {
                version: "codex-cli 0.181.2",
                saved: LAUNCH_HOOKS,
                approved: true,
                ..quiet
            },
            // The session is confirmed, but Codex still asks about the other two.
            HookCase {
                saved: &["session_start"],
                approved: true,
                ..NOTHING_SAVED
            },
            HookCase {
                hooks_file: true,
                approved: true,
                ..NOTHING_SAVED
            },
            // Codex does not ask about a hook that was switched off, and no session is confirmed.
            HookCase {
                saved: LAUNCH_HOOKS,
                switched_off: &["session_start"],
                needs_person: true,
                ..quiet
            },
        ] {
            let created = fixture::created(&[ACCOUNT]);
            let service = &created.service;
            let paths = &service.platform.paths;
            let program = paths.home().join(".local/bin/codex");
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(&program, "fixture").unwrap();
            ade_platform::set_permission_bits(&program, 0o755).unwrap();
            let version = case.version;
            created.world.register_program(
                &program,
                Arc::new(move |ctx, _| {
                    ctx.write_out(format!("{version}\n").as_bytes()).unwrap();
                    ctx.exit(0);
                }),
            );
            let mut record = created.records[0].clone();
            record.account.client = AccountClient::Codex;
            let home = record.canonical.as_path().to_owned();
            let mut config = String::new();
            for label in case.saved {
                config += &format!(
                    "[hooks.state.'/<session-flags>/config.toml:{label}:0:0']\ntrusted_hash = 'x'\n"
                );
                if case.switched_off.contains(label) {
                    config += "enabled = false\n";
                }
            }
            if case.hooks_file {
                let data = &paths.dirs().data;
                let data = paths
                    .canonicalize(data)
                    .map_or_else(|_| data.clone(), |data| data.as_path().to_owned());
                let file = home.join("hooks.json");
                std::fs::write(&file, codex_hooks::ade_document(&data).to_string()).unwrap();
                config += &format!(
                    "[hooks.state.'{}:session_start:0:0']\ntrusted_hash = 'x'\n",
                    file.display()
                );
            }
            std::fs::write(home.join("config.toml"), &config).unwrap();

            let told = format!("{version}\n{config}");
            let approved =
                service.codex_hook_approved(&record, || service.codex_takes_launch_hooks());
            assert_eq!(approved, case.approved, "approved: {told}");
            // An adopted account that keeps its configuration gets the same launch hooks.
            for projection in [Projection::Ade, Projection::External] {
                record.account.projection = projection;
                assert_eq!(
                    service.codex_will_ask(&record),
                    case.asks,
                    "asks, {projection:?}: {told}"
                );
                assert_eq!(
                    service.codex_needs_person(&record),
                    case.needs_person,
                    "needs a person, {projection:?}: {told}"
                );
            }
        }
    }

    const CODEX_ACCOUNT: &str = "01a254bc-f780-7004-8004-448000000004";

    /// A created Codex account in the store, with a Codex that takes launch hooks.
    fn codex_account() -> (fixture::Created, AccountRecord) {
        let created = fixture::created(&[ACCOUNT]);
        let service = &created.service;
        let program = service.platform.paths.home().join(".local/bin/codex");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "fixture").unwrap();
        ade_platform::set_permission_bits(&program, 0o755).unwrap();
        created.world.register_program(
            &program,
            Arc::new(|ctx, _| {
                ctx.write_out(b"codex-cli 0.178.0\n").unwrap();
                ctx.exit(0);
            }),
        );
        let mut record = created.records[0].clone();
        record.account.id = CODEX_ACCOUNT.into();
        record.account.client = AccountClient::Codex;
        let store = service.store_handle().unwrap();
        store
            .lock()
            .unwrap()
            .change_accounts(&[crate::store::Change::PutAccount(&record)])
            .unwrap();
        (created, record)
    }

    /// Saves the trust as Codex does: a new `config.toml` renamed over the old one.
    fn trust_all(home: &Path) {
        let config: String = LAUNCH_HOOKS
            .iter()
            .map(|label| {
                format!(
                    "[hooks.state.'/<session-flags>/config.toml:{label}:0:0']\ntrusted_hash = 'x'\n"
                )
            })
            .collect();
        let next = home.join("config.toml.next");
        std::fs::write(&next, config).unwrap();
        std::fs::rename(&next, home.join("config.toml")).unwrap();
    }

    fn home_approved(service: &Service, record: &AccountRecord) -> bool {
        let directory = crate::claude::ProfileDirectory::registered(record);
        let profile = ProfileScope::Bound(service.platform.paths.clone(), directory);
        service.codex_home_approved(&profile, record.canonical.as_path(), || true)
    }

    #[test]
    fn a_trust_codex_saves_keeps_the_folder_and_ends_the_question() {
        // Without LOCALAPPDATA the fake Windows has no default Codex location to find.
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            ade_platform::fixture_fs::left_out(
                "the test needs POSIX fixture semantics, a launcher, or file permissions",
            );
            return;
        }
        let (created, record) = codex_account();
        let service = &created.service;
        let home = record.canonical.as_path();
        std::fs::write(home.join("config.toml"), "model = 'fixture'\n").unwrap();
        assert!(service.check_account_home(&record).is_ok());
        assert!(service.codex_will_ask(&record));
        assert!(service.codex_needs_person(&record));
        assert!(service.codex_trust_pending(CODEX_ACCOUNT, true));
        assert!(!service.codex_hook_approved(&record, || true));
        assert!(!home_approved(service, &record));

        trust_all(home);
        assert!(service.check_account_home(&record).is_ok());
        assert!(service.codex_hook_approved(&record, || service.codex_takes_launch_hooks()));
        assert!(home_approved(service, &record));
        assert!(!service.codex_will_ask(&record));
        assert!(!service.codex_needs_person(&record));
        assert!(!service.codex_trust_pending(CODEX_ACCOUNT, true));
    }

    #[test]
    fn a_trust_in_a_replaced_folder_counts_for_nothing_and_asks_nothing() {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            ade_platform::fixture_fs::left_out(
                "the test needs POSIX fixture semantics, a launcher, or file permissions",
            );
            return;
        }
        let (created, record) = codex_account();
        let service = &created.service;
        let home = record.canonical.as_path();
        trust_all(home);
        assert!(service.codex_hook_approved(&record, || true));
        assert!(home_approved(service, &record));

        std::fs::rename(home, home.with_extension("parked")).unwrap();
        std::fs::create_dir(home).unwrap();
        // Also without a saved trust the folder's own refusal is what the person sees.
        for trusted in [false, true] {
            if trusted {
                trust_all(home);
            }
            assert!(service.check_account_home(&record).is_err());
            assert!(!service.codex_hook_approved(&record, || true), "{trusted}");
            assert!(!home_approved(service, &record), "{trusted}");
            assert!(!service.codex_will_ask(&record), "{trusted}");
            assert!(!service.codex_needs_person(&record), "{trusted}");
            assert!(
                !service.codex_trust_pending(CODEX_ACCOUNT, true),
                "{trusted}"
            );
        }
    }
}
