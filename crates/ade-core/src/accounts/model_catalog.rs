//! Account-scoped catalogue discovery and response-time rate annotations.

mod anthropic;

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use ade_platform::FileId;
use chrono::{DateTime, Datelike, Utc};
use serde_json::Value;

use super::{
    Result, get, internal, invalid,
    models::{json, model_id, read, valid_effort},
    select,
};
use crate::{
    ipc::Fault,
    store::AccountRecord,
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountModelOption, ModelCatalog, ModelCatalogError as Why,
            ModelCatalogSource as Source, ModelCatalogStatus as Status, ModelOptionsRefreshArgs,
            ModelOptionsResult, ModelRefreshMode, ResolveArgs, SignInState,
        },
        common::{ErrorCode, Principal},
    },
};

const MAX_MODELS: usize = 512;
const STALE_MS: i64 = 300_000;
const MIN_ATTEMPT: Duration = Duration::from_secs(30);
pub(super) const CODEX_VERSION_BUDGET: Duration = Duration::from_secs(10);

#[derive(Clone)]
struct Snapshot {
    rows: Vec<AccountModelOption>,
    source: Source,
    fetched_at: Option<i64>,
}

#[derive(Clone, PartialEq, Eq)]
struct AccountBinding {
    home: FileId,
    kind: AccountKind,
    sign_in: SignInState,
    identity: Option<String>,
    method: Option<String>,
}

impl From<&AccountRecord> for AccountBinding {
    fn from(row: &AccountRecord) -> Self {
        Self {
            home: row.file_id.clone(),
            kind: row.account.kind,
            sign_in: row.account.sign_in.state,
            identity: row.account.sign_in.identity.clone(),
            method: row.account.sign_in.method.clone(),
        }
    }
}

#[derive(Default)]
pub(super) struct Catalogs {
    api: Mutex<HashMap<String, Arc<Refresh>>>,
    codex: Mutex<HashMap<String, (AccountBinding, Value)>>,
}

impl Catalogs {
    pub(super) fn remove(&self, id: &str) {
        self.unbind_api(id);
        self.codex
            .lock()
            .expect("Codex catalogue poisoned")
            .remove(id);
    }

    pub(super) fn unbind_api(&self, id: &str) {
        self.api.lock().expect("API catalogues poisoned").remove(id);
    }

    fn api_scope(&self, row: &AccountRecord, key: &anthropic::Key) -> Arc<Refresh> {
        let mut map = self.api.lock().expect("API catalogues poisoned");
        let account = AccountBinding::from(row);
        let fingerprint = key.fingerprint();
        if let Some(scope) = map.get(&row.account.id)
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
        map.insert(row.account.id.clone(), scope.clone());
        scope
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
        for row in store
            .accounts()?
            .into_iter()
            .filter(|row| row.account.client == client)
        {
            let (_, catalogue) = self.model_catalog_local(&row);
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
        let Some(row) = self.model_catalog_account(args)? else {
            return Ok(self.model_catalog_result(args.client, None, None, Catalogue::default()));
        };
        let (default, catalogue) = self.model_catalog_local(&row);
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
            || signed_out(&row)
        {
            return self.read_model_catalog(&selection);
        }
        let key = match anthropic::account_key(self, &row) {
            Ok(key) => key,
            Err(_) => return self.read_model_catalog(&selection),
        };
        let scope = self.accounts.model_catalogs.api_scope(&row, &key);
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

                let result = anthropic::fetch(self, key);
                let mut state = scope.state.lock().expect("API catalogue poisoned");
                // The result stays under the binding that started the request.
                state.record(result);
                state.running = false;
                scope.complete.notify_all();
                Catalogue::api(&state, false)
            }
        };

