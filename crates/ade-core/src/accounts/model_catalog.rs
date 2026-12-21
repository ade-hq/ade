//! Account-scoped catalogue discovery and response-time rate annotations.

mod anthropic;
mod codex;
mod qwen;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use ade_platform::{CanonicalPath, FileId};
use serde_json::Value;

use super::{
    Result, get, internal, invalid,
    models::{json, model_id},
    select,
};
use crate::{
    ipc::Fault,
    store::{AccountRecord, Store},
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountModelOption, HomeLocation, ModelCatalog,
            ModelCatalogError as Why, ModelCatalogSource as Source, ModelCatalogStatus as Status,
            ModelOptionsRefreshArgs, ModelOptionsResult, ModelRefreshMode, ResolveArgs,
            SignInState,
        },
        common::{ErrorCode, Principal},
        projects::ProjectOrigin,
        worktrees,
    },
};

const MAX_MODELS: usize = 512;
const STALE_MS: i64 = 300_000;
const MIN_ATTEMPT: Duration = Duration::from_secs(30);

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
struct LaunchDirectory {
    cwd: CanonicalPath,
    file: FileId,
    project: String,
    worktree: Option<String>,
    generation: Option<u64>,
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
        }
    }

    fn status(&self, at: i64) -> Status {
        match &self.snapshot {
            None => Status::Unavailable,
            Some(_) if self.error == Some(Why::Offline) => Status::Offline,
            Some(_) if self.error.is_some() => Status::Stale,
            Some(snapshot) => match snapshot.source {
                Source::Configured | Source::AdeBuiltin => Status::Ready,
                _ if snapshot
                    .fetched_at
                    .is_some_and(|fetched| at < fetched + STALE_MS) =>
                {
                    Status::Ready
                }
                _ => Status::Stale,
            },
        }
    }
}

