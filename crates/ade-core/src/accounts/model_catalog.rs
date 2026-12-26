//! Account-scoped catalogue discovery and response-time rate annotations.

mod anthropic;
pub(in crate::accounts) mod claude_list;
pub(crate) mod codex;
mod qwen;

use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs::{self, Metadata},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use ade_platform::{CanonicalPath, FileId, HostOs, Paths, host_os, same_file_revision};
use serde_json::Value;

use self::claude_list::Named;
use super::{
    Result, claude_usage,
    gate::{self, StartOn},
    get, internal, invalid,
    models::{json, model_id},
    select,
};
use crate::{
    ipc::Fault,
    pick::Tuple,
    store::{AccountRecord, ProjectRecord, Store, StoreError, account_plan::EffectiveAccountPlan},
    supervisor::{Service, duty, now, timestamp},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountModelOption, HomeLocation, ModelCatalog,
            ModelCatalogError as Why, ModelCatalogSource as Source, ModelCatalogStatus as Status,
            ModelOptionsRefreshArgs, ModelOptionsResult, ModelRefreshMode, ResolveArgs,
            SignInState, parse_limit_timestamp,
        },
        common::{ErrorCode, Principal},
        pick::ExceptionArgs,
        projects::ProjectOrigin,
        usage::UsageNoneWhy,
        worktrees,
    },
};

const MAX_MODELS: usize = 512;
const STALE_MS: i64 = 300_000;
const MIN_ATTEMPT: Duration = Duration::from_secs(30);
pub(super) const CODEX_VERSION_BUDGET: Duration = Duration::from_secs(10);

/// Windows admission's policy read, bound to the homes read outside the store lock.
#[derive(Default)]
pub(crate) struct ClaudeModelPolicy {
    homes: HashMap<CanonicalPath, (FileId, bool)>,
    launch_model: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum LimitPolicy<'a> {
    View,
    Road(&'a ClaudeModelPolicy),
}

impl<'a> From<Option<&'a ClaudeModelPolicy>> for LimitPolicy<'a> {
    fn from(policy: Option<&'a ClaudeModelPolicy>) -> Self {
        policy.map_or(Self::View, Self::Road)
    }
}

impl ClaudeModelPolicy {
    fn managed(&self, row: &AccountRecord) -> Option<bool> {
        let (id, managed) = self.homes.get(&row.canonical)?;
        (*id == row.file_id).then_some(*managed)
    }

    pub(crate) fn unaskable(&self, row: &AccountRecord) -> bool {
        self.managed(row).is_some() && self.probe_refusal(row).is_some()
    }

    pub(super) fn probe_refusal(&self, row: &AccountRecord) -> Option<UsageNoneWhy> {
        claude_usage::eligibility_from_policy(row, self.managed(row))
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    rows: Vec<AccountModelOption>,
    source: Source,
    fetched_at: Option<i64>,
}

#[derive(Clone, PartialEq, Eq)]
struct AccountBinding {
    path: CanonicalPath,
    home: FileId,
    kind: AccountKind,
    location: HomeLocation,
    sign_in: SignInState,
    identity: Option<String>,
    method: Option<String>,
}

impl From<&AccountRecord> for AccountBinding {
    fn from(row: &AccountRecord) -> Self {
        Self {
            path: row.canonical.clone(),
            home: row.file_id.clone(),
            kind: row.account.kind,
            location: row.account.home.location,
            sign_in: row.account.sign_in.state,
            identity: row.account.sign_in.identity.clone(),
            method: row.account.sign_in.method.clone(),
        }
    }
}

#[derive(Default)]
pub(super) struct Catalogs {
    scopes: Mutex<Scopes>,
    /// The lists that Claude Code gave for subscription accounts.
    pub(in crate::accounts) lists: claude_list::Lists,
}

#[derive(Default)]
struct Scopes {
    api: HashMap<String, Arc<Refresh>>,
    codex: codex::State,
}

impl Catalogs {
    pub(super) fn remove(&self, id: &str) {
        let mut scopes = self.scopes.lock().expect("catalogue scopes poisoned");
        scopes.api.remove(id);
        scopes.codex.invalidate(id);
    }

    // The sign-in writer calls this after a change in state, method or identity.
    pub(super) fn unbind_api(&self, id: &str) {
        let mut scopes = self.scopes.lock().expect("catalogue scopes poisoned");
        scopes.api.remove(id);
        scopes.codex.invalidate_observed(id);
    }

    pub(super) fn unbind_home(&self, row: &AccountRecord) {
        let id = &row.account.id;
        let mut scopes = self.scopes.lock().expect("catalogue scopes poisoned");
        if scopes.api.get(id).is_some_and(|scope| {
            scope.account.path == row.canonical && scope.account.home == row.file_id
        }) {
            scopes.api.remove(id);
        }
        if row.account.client == AccountClient::Codex {
            scopes.codex.invalidate_binding(row);
        }
    }

