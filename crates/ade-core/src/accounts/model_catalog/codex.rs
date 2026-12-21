//! Local Codex catalogue sources for a verified account binding.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{ErrorKind, Read},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use ade_platform::{
    Environment, FileId, Paths, has_single_file_link, is_link, open_regular_canonical,
    same_file_revision, system_config_paths,
};
use chrono::{DateTime, Datelike, Utc};
use serde_json::Value;

use super::{
    AccountBinding, AccountClient, AccountKind, AccountRecord, Catalogue, CatalogueFiles,
    HomeLocation, LaunchDirectory, ResolveArgs, Result, Service, SignInState, Snapshot, Source,
    Why, label, model, model_id, now, parse_rows, watch_absence, watch_file,
};
use crate::accounts::{billing_route, detection, models::valid_effort, versions};

const CLIENT: AccountClient = AccountClient::Codex;
const CACHE_FILE: &str = "models_cache.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const VERSION_BUDGET: Duration = Duration::from_secs(10);

type Local<T> = std::result::Result<T, Why>;

#[derive(Default)]
pub(super) struct State(HashMap<String, Entry>);

#[derive(Default)]
struct Entry {
    generation: Arc<AtomicBool>,
    scope: Option<Scope>,
    published: Option<Cached>,
    configured: Option<Snapshot>,
    default: Option<String>,
    after: Option<i64>,
    ambiguous_identity: bool,
}

impl State {
    /// Fence an account mutation even when its final binding equals an earlier one.
    pub(super) fn invalidate(&mut self, id: &str) {
        self.0.entry(id.to_owned()).or_default().invalidate(now());
    }

    pub(super) fn invalidate_observed(&mut self, id: &str) {
        if let Some(entry) = self.0.get_mut(id) {
            entry.invalidate(now());
        }
    }

    pub(super) fn invalidate_binding(&mut self, row: &AccountRecord) {
        if let Some(entry) = self.0.get_mut(&row.account.id)
            && entry.scope.as_ref().is_none_or(|scope| {
                scope.binding.path == row.canonical && scope.binding.home == row.file_id
            })
        {
            entry.discard(now());
        }
    }

    fn begin(&mut self, id: &str) -> Arc<AtomicBool> {
        self.0.entry(id.to_owned()).or_default().generation.clone()
    }

    fn current(&self, id: &str, generation: &Arc<AtomicBool>) -> bool {
        self.0
            .get(id)
            .is_some_and(|entry| Arc::ptr_eq(generation, &entry.generation))
    }

    fn finish(
        &mut self,
        id: &str,
        generation: &Arc<AtomicBool>,
        input: Local<LocalRead>,
    ) -> Local<Publication> {
        let entry = self.0.get_mut(id).ok_or(Why::AuthRequired)?;
        if !Arc::ptr_eq(generation, &entry.generation) {
            return Err(Why::AuthRequired);
        }
        let reading = match input {
            Ok(reading) => reading,
            Err(why) => {
                if entry.scope.is_some() {
                    entry.discard(now());
                }
                return Err(why);
            }
        };
        if entry
            .scope
            .as_ref()
            .is_some_and(|scope| scope != &reading.scope)
        {
            entry.discard(now());
        }
        if entry.scope.as_ref() != Some(&reading.scope) {
            entry.scope = Some(reading.scope);
            entry.advance();
        }

        let catalogue = match reading.source {
            Reading::Configured(result) => {
                if entry.configured.as_ref() != result.as_ref().ok() {
                    entry.configured = result.as_ref().ok().cloned();
                    entry.advance();
                }
                Catalogue::local(result, true)
            }
            Reading::Vendor(result) => entry.vendor(result, now()),
        };
        let default = reading.default.filter(|id| {
            catalogue
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.rows.iter().any(|row| row.id == *id))
        });
        if entry.default != default {
            entry.default.clone_from(&default);
            entry.advance();
        }
        Ok(Publication {
            default,
            catalogue,
            generation: entry.generation.clone(),
        })
    }
}

impl Entry {
    fn advance(&mut self) {
        self.generation.store(true, Ordering::Release);
        self.generation = Arc::default();
    }

    fn invalidate(&mut self, at: i64) {
        self.discard(at);
        self.ambiguous_identity = false;
    }

    fn discard(&mut self, at: i64) {
        self.after = [
            Some(at),
            self.after,
            self.published.as_ref().and_then(|c| c.snapshot.fetched_at),
        ]
        .into_iter()
        .flatten()
        .max();
        self.advance();
        self.scope = None;
        self.published = None;
        self.configured = None;
        self.default = None;
    }