impl Service {
    /// The offline adapter evidence permitted for a recorded pick exception.
    pub(crate) fn supports_pick_tuple(
        &self,
        store: &crate::store::Store,
        tuple: &crate::pick::Tuple,
    ) -> std::result::Result<bool, crate::store::StoreError> {
        let client = tuple.client;
        let adapter = client.definition();
        let effort = tuple.effective();
        if !adapter.launch_available
            || effort
                .is_some_and(|level| !adapter.capabilities.effort_options.contains(&level.name()))
        {
            return Ok(false);
        }
        if client == AccountClient::Antigravity && tuple.effort.is_some() {
            return Ok(false);
        }
        let release = crate::pick::ActivePolicy::release();
        let known_to_release = release.kinds.values().flatten().any(|row| {
            row.client == client
                && row.model == tuple.model
                && (effort.is_some() || row.effort.is_none())
        });
        if known_to_release {
            return Ok(true);
        }
        if client == AccountClient::ClaudeCode
            && effort.is_some()
            && builtin_claude()
                .rows
                .iter()
                .any(|row| row.id == tuple.model)
        {
            return Ok(true);
        }
        // This caller holds the store. The account catalogue adapters need a
        // separate read phase to qualify the executable or effective launch context.
        if matches!(client, AccountClient::Codex | AccountClient::QwenCode) {
            return Ok(false);
        }
        for row in store
            .accounts()?
            .into_iter()
            .filter(|row| row.account.client == client)
        {
            let (_, catalogue) = self.model_catalog_local(&row, Some(store));
            if catalogue.snapshot.is_some_and(|snapshot| {
                snapshot.rows.iter().any(|model| {
                    model.id == tuple.model
                        && match &model.efforts {
                            Some(efforts) => effort.is_some_and(|level| {
                                efforts.iter().any(|entry| entry == level.name())
                            }),
                            None => true,
                        }
                })
            }) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn read_model_catalog(&self, args: &ResolveArgs) -> Result<ModelOptionsResult> {
        self.read_model_catalog_inner(args, true)
    }

    /// Reread local sources without starting or waiting for a Codex version probe.
    pub(crate) fn read_model_catalog_passive(
        &self,
        args: &ResolveArgs,
    ) -> Result<ModelOptionsResult> {
        self.read_model_catalog_inner(args, false)
    }

    fn read_model_catalog_inner(
        &self,
        args: &ResolveArgs,
        probe: bool,
    ) -> Result<ModelOptionsResult> {
        let Some(row) = self.model_catalog_account(args)? else {
            return Ok(self.model_catalog_result(args.client, None, None, Catalogue::default()));
        };
        let (mut default, mut catalogue) = match args.client {
            AccountClient::Codex => codex::read(self, args, &row, probe)?,
            AccountClient::QwenCode => self.qwen_model_catalog(args, &row)?,
            _ => self.model_catalog_local(&row, None),
        };
        if !self.catalogue_still_selected(args, &row)? {
            default = None;
            catalogue = Catalogue::local(Err(Why::AuthRequired), false);
        }
        Ok(self.model_catalog_result(args.client, Some(&row), default, catalogue))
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
        let row = self
            .model_catalog_account(&selection)?
            .ok_or_else(internal)?;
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

        let default = self
            .catalogue_still_selected(&selection, &row)?
            .then(|| default_model(&row))
            .flatten();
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
            return Err(Why::AuthRequired);
        }
        Ok(())
    }

    fn model_catalog_local(
        &self,
        row: &AccountRecord,
        store: Option<&Store>,
    ) -> (Option<String>, Catalogue) {
        if let Err(reason) = self.catalogue_access(row) {
            return (None, Catalogue::local(Err(reason), false));
        }
        let default = default_model(row);
        if let Err(reason) = self.catalogue_access(row) {
            return (None, Catalogue::local(Err(reason), false));
        }
        let catalogue = match (row.account.client, row.account.kind) {
            (AccountClient::ClaudeCode, AccountKind::Subscription) => {
                Catalogue::local(Ok(builtin_claude()), false)
            }
            (AccountClient::ClaudeCode, AccountKind::ApiKey) => {
                match anthropic::account_key(self, row) {
                    Ok(key) => {
                        let scope = if let Some(store) = store {
                            self.current_api_scope(store, row, &key)
                        } else {
                            self.store_handle().and_then(|store| {
                                self.current_api_scope(
                                    &store.lock().expect("store poisoned"),
                                    row,
                                    &key,
                                )
                            })
                        };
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
            _ => Catalogue::local(Err(Why::Unsupported), false),
        };
        if let Err(reason) = self.catalogue_access(row) {
            return (None, Catalogue::local(Err(reason), false));
        }
        (default, catalogue)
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
        let source = catalogue.snapshot.as_ref().map(|s| s.source);
        let fetched_at = catalogue.snapshot.as_ref().and_then(|s| s.fetched_at);
        let mut models = catalogue.snapshot.map_or_else(Vec::new, |s| s.rows);
        let mut seen = HashSet::new();
        models.retain(|model| seen.insert(model.id.clone()));
        for model in &mut models {
            model.output_micros_per_mtok = self
                .usage
                .rates
                .lookup(client, &model.id, at)
                .map(|rate| rate.micros_per_mtok.output);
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
                stale_at: fetched_at.map(|at| timestamp(at + STALE_MS)),
                published_on: (source == Some(Source::AdeBuiltin)).then(|| CLAUDE_PUBLISHED.into()),
                refreshable: catalogue.refreshable,
                status,
                error: catalogue.error,
            }),
            refresh_throttled: catalogue.throttled.then_some(true),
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

    fn catalogue_launch_directory(&self, args: &ResolveArgs) -> Result<Option<LaunchDirectory>> {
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
        let paths = self.platform.paths.as_ref();
        let path = cwd.as_path();
        if !path.is_dir()
            || paths.canonicalize(path).as_ref().ok() != Some(&cwd)
            || paths.file_id(path).as_ref().ok() != Some(&file)
        {
            return Ok(None);
        }
        Ok(Some(LaunchDirectory {
            cwd,
            file,
            project: project_id.clone(),
            worktree,
            generation,
        }))
    }

    fn qwen_model_catalog(
        &self,
        args: &ResolveArgs,
        row: &AccountRecord,
    ) -> Result<(Option<String>, Catalogue)> {
        let unavailable = |why| (None, Catalogue::local(Err(why), false));
        if let Err(why) = self.catalogue_access(row) {
            return Ok(unavailable(why));
        }
        let Some(directory) = self.catalogue_launch_directory(args)? else {
            return Ok(unavailable(Why::Unsupported));
        };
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
        let result = qwen::configured(
            row.account.kind,
            home,
            self.platform.paths.home(),
            directory.cwd.as_path(),
            &env,
            None,
        );
        if self.catalogue_launch_directory(args)?.as_ref() != Some(&directory) {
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

fn default_model(row: &AccountRecord) -> Option<String> {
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

const CLAUDE_PUBLISHED: &str = "2026-12-17";

fn builtin_claude() -> Snapshot {
    // The packaged suggestions preserve the previous picker order as of publication.
    let rows = include_str!("model_catalog/claude-subscription.txt")
        .lines()
        .map(|id| model(id.into(), None, None))
        .collect();
    Snapshot {
        rows,
        source: Source::AdeBuiltin,
        fetched_at: None,
    }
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