    fn is_api_scope(&self, id: &str, scope: &Arc<Refresh>) -> bool {
        self.scopes
            .lock()
            .expect("catalogue scopes poisoned")
            .api
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, scope))
    }

    fn discard_api_scope(&self, id: &str, scope: &Arc<Refresh>) {
        let mut scopes = self.scopes.lock().expect("catalogue scopes poisoned");
        if scopes
            .api
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, scope))
        {
            scopes.api.remove(id);
        }
    }

    fn api_scope(&self, row: &AccountRecord, key: &anthropic::Key) -> Arc<Refresh> {
        let mut scopes = self.scopes.lock().expect("catalogue scopes poisoned");
        let account = AccountBinding::from(row);
        let fingerprint = key.fingerprint();
        if let Some(scope) = scopes.api.get(&row.account.id)
            && scope.account == account
            && scope.fingerprint == fingerprint
        {
            return scope.clone();
        }
        let scope = Arc::new(Refresh {
            account,
            fingerprint,
            state: Mutex::default(),
            complete: Condvar::new(),
        });
        scopes.api.insert(row.account.id.clone(), scope.clone());
        scope
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct LaunchDirectory {
    cwd: CanonicalPath,
    file: FileId,
    project: String,
    worktree: Option<String>,
    generation: Option<u64>,
}

impl LaunchDirectory {
    fn for_cwd(
        store: &Store,
        project: ProjectRecord,
        cwd: &Path,
    ) -> std::result::Result<Option<Self>, StoreError> {
        let (cwd, file, worktree) = if project.canonical_path.as_path() == cwd {
            (project.canonical_path, project.file_id, None)
        } else {
            let Some(tree) = store.worktrees(&project.id)?.into_iter().find(|tree| {
                tree.state == worktrees::State::Ready
                    && tree
                        .canonical_path
                        .as_ref()
                        .is_some_and(|path| path.as_path() == cwd)
            }) else {
                return Ok(None);
            };
            let (Some(path), Some(file)) = (tree.canonical_path, tree.file_id) else {
                return Ok(None);
            };
            (path, file, Some(tree.id))
        };
        Ok(Some(Self {
            cwd,
            file,
            project: project.id,
            worktree,
            generation: None,
        }))
    }

    fn is_current(&self, paths: &dyn Paths) -> bool {
        let path = self.cwd.as_path();
        path.is_dir()
            && paths.canonicalize(path).as_ref().ok() == Some(&self.cwd)
            && paths.file_id(path).as_ref().ok() == Some(&self.file)
    }
}

#[derive(PartialEq, Eq)]
struct PickLaunch {
    directory: LaunchDirectory,
    plan: EffectiveAccountPlan,
}

impl PickLaunch {
    fn read(store: &Store, project: &str) -> std::result::Result<Option<Self>, StoreError> {
        let Some(row) = store
            .project(project)?
            .filter(|row| row.removed_at.is_none() && row.origin != ProjectOrigin::Sandbox)
        else {
            return Ok(None);
        };
        // The exception names a project and start ID. A separate launch directory
        // cannot be selected from those arguments.
        if store.worktrees(project)?.iter().any(|tree| {
            tree.state == worktrees::State::Ready
                && (tree.canonical_path.as_ref() != Some(&row.canonical_path)
                    || tree.file_id.as_ref() != Some(&row.file_id))
        }) {
            return Ok(None);
        }
        Ok(Some(Self {
            directory: LaunchDirectory {
                cwd: row.canonical_path,
                file: row.file_id,
                project: row.id,
                worktree: None,
                generation: None,
            },
            plan: store.effective_account_plan(project)?,
        }))
    }

    fn accounts(&self, client: AccountClient) -> impl Iterator<Item = &str> {
        self.plan
            .plan
            .allowed
            .iter()
            .filter(move |entry| entry.account.client.is_none_or(|value| value == client))
            .map(|entry| entry.account.account_id.as_str())
            .chain(
                self.plan
                    .plan
                    .overflow
                    .iter()
                    .filter(move |entry| entry.client.is_none_or(|value| value == client))
                    .map(|entry| entry.account_id.as_str()),
            )
    }
}

pub(crate) enum PickTupleInput {
    Unsupported,
    Release,
    Accounts(Vec<AccountRecord>),
    Scoped(ScopedPickInput),
}

pub(crate) struct ScopedPickInput {
    launch: PickLaunch,
    accounts: Vec<AccountRecord>,
}

pub(crate) enum PickTupleEvidence {
    Unsupported,
    Release,
    Account(Box<AccountRecord>),
    Scoped(Box<ScopedPickEvidence>),
}

pub(crate) struct ScopedPickEvidence {
    launch: PickLaunch,
    account: AccountRecord,
    tuple: Tuple,
    source: CatalogueFiles,
    expires_at: Option<i64>,
}

#[derive(Default)]
struct CatalogueFiles {
    files: Vec<(PathBuf, Option<FileRevision>)>,
    directories: Vec<(PathBuf, CanonicalPath, FileId)>,
    codex: Option<Arc<AtomicBool>>,
}

struct FileRevision {
    canonical: CanonicalPath,
    file: FileId,
    metadata: Metadata,
}

impl FileRevision {
    fn at(paths: &dyn Paths, path: &Path) -> std::result::Result<Option<Self>, Why> {
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => Ok(Some(Self {
                canonical: paths.canonicalize(path).map_err(|_| Why::InvalidCatalog)?,
                file: paths.file_id(path).map_err(|_| Why::InvalidCatalog)?,
                metadata,
            })),
            Err(error)
                if error.kind() == ErrorKind::NotFound
                    && fs::symlink_metadata(path)
                        .is_err_and(|error| error.kind() == ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            _ => Err(Why::InvalidCatalog),
        }
    }

    fn matches(&self, current: &Self) -> bool {
        self.canonical == current.canonical
            && self.file == current.file
            && same_file_revision(&self.metadata, &current.metadata)
    }
}

fn watch_file(
    files: Option<&mut CatalogueFiles>,
    paths: &dyn Paths,
    path: &Path,
    required: bool,
) -> std::result::Result<(), Why> {
    if let Some(files) = files {
        let revision = FileRevision::at(paths, path)?;
        if required && revision.is_none() {
            return Err(Why::SourceFailed);
        }
        files.files.push((path.to_path_buf(), revision));
    }
    Ok(())
}

fn watch_absence(files: Option<&mut CatalogueFiles>, path: &Path) {
    if let Some(files) = files {
        files.files.push((path.to_path_buf(), None));
    }
}

impl CatalogueFiles {
    fn watch_directory(&mut self, paths: &dyn Paths, path: &Path) -> std::result::Result<(), Why> {
        if !path.is_dir() {
            return Err(Why::Unsupported);
        }
        let canonical = paths.canonicalize(path).map_err(|_| Why::Unsupported)?;
        let file = paths.file_id(path).map_err(|_| Why::Unsupported)?;
        self.directories.push((path.to_path_buf(), canonical, file));
        Ok(())
    }

    fn is_current(&self, paths: &dyn Paths) -> bool {
        self.files.iter().all(
            |(path, prior)| match (prior, FileRevision::at(paths, path)) {
                (None, Ok(None)) => true,
                (Some(prior), Ok(Some(current))) => prior.matches(&current),
                _ => false,
            },
        ) && self.directories.iter().all(|(path, canonical, file)| {
            path.is_dir()
                && paths.canonicalize(path).as_ref().ok() == Some(canonical)
                && paths.file_id(path).as_ref().ok() == Some(file)
        }) && self
            .codex
            .as_ref()
            .is_none_or(|invalidated| !invalidated.load(Ordering::Acquire))
    }
}

struct Refresh {
    account: AccountBinding,
    fingerprint: [u8; 32],
    state: Mutex<RefreshState>,
    complete: Condvar,
}

#[derive(Default)]
struct RefreshState {
    snapshot: Option<Snapshot>,
    error: Option<Why>,
    running: bool,
    next_attempt: Option<Instant>,
}

impl RefreshState {
    fn record(&mut self, result: anthropic::FetchResult) {
        match result {
            Ok(rows) => {
                self.snapshot = Some(Snapshot {
                    rows,
                    source: Source::VendorApi,
                    fetched_at: Some(now()),
                });
                self.error = None;
            }
            Err(failure) => {
                if matches!(failure.why, Why::AuthRequired | Why::AccessDenied) {
                    self.snapshot = None;
                }
                if let Some(delay) = failure.retry_after
                    && let Some(next) = Instant::now().checked_add(delay)
                {
                    self.next_attempt = self.next_attempt.max(Some(next));
                }
                self.error = Some(failure.why);
            }
        }
    }
}

#[derive(Default)]
struct Catalogue {
    snapshot: Option<Snapshot>,
    error: Option<Why>,
    refreshable: bool,
    throttled: bool,
    /// A policy of an organisation is seen for the account's folder.
    set_by_organization: bool,
    /// How long after its reading a list is ready, where that is not `STALE_MS`.
    fresh_ms: Option<i64>,
}

impl Catalogue {
    fn local(result: std::result::Result<Snapshot, Why>, refreshable: bool) -> Self {
        match result {
            Ok(snapshot) => Self {
                snapshot: Some(snapshot),
                refreshable,
                ..Self::default()
            },
            Err(error) => Self {
                error: Some(error),
                refreshable,
                ..Self::default()
            },
        }
    }

    fn api(state: &RefreshState, throttled: bool) -> Self {
        Self {
            snapshot: state.snapshot.clone(),
            error: state.error,
            refreshable: true,
            throttled,
            fresh_ms: None,
            set_by_organization: false,
        }
    }

    fn fresh_ms(&self) -> i64 {
        self.fresh_ms.unwrap_or(STALE_MS)
    }

    fn status(&self, at: i64) -> Status {
        match &self.snapshot {
            None => Status::Unavailable,
            Some(_) if self.error == Some(Why::Offline) => Status::Offline,
            Some(_) if self.error.is_some() => Status::Stale,
            Some(snapshot) => match snapshot.source {
                Source::Configured => Status::Ready,
                // With nothing to ask, the documented names are all there will be.
                Source::Documented if !self.refreshable => Status::Ready,
                _ if snapshot
                    .fetched_at
                    .is_some_and(|fetched| at < fetched + self.fresh_ms()) =>
                {
                    Status::Ready
                }
                _ => Status::Stale,
            },
        }
    }
}

fn matching_snapshot<'a>(catalogue: &'a Catalogue, tuple: &Tuple, at: i64) -> Option<&'a Snapshot> {
    let snapshot = catalogue.snapshot.as_ref()?;
    (catalogue.status(at) == Status::Ready
        && snapshot.rows.iter().any(|model| {
            model.id == tuple.model
                && tuple.effective().is_none_or(|level| {
                    model
                        .efforts
                        .as_ref()
                        .is_some_and(|efforts| efforts.iter().any(|entry| entry == level.name()))
                })
        }))
    .then_some(snapshot)
}

impl Service {
    /// Snapshot the registry inputs before reading the local catalogue sources.
    pub(crate) fn pick_tuple_input(
        &self,
        store: &Store,
        args: &ExceptionArgs,
    ) -> Result<PickTupleInput> {
        let tuple = &args.tuple;
        let client = tuple.client;
        let adapter = client.definition();
        let effort = tuple.effective();
        if !adapter.launch_available
            || effort
                .is_some_and(|level| !adapter.capabilities.effort_options.contains(&level.name()))
        {
            return Ok(PickTupleInput::Unsupported);
        }
        if client == AccountClient::Antigravity && tuple.effort.is_some() {
            return Ok(PickTupleInput::Unsupported);
        }
        let release = crate::pick::ActivePolicy::release();
        let known_to_release = release.kinds.values().flatten().any(|row| {
            row.client == client
                && row.model == tuple.model
                && (effort.is_some() || row.effort.is_none())
        });
        if known_to_release {
            return Ok(PickTupleInput::Release);
        }
        if client == AccountClient::ClaudeCode
            && effort.is_some()
            && claude_offline_pick_model(&tuple.model)
        {
            return Ok(PickTupleInput::Release);
        }
        if matches!(client, AccountClient::Codex | AccountClient::QwenCode) {
            let Some(launch) =
                PickLaunch::read(store, &args.project_id).map_err(super::store_error)?
            else {
                return Ok(PickTupleInput::Unsupported);
            };
            let mut accounts = Vec::new();
            let mut seen = HashSet::new();
            for id in launch.accounts(client).filter(|id| seen.insert(*id)) {
                if let Some(row) = store.account(id).map_err(super::store_error)?
                    && row.account.client == client
                    && !signed_out(&row)
                {
                    accounts.push(row);
                }
            }
            return Ok(PickTupleInput::Scoped(ScopedPickInput { launch, accounts }));
        }
        if client != AccountClient::ClaudeCode {
            return Ok(PickTupleInput::Unsupported);
        }
        let accounts = store
            .accounts()
            .map_err(super::store_error)?
            .into_iter()
            .filter(|row| row.account.client == client)
            .collect();
        Ok(PickTupleInput::Accounts(accounts))
    }