    fn vendor(&mut self, result: CacheRead, at: i64) -> Catalogue {
        if self.ambiguous_identity {
            return Catalogue::local(Err(Why::AuthRequired), false);
        }
        let identity = match &result {
            CacheRead::Complete(candidate) => Some(candidate.identity.as_str()),
            CacheRead::Rejected(_, identity) => identity.as_deref(),
            CacheRead::Incomplete => None,
        };
        if let Some((identity, previous)) = identity.zip(self.published.as_ref())
            && identity != previous.identity
        {
            self.discard(at);
            self.ambiguous_identity = true;
            return Catalogue::local(Err(Why::AuthRequired), false);
        }
        match result {
            CacheRead::Complete(candidate) => {
                if self.after.is_some_and(|after| {
                    candidate
                        .snapshot
                        .fetched_at
                        .is_none_or(|fetched| fetched <= after)
                }) {
                    return Catalogue::local(Err(Why::AuthRequired), false);
                }
                let result = Catalogue::local(Ok(candidate.snapshot.clone()), false);
                if self.published.as_ref().is_none_or(|previous| {
                    previous.snapshot.rows != candidate.snapshot.rows
                        || previous.snapshot.fetched_at != candidate.snapshot.fetched_at
                }) {
                    self.published = Some(candidate);
                    self.advance();
                }
                result
            }
            CacheRead::Incomplete => Catalogue {
                snapshot: self.published.as_ref().map(|entry| entry.snapshot.clone()),
                error: Some(Why::InvalidCatalog),
                ..Catalogue::default()
            },
            CacheRead::Rejected(why, _) => {
                if self.published.is_some() && matches!(why, Why::AccessDenied | Why::Unsupported) {
                    self.discard(at);
                }
                Catalogue::local(Err(why), false)
            }
        }
    }
}

#[derive(PartialEq, Eq)]
struct Scope {
    binding: AccountBinding,
    auth_store: Option<AuthStore>,
    source: SelectedSource,
}

#[derive(PartialEq, Eq)]
enum SelectedSource {
    Configured(PathBuf),
    Vendor(Binary, String),
}

struct Publication {
    default: Option<String>,
    catalogue: Catalogue,
    generation: Arc<AtomicBool>,
}

struct LocalRead {
    default: Option<String>,
    scope: Scope,
    source: Reading,
}

enum Reading {
    Configured(Local<Snapshot>),
    Vendor(CacheRead),
}

struct Cached {
    identity: String,
    snapshot: Snapshot,
}

enum CacheRead {
    Complete(Cached),
    Incomplete,
    Rejected(Why, Option<String>),
}

#[derive(PartialEq, Eq)]
struct Binary {
    path: PathBuf,
    file: FileId,
    len: u64,
    modified: Option<SystemTime>,
}