        let current = self
            .model_catalog_account(&selection)?
            .ok_or_else(internal)?;
        if AccountBinding::from(&current) != scope.account
            || !anthropic::account_key(self, &current).is_ok_and(|key| {
                Arc::ptr_eq(
                    &scope,
                    &self.accounts.model_catalogs.api_scope(&current, &key),
                )
            })
        {
            let result = self.read_model_catalog(&selection)?;
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            return Ok(result);
        }
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        let default = default_model(&current);
        Ok(self.model_catalog_result(args.client, Some(&current), default, catalogue))
    }

    fn model_catalog_account(&self, args: &ResolveArgs) -> Result<Option<AccountRecord>> {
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

    fn model_catalog_local(&self, row: &AccountRecord) -> (Option<String>, Catalogue) {
        let default = default_model(row);
        let matching_home = self
            .platform
            .paths
            .file_id(row.canonical.as_path())
            .is_ok_and(|id| id == row.file_id);
        let catalogue = if signed_out(row) || !matching_home {
            self.accounts.model_catalogs.unbind_api(&row.account.id);
            Catalogue::local(Err(Why::AuthRequired), false)
        } else {
            match (row.account.client, row.account.kind) {
                (AccountClient::ClaudeCode, AccountKind::Subscription) => {
                    Catalogue::local(Ok(builtin_claude()), false)
                }
                (AccountClient::ClaudeCode, AccountKind::ApiKey) => {
                    match anthropic::account_key(self, row) {
                        Ok(key) => {
                            let scope = self.accounts.model_catalogs.api_scope(row, &key);
                            Catalogue::api(
                                &scope.state.lock().expect("API catalogue poisoned"),
                                false,
                            )
                        }
                        Err(error) => {
                            self.accounts.model_catalogs.unbind_api(&row.account.id);
                            Catalogue::local(Err(error), false)
                        }
                    }
                }
                (AccountClient::Codex, _) => self.codex_catalogue(row),
                (AccountClient::QwenCode, AccountKind::ApiKey | AccountKind::Prepaid) => {
                    Catalogue::local(qwen_configured(self, row), true)
                }
                _ => Catalogue::local(Err(Why::Unsupported), false),
            }
        };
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
            efforts: client
                .definition()
                .capabilities
                .effort_options
                .iter()
                .map(|level| (*level).into())
                .collect(),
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
            codex_hooks_question: row
                .is_some_and(|row| self.codex_will_ask(row))
                .then_some(true),
        }
    }

    fn codex_catalogue(&self, row: &AccountRecord) -> Catalogue {
        let home = row.canonical.as_path();
        let config = match codex_config(home) {
            Ok(config) => config,
            Err(error) => return Catalogue::local(Err(error), false),
        };
        if let Some(path) = config.get("model_catalog_json") {
            let result = path.as_str().ok_or(Why::InvalidCatalog).and_then(|path| {
                // model_catalog_json names a separate local file. Do not follow it into auth storage.
                let path = home.join(path);
                let path = std::fs::canonicalize(path).map_err(|_| Why::SourceFailed)?;
                if [
                    "auth.json",
                    "credentials.json",
                    ".credentials.json",
                    "subscription_credentials.json",
                    "oauth_creds.json",
                ]
                .iter()
                .any(|name| {
                    path.file_name()
                        .is_some_and(|file| file.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
                }) {
                    return Err(Why::Unsupported);
                }
                let raw = json(&path, false).ok_or(Why::InvalidCatalog)?;
                Ok(Snapshot {
                    rows: codex_rows(&raw, row.account.kind)?,
                    source: Source::Configured,
                    fetched_at: None,
                })
            });
            return Catalogue::local(result, true);
        }
        Catalogue::local(self.codex_cache(row, &config), false)
    }

    fn codex_cache(
        &self,
        row: &AccountRecord,
        config: &toml::Table,
    ) -> std::result::Result<Snapshot, Why> {
        let mut env = self
            .platform
            .shells
            .base_environment(false)
            .map_err(|_| Why::Unsupported)?
            .env;
        if row.account.kind == AccountKind::Subscription {
            super::billing_route::subscription_environment(AccountClient::Codex, &mut env);
        }
        if [
            "OPENAI_BASE_URL",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "CODEX_PROFILE",
            "CODEX_CONFIG",
        ]
        .iter()
        .any(|name| env.get(std::ffi::OsStr::new(name)).is_some())
            || ["profile", "openai_base_url", "chatgpt_base_url"]
                .iter()
                .any(|name| config.contains_key(*name))
            || config
                .get("model_provider")
                .is_some_and(|provider| provider.as_str() != Some("openai"))
            || config
                .get("model_providers")
                .and_then(|providers| providers.get("openai"))
                .is_some()
        {
            return Err(Why::Unsupported);
        }
        if !matches!(
            row.account.sign_in.state,
            SignInState::SignedIn | SignInState::Configured
        ) {
            return Err(Why::AuthRequired);
        }
        let path = row.canonical.as_path().join("models_cache.json");
        if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            return Err(Why::SourceFailed);
        }
        let raw = json(&path, false).ok_or(Why::InvalidCatalog)?;
        if raw["client_version"].as_str().is_none() || raw["identity"].is_null() {
            return Err(Why::Unsupported);
        }
        let version =
            super::versions::verified(self, AccountClient::Codex, &env, CODEX_VERSION_BUDGET)
                .ok_or(Why::Unsupported)?;
        let (snapshot, identity) = codex_snapshot(&raw, &version, row.account.kind, now())?;
        let binding = AccountBinding::from(row);
        let store = self.store_handle().ok_or(Why::SourceFailed)?;
        let store = store.lock().expect("store poisoned");
        if !get(&store, &row.account.id)
            .is_ok_and(|current| AccountBinding::from(&current) == binding)
        {
            return Err(Why::AuthRequired);
        }
        let mut accepted = self
            .accounts
            .model_catalogs
            .codex
            .lock()
            .expect("Codex catalogue poisoned");
        if accepted
            .get(&row.account.id)
            .is_some_and(|(previous, opaque)| previous != &binding && opaque == identity)
        {
            return Err(Why::AuthRequired);
        }
        accepted.insert(row.account.id.clone(), (binding, identity.clone()));
        Ok(snapshot)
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
        AccountClient::Codex => codex_config(home)
            .ok()?
            .get("model")?
            .as_str()
            .and_then(model_id),
        AccountClient::ClaudeCode | AccountClient::Antigravity => {
            json(&home.join("settings.json"), false)?["model"]
                .as_str()
                .and_then(model_id)
        }
        AccountClient::QwenCode => json(&home.join("settings.json"), true)?["model"]["name"]
            .as_str()
            .and_then(model_id),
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

fn codex_config(home: &Path) -> std::result::Result<toml::Table, Why> {
    let path = home.join("config.toml");
    if matches!(path.try_exists(), Ok(false)) {
        return Ok(toml::Table::new());
    }
    read(&path)
        .and_then(|text| toml::from_str(&text).ok())
        .ok_or(Why::InvalidCatalog)
}

fn codex_rows(raw: &Value, kind: AccountKind) -> std::result::Result<Vec<AccountModelOption>, Why> {
    parse_rows(&raw["models"], |entry| {
        match entry["visibility"].as_str() {
            Some("list") => {}
            Some("hide" | "hidden") => return Ok(None),
            _ => return Err(Why::InvalidCatalog),
        }
        if kind == AccountKind::ApiKey
            && !entry["supported_in_api"]
                .as_bool()
                .ok_or(Why::InvalidCatalog)?
        {
            return Ok(None);
        }
        let id = entry["slug"]
            .as_str()
            .and_then(model_id)
            .ok_or(Why::InvalidCatalog)?;
        let efforts = entry
            .get("supported_reasoning_levels")
            .filter(|value| !value.is_null())
            .map(|levels| {
                levels
                    .as_array()
                    .ok_or(Why::InvalidCatalog)?
                    .iter()
                    .map(|level| {
                        level["effort"]
                            .as_str()
                            .filter(|value| valid_effort(value))
                            .map(str::to_owned)
                            .ok_or(Why::InvalidCatalog)
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()
            })
            .transpose()?;
        Ok(Some(model(id, label(&entry["display_name"]), efforts)))
    })
}

fn codex_snapshot<'a>(
    raw: &'a Value,
    version: &str,
    kind: AccountKind,
    at: i64,
) -> std::result::Result<(Snapshot, &'a Value), Why> {
    if raw["client_version"].as_str() != Some(version) || raw["identity"].is_null() {
        return Err(Why::Unsupported);
    }
    let recorded = raw["fetched_at"].as_str();
    // Chrono's RFC3339 parser rejects the extended year its minimum date serializes with.
    if recorded.is_some_and(|time| {
        time.strip_prefix("-262143-01-01T00:00:00")
            .is_some_and(|suffix| matches!(suffix, "Z" | "+00:00"))
    }) {
        return Err(Why::Unsupported);
    }
    let fetched_at = recorded
        .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
        .map(|time| time.with_timezone(&Utc))
        .filter(|time| time.year() >= 1)
        .map(|time| time.timestamp_millis())
        .filter(|time| *time <= at);
    Ok((
        Snapshot {
            rows: codex_rows(raw, kind)?,
            source: Source::VendorCache,
            fetched_at,
        },
        &raw["identity"],
    ))
}

fn qwen_configured(service: &Service, row: &AccountRecord) -> std::result::Result<Snapshot, Why> {
    let home = row.canonical.as_path();
    let env = service
        .platform
        .shells
        .base_environment(false)
        .map_err(|_| Why::Unsupported)?;
    let paths = crate::agents::qwen::billing_settings(&env.env, home, home);
    // A managed override or defaults layer can change both the auth selection and provider registry.
    if paths
        .iter()
        .enumerate()
        .any(|(index, path)| index != 2 && !matches!(path.try_exists(), Ok(false)))
    {
        return Err(Why::Unsupported);
    }
    let raw = json(&paths[2], true).ok_or(Why::Unsupported)?;
    qwen_settings(&raw)
}

fn qwen_settings(raw: &Value) -> std::result::Result<Snapshot, Why> {
    let provider = raw["security"]["auth"]["selectedType"]
        .as_str()
        .ok_or(Why::Unsupported)?;
    if matches!(provider, "qwen-subscription" | "qwen-oauth") {
        return Err(Why::Unsupported);
    }
    let entries = raw["modelProviders"]
        .get(provider)
        .ok_or(Why::Unsupported)?;
    let rows = parse_rows(entries, |entry| {
        let id = entry["id"]
            .as_str()
            .and_then(model_id)
            .ok_or(Why::InvalidCatalog)?;
        Ok(Some(model(id, label(&entry["name"]), None)))
    })?;
    Ok(Snapshot {
        rows,
        source: Source::Configured,
        fetched_at: None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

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
        let list = qwen_settings(&raw).unwrap();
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
        assert!(matches!(qwen_settings(&raw), Err(Why::InvalidCatalog)));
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