    pub(crate) fn read_pick_tuple(
        &self,
        input: PickTupleInput,
        tuple: &Tuple,
    ) -> Result<PickTupleEvidence> {
        let paths = self.platform.paths.as_ref();
        match input {
            PickTupleInput::Unsupported => return Ok(PickTupleEvidence::Unsupported),
            PickTupleInput::Release => return Ok(PickTupleEvidence::Release),
            PickTupleInput::Accounts(accounts) => {
                for row in accounts {
                    let supports = match row.account.kind {
                        AccountKind::Subscription => {
                            self.catalogue_access(&row).is_ok()
                                && claude_offline_pick_model(&tuple.model)
                        }
                        AccountKind::ApiKey => {
                            self.pick_api_snapshot(&row).is_some_and(|snapshot| {
                                snapshot.rows.iter().any(|model| {
                                    model.id == tuple.model
                                        && model.efforts.as_ref().is_none_or(|efforts| {
                                            tuple.effective().is_some_and(|level| {
                                                efforts.iter().any(|entry| entry == level.name())
                                            })
                                        })
                                })
                            })
                        }
                        _ => false,
                    };
                    if supports {
                        return Ok(PickTupleEvidence::Account(Box::new(row)));
                    }
                }
            }
            PickTupleInput::Scoped(ScopedPickInput { launch, accounts }) => {
                if !launch.directory.is_current(paths) {
                    return Ok(PickTupleEvidence::Unsupported);
                }
                for account in accounts {
                    let args = ResolveArgs {
                        client: tuple.client,
                        account_id: Some(account.account.id.clone()),
                        role_id: None,
                        project_id: Some(launch.directory.project.clone()),
                    };
                    let mut source = CatalogueFiles::default();
                    let evidence = Some((&launch.directory, &mut source));
                    let read = if tuple.client == AccountClient::Codex {
                        codex::read(self, &args, &account, false, None, evidence)
                    } else {
                        self.qwen_model_catalog(&args, &account, None, evidence)
                    };
                    let (_, catalogue) = match read {
                        Ok(catalogue) => catalogue,
                        Err(error)
                            if matches!(error.code, ErrorCode::NotFound | ErrorCode::NoAccount) =>
                        {
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    if let Some(snapshot) = matching_snapshot(&catalogue, tuple, now())
                        && source.is_current(paths)
                    {
                        return Ok(PickTupleEvidence::Scoped(Box::new(ScopedPickEvidence {
                            launch,
                            account,
                            tuple: tuple.clone(),
                            source,
                            expires_at: snapshot.fetched_at.map(|at| at + STALE_MS),
                        })));
                    }
                }
            }
        }
        Ok(PickTupleEvidence::Unsupported)
    }

    /// Revalidate the registry and source metadata without taking catalogue or shell locks.
    pub(crate) fn pick_tuple_is_current(
        &self,
        store: &Store,
        args: &ExceptionArgs,
        evidence: PickTupleEvidence,
    ) -> std::result::Result<bool, StoreError> {
        let paths = self.platform.paths.as_ref();
        let current = |prior: &AccountRecord| -> std::result::Result<bool, StoreError> {
            Ok(store.account(&prior.account.id)?.is_some_and(|row| {
                row.account.client == args.tuple.client
                    && row.updated_at == prior.updated_at
                    && AccountBinding::from(&row) == AccountBinding::from(prior)
                    && super::home_binding::check(paths, &row).is_ok()
            }))
        };
        match evidence {
            PickTupleEvidence::Unsupported => Ok(false),
            PickTupleEvidence::Release => Ok(true),
            PickTupleEvidence::Account(row) => current(&row),
            PickTupleEvidence::Scoped(proof) => Ok(args.tuple == proof.tuple
                && PickLaunch::read(store, &args.project_id)?.as_ref() == Some(&proof.launch)
                && current(&proof.account)?
                && proof.launch.directory.is_current(paths)
                && proof.expires_at.is_none_or(|expires| now() < expires)
                && proof.source.is_current(paths)),
        }
    }

    fn pick_api_snapshot(&self, row: &AccountRecord) -> Option<Snapshot> {
        self.catalogue_access(row).ok()?;
        let key = anthropic::account_key(self, row).ok()?;
        let catalogs = &self.accounts.model_catalogs;
        let scope = catalogs
            .scopes
            .lock()
            .expect("catalogue scopes poisoned")
            .api
            .get(&row.account.id)?
            .clone();
        if scope.account != AccountBinding::from(row) || scope.fingerprint != key.fingerprint() {
            return None;
        }
        let snapshot = scope
            .state
            .lock()
            .expect("API catalogue poisoned")
            .snapshot
            .clone();
        self.catalogue_access(row).ok()?;
        catalogs
            .is_api_scope(&row.account.id, &scope)
            .then_some(snapshot)
            .flatten()
    }

    pub(crate) fn read_model_catalog(&self, args: &ResolveArgs) -> Result<ModelOptionsResult> {
        self.read_model_catalog_inner(args, true, None)
    }

    pub(crate) fn read_model_catalog_at_cwd(
        &self,
        args: &ResolveArgs,
        cwd: &Path,
    ) -> Result<ModelOptionsResult> {
        self.read_model_catalog_inner(args, true, Some(cwd))
    }

    pub(crate) fn managed_catalogue_directory(
        &self,
        store: &Store,
        project: &str,
        cwd: &Path,
    ) -> Result<Option<LaunchDirectory>> {
        let Some(project) = store
            .project(project)
            .map_err(super::store_error)?
            .filter(|row| row.removed_at.is_none())
        else {
            return Ok(None);
        };
        Ok(LaunchDirectory::for_cwd(store, project, cwd)
            .map_err(super::store_error)?
            .filter(|dir| dir.is_current(self.platform.paths.as_ref())))
    }

    /// Existing offline model support for managed Claude subscription routing.
    pub(crate) fn managed_claude_subscription_models(
        &self,
        args: &ResolveArgs,
    ) -> Result<Vec<&'static str>> {
        let Some(row) = self.model_catalog_account(args)? else {
            return Ok(Vec::new());
        };
        if row.account.client != AccountClient::ClaudeCode
            || row.account.kind != AccountKind::Subscription
            || !self.catalogue_still_selected(args, &row)?
        {
            return Ok(Vec::new());
        }
        Ok(CLAUDE_OFFLINE_PICK_MODELS.lines().collect())
    }

    /// Reread local sources without starting or waiting for a Codex version probe.
    pub(crate) fn read_model_catalog_passive(
        &self,
        args: &ResolveArgs,
    ) -> Result<ModelOptionsResult> {
        self.read_model_catalog_inner(args, false, None)
    }

    fn read_model_catalog_inner(
        &self,
        args: &ResolveArgs,
        probe: bool,
        cwd: Option<&Path>,
    ) -> Result<ModelOptionsResult> {
        let Some(row) = self.model_catalog_account(args)? else {
            return Ok(self.model_catalog_result(args.client, None, None, Catalogue::default()));
        };
        let (mut default, mut catalogue) = match args.client {
            AccountClient::Codex => codex::read(self, args, &row, probe, cwd, None)?,
            AccountClient::QwenCode => self.qwen_model_catalog(args, &row, cwd, None)?,
            _ => self.model_catalog_local(&row, args, cwd)?,
        };
        // It can wait for a version check, so the selection is checked after it.
        let mut asks = self.codex_question_ahead(&row, probe);
        if !self.catalogue_still_selected(args, &row)? {
            default = None;
            catalogue = Catalogue::local(Err(Why::AuthRequired), false);
            asks = false;
        }
        let mut result = self.model_catalog_result(args.client, Some(&row), default, catalogue);
        result.codex_hooks_question = asks.then_some(true);
        Ok(result)
    }

    pub(crate) fn refresh_model_catalog(
        &self,
        principal: &Principal,
        args: &ModelOptionsRefreshArgs,
    ) -> Result<ModelOptionsResult> {
        let selection = ResolveArgs {
            client: args.client,
            account_id: Some(args.account_id.clone()),
            role_id: None,
            project_id: None,
        };
        if args.client == AccountClient::Codex {
            // A deliberate refresh can qualify a cold executable via the adapter's
            // bounded version probe. If-stale uses the same local reads as passive picking.
            return self.read_model_catalog_inner(
                &selection,
                args.mode == ModelRefreshMode::Force,
                None,
            );
        }
        let row = self
            .model_catalog_account(&selection)?
            .ok_or_else(internal)?;
        if row.account.client == AccountClient::ClaudeCode
            && row.account.kind == AccountKind::Subscription
        {
            return self.refresh_claude_list(principal, &selection, &row, args.mode);
        }
        if row.account.client != AccountClient::ClaudeCode
            || row.account.kind != AccountKind::ApiKey
            || self.catalogue_access(&row).is_err()
        {
            return self.read_model_catalog_passive(&selection);
        }
        let key = match anthropic::account_key(self, &row) {
            Ok(key) => key,
            Err(_) => return self.read_model_catalog(&selection),
        };
        let scope = {
            let store = self.store_handle().ok_or_else(internal)?;
            let store = store.lock().expect("store poisoned");
            let Some(scope) = self.current_api_scope(&store, &row, &key) else {
                return Ok(self.model_catalog_result(
                    args.client,
                    Some(&row),
                    None,
                    Catalogue::local(Err(Why::AuthRequired), false),
                ));
            };
            scope
        };
        let catalogue = {
            let mut state = scope.state.lock().expect("API catalogue poisoned");
            if state.running {
                state = scope
                    .complete
                    .wait_while(state, |state| state.running)
                    .expect("API catalogue poisoned");
                Catalogue::api(&state, false)
            } else if args.mode == ModelRefreshMode::IfStale
                && state.error.is_none()
                && state
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.fetched_at)
                    .is_some_and(|at| now() < at + STALE_MS)
            {
                Catalogue::api(&state, false)
            } else if state.next_attempt.is_some_and(|at| Instant::now() < at) {
                Catalogue::api(&state, true)
            } else {
                {
                    let _pass = self
                        .lan
                        .fence
                        .pass(principal)
                        .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                    state.running = true;
                    state.next_attempt = Some(Instant::now() + MIN_ATTEMPT);
                }
                drop(state);

                let admitting = self.catalogue_still_selected(&selection, &row);
                let result = (matches!(admitting, Ok(true))
                    && self
                        .accounts
                        .model_catalogs
                        .is_api_scope(&row.account.id, &scope))
                .then(|| anthropic::fetch(self, key));
                let current = self.api_scope_is_current(&selection, &row, &scope);
                if result.is_none() || !matches!(current, Ok(true)) {
                    self.accounts
                        .model_catalogs
                        .discard_api_scope(&row.account.id, &scope);
                }
                let mut state = scope.state.lock().expect("API catalogue poisoned");
                if matches!(current, Ok(true))
                    && let Some(result) = result
                {
                    state.record(result);
                }
                state.running = false;
                scope.complete.notify_all();
                admitting?;
                current?;
                Catalogue::api(&state, false)
            }
        };

        let default = if self.catalogue_still_selected(&selection, &row)? {
            let (managed, launch) = self.claude_model_source(&row);
            if managed {
                None
            } else {
                self.claude_default(&selection, &row, None, launch.as_deref())?
            }
        } else {
            None
        };
        let current = self.api_scope_is_current(&selection, &row, &scope)?;
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        if !current {
            self.accounts
                .model_catalogs
                .discard_api_scope(&row.account.id, &scope);
            return Ok(self.model_catalog_result(
                args.client,
                Some(&row),
                None,
                Catalogue::local(Err(Why::AuthRequired), false),
            ));
        }
        Ok(self.model_catalog_result(args.client, Some(&row), default, catalogue))
    }