impl Binary {
    fn resolve(service: &Service, env: &Environment) -> Local<Self> {
        let path = detection::program(&service.platform, CLIENT, env).ok_or(Why::Unsupported)?;
        if service
            .preferred_codex_launcher()
            .is_some_and(|preferred| preferred != path)
        {
            return Err(Why::Unsupported);
        }
        let meta = fs::metadata(&path).map_err(|_| Why::Unsupported)?;
        Ok(Self {
            file: service
                .platform
                .paths
                .file_id(&path)
                .map_err(|_| Why::Unsupported)?,
            path,
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

/// Read the selected local source, then check the account and launch scope again
/// before returning a result. The store and catalogue locks are acquired separately.
pub(super) fn read(
    service: &Service,
    args: &ResolveArgs,
    row: &AccountRecord,
    probe: bool,
    mut evidence: Option<(&LaunchDirectory, &mut CatalogueFiles)>,
) -> Result<(Option<String>, Catalogue)> {
    let unavailable = |why| (None, Catalogue::local(Err(why), false));
    if let Err(why) = service.catalogue_access(row) {
        return Ok(unavailable(why));
    }
    let directory = service.catalogue_launch_directory(args)?;
    if (directory.is_none() && (args.project_id.is_some() || args.role_id.is_some()))
        || evidence
            .as_ref()
            .is_some_and(|(expected, _)| directory.as_ref() != Some(*expected))
    {
        return Ok(unavailable(Why::Unsupported));
    }
    let cwd = directory.as_ref().map(|directory| directory.cwd.as_path());
    let scopes = &service.accounts.model_catalogs.scopes;
    let id = &row.account.id;
    let generation = scopes
        .lock()
        .expect("catalogue scopes poisoned")
        .codex
        .begin(id);
    let input = read_sources(
        service,
        row,
        cwd,
        probe,
        evidence.as_mut().map(|(_, files)| &mut **files),
    );
    if !service.catalogue_still_selected(args, row)? {
        return Ok(unavailable(Why::AuthRequired));
    }
    if service.catalogue_launch_directory(args)? != directory {
        return Ok(unavailable(Why::Unsupported));
    }
    let publication = match scopes
        .lock()
        .expect("catalogue scopes poisoned")
        .codex
        .finish(id, &generation, input)
    {
        Ok(publication) => publication,
        Err(why) => return Ok(unavailable(why)),
    };
    if !service.catalogue_still_selected(args, row)?
        || service.catalogue_launch_directory(args)? != directory
        || !scopes
            .lock()
            .expect("catalogue scopes poisoned")
            .codex
            .current(id, &publication.generation)
    {
        return Ok(unavailable(Why::AuthRequired));
    }
    if let Some((_, files)) = evidence {
        files.codex = Some(publication.generation);
    }
    let mut catalogue = publication.catalogue;
    catalogue.refreshable &= directory.is_none();
    Ok((publication.default, catalogue))
}

fn read_sources(
    service: &Service,
    row: &AccountRecord,
    cwd: Option<&Path>,
    probe: bool,
    mut evidence: Option<&mut CatalogueFiles>,
) -> Local<LocalRead> {
    service.catalogue_access(row)?;
    let paths = service.platform.paths.as_ref();
    let home = row.canonical.as_path();
    if row.account.home.location == HomeLocation::ClientDefault
        && let Some(files) = &mut evidence
    {
        files.watch_directory(paths, &paths.home().join(".codex"))?;
    }
    let env = environment(service, row)?;
    let config = configuration(paths, home, cwd, &env, evidence.as_deref_mut())?;
    service.catalogue_access(row)?;

    let (source, selected) = if let Some(path) = &config.path {
        watch_file(evidence.as_deref_mut(), paths, path, true)?;
        let result = configured(paths, path, row.account.kind).and_then(|snapshot| {
            (configured(paths, path, row.account.kind)? == snapshot)
                .then_some(snapshot)
                .ok_or(Why::InvalidCatalog)
        });
        (
            Reading::Configured(result),
            SelectedSource::Configured(path.clone()),
        )
    } else {
        if !matches!(
            (
                row.account.kind,
                row.account.sign_in.state,
                row.account.sign_in.method.as_deref()
            ),
            (
                AccountKind::Subscription,
                SignInState::SignedIn,
                Some("chatgpt")
            ) | (
                AccountKind::ApiKey,
                SignInState::SignedIn | SignInState::Configured,
                Some("apiKey")
            )
        ) {
            return Err(Why::AuthRequired);
        }
        let path = home.join(CACHE_FILE);
        watch_file(evidence.as_deref_mut(), paths, &path, true)?;
        if evidence.is_some() {
            watch_file(
                evidence.as_deref_mut(),
                paths,
                &paths.dirs().state.join("ui-settings.json"),
                false,
            )?;
        }
        let binary = Binary::resolve(service, &env)?;
        watch_file(evidence, paths, &binary.path, true)?;
        let observed = || {
            service
                .accounts
                .versions
                .observed(paths, CLIENT, &binary.path)
        };
        let version = match observed() {
            Some(version) => version,
            None if probe => {
                // A broken or absent cache gives no reason to launch a version probe.
                let candidate = cache_document(paths, &path)?;
                cache_identity(&candidate)?;
                if candidate["client_version"].as_str().is_none() {
                    return Err(Why::Unsupported);
                }
                service.catalogue_access(row)?;
                versions::verified(service, CLIENT, &env, VERSION_BUDGET).ok_or(Why::Unsupported)?
            }
            None => return Err(Why::Unsupported),
        };
        service.catalogue_access(row)?;
        let result = cache_read(
            cache_document(paths, &path),
            &version,
            row.account.kind,
            now(),
        );
        let current_env = environment(service, row)?;
        if Binary::resolve(service, &current_env)? != binary
            || observed().as_deref() != Some(version.as_str())
        {
            return Err(Why::Unsupported);
        }
        (
            Reading::Vendor(result),
            SelectedSource::Vendor(binary, version),
        )
    };
    service.catalogue_access(row)?;
    if config != configuration(paths, home, cwd, &environment(service, row)?, None)? {
        return Err(Why::Unsupported);
    }
    Ok(LocalRead {
        default: config.default,
        scope: Scope {
            binding: AccountBinding::from(row),
            auth_store: config.auth_store,
            source: selected,
        },
        source,
    })
}

fn environment(service: &Service, row: &AccountRecord) -> Local<Environment> {
    let mut env = crate::pty::terminal_environment(service).map_err(|_| Why::Unsupported)?;
    let home = row.canonical.as_path();
    if row.account.home.location == HomeLocation::ClientDefault {
        let owner = service.platform.paths.home();
        if service
            .platform
            .paths
            .canonicalize(&owner.join(".codex"))
            .ok()
            .as_ref()
            != Some(&row.canonical)
            || ["HOME", "USERPROFILE"]
                .iter()
                .filter_map(|name| env.get(OsStr::new(name)))
                .filter(|value| !value.is_empty())
                .any(|value| {
                    let path = Path::new(value);
                    !path.is_absolute()
                        || fs::canonicalize(path).ok() != fs::canonicalize(owner).ok()
                })
        {
            return Err(Why::Unsupported);
        }
        env.remove(OsStr::new("CODEX_HOME"));
    } else {
        env.set("CODEX_HOME", home.as_os_str());
    }
    if row.account.kind == AccountKind::Subscription {
        billing_route::subscription_environment(CLIENT, &mut env);
    }
    let sign_in = &row.account.sign_in;
    check_environment(
        &env,
        row.account.kind,
        sign_in.state,
        sign_in.method.as_deref(),
    )?;
    Ok(env)
}

fn check_environment(
    env: &Environment,
    kind: AccountKind,
    state: SignInState,
    method: Option<&str>,
) -> Local<()> {
    let native_chatgpt = (kind, state, method)
        == (
            AccountKind::Subscription,
            SignInState::SignedIn,
            Some("chatgpt"),
        );
    // The built-in OpenAI provider does not use OPENAI_API_KEY for this login.
    // The independent file and provider guards still have to qualify the route.
    if (!native_chatgpt && env.get(OsStr::new("OPENAI_API_KEY")).is_some())
        || [
            "OPENAI_BASE_URL",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "CODEX_PROFILE",
            "CODEX_CONFIG",
        ]
        .iter()
        .any(|key| env.get(OsStr::new(key)).is_some())
    {
        return Err(Why::Unsupported);
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Configuration {
    default: Option<String>,
    path: Option<PathBuf>,
    auth_store: Option<AuthStore>,
}

#[derive(PartialEq, Eq)]
enum AuthStore {
    File,
    Keyring,
    Auto,
}

fn configuration(
    paths: &dyn Paths,
    home: &Path,
    cwd: Option<&Path>,
    env: &Environment,
    mut evidence: Option<&mut CatalogueFiles>,
) -> Local<Configuration> {
    let mut absent = |path: PathBuf| -> Local<()> {
        reject_layer(&path)?;
        watch_absence(evidence.as_deref_mut(), &path);
        Ok(())
    };
    if let Some(cwd) = cwd {
        for ancestor in cwd.ancestors() {
            let layer = ancestor.join(".codex");
            if layer != home {
                absent(layer.join("config.toml"))?;
            }
        }
    }
    for path in system_config_paths(
        env,
        &[
            "/etc/codex/config.toml",
            "/etc/codex/requirements.toml",
            "/etc/codex/managed_config.toml",
        ],
        &["/Library/Managed Preferences/com.openai.codex.plist"],
        &[
            r"OpenAI\Codex\config.toml",
            r"OpenAI\Codex\requirements.toml",
        ],
    ) {
        absent(path)?;
    }
    let path = home.join("config.toml");
    watch_file(evidence, paths, &path, false)?;
    let file = read_file(paths, &path)?;
    let raw = match file {
        None => toml::Table::new(),
        Some(bytes) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| toml::from_str::<toml::Table>(text).ok())
            .ok_or(Why::InvalidCatalog)?,
    };
    selected_config(home, &raw)
}

fn reject_layer(path: impl AsRef<Path>) -> Local<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err(Why::Unsupported),
    }
}

fn selected_config(home: &Path, raw: &toml::Table) -> Local<Configuration> {
    if [
        "profile",
        "include",
        "openai_base_url",
        "chatgpt_base_url",
        "model_catalog_url",
        "oss_provider",
        "forced_login_method",
        "forced_chatgpt_workspace_id",
    ]
    .iter()
    .any(|key| raw.contains_key(*key))
        || raw
            .get("model_provider")
            .is_some_and(|value| value.as_str() != Some("openai"))
        || raw.get("model_providers").is_some_and(|providers| {
            providers
                .as_table()
                .is_none_or(|table| table.contains_key("openai"))
        })
    {
        return Err(Why::Unsupported);
    }
    let path = raw
        .get("model_catalog_json")
        .map(|value| configured_path(home, value.as_str().ok_or(Why::InvalidCatalog)?))
        .transpose()?;
    let default = raw
        .get("model")
        .and_then(toml::Value::as_str)
        .and_then(model_id);
    let auth_store = raw
        .get("cli_auth_credentials_store")
        .map(|value| match value.as_str() {
            Some("file") => Ok(AuthStore::File),
            Some("keyring") => Ok(AuthStore::Keyring),
            Some("auto") => Ok(AuthStore::Auto),
            _ => Err(Why::Unsupported),
        })
        .transpose()?;
    Ok(Configuration {
        default,
        path,
        auth_store,
    })
}

fn configured_path(home: &Path, name: &str) -> Local<PathBuf> {
    let path = Path::new(name);
    let relative = if path.is_absolute() {
        path.strip_prefix(home).map_err(|_| Why::Unsupported)?
    } else {
        path
    };
    // Restrict the configured source to a dedicated file directly under the registered home.
    let mut components = relative.components();
    let Some(Component::Normal(name)) = components.next() else {
        return Err(Why::Unsupported);
    };
    let name = name.to_str().ok_or(Why::Unsupported)?;
    let lower = name.to_ascii_lowercase();
    if components.next().is_some()
        || !name.is_ascii()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || !lower.ends_with(".json")
        || lower.starts_with("models_cache")
        || ["auth", "credential", "oauth", "token", "secret"]
            .iter()
            .any(|word| lower.contains(word))
    {
        return Err(Why::Unsupported);
    }
    Ok(home.join(name))
}

fn read_file(paths: &dyn Paths, path: &Path) -> Local<Option<Vec<u8>>> {
    let expected = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(read_error(error.kind())),
    };
    if is_link(&expected) || !expected.is_file() {
        return Err(Why::AccessDenied);
    }
    let canonical = paths.canonicalize(path).map_err(|_| Why::SourceFailed)?;
    if canonical.as_path() != path {
        return Err(Why::AccessDenied);
    }
    let file = open_regular_canonical(&canonical).map_err(|error| read_error(error.kind()))?;
    let before = file.metadata().map_err(|_| Why::SourceFailed)?;
    if !same_file_revision(&expected, &before) {
        return Err(Why::InvalidCatalog);
    }
    if !has_single_file_link(&file, &before) {
        return Err(Why::AccessDenied);
    }
    if before.len() > MAX_BYTES {
        return Err(Why::InvalidCatalog);
    }
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| read_error(error.kind()))?;
    let after = file.metadata().map_err(|_| Why::SourceFailed)?;
    let current = fs::symlink_metadata(path).map_err(|error| read_error(error.kind()))?;
    if is_link(&current) || !current.is_file() {
        return Err(Why::AccessDenied);
    }
    if bytes.len() as u64 != after.len()
        || bytes.len() as u64 > MAX_BYTES
        || !same_file_revision(&before, &after)
        || !same_file_revision(&after, &current)
    {
        return Err(Why::InvalidCatalog);
    }
    Ok(Some(bytes))
}

fn read_error(kind: ErrorKind) -> Why {
    if kind == ErrorKind::PermissionDenied {
        Why::AccessDenied
    } else {
        Why::SourceFailed
    }
}

fn configured(paths: &dyn Paths, path: &Path, kind: AccountKind) -> Local<Snapshot> {
    let raw = cache_document(paths, path)?;
    if raw["models"].as_array().is_none_or(Vec::is_empty)
        || ["client_version", "identity", "fetched_at", "etag"]
            .iter()
            .any(|key| raw.get(key).is_some())
    {
        return Err(Why::InvalidCatalog);
    }
    Ok(Snapshot {
        rows: codex_rows(&raw, kind)?,
        source: Source::Configured,
        fetched_at: None,
    })
}

fn cache_document(paths: &dyn Paths, path: &Path) -> Local<Value> {
    let bytes = read_file(paths, path)?.ok_or(Why::SourceFailed)?;
    serde_json::from_slice(&bytes).map_err(|_| Why::InvalidCatalog)
}

fn cache_read(raw: Local<Value>, version: &str, kind: AccountKind, at: i64) -> CacheRead {
    match raw {
        Ok(raw) => match codex_snapshot(&raw, whole_version(version), kind, at) {
            Ok((snapshot, identity)) => CacheRead::Complete(Cached {
                identity: identity
                    .as_str()
                    .expect("validated cache identity")
                    .to_owned(),
                snapshot,
            }),
            Err(why) => CacheRead::Rejected(why, cache_identity(&raw).ok().map(str::to_owned)),
        },
        Err(Why::InvalidCatalog) => CacheRead::Incomplete,
        Err(why) => CacheRead::Rejected(why, None),
    }
}

fn cache_identity(raw: &Value) -> Local<&str> {
    raw["identity"]
        .as_str()
        .filter(|identity| !identity.trim().is_empty() && identity.len() <= 1024)
        .ok_or(Why::Unsupported)
}

fn whole_version(version: &str) -> &str {
    version
        .split_once(['-', '+'])
        .map_or(version, |(whole, _)| whole)
}

pub(super) fn codex_snapshot<'a>(
    raw: &'a Value,
    version: &str,
    kind: AccountKind,
    at: i64,
) -> Local<(Snapshot, &'a Value)> {
    cache_identity(raw)?;
    if raw["client_version"].as_str() != Some(version) {
        return Err(Why::Unsupported);
    }
    let time = raw["fetched_at"].as_str();
    // Chrono's RFC3339 parser rejects the extended year used by this sentinel.
    if time.is_some_and(|time| {
        time.strip_prefix("-262143-01-01T00:00:00")
            .is_some_and(|zone| matches!(zone, "Z" | "+00:00"))
    }) {
        return Err(Why::Unsupported);
    }
    let fetched_at = time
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

fn codex_rows(raw: &Value, kind: AccountKind) -> Local<Vec<super::AccountModelOption>> {
    parse_rows(&raw["models"], |entry| {
        match entry["visibility"].as_str() {
            Some("list") => {}
            Some("hide" | "hidden" | "none") => return Ok(None),
            _ => return Err(Why::InvalidCatalog),
        }
        if matches!(kind, AccountKind::ApiKey | AccountKind::Prepaid)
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
                    .collect::<Local<Vec<_>>>()
            })
            .transpose()?;
        Ok(Some(model(id, label(&entry["display_name"]), efforts)))
    })
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{FakeConfig, fixture_file_symlink, platform};
    use serde_json::json;

    use super::*;

    fn cache(version: &str, time: &str, rows: Value) -> Value {
        json!({
            "client_version": version,
            "fetched_at": time,
            "identity": "opaque-fixture",
            "models": rows,
        })
    }

    fn row(slug: &str) -> Value {
        json!({
            "slug": slug,
            "display_name": "Future fixture",
            "visibility": "list",
            "supported_in_api": true,
            "supported_reasoning_levels": [{"effort":"future_effort"},{"effort":"xhigh"}],
        })
    }

    fn millis(time: &str) -> i64 {
        DateTime::parse_from_rfc3339(time)
            .unwrap()
            .timestamp_millis()
    }

    const FIRST: &str = "2026-12-21T14:00:00Z";
    const SECOND: &str = "2026-12-21T14:01:00Z";

    #[test]
    fn vendor_pick_evidence_expires_and_never_uses_a_partial_cache() {
        let at = millis(FIRST);
        let raw = cache("0.178.0", FIRST, json!([row("vendor/Unannounced+1")]));
        let (snapshot, _) = codex_snapshot(&raw, "0.178.0", AccountKind::Subscription, at).unwrap();
        let mut catalogue = Catalogue::local(Ok(snapshot), false);
        let tuple = crate::pick::Tuple {
            client: CLIENT,
            model: "vendor/Unannounced+1".into(),
            effort: Some(crate::pick::Effort::Xhigh),
        };
        assert!(super::super::matching_snapshot(&catalogue, &tuple, at).is_some());
        assert!(
            super::super::matching_snapshot(&catalogue, &tuple, at + super::super::STALE_MS)
                .is_none()
        );
        catalogue.error = Some(Why::InvalidCatalog);
        assert!(super::super::matching_snapshot(&catalogue, &tuple, at).is_none());
        let mut state = State::default();
        let mut files = CatalogueFiles {
            codex: Some(state.begin("fixture")),
            ..Default::default()
        };
        state.invalidate("fixture");
        let temp = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(temp.path())).unwrap();
        assert!(!files.is_current(platform.paths.as_ref()));
        files.codex = Some(state.begin("fixture"));
        assert!(files.is_current(platform.paths.as_ref()));
    }

    #[test]
    fn ambient_openai_key_is_ignored_only_for_a_verified_native_chatgpt_route() {
        let mut env = Environment::new();
        env.set("OPENAI_API_KEY", "synthetic");
        let chatgpt = |env: &Environment| {
            check_environment(
                env,
                AccountKind::Subscription,
                SignInState::SignedIn,
                Some("chatgpt"),
            )
        };
        assert_eq!(chatgpt(&env), Ok(()));
        for (kind, state, method) in [
            (AccountKind::ApiKey, SignInState::SignedIn, Some("apiKey")),
            (
                AccountKind::Prepaid,
                SignInState::Configured,
                Some("apiKey"),
            ),
            (
                AccountKind::Subscription,
                SignInState::Unknown,
                Some("chatgpt"),
            ),
            (AccountKind::Subscription, SignInState::SignedIn, None),
            (
                AccountKind::Subscription,
                SignInState::SignedIn,
                Some("apiKey"),
            ),
        ] {
            assert_eq!(
                check_environment(&env, kind, state, method),
                Err(Why::Unsupported)
            );
        }
        env.set("OPENAI_BASE_URL", "https://fixture.invalid");
        assert_eq!(chatgpt(&env), Err(Why::Unsupported));
        let custom = "model_provider = 'fixture'".parse::<toml::Table>().unwrap();
        assert!(matches!(
            selected_config(Path::new("fixture"), &custom),
            Err(Why::Unsupported)
        ));
    }

    #[test]
    fn selects_ordered_exact_ids_and_efforts_for_both_releases() {
        for version in ["0.178.0", "0.179.0"] {
            let raw = cache(
                version,
                FIRST,
                json!([
                    row("vendor/Unannounced+1"),
                    {"visibility":"none"},
                    {"visibility":"hide"},
                    {"visibility":"list","supported_in_api":false},
                    row("vendor/older"),
                ]),
            );
            let (snapshot, opaque) =
                codex_snapshot(&raw, version, AccountKind::ApiKey, millis(FIRST)).unwrap();
            assert_eq!(opaque, "opaque-fixture");
            assert_eq!(snapshot.fetched_at, Some(millis(FIRST)));
            assert_eq!(
                snapshot
                    .rows
                    .iter()
                    .map(|row| row.id.as_str())
                    .collect::<Vec<_>>(),
                ["vendor/Unannounced+1", "vendor/older"]
            );
            assert_eq!(
                snapshot.rows[0].efforts,
                Some(vec!["future_effort".into(), "xhigh".into()])
            );
        }
    }

    #[test]
    fn partial_direct_write_keeps_last_time_and_atomic_replacement_can_empty_the_list() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let root = paths.canonicalize(root.path()).unwrap();
        let path = root.as_path().join(CACHE_FILE);
        let mut accepted = Entry::default();
        let read = |entry: &mut Entry| {
            entry.vendor(
                cache_read(
                    cache_document(paths, &path),
                    "0.179.0",
                    AccountKind::Subscription,
                    millis(SECOND),
                ),
                millis(SECOND),
            )
        };
        fs::write(
            &path,
            cache("0.179.0", FIRST, json!([row("first")])).to_string(),
        )
        .unwrap();
        let first = read(&mut accepted).snapshot.unwrap();
        assert_eq!(first.rows[0].id, "first");
        assert_eq!(first.fetched_at, Some(millis(FIRST)));

        let next = cache("0.179.0", SECOND, json!([row("second")])).to_string();
        fs::write(&path, &next.as_bytes()[..next.len() - 2]).unwrap();
        let interrupted = read(&mut accepted);
        assert_eq!(interrupted.error, Some(Why::InvalidCatalog));
        let last_good = interrupted.snapshot.unwrap();
        assert_eq!(last_good.rows[0].id, "first");
        assert_eq!(last_good.fetched_at, first.fetched_at);

        fs::write(&path, next).unwrap();
        let second = read(&mut accepted).snapshot.unwrap();
        assert_eq!(second.rows[0].id, "second");
        assert_eq!(second.fetched_at, Some(millis(SECOND)));

        let replacement = root.as_path().join("replacement.json");
        fs::write(
            &replacement,
            cache("0.179.0", SECOND, json!([])).to_string(),
        )
        .unwrap();
        fs::rename(replacement, &path).unwrap();
        let empty = read(&mut accepted).snapshot.unwrap();
        assert!(empty.rows.is_empty());
        assert_eq!(empty.fetched_at, second.fetched_at);
    }

    #[test]
    fn changed_identity_and_invalidated_generation_cannot_reuse_old_data() {
        let mut entry = Entry::default();
        let at = millis(SECOND);
        let old = cache("0.179.0", FIRST, json!([row("old")]));
        let evaluate = |entry: &mut Entry, raw: Value| {
            entry.vendor(
                cache_read(Ok(raw), "0.179.0", AccountKind::Subscription, at),
                at,
            )
        };
        assert!(evaluate(&mut entry, old.clone()).snapshot.is_some());
        let mut different = old.clone();
        different["identity"] = json!("different-scope");
        assert_eq!(
            evaluate(&mut entry, different).error,
            Some(Why::AuthRequired)
        );
        assert!(evaluate(&mut entry, old.clone()).snapshot.is_none());
        entry.invalidate(millis(FIRST));
        assert!(evaluate(&mut entry, old).snapshot.is_none());
        let later = "2026-12-21T14:02:00Z";
        let current = cache("0.179.0", later, json!([row("current")]));
        let refreshed = entry.vendor(
            cache_read(
                Ok(current),
                "0.179.0",
                AccountKind::Subscription,
                millis(later),
            ),
            millis(later),
        );
        assert_eq!(refreshed.snapshot.unwrap().rows[0].id, "current");

        let mut state = State::default();
        let previous = state.begin("fixture");
        state.invalidate("fixture");
        assert!(matches!(
            state.finish("fixture", &previous, Err(Why::SourceFailed)),
            Err(Why::AuthRequired)
        ));
        assert!(!Arc::ptr_eq(&previous, &state.begin("fixture")));
    }

    #[test]
    fn invalid_cache_metadata_never_promotes_a_timestamp() {
        let mut raw = cache("0.179.0", SECOND, json!([]));
        let (future, _) =
            codex_snapshot(&raw, "0.179.0", AccountKind::Subscription, millis(FIRST)).unwrap();
        assert_eq!(future.fetched_at, None);
        assert!(
            codex_snapshot(&raw, "0.178.0", AccountKind::Subscription, millis(SECOND)).is_err()
        );
        raw["identity"] = json!({"opaque":true});
        assert!(
            codex_snapshot(&raw, "0.179.0", AccountKind::Subscription, millis(SECOND)).is_err()
        );
        raw["identity"] = json!("opaque-fixture");
        raw["fetched_at"] = json!(DateTime::<Utc>::MIN_UTC.to_rfc3339());
        assert!(
            codex_snapshot(&raw, "0.179.0", AccountKind::Subscription, millis(SECOND)).is_err()
        );
        assert_eq!(whole_version("0.179.0-alpha.1"), "0.179.0");
    }

    #[test]
    fn configured_source_has_no_vendor_freshness_and_requires_an_unambiguous_route() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let root = paths.canonicalize(root.path()).unwrap();
        let home = root.as_path();
        let config =
            toml::from_str("model_catalog_json = 'catalogue.json'\nmodel = 'fixture'").unwrap();
        let info = selected_config(home, &config).unwrap();
        assert_eq!(info.default.as_deref(), Some("fixture"));
        let file = info.path.unwrap();
        fs::write(&file, json!({"models":[row("fixture")]}).to_string()).unwrap();
        let list = configured(paths, &file, AccountKind::ApiKey).unwrap();
        assert_eq!(list.source, Source::Configured);
        assert_eq!(list.fetched_at, None);
        fs::write(
            &file,
            cache("0.179.0", FIRST, json!([row("fixture")])).to_string(),
        )
        .unwrap();
        assert!(configured(paths, &file, AccountKind::ApiKey).is_err());

        for name in [
            "../outside.json",
            "auth.json",
            CACHE_FILE,
            "catalogue.json:stream",
        ] {
            assert!(configured_path(home, name).is_err());
        }
        for override_setting in [
            "model_provider = 'gateway'",
            "profile = 'fixture'",
            "[model_providers.openai]",
        ] {
            let raw = toml::from_str(override_setting).unwrap();
            assert!(matches!(selected_config(home, &raw), Err(Why::Unsupported)));
        }
    }

    #[test]
    fn rejects_symlinks_and_hard_links_for_local_sources() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let root = paths.canonicalize(root.path()).unwrap();
        let real = root.as_path().join("underlying.json");
        let alias = root.as_path().join("alias.json");
        fs::write(&real, "{}").unwrap();
        if fixture_file_symlink(&real, &alias).unwrap() {
            assert!(matches!(read_file(paths, &alias), Err(Why::AccessDenied)));
            fs::remove_file(&alias).unwrap();
        }
        fs::hard_link(real, &alias).unwrap();
        assert!(matches!(read_file(paths, &alias), Err(Why::AccessDenied)));
    }
}
