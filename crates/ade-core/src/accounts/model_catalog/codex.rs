//! Local Codex catalogue sources for a verified account binding.

use std::{
    collections::HashMap,
    env::consts::OS,
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{ErrorKind, Read},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use ade_platform::{Environment, FileId, Paths, is_link, open_regular_canonical};
use chrono::{DateTime, Datelike, Utc};
use serde_json::Value;

use super::{
    AccountBinding, AccountClient, AccountKind, AccountRecord, Catalogue, Service, SignInState,
    Snapshot, Source, Why, get, label, model, model_id, now, parse_rows, valid_effort,
};
use crate::accounts::{billing_route, detection, versions};
use crate::store::Store;

const CLIENT: AccountClient = AccountClient::Codex;
const CACHE_FILE: &str = "models_cache.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const VERSION_BUDGET: Duration = Duration::from_secs(10);

type Local<T> = std::result::Result<T, Why>;

#[derive(Default)]
pub(super) struct State(Mutex<HashMap<String, Entry>>);

#[derive(Default)]
struct Entry {
    generation: Arc<()>,
    scope: Option<Scope>,
    published: Option<Cached>,
    after: Option<i64>,
    ambiguous_identity: bool,
}

impl State {
    /// Fence an account mutation even when its final binding equals an earlier one.
    pub(super) fn invalidate(&self, id: &str) {
        self.0
            .lock()
            .expect("Codex catalogue poisoned")
            .entry(id.to_owned())
            .or_default()
            .invalidate(now());
    }

    fn begin(&self, id: &str) -> Arc<()> {
        self.0
            .lock()
            .expect("Codex catalogue poisoned")
            .entry(id.to_owned())
            .or_default()
            .generation
            .clone()
    }

    fn finish(
        &self,
        id: &str,
        generation: &Arc<()>,
        input: Local<LocalRead>,
    ) -> Local<(Option<String>, Catalogue)> {
        let mut entries = self.0.lock().expect("Codex catalogue poisoned");
        let entry = entries.get_mut(id).ok_or(Why::AuthRequired)?;
        if !Arc::ptr_eq(generation, &entry.generation) {
            return Err(Why::AuthRequired);
        }
        let reading = match input {
            Ok(reading) => reading,
            Err(why) => {
                if entry.scope.is_some() {
                    entry.invalidate(now());
                }
                return Err(why);
            }
        };
        if entry
            .scope
            .as_ref()
            .is_some_and(|scope| scope != &reading.scope)
        {
            entry.invalidate(now());
        }
        if entry.scope.as_ref() != Some(&reading.scope) {
            entry.scope = Some(reading.scope);
            entry.generation = Arc::new(());
        }

        let catalogue = match reading.source {
            Reading::Configured(result) => Catalogue::local(result, true),
            Reading::Vendor(result) => entry.vendor(result, now()),
        };
        let default = catalogue.snapshot.as_ref().and(reading.default);
        Ok((default, catalogue))
    }
}

impl Entry {
    fn invalidate(&mut self, at: i64) {
        self.after = [
            Some(at),
            self.after,
            self.published.as_ref().and_then(|c| c.snapshot.fetched_at),
        ]
        .into_iter()
        .flatten()
        .max();
        self.generation = Arc::new(());
        self.scope = None;
        self.published = None;
        self.ambiguous_identity = false;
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
            self.invalidate(at);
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
                    self.generation = Arc::new(());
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
                    self.invalidate(at);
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

/// Call from both wire shapes, after the common selection and binding guard.
/// A supplied store is already locked and permits only observed executable versions.
pub(super) fn read(
    service: &Service,
    row: &AccountRecord,
    store: Option<&Store>,
) -> (Option<String>, Catalogue) {
    let state = &service.accounts.model_catalogs.codex;
    let id = &row.account.id;
    let generation = state.begin(id);
    let input = read_sources(service, row, store.is_none());
    let finish = |store: &Store| {
        service.catalogue_access(row)?;
        if !get(store, id)
            .is_ok_and(|current| AccountBinding::from(&current) == AccountBinding::from(row))
        {
            return Err(Why::AuthRequired);
        }
        state.finish(id, &generation, input)
    };
    let result = if let Some(store) = store {
        finish(store)
    } else if let Some(store) = service.store_handle() {
        finish(&store.lock().expect("store poisoned"))
    } else {
        Err(Why::SourceFailed)
    };
    result.unwrap_or_else(|why| (None, Catalogue::local(Err(why), false)))
}

fn read_sources(service: &Service, row: &AccountRecord, probe: bool) -> Local<LocalRead> {
    service.catalogue_access(row)?;
    let paths = service.platform.paths.as_ref();
    let home = row.canonical.as_path();
    let env = environment(service, row.account.kind)?;
    let config = configuration(paths, home, &env)?;
    service.catalogue_access(row)?;

    let (source, selected) = if let Some(path) = &config.path {
        let result = configured(paths, path, row.account.kind);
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
        let binary = Binary::resolve(service, &env)?;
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
        let current_env = environment(service, row.account.kind)?;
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
    if config != configuration(paths, home, &environment(service, row.account.kind)?)? {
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

fn environment(service: &Service, kind: AccountKind) -> Local<Environment> {
    let mut env = service
        .platform
        .shells
        .base_environment(false)
        .map_err(|_| Why::Unsupported)?
        .env;
    if kind == AccountKind::Subscription {
        billing_route::subscription_environment(CLIENT, &mut env);
    }
    if [
        "OPENAI_BASE_URL",
        "OPENAI_API_KEY",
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
    Ok(env)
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

fn configuration(paths: &dyn Paths, home: &Path, env: &Environment) -> Local<Configuration> {
    if OS == "linux" || OS == "macos" {
        reject_layer(Path::new("/etc/codex/config.toml"))?;
        reject_layer(Path::new("/etc/codex/requirements.toml"))?;
        reject_layer(Path::new("/etc/codex/managed_config.toml"))?;
    }
    if OS == "macos" {
        reject_layer(Path::new(
            "/Library/Managed Preferences/com.openai.codex.plist",
        ))?;
    }
    if OS == "windows" {
        let root = env
            .get(OsStr::new("ProgramData"))
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let system = root.join("OpenAI").join("Codex");
        reject_layer(system.join("config.toml"))?;
        reject_layer(system.join("requirements.toml"))?;
    }
    let file = read_file(paths, &home.join("config.toml"))?;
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
    if !single_link(&file, &before) {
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
    if bytes.len() as u64 != after.len()
        || bytes.len() as u64 > MAX_BYTES
        || !same_revision(&before, &after)
    {
        return Err(Why::InvalidCatalog);
    }
    Ok(Some(bytes))
}

#[cfg(unix)]
fn single_link(_file: &File, metadata: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink() == 1
}

#[cfg(windows)]
fn single_link(file: &File, _metadata: &Metadata) -> bool {
    use std::{ffi::c_void, mem::MaybeUninit, os::windows::io::AsRawHandle};

    #[repr(C)]
    struct FileStandardInfo {
        allocation_size: i64,
        end_of_file: i64,
        number_of_links: u32,
        delete_pending: u8,
        directory: u8,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "GetFileInformationByHandleEx"]
        fn get_file_information_by_handle_ex(
            handle: *mut c_void,
            class: i32,
            buffer: *mut c_void,
            size: u32,
        ) -> i32;
    }

    const FILE_STANDARD_INFO_CLASS: i32 = 1;
    let mut info = MaybeUninit::<FileStandardInfo>::uninit();
    // SAFETY: The live file and writable FILE_STANDARD_INFO buffer remain valid for the call.
    let read = unsafe {
        get_file_information_by_handle_ex(
            file.as_raw_handle(),
            FILE_STANDARD_INFO_CLASS,
            info.as_mut_ptr().cast(),
            std::mem::size_of::<FileStandardInfo>() as u32,
        )
    };
    // SAFETY: A successful call initialized the output buffer.
    read != 0 && unsafe { info.assume_init().number_of_links == 1 }
}

fn same_revision(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.ctime(), before.ctime_nsec()) != (after.ctime(), after.ctime_nsec()) {
            return false;
        }
    }
    before.len() == after.len()
        && before
            .modified()
            .ok()
            .zip(after.modified().ok())
            .is_some_and(|(a, b)| a == b)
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
                identity: identity.to_owned(),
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
) -> Local<(Snapshot, &'a str)> {
    let identity = cache_identity(raw)?;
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
        identity,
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
    use ade_platform::fake::{FakeConfig, platform};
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

        let state = State::default();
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
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real, &alias).unwrap();
            assert!(matches!(read_file(paths, &alias), Err(Why::AccessDenied)));
            fs::remove_file(&alias).unwrap();
        }
        fs::hard_link(real, &alias).unwrap();
        assert!(matches!(read_file(paths, &alias), Err(Why::AccessDenied)));
    }
}