    /// The list of a subscription account, asked of Claude Code with the limits when it is wanted
    /// (core-ipc.md 14.3). The account keeps the list it has until a new one is proved.
    fn refresh_claude_list(
        &self,
        principal: &Principal,
        selection: &ResolveArgs,
        row: &AccountRecord,
        mode: ModelRefreshMode,
    ) -> Result<ModelOptionsResult> {
        let paths = self.platform.paths.as_ref();
        let lists = &self.accounts.model_catalogs.lists;
        let read = || lists.kept(paths, row).map(|kept| kept.read_at);
        let before = read();
        let fresh = before.is_some_and(|at| now() - at < claude_list::FRESH_MS);
        if mode == ModelRefreshMode::IfStale && fresh
            || claude_usage::unavailable(&self.platform, &self.accounts.limits.claude_policy, row)
                .is_some()
            || self.catalogue_access(row).is_err()
        {
            return self.read_model_catalog_passive(selection);
        }
        drop(
            self.lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?,
        );
        let id = &row.account.id;
        let live = self
            .store_handle()
            .ok_or_else(internal)?
            .lock()
            .expect("store poisoned")
            .has_live_claude_account(id)
            .map_err(super::store_error)?;
        let (_, asked) = self.claude_reading(id, live, true)?;
        let after = read();
        let mut result = self.read_model_catalog_passive(selection)?;
        if after == before
            && let Some(catalog) = &mut result.catalog
            && catalog.status != Status::Unavailable
        {
            if asked {
                catalog.status = Status::Stale;
                catalog.error = Some(Why::SourceFailed);
            } else {
                result.refresh_throttled = Some(true);
            }
        }
        Ok(result)
    }

    /// Whether a policy governs the model and which model the launch environment names.
    fn claude_model_source(&self, row: &AccountRecord) -> (bool, Option<String>) {
        let read_environment = || self.platform.shells.base_environment(false).ok();
        // On Windows the profile also locates the machine's managed settings.
        let windows = host_os() == HostOs::Windows;
        let base = windows.then(read_environment).flatten();
        if claude_usage::managed(
            row.canonical.as_path(),
            &self.platform,
            base.as_ref().map(|base| &base.env),
        ) {
            return (true, None);
        }
        let base = if windows { base } else { read_environment() };
        let launch = base.and_then(|base| {
            let value = base.env.get(OsStr::new("ANTHROPIC_MODEL"))?;
            value.to_str().map(str::to_owned)
        });
        (false, launch)
    }

    /// Read only the Windows policy inputs that a decision about these accounts can use.
    pub(crate) fn read_model_policy<'a>(
        &self,
        store: &Mutex<Store>,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> std::result::Result<Option<ClaudeModelPolicy>, StoreError> {
        if host_os() != HostOs::Windows {
            return Ok(None);
        }
        self.read_road_policy(store, ids).map(Some)
    }

    pub(crate) fn read_road_policy<'a>(
        &self,
        store: &Mutex<Store>,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> std::result::Result<ClaudeModelPolicy, StoreError> {
        let rows = {
            let store = store.lock().expect("store poisoned");
            ids.into_iter()
                .map(|id| store.account(id))
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        Ok(self.road_policy_for_rows(rows.iter().flatten()))
    }

    /// The caller has released the store before reading Windows policy and profile metadata.
    pub(crate) fn model_policy_for_rows<'a>(
        &self,
        rows: impl IntoIterator<Item = &'a AccountRecord>,
    ) -> Option<ClaudeModelPolicy> {
        if host_os() != HostOs::Windows {
            return None;
        }
        Some(self.road_policy_for_rows(rows))
    }

    pub(super) fn road_policy_for_rows<'a>(
        &self,
        rows: impl IntoIterator<Item = &'a AccountRecord>,
    ) -> ClaudeModelPolicy {
        let mut rows = rows
            .into_iter()
            .filter(|row| row.account.client == AccountClient::ClaudeCode)
            .peekable();
        let mut policy = ClaudeModelPolicy::default();
        if rows.peek().is_none() {
            return policy;
        }
        let cache = &self.accounts.limits.claude_policy;
        let windows = host_os() == HostOs::Windows;
        let started = windows.then(|| cache.begin_read());
        let base = self.platform.shells.base_environment(false).ok();
        let env = base.as_ref().map(|base| &base.env);
        let machine_managed = windows && claude_usage::windows_machine_managed(&self.platform, env);
        policy.launch_model = env
            .and_then(|env| env.get(OsStr::new("ANTHROPIC_MODEL")))
            .and_then(OsStr::to_str)
            .map(str::to_owned);
        for row in rows {
            let home = row.canonical.as_path();
            if self.check_account_home(row).is_err() {
                if let Some(started) = started {
                    cache.record_road(row, started, None);
                }
                continue;
            }
            policy
                .homes
                .entry(row.canonical.clone())
                .or_insert_with(|| {
                    let managed = if windows {
                        machine_managed || claude_usage::home_policy_seen(home)
                    } else {
                        claude_usage::managed(home, &self.platform, env)
                    };
                    if let Some(started) = started {
                        cache.record_road(row, started, Some(managed));
                    }
                    (row.file_id.clone(), managed)
                });
        }
        policy
    }

    /// The model of the default row for Claude Code: what the settings and the environment of the
    /// start name, the list's own default when nothing does, and nothing when adehq cannot tell.
    fn claude_default(
        &self,
        args: &ResolveArgs,
        row: &AccountRecord,
        cwd: Option<&Path>,
        launch: Option<&str>,
    ) -> Result<Option<String>> {
        let project = self.catalogue_launch_directory(args, cwd)?;
        let project = project.as_ref().map(|directory| directory.cwd.as_path());
        Ok(self.claude_default_in(row, project, launch, || {
            !self.claude_models_unavailable(row)
        }))
    }

    /// The same for a start in the folder `project`, which stands.
    fn claude_default_in(
        &self,
        row: &AccountRecord,
        project: Option<&Path>,
        launch: Option<&str>,
        may_use_list: impl FnOnce() -> bool,
    ) -> Option<String> {
        let home = row.canonical.as_path();
        match claude_list::named(home, project, launch) {
            Named::Model(model) => Some(model),
            Named::ListDefault if may_use_list() => {
                let paths = self.platform.paths.as_ref();
                let kept = self.accounts.model_catalogs.lists.kept(paths, row);
                kept.and_then(|kept| kept.default)
            }
            Named::ListDefault | Named::Unknown => None,
        }
    }

    /// The model that a start runs on, by the names under which the account knows its models: what
    /// the start names, or what Claude Code's own settings give there. The one place that resolves
    /// a name for the windows of one model (accounts.md 4.4).
    fn start_model(
        &self,
        store: &Store,
        row: &AccountRecord,
        start: &StartOn<'_>,
        policy: LimitPolicy<'_>,
    ) -> gate::Model {
        if row.account.client != AccountClient::ClaudeCode {
            return gate::Model::new(None, &[]);
        }
        let listed = self.limit_model_names(row, policy);
        let default;
        let named = match start.model.filter(|model| *model != "default") {
            Some(model) => Some(model),
            None => {
                let (managed, launch) = match policy {
                    LimitPolicy::Road(policy) => (
                        policy.managed(row) != Some(false),
                        policy.launch_model.clone(),
                    ),
                    LimitPolicy::View if host_os() == HostOs::Windows => (true, None),
                    LimitPolicy::View => self.claude_model_source(row),
                };
                default = if managed {
                    None
                } else {
                    let folder = start_folder(store, start);
                    self.claude_default_in(row, folder.as_deref(), launch.as_deref(), || {
                        listed.is_some()
                    })
                };
                default.as_deref()
            }
        };
        gate::Model::new(named, listed.as_deref().unwrap_or_default())
    }

    /// The model of an agent at work: the one that its session told last, or that of its launch
    /// where it told none or one that adehq cannot place (accounts.md 4.4).
    fn running_model(
        &self,
        store: &Store,
        row: &AccountRecord,
        launch: &StartOn<'_>,
        told: Option<&str>,
    ) -> gate::Model {
        let told = told
            .filter(|_| row.account.client == AccountClient::ClaudeCode)
            .map(|model| {
                let listed = self.limit_model_names(row, LimitPolicy::View);
                gate::Model::new(Some(model), listed.as_deref().unwrap_or_default())
            });
        told.filter(|model| model.placed(row.account.limits.as_ref()))
            .unwrap_or_else(|| self.start_model(store, row, launch, LimitPolicy::View))
    }

    /// The single models whose windows count for the agent of a tab, for the page
    /// (`Terminal.limit_models`).
    pub(crate) fn agent_limit_models(
        &self,
        store: &Store,
        account: &str,
        launch: &StartOn<'_>,
        told: Option<&str>,
    ) -> std::result::Result<Vec<String>, StoreError> {
        let Some(row) = self.with_model_windows(store, account)? else {
            return Ok(Vec::new());
        };
        let model = self.running_model(store, &row, launch, told);
        Ok(model
            .limit_models(row.account.limits.as_ref())
            .into_iter()
            .collect())
    }

    /// The same for a session that a person started by hand, on the model that it names.
    pub(crate) fn session_limit_models(
        &self,
        store: &Store,
        account: &str,
        model: &str,
    ) -> std::result::Result<Vec<String>, StoreError> {
        let Some(row) = self.with_model_windows(store, account)? else {
            return Ok(Vec::new());
        };
        let listed = self.limit_model_names(&row, LimitPolicy::View);
        let model = gate::Model::new(Some(model), listed.as_deref().unwrap_or_default());
        Ok(model
            .limit_models(row.account.limits.as_ref())
            .into_iter()
            .collect())
    }

    fn with_model_windows(
        &self,
        store: &Store,
        account: &str,
    ) -> std::result::Result<Option<AccountRecord>, StoreError> {
        let Some(row) = store.account(account)? else {
            return Ok(None);
        };
        let models = gate::named_models(row.account.limits.as_ref());
        if models.is_empty() {
            return Ok(None);
        }
        let mut windows = (self.accounts.model_windows.lock()).expect("account windows poisoned");
        windows.shown(account, models);
        Ok(Some(row))
    }

    /// The models that Claude Code has listed for the account, with what each name stands for.
    pub(crate) fn claude_names(&self, row: &AccountRecord) -> Vec<AccountModelOption> {
        if row.account.client != AccountClient::ClaudeCode || self.claude_models_unavailable(row) {
            return Vec::new();
        }
        self.kept_claude_names(row)
    }

    fn claude_models_unavailable(&self, row: &AccountRecord) -> bool {
        claude_usage::not_asked(&self.platform, &self.accounts.limits.claude_policy, row)
    }

    fn limit_model_names(
        &self,
        row: &AccountRecord,
        policy: LimitPolicy<'_>,
    ) -> Option<Vec<AccountModelOption>> {
        if row.account.client != AccountClient::ClaudeCode {
            return None;
        }
        match policy {
            LimitPolicy::Road(policy) => (policy.managed(row) == Some(false)
                && !policy.unaskable(row)
                && !claude_usage::probe_failure(row))
            .then(|| self.kept_claude_names(row)),
            LimitPolicy::View if host_os() == HostOs::Windows => {
                (self.accounts.limits.claude_policy.kept_absence(row)
                    && claude_usage::eligibility_from_policy(row, Some(false)).is_none()
                    && !claude_usage::probe_failure(row))
                .then(|| self.accounts.model_catalogs.lists.in_memory_names(row))
            }
            LimitPolicy::View => {
                (!self.claude_models_unavailable(row)).then(|| self.kept_claude_names(row))
            }
        }
    }

    fn kept_claude_names(&self, row: &AccountRecord) -> Vec<AccountModelOption> {
        let paths = self.platform.paths.as_ref();
        let kept = self.accounts.model_catalogs.lists.kept(paths, row);
        kept.map(|kept| kept.models).unwrap_or_default()
    }

    /// The account's record as a start sees it: without the windows of other models and of the
    /// connected apps, with the verdict of the rest. Every gate and verdict of a start goes by it.
    pub(crate) fn for_start(
        &self,
        store: &Store,
        row: &AccountRecord,
        start: &StartOn<'_>,
    ) -> AccountRecord {
        self.for_start_with_policy(store, row, start, None)
    }

    pub(crate) fn for_start_with_policy(
        &self,
        store: &Store,
        row: &AccountRecord,
        start: &StartOn<'_>,
        policy: Option<&ClaudeModelPolicy>,
    ) -> AccountRecord {
        self.for_start_using(store, row, start, policy.into())
    }

    pub(crate) fn for_start_using(
        &self,
        store: &Store,
        row: &AccountRecord,
        start: &StartOn<'_>,
        policy: LimitPolicy<'_>,
    ) -> AccountRecord {
        if !gate::stands_apart(row.account.limits.as_ref()) {
            return row.clone();
        }
        let model = self.start_model(store, row, start, policy);
        let reading = row.account.limits.as_ref();
        let read = reading.and_then(|reading| parse_limit_timestamp(&reading.read_at));
        let at = now();
        gate::narrowed(self.accounts.limits.room_percent, row, |window| {
            // The week of one model can be older than the reading, and so end before the rest.
            let over = gate::of_one_model(window)
                && duty::window_end(window, read).is_some_and(|end| end <= at);
            !over && model.counts(window, start.unsure)
        })
    }

    /// The record as the next start of this agent sees it.
    pub(crate) fn for_role(
        &self,
        store: &Store,
        row: &AccountRecord,
        role: &str,
        unsure: gate::Unsure,
    ) -> std::result::Result<AccountRecord, StoreError> {
        self.for_role_with_policy(store, row, role, unsure, None)
    }

    pub(crate) fn for_role_with_policy(
        &self,
        store: &Store,
        row: &AccountRecord,
        role: &str,
        unsure: gate::Unsure,
        policy: Option<&ClaudeModelPolicy>,
    ) -> std::result::Result<AccountRecord, StoreError> {
        self.for_role_using(store, row, role, unsure, policy.into())
    }

    pub(crate) fn for_role_using(
        &self,
        store: &Store,
        row: &AccountRecord,
        role: &str,
        unsure: gate::Unsure,
        policy: LimitPolicy<'_>,
    ) -> std::result::Result<AccountRecord, StoreError> {
        let role = store.role(role)?;
        let start = role.as_ref().map_or_else(
            || StartOn::of_project(None, unsure),
            |role| StartOn::role(role, unsure),
        );
        Ok(self.for_start_using(store, row, &start, policy))
    }

    /// The record for an agent that stands at a limit. A person can have changed its model since
    /// the start, so the window that ends when its own limit does counts too.
    pub(crate) fn for_standing(
        &self,
        store: &Store,
        row: &AccountRecord,
        role: &str,
        resets_at: Option<i64>,
    ) -> std::result::Result<AccountRecord, StoreError> {
        if !gate::stands_apart(row.account.limits.as_ref()) {
            return Ok(row.clone());
        }
        let role = store.role(role)?;
        let start = role.as_ref().map_or_else(
            || StartOn::of_project(None, gate::Unsure::Counts),
            |role| StartOn::role(role, gate::Unsure::Counts),
        );
        let model = self.start_model(store, row, &start, LimitPolicy::View);
        let room = self.accounts.limits.room_percent;
        Ok(gate::narrowed(room, row, |window| {
            let end = window.resets_at.as_deref().and_then(parse_limit_timestamp);
            model.counts(window, start.unsure)
                || resets_at.is_some() && end == resets_at && !gate::of_apps(window)
        }))
    }

    fn api_scope_is_current(
        &self,
        args: &ResolveArgs,
        row: &AccountRecord,
        scope: &Arc<Refresh>,
    ) -> Result<bool> {
        if !self.catalogue_still_selected(args, row)? {
            return Ok(false);
        }
        let Ok(key) = anthropic::account_key(self, row) else {
            return Ok(false);
        };
        Ok(key.fingerprint() == scope.fingerprint
            && self.catalogue_still_selected(args, row)?
            && self
                .accounts
                .model_catalogs
                .is_api_scope(&row.account.id, scope))
    }

    pub(super) fn model_catalog_account(
        &self,
        args: &ResolveArgs,
    ) -> Result<Option<AccountRecord>> {
        let store = self.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let row = match select(&store, args) {
            Ok((id, _)) => get(&store, &id)?,
            Err(error) if error.code == ErrorCode::NoAccount => return Ok(None),
            Err(error) => return Err(error),
        };
        if row.account.client != args.client {
            return Err(invalid("/args/account_id", "client_mismatch"));
        }
        Ok(Some(row))
    }

    pub(super) fn catalogue_still_selected(
        &self,
        args: &ResolveArgs,
        row: &AccountRecord,
    ) -> Result<bool> {
        let current = self.model_catalog_account(args)?;
        Ok(self.catalogue_access(row).is_ok()
            && current.is_some_and(|current| {
                current.account.id == row.account.id
                    && AccountBinding::from(&current) == AccountBinding::from(row)
            }))
    }

    pub(super) fn catalogue_access(&self, row: &AccountRecord) -> std::result::Result<(), Why> {
        self.check_account_home(row)
            .map_err(|_| Why::AuthRequired)?;
        if signed_out(row) {
            self.accounts.model_catalogs.unbind_home(row);
            let paths = self.platform.paths.as_ref();
            self.accounts
                .model_catalogs
                .lists
                .remove(paths, &row.account.id);
            return Err(Why::AuthRequired);
        }
        Ok(())
    }

    fn model_catalog_local(
        &self,
        row: &AccountRecord,
        args: &ResolveArgs,
        cwd: Option<&Path>,
    ) -> Result<(Option<String>, Catalogue)> {
        if let Err(reason) = self.catalogue_access(row) {
            return Ok((None, Catalogue::local(Err(reason), false)));
        }
        let claude = row.account.client == AccountClient::ClaudeCode;
        let default = if claude { None } else { default_model(row) };
        let (managed, launch) = if claude {
            self.claude_model_source(row)
        } else {
            (false, None)
        };
        if let Err(reason) = self.catalogue_access(row) {
            return Ok((None, Catalogue::local(Err(reason), false)));
        }
        let catalogue = match (row.account.client, row.account.kind) {
            (AccountClient::ClaudeCode, AccountKind::ApiKey) => {
                match anthropic::account_key(self, row) {
                    Ok(key) => {
                        let scope = self.store_handle().and_then(|store| {
                            self.current_api_scope(
                                &store.lock().expect("store poisoned"),
                                row,
                                &key,
                            )
                        });
                        scope.map_or_else(
                            || Catalogue::local(Err(Why::AuthRequired), false),
                            |scope| {
                                Catalogue::api(
                                    &scope.state.lock().expect("API catalogue poisoned"),
                                    false,
                                )
                            },
                        )
                    }
                    Err(error) => {
                        self.accounts.model_catalogs.unbind_home(row);
                        Catalogue::local(Err(error), false)
                    }
                }
            }
            (AccountClient::ClaudeCode, AccountKind::Subscription) => {
                self.claude_listed(row, managed)
            }
            _ => Catalogue::local(Err(Why::Unsupported), false),
        };
        if let Err(reason) = self.catalogue_access(row) {
            return Ok((None, Catalogue::local(Err(reason), false)));
        }
        let default = if claude && !managed && catalogue.error != Some(Why::AuthRequired) {
            self.claude_default(args, row, cwd, launch.as_deref())?
        } else {
            default
        };
        Ok((default, catalogue))
    }

    /// The list that Claude Code gave for the account, or the names of its documentation.
    fn claude_listed(&self, row: &AccountRecord, managed: bool) -> Catalogue {
        // A policy may forbid a model, so nothing is offered where one is seen.
        if managed {
            return Catalogue {
                set_by_organization: true,
                ..Catalogue::local(Err(Why::Unsupported), false)
            };
        }
        let not_asked =
            claude_usage::not_asked(&self.platform, &self.accounts.limits.claude_policy, row);
        let paths = self.platform.paths.as_ref();
        let lists = &self.accounts.model_catalogs.lists;
        let kept = (!not_asked).then(|| lists.kept(paths, row)).flatten();
        let snapshot = match kept {
            Some(kept) => Snapshot {
                rows: kept.models,
                source: Source::VendorClient,
                fetched_at: Some(kept.read_at),
            },
            None => {
                let mut rows = claude_list::documented();
                // Which version that is, is not kept: it may not know the newest name.
                if claude_usage::version_refused(row) {
                    rows.retain(|model| model.id != claude_list::NEWEST);
                }
                Snapshot {
                    rows,
                    source: Source::Documented,
                    fetched_at: None,
                }
            }
        };
        let askable = !not_asked
            && claude_usage::unavailable(&self.platform, &self.accounts.limits.claude_policy, row)
                .is_none();
        Catalogue {
            fresh_ms: Some(claude_list::FRESH_MS),
            ..Catalogue::local(Ok(snapshot), askable)
        }
    }

    fn model_catalog_result(
        &self,
        client: AccountClient,
        row: Option<&AccountRecord>,
        default_model: Option<String>,
        catalogue: Catalogue,
    ) -> ModelOptionsResult {
        let at = now();
        let status = catalogue.status(at);
        let fresh_ms = catalogue.fresh_ms();
        let source = catalogue.snapshot.as_ref().map(|s| s.source);
        let fetched_at = catalogue.snapshot.as_ref().and_then(|s| s.fetched_at);
        let mut models = catalogue.snapshot.map_or_else(Vec::new, |s| s.rows);
        let mut seen = HashSet::new();
        models.retain(|model| seen.insert(model.id.clone()));
        if !models.is_empty() {
            let prices: HashMap<_, _> = self
                .usage
                .rates
                .models_for(client, at)
                .map(|rate| (rate.model.as_str(), rate.micros_per_mtok.output))
                .collect();
            for model in &mut models {
                let named = model.resolved_id.as_deref();
                model.output_micros_per_mtok = prices
                    .get(model.id.as_str())
                    .or_else(|| prices.get(named?))
                    .copied();
            }
        }
        ModelOptionsResult {
            default_model,
            models,
            efforts: if matches!(client, AccountClient::Codex | AccountClient::QwenCode) {
                Vec::new()
            } else {
                client
                    .definition()
                    .capabilities
                    .effort_options
                    .iter()
                    .map(|level| (*level).into())
                    .collect()
            },
            catalog: Some(ModelCatalog {
                account_id: row.map(|row| row.account.id.clone()),
                account_kind: row.map(|row| row.account.kind),
                source,
                fetched_at: fetched_at.map(timestamp),
                stale_at: fetched_at.map(|at| timestamp(at + fresh_ms)),
                published_on: None,
                refreshable: catalogue.refreshable,
                status,
                error: catalogue.error,
                set_by_organization: catalogue.set_by_organization,
            }),
            refresh_throttled: catalogue.throttled.then_some(true),
            codex_hooks_question: None,
        }
    }

    fn current_api_scope(
        &self,
        store: &Store,
        row: &AccountRecord,
        key: &anthropic::Key,
    ) -> Option<Arc<Refresh>> {
        self.catalogue_access(row).ok()?;
        let current = get(store, &row.account.id).ok()?;
        (AccountBinding::from(&current) == AccountBinding::from(row))
            .then(|| self.accounts.model_catalogs.api_scope(row, key))
    }

    fn catalogue_launch_directory(
        &self,
        args: &ResolveArgs,
        cwd: Option<&Path>,
    ) -> Result<Option<LaunchDirectory>> {
        if args.role_id.is_none() && args.project_id.is_none() {
            return Ok(None);
        }
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        let role = args
            .role_id
            .as_ref()
            .map(|id| store.role(id))
            .transpose()
            .map_err(super::store_error)?
            .flatten();
        if args.role_id.is_some() && role.is_none() {
            return Ok(None);
        }
        let Some(project_id) = role
            .as_ref()
            .map(|role| &role.project_id)
            .or(args.project_id.as_ref())
        else {
            return Ok(None);
        };
        let Some(project) = store
            .project(project_id)
            .map_err(super::store_error)?
            .filter(|project| {
                project.removed_at.is_none() && project.origin != ProjectOrigin::Sandbox
            })
        else {
            return Ok(None);
        };
        if let Some(cwd) = cwd {
            let directory =
                LaunchDirectory::for_cwd(&store, project, cwd).map_err(super::store_error)?;
            drop(store);
            return Ok(directory.filter(|dir| dir.is_current(self.platform.paths.as_ref())));
        }
        let terminal_id = role.as_ref().and_then(|role| role.terminal_id.as_deref());
        let terminal = terminal_id
            .map(|id| store.terminal(id))
            .transpose()
            .map_err(super::store_error)?
            .flatten();
        if terminal_id.is_some()
            && !terminal.as_ref().is_some_and(|tab| {
                tab.closed_at.is_none() && tab.project_id.as_deref() == Some(project_id.as_str())
            })
        {
            return Ok(None);
        }
        let generation = terminal.as_ref().map(|tab| tab.generation);
        let worktree = terminal.and_then(|tab| tab.worktree_id);
        let (cwd, file) = if let Some(id) = &worktree {
            let Some(tree) = store
                .worktree(id)
                .map_err(super::store_error)?
                .filter(|tree| {
                    tree.project_id == *project_id && tree.state == worktrees::State::Ready
                })
            else {
                return Ok(None);
            };
            let (Some(path), Some(file)) = (tree.canonical_path, tree.file_id) else {
                return Ok(None);
            };
            (path, file)
        } else {
            (project.canonical_path, project.file_id)
        };
        drop(store);
        let directory = LaunchDirectory {
            cwd,
            file,
            project: project_id.clone(),
            worktree,
            generation,
        };
        Ok(directory
            .is_current(self.platform.paths.as_ref())
            .then_some(directory))
    }

    fn qwen_model_catalog(
        &self,
        args: &ResolveArgs,
        row: &AccountRecord,
        cwd: Option<&Path>,
        evidence: Option<(&LaunchDirectory, &mut CatalogueFiles)>,
    ) -> Result<(Option<String>, Catalogue)> {
        let unavailable = |why| (None, Catalogue::local(Err(why), false));
        if let Err(why) = self.catalogue_access(row) {
            return Ok(unavailable(why));
        }
        let Some(directory) = self.catalogue_launch_directory(args, cwd)? else {
            return Ok(unavailable(Why::Unsupported));
        };
        if evidence
            .as_ref()
            .is_some_and(|(expected, _)| *expected != &directory)
        {
            return Ok(unavailable(Why::Unsupported));
        }
        let Ok(mut env) = crate::pty::terminal_environment(self) else {
            return Ok(unavailable(Why::Unsupported));
        };
        env.set("ADE_PROJECT_ID", &directory.project);
        if let Some(id) = &directory.worktree {
            env.set("ADE_WORKTREE_ID", id);
        }
        let home = row.canonical.as_path();
        if row.account.home.location == HomeLocation::ClientDefault {
            env.remove(std::ffi::OsStr::new("QWEN_HOME"));
        } else {
            env.set("QWEN_HOME", home.as_os_str());
        }
        // Only the configured API-key and prepaid launch paths omit --auth-type.
        let result = qwen::configured_scoped(
            self.platform.paths.as_ref(),
            row.account.kind,
            home,
            directory.cwd.as_path(),
            &env,
            evidence.map(|(_, files)| files),
        );
        if self.catalogue_launch_directory(args, cwd)?.as_ref() != Some(&directory) {
            return Ok(unavailable(Why::Unsupported));
        }
        // The account-only refresh request cannot recover this launch directory.
        Ok(match result {
            Ok((default, snapshot)) => (default, Catalogue::local(Ok(snapshot), false)),
            Err(why) => unavailable(why),
        })
    }
}

fn signed_out(row: &AccountRecord) -> bool {
    matches!(
        row.account.sign_in.state,
        SignInState::SignedOut | SignInState::Expired
    )
}

/// The folder whose settings a start reads. A store that cannot tell leaves the account's own.
fn start_folder(store: &Store, start: &StartOn<'_>) -> Option<PathBuf> {
    if let Some(cwd) = start.cwd {
        return Some(cwd.to_owned());
    }
    let tab = start.terminal.and_then(|id| store.terminal(id).ok()?);
    let folder = tab.map(|tab| tab.cwd_canonical).or_else(|| {
        let project = store.project(start.project?).ok()??;
        Some(project.canonical_path)
    })?;
    Some(folder.as_path().to_owned())
}

/// The model that the account's own settings name.
pub(crate) fn default_model(row: &AccountRecord) -> Option<String> {
    let home = row.canonical.as_path();
    match row.account.client {
        AccountClient::ClaudeCode | AccountClient::Antigravity => {
            json(&home.join("settings.json"), false)?["model"]
                .as_str()
                .and_then(model_id)
        }
        AccountClient::Codex | AccountClient::QwenCode => None,
        AccountClient::OpenCode2 => {
            json(&home.join("config/opencode/opencode.json"), true)?["model"]
                .as_str()
                .and_then(model_id)
        }
    }
}

const CLAUDE_OFFLINE_PICK_MODELS: &str = include_str!("model_catalog/claude-subscription.txt");

fn claude_offline_pick_model(id: &str) -> bool {
    CLAUDE_OFFLINE_PICK_MODELS.lines().any(|model| model == id)
}

fn model(
    id: String,
    display_name: Option<String>,
    efforts: Option<Vec<String>>,
) -> AccountModelOption {
    AccountModelOption {
        id,
        display_name,
        efforts,
        output_micros_per_mtok: None,
        resolved_id: None,
    }
}

fn parse_rows(
    raw: &Value,
    parse: impl FnMut(&Value) -> std::result::Result<Option<AccountModelOption>, Why>,
) -> std::result::Result<Vec<AccountModelOption>, Why> {
    let entries = raw
        .as_array()
        .filter(|entries| entries.len() <= MAX_MODELS)
        .ok_or(Why::InvalidCatalog)?;
    entries
        .iter()
        .map(parse)
        .filter_map(|row| row.transpose())
        .collect()
}

fn label(raw: &Value) -> Option<String> {
    let label = raw.as_str()?.trim();
    (!label.is_empty() && label.chars().count() <= 200 && !label.chars().any(char::is_control))
        .then(|| label.into())
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use serde_json::json;

    use super::codex::codex_snapshot;

    use super::*;

    #[test]
    fn codex_uses_only_eligible_vendor_timestamps_and_visible_rows() {
        let raw: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/model_catalog/codex-models-cache.json"
        ))
        .unwrap();
        let fetched = DateTime::parse_from_rfc3339("2026-12-17T15:37:00Z")
            .unwrap()
            .timestamp_millis();
        let (snapshot, identity) =
            codex_snapshot(&raw, "0.178.0", AccountKind::ApiKey, fetched).unwrap();
        assert_eq!(identity, &raw["identity"]);
        assert_eq!(snapshot.fetched_at, Some(fetched));
        assert_eq!(
            snapshot
                .rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["gpt-6.2-sol", "a-second-visible-fixture"]
        );
        assert_eq!(
            snapshot.rows[0].efforts.as_deref(),
            Some(&["xhigh".to_owned(), "persistent".to_owned()][..])
        );
        let list = Catalogue::local(Ok(snapshot), false);
        assert_eq!(list.status(fetched + STALE_MS - 1), Status::Ready);
        assert_eq!(list.status(fetched + STALE_MS), Status::Stale);
        assert!(codex_snapshot(&raw, "0.178.1", AccountKind::ApiKey, fetched).is_err());

        let (future, _) =
            codex_snapshot(&raw, "0.178.0", AccountKind::ApiKey, fetched - 1).unwrap();
        assert_eq!(future.fetched_at, None);
        let mut ineligible = raw.clone();
        ineligible["fetched_at"] = json!(DateTime::<Utc>::MIN_UTC.to_rfc3339());
        assert!(codex_snapshot(&ineligible, "0.178.0", AccountKind::ApiKey, fetched).is_err());
        ineligible["fetched_at"] = raw["fetched_at"].clone();
        ineligible["identity"] = Value::Null;
        assert!(codex_snapshot(&ineligible, "0.178.0", AccountKind::ApiKey, fetched).is_err());
    }

    #[test]
    fn qwen_keeps_the_configured_route_order_and_rejects_partial_lists() {
        let mut raw: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/model_catalog/qwen-model-providers.json"
        ))
        .unwrap();
        let list = qwen::settings(&raw, &ade_platform::Environment::new(), None)
            .map(|(_, snapshot)| snapshot)
            .unwrap();
        assert_eq!(list.source, Source::Configured);
        assert_eq!(list.fetched_at, None);
        assert_eq!(
            list.rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["qwen3-coder-plus", "qwen3-coder-flash"]
        );
        raw["modelProviders"]["openai"][1] = json!({});
        assert!(matches!(
            qwen::settings(&raw, &ade_platform::Environment::new(), None)
                .map(|(_, snapshot)| snapshot),
            Err(Why::InvalidCatalog)
        ));
    }

    #[test]
    fn qwen_project_reads_share_the_verified_choices_and_require_a_launch_scope() {
        use crate::usage::fixture::{AccountSpec, Fixture};

        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.service.platform.paths.home()).unwrap();
        let mut account = AccountSpec::new("qwen-model-fixture", AccountClient::QwenCode, 0);
        account.kind = AccountKind::ApiKey;
        fixture.account(account);
        fixture.project("model-project", 0, false);
        let (home, project) = fixture.with(|store| {
            let home = get(store, "qwen-model-fixture").unwrap().canonical;
            let project = store
                .project("model-project")
                .unwrap()
                .unwrap()
                .canonical_path;
            (home, project)
        });
        let settings = json!({
            "security": {"auth": {"selectedType": "openai"}},
            "model": {"name": "fixture-new/second"},
            "modelProviders": {"openai": [
                {"id": "fixture-new/second", "name": "Second"},
                {"id": "fixture-new/first", "name": "First"}
            ]}
        });
        std::fs::write(home.as_path().join("settings.json"), settings.to_string()).unwrap();

        let mut args = ResolveArgs {
            client: AccountClient::QwenCode,
            account_id: Some("qwen-model-fixture".into()),
            role_id: None,
            project_id: Some("model-project".into()),
        };
        let negotiated = fixture.service.read_model_catalog(&args).unwrap();
        assert_eq!(
            negotiated.default_model.as_deref(),
            Some("fixture-new/second")
        );
        assert_eq!(
            negotiated
                .models
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["fixture-new/second", "fixture-new/first"]
        );
        assert_eq!(negotiated.models[0].display_name.as_deref(), Some("Second"));
        assert!(
            negotiated
                .models
                .iter()
                .all(|row| row.efforts.is_none() && row.output_micros_per_mtok.is_none())
        );
        assert!(negotiated.efforts.is_empty());
        let catalog = negotiated.catalog.unwrap();
        assert_eq!(catalog.source, Some(Source::Configured));
        assert_eq!(catalog.fetched_at, None);
        assert!(!catalog.refreshable);

        let legacy = fixture.service.account_model_options(&args).unwrap();
        assert_eq!(legacy.default_model, negotiated.default_model);
        let mut rows = negotiated.models;
        for row in &mut rows {
            row.display_name = None;
        }
        assert_eq!(legacy.models, rows);
        assert!(legacy.efforts.is_empty());
        assert!(legacy.catalog.is_none());
        assert!(legacy.refresh_throttled.is_none());

        let workspace = project.as_path().join(".qwen");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(workspace.join("settings.json"), "{}").unwrap();
        let conflict = fixture.service.read_model_catalog(&args).unwrap();
        assert_eq!(conflict.catalog.unwrap().error, Some(Why::Unsupported));
        assert!(conflict.default_model.is_none() && conflict.models.is_empty());
        args.project_id = None;
        let unscoped = fixture.service.read_model_catalog(&args).unwrap();
        let catalog = unscoped.catalog.unwrap();
        assert_eq!(catalog.error, Some(Why::Unsupported));
        assert!(!catalog.refreshable);
        assert!(unscoped.default_model.is_none() && unscoped.models.is_empty());
    }

    #[test]
    fn codex_pick_evidence_requires_the_exact_effort_and_current_source_and_plan() {
        use crate::{
            pick::Effort,
            usage::fixture::{AccountSpec, Fixture},
            wire::accounts::{AccountProjectEntry, AccountProjectSettings},
        };

        let fixture = Fixture::new();
        let service = &fixture.service;
        let mut account = AccountSpec::new("codex-pick", AccountClient::Codex, 0);
        account.sign_in.method = Some("chatgpt".into());
        fixture.account(account);
        fixture.project("codex-pick-project", 0, false);
        let home = fixture.with(|store| store.account("codex-pick").unwrap().unwrap().canonical);
        fs::write(
            home.as_path().join("config.toml"),
            "model_catalog_json = 'models.json'",
        )
        .unwrap();
        let file = home.as_path().join("models.json");
        let models = json!({"models": [{
            "slug": "fixture-offline/codex",
            "visibility": "list",
            "supported_reasoning_levels": [{"effort": "high"}]
        }]});
        fs::write(&file, models.to_string()).unwrap();
        let args = ExceptionArgs {
            project_id: "codex-pick-project".into(),
            start_op_id: uuid::Uuid::now_v7().to_string(),
            tuple: Tuple {
                client: AccountClient::Codex,
                model: "fixture-offline/codex".into(),
                effort: Some(Effort::High),
            },
            owner_words: "Use the fixture model".into(),
            said_at: timestamp(now()),
        };
        let prepare = |args: &ExceptionArgs| {
            let input = fixture
                .with(|store| service.pick_tuple_input(store, args))
                .unwrap();
            service.read_pick_tuple(input, &args.tuple).unwrap()
        };
        let current = |args: &ExceptionArgs, proof| {
            fixture
                .with(|store| service.pick_tuple_is_current(store, args, proof))
                .unwrap()
        };
        assert!(!current(&args, prepare(&args)));
        let handle = service.store_handle().unwrap();
        let set_allowed = |allowed| {
            handle
                .lock()
                .unwrap()
                .replace_project_accounts(&AccountProjectSettings {
                    project_id: args.project_id.clone(),
                    auto_move: false,
                    limit_share_percent: None,
                    allowed,
                })
                .unwrap()
        };
        let allowed = vec![AccountProjectEntry {
            account_id: "codex-pick".into(),
            client: Some(AccountClient::Codex),
            spend_cap: None,
        }];
        set_allowed(allowed.clone());
        assert!(current(&args, prepare(&args)));
        let mut wrong = args.clone();
        wrong.tuple.effort = Some(Effort::Low);
        assert!(!current(&wrong, prepare(&wrong)));
        assert!(!current(&wrong, prepare(&args)));

        let proof = prepare(&args);
        fs::write(&file, "{}").unwrap();
        assert!(!current(&args, proof));
        assert!(!current(&args, prepare(&args)));
        fs::write(&file, models.to_string()).unwrap();
        assert!(current(&args, prepare(&args)));
        let proof = prepare(&args);
        set_allowed(Vec::new());
        assert!(!current(&args, proof));
        set_allowed(allowed);

        fixture.project("other-root", 0, false);
        let proof = prepare(&args);
        fixture
            .with(|store| {
                store.connection().execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, location,
                origin, state, created_at, updated_at)
             SELECT 'other-launch', 'codex-pick-project', path, canonical_path, file_id,
                'sibling', 'ade', 'ready', 0, 0 FROM projects WHERE id = 'other-root'", [],
        )
            })
            .unwrap();
        assert!(!current(&args, proof));
        assert!(!current(&args, prepare(&args)));
        fixture
            .with(|store| {
                store
                    .connection()
                    .execute("DELETE FROM worktrees WHERE id = 'other-launch'", [])
            })
            .unwrap();

        let proof = prepare(&args);
        assert!(current(&args, prepare(&args)));
        fixture
            .with(|store| {
                store.connection().execute(
                    "UPDATE accounts SET removed_at = 1 WHERE id = 'codex-pick'",
                    [],
                )
            })
            .unwrap();
        assert!(!current(&args, proof));
    }

    #[test]
    fn errors_keep_the_verified_timestamp_except_after_credential_rejection() {
        let mut state = RefreshState::default();
        state.record(Ok(vec![model("model-fixture".into(), None, None)]));
        let fetched = state.snapshot.as_ref().unwrap().fetched_at;
        for (error, status) in [
            (Why::Offline, Status::Offline),
            (Why::Timeout, Status::Stale),
            (Why::InvalidCatalog, Status::Stale),
        ] {
            state.record(Err(error.into()));
            let list = Catalogue::api(&state, false);
            assert_eq!(list.status(now()), status);
            let data = list.snapshot.unwrap();
            assert_eq!(data.fetched_at, fetched);
            assert_eq!(data.rows[0].id, "model-fixture");
        }
        state.record(Err(Why::AccessDenied.into()));
        assert_eq!(
            Catalogue::api(&state, false).status(now()),
            Status::Unavailable
        );
        state.record(Ok(Vec::new()));
        assert_eq!(Catalogue::api(&state, false).status(now()), Status::Ready);
        assert!(state.snapshot.unwrap().rows.is_empty());
    }
}
