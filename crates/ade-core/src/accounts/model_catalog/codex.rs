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
    time::SystemTime,
};

use ade_platform::{
    Environment, FileId, LaunchSpec, Paths, has_single_file_link, host_os, is_link,
    open_regular_canonical, same_file_revision,
};
use chrono::{DateTime, Datelike, Utc};
use serde_json::Value;

use super::{
    AccountBinding, AccountClient, AccountKind, AccountRecord, CODEX_VERSION_BUDGET, Catalogue,
    CatalogueFiles, HomeLocation, LaunchDirectory, ResolveArgs, Result, Service, SignInState,
    Snapshot, Source, Why, label, model, model_id, now, parse_rows, watch_absence, watch_file,
};
use crate::accounts::{billing_route, models::valid_effort, vendor_output, versions};
use crate::agents::policy_files::{CODEX_INCLUDE, codex_home_layers, codex_system_layers};

const CLIENT: AccountClient = AccountClient::Codex;
const CACHE_FILE: &str = "models_cache.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;

type Local<T> = std::result::Result<T, Why>;
type SourceRead<T> = std::result::Result<T, ReadFailure>;

#[derive(Debug)]
enum ReadFailure {
    Source(Why),
    Project(Why),
    UnobservedVersion,
    Superseded,
}

impl From<Why> for ReadFailure {
    fn from(why: Why) -> Self {
        Self::Source(why)
    }
}

#[derive(Default)]
pub(super) struct State(HashMap<String, Entry>);

#[derive(Default)]
struct Entry {
    fence: Arc<()>,
    evidence: Arc<AtomicBool>,
    started: u64,
    settled: u64,
    binding: Option<AccountBinding>,
    scope: Option<Scope>,
    published: Option<Cached>,
    configured: Option<Snapshot>,
    default: Option<String>,
    error: Option<Why>,
    after: Option<i64>,
    last_identity: Option<String>,
    last_fetched_at: Option<i64>,
    ambiguous_identity: bool,
}

struct ReadTicket {
    fence: Arc<()>,
    order: u64,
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
            && entry
                .binding
                .as_ref()
                .is_none_or(|binding| binding.path == row.canonical && binding.home == row.file_id)
        {
            entry.discard(now());
        }
    }

    fn begin(&mut self, id: &str) -> ReadTicket {
        let entry = self.0.entry(id.to_owned()).or_default();
        entry.started += 1;
        ReadTicket {
            fence: entry.fence.clone(),
            order: entry.started,
        }
    }

    fn current(&self, id: &str, fence: &Arc<()>) -> bool {
        self.0
            .get(id)
            .is_some_and(|entry| Arc::ptr_eq(fence, &entry.fence))
    }

    fn finish_observed(
        &mut self,
        id: &str,
        ticket: &ReadTicket,
        input: SourceRead<LocalRead>,
        observed: &CatalogueFiles,
        paths: &dyn Paths,
    ) -> Local<Publication> {
        // Reads can reach the source in a different order than they started.
        let input = input.and_then(|reading| {
            observed
                .is_current(paths)
                .then_some(reading)
                .ok_or(ReadFailure::Superseded)
        });
        self.finish(id, ticket, input)
    }

    fn finish(
        &mut self,
        id: &str,
        ticket: &ReadTicket,
        input: SourceRead<LocalRead>,
    ) -> Local<Publication> {
        let entry = self.0.get_mut(id).ok_or(Why::AuthRequired)?;
        if !Arc::ptr_eq(&ticket.fence, &entry.fence) {
            return Err(Why::AuthRequired);
        }
        let LocalRead {
            default,
            scope,
            source,
        } = match input {
            Ok(reading) => reading,
            Err(ReadFailure::Project(why)) => return Err(why),
            // A passive miss has no qualified source observation to publish.
            Err(ReadFailure::UnobservedVersion) => return Err(Why::Unsupported),
            Err(ReadFailure::Superseded) => return Err(Why::InvalidCatalog),
            Err(ReadFailure::Source(why)) => {
                if ticket.order >= entry.settled {
                    entry.settled = ticket.order;
                    entry.evidence.store(true, Ordering::Release);
                }
                return Err(why);
            }
        };
        if ticket.order < entry.settled {
            return entry.finish_late(default, &scope, source);
        }
        if entry
            .binding
            .as_ref()
            .is_some_and(|binding| binding != &scope.binding)
        {
            entry.invalidate(now());
        }
        if entry.scope.as_ref() != Some(&scope) {
            entry.clear_source();
            entry.binding = Some(scope.binding.clone());
            entry.scope = Some(scope);
        }
        entry.settled = ticket.order;

        let catalogue = match source {
            Reading::Configured(result) => {
                if entry.configured.as_ref() != result.as_ref().ok() {
                    entry.configured = result.as_ref().ok().cloned();
                    entry.invalidate_evidence();
                }
                Catalogue::local(result, true)
            }
            Reading::Vendor(result) => entry.vendor(result, now()),
        };
        let default = eligible_default(default, catalogue.snapshot.as_ref());
        if entry.default != default
            || entry.error != catalogue.error
            || entry.evidence.load(Ordering::Acquire)
        {
            entry.default.clone_from(&default);
            entry.error = catalogue.error;
            entry.invalidate_evidence();
        }
        Ok(Publication {
            default,
            catalogue,
            fence: entry.fence.clone(),
            evidence: entry.evidence.clone(),
        })
    }
}

impl Entry {
    fn invalidate_evidence(&mut self) {
        self.evidence.store(true, Ordering::Release);
        self.evidence = Arc::default();
    }

    fn invalidate(&mut self, at: i64) {
        self.discard(at);
        self.binding = None;
        self.ambiguous_identity = false;
    }

    fn discard(&mut self, at: i64) {
        self.after = [Some(at), self.after, self.last_fetched_at]
            .into_iter()
            .flatten()
            .max();
        self.fence = Arc::default();
        self.last_identity = None;
        self.last_fetched_at = None;
        self.clear_source();
    }

    fn clear_source(&mut self) {
        self.invalidate_evidence();
        self.scope = None;
        self.published = None;
        self.configured = None;
        self.default = None;
        self.error = None;
    }

    fn finish_late(
        &self,
        default: Option<String>,
        scope: &Scope,
        source: Reading,
    ) -> Local<Publication> {
        if self.binding.as_ref() != Some(&scope.binding) {
            return Err(Why::AuthRequired);
        }
        if self.scope.as_ref() != Some(scope) {
            return Err(Why::Unsupported);
        }
        let (observed, current, refreshable) = match source {
            Reading::Configured(result) => (result?, self.configured.as_ref(), true),
            Reading::Vendor(CacheRead::Complete(candidate)) => {
                if self.last_identity.as_deref() != Some(candidate.identity.as_str()) {
                    return Err(Why::AuthRequired);
                }
                (
                    candidate.snapshot,
                    self.published.as_ref().map(|value| &value.snapshot),
                    false,
                )
            }
            Reading::Vendor(CacheRead::Rejected(why, _)) => return Err(why),
            Reading::Vendor(CacheRead::Incomplete) => return Err(Why::InvalidCatalog),
        };
        if let Some(error) = self.error {
            return Err(error);
        }
        let current = current.ok_or(Why::InvalidCatalog)?;
        let same = *current == observed && self.default == eligible_default(default, Some(current));
        // The newer view is safe to display. Only a matching observation can also
        // carry its evidence, since callers checked the old read's file revisions.
        Ok(Publication {
            default: self.default.clone(),
            catalogue: Catalogue::local(Ok(current.clone()), refreshable),
            fence: self.fence.clone(),
            evidence: if same {
                self.evidence.clone()
            } else {
                Arc::new(AtomicBool::new(true))
            },
        })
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
        if let Some((identity, previous)) = identity.zip(self.last_identity.as_deref())
            && identity != previous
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
                if candidate
                    .snapshot
                    .fetched_at
                    .zip(
                        self.published
                            .as_ref()
                            .and_then(|previous| previous.snapshot.fetched_at),
                    )
                    .is_some_and(|(candidate, previous)| candidate < previous)
                {
                    return Catalogue::local(Err(Why::InvalidCatalog), false);
                }
                let result = Catalogue::local(Ok(candidate.snapshot.clone()), false);
                self.last_identity = Some(candidate.identity.clone());
                self.last_fetched_at = self.last_fetched_at.max(candidate.snapshot.fetched_at);
                if self.published.as_ref().is_none_or(|previous| {
                    previous.snapshot.rows != candidate.snapshot.rows
                        || previous.snapshot.fetched_at != candidate.snapshot.fetched_at
                }) {
                    self.published = Some(candidate);
                    self.invalidate_evidence();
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
                    self.published = None;
                    self.invalidate_evidence();
                }
                Catalogue::local(Err(why), false)
            }
        }
    }
}

fn eligible_default(default: Option<String>, snapshot: Option<&Snapshot>) -> Option<String> {
    default
        .filter(|id| snapshot.is_some_and(|snapshot| snapshot.rows.iter().any(|row| row.id == *id)))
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
    fence: Arc<()>,
    evidence: Arc<AtomicBool>,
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
        let path = service.codex_check_program(env).ok_or(Why::Unsupported)?;
        let paths = &service.platform.paths;
        let file = paths.file_id(&path).map_err(|_| Why::Unsupported)?;
        let meta = fs::metadata(&path).map_err(|_| Why::Unsupported)?;
        Ok(Self {
            file,
            path,
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

/// Obtain the installed client's bundled catalogue without asking it to sign in or refresh.
pub(super) fn bundled_key_models(service: &Service) -> Local<Vec<super::AccountModelOption>> {
    let mut env = crate::pty::terminal_environment(service).map_err(|_| Why::Unsupported)?;
    let binary = Binary::resolve(service, &env)?;
    billing_route::owned_key_environment(CLIENT, &mut env);
    env.remove(std::ffi::OsStr::new("CODEX_HOME"));
    let (code, bytes) = vendor_output(
        &service.platform,
        &LaunchSpec {
            program: binary.path.clone(),
            args: ["debug", "models", "--bundled"].map(Into::into).into(),
            cwd: service.platform.paths.home().to_owned(),
            env: env.clone(),
            tag: format!("account.codex_models:{}", uuid::Uuid::now_v7()),
            sandbox: None,
        },
        CODEX_VERSION_BUDGET,
        MAX_BYTES,
    )
    .ok_or(Why::SourceFailed)?;
    if code != 0 || Binary::resolve(service, &env)? != binary {
        return Err(Why::Unsupported);
    }
    let catalogue = serde_json::from_slice(&bytes).map_err(|_| Why::InvalidCatalog)?;
    // Only the rows are kept: the caller records where they came from.
    Ok(codex_catalogue(&catalogue, AccountKind::ApiKey, Source::VendorClient, None)?.rows)
}

/// Read the selected local source, then check the account and launch scope again
/// before returning a result. The store and catalogue locks are acquired separately.
pub(super) fn read(
    service: &Service,
    args: &ResolveArgs,
    row: &AccountRecord,
    probe: bool,
    requested_cwd: Option<&Path>,
    evidence: Option<(&LaunchDirectory, &mut CatalogueFiles)>,
) -> Result<(Option<String>, Catalogue, bool)> {
    let unavailable = |why| (None, Catalogue::local(Err(why), false), false);
    if let Err(why) = service.catalogue_access(row) {
        return Ok(unavailable(why));
    }
    let directory = service.catalogue_launch_directory(args, requested_cwd)?;
    if (directory.is_none()
        && (requested_cwd.is_some() || args.project_id.is_some() || args.role_id.is_some()))
        || evidence
            .as_ref()
            .is_some_and(|(expected, _)| directory.as_ref() != Some(*expected))
    {
        return Ok(unavailable(Why::Unsupported));
    }
    let cwd = directory.as_ref().map(|directory| directory.cwd.as_path());
    let scopes = &service.accounts.model_catalogs.scopes;
    let id = &row.account.id;
    let ticket = scopes
        .lock()
        .expect("catalogue scopes poisoned")
        .codex
        .begin(id);
    let mut observed = CatalogueFiles::default();
    let input = read_sources(service, row, cwd, probe, &mut observed);
    if !service.catalogue_still_selected(args, row)? {
        return Ok(unavailable(Why::AuthRequired));
    }
    if service.catalogue_launch_directory(args, requested_cwd)? != directory {
        return Ok(unavailable(Why::Unsupported));
    }
    let pending_version = matches!(input, Err(ReadFailure::UnobservedVersion));
    let result = {
        let mut scopes = scopes.lock().expect("catalogue scopes poisoned");
        scopes.codex.finish_observed(
            id,
            &ticket,
            input,
            &observed,
            service.platform.paths.as_ref(),
        )
    };
    let publication = match result {
        Ok(publication) => publication,
        Err(Why::Unsupported) if pending_version => {
            return Ok((None, Catalogue::local(Err(Why::Unsupported), false), true));
        }
        Err(why) => return Ok(unavailable(why)),
    };
    if !service.catalogue_still_selected(args, row)?
        || service.catalogue_launch_directory(args, requested_cwd)? != directory
        || !scopes
            .lock()
            .expect("catalogue scopes poisoned")
            .codex
            .current(id, &publication.fence)
    {
        return Ok(unavailable(Why::AuthRequired));
    }
    if let Some((_, files)) = evidence {
        observed.codex = Some(publication.evidence);
        *files = observed;
    }
    let mut catalogue = publication.catalogue;
    catalogue.refreshable &= directory.is_none();
    Ok((publication.default, catalogue, false))
}

fn read_sources(
    service: &Service,
    row: &AccountRecord,
    cwd: Option<&Path>,
    probe: bool,
    evidence: &mut CatalogueFiles,
) -> SourceRead<LocalRead> {
    service.catalogue_access(row)?;
    let paths = service.platform.paths.as_ref();
    let home = row.canonical.as_path();
    if row.account.home.location == HomeLocation::ClientDefault {
        evidence.watch_directory(paths, &paths.home().join(".codex"))?;
    }
    let env = environment(service, row)?;
    let config = configuration(paths, home, cwd, &env, Some(evidence))?;
    service.catalogue_access(row)?;

    let (source, selected) = if let Some(path) = &config.path {
        watch_file(Some(evidence), paths, path, true)?;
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
            return Err(Why::AuthRequired.into());
        }
        let path = home.join(CACHE_FILE);
        watch_file(
            Some(evidence),
            paths,
            &paths.dirs().state.join("ui-settings.json"),
            false,
        )?;
        let binary = Binary::resolve(service, &env)?;
        watch_file(Some(evidence), paths, &binary.path, true)?;
        let observed = || {
            service
                .accounts
                .versions
                .observed(paths, CLIENT, &binary.path)
        };
        let version = observed();
        if version.is_none() && !probe {
            // An absent or unreadable cache is a source error, even before the version is known.
            let usable = cache_document(paths, &path).is_ok_and(|candidate| {
                candidate["client_version"].as_str().is_some_and(|claimed| {
                    codex_snapshot(&candidate, claimed, row.account.kind, now()).is_ok()
                })
            });
            if !usable {
                return Err(ReadFailure::Project(Why::Unsupported));
            }
        }
        let version = catalogue_version(version, probe, || {
            // A broken or absent cache gives no reason to launch a version probe.
            let candidate = cache_document(paths, &path)?;
            cache_identity(&candidate)?;
            if candidate["client_version"].as_str().is_none() {
                return Err(Why::Unsupported);
            }
            service.catalogue_access(row)?;
            versions::verified_program(
                service,
                CLIENT,
                binary.path.clone(),
                &env,
                CODEX_VERSION_BUDGET,
            )
            .ok_or(Why::Unsupported)
        })?;
        service.catalogue_access(row)?;
        watch_file(Some(evidence), paths, &path, true)?;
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
            return Err(Why::Unsupported.into());
        }
        (
            Reading::Vendor(result),
            SelectedSource::Vendor(binary, version),
        )
    };
    service.catalogue_access(row)?;
    let current_config = configuration(paths, home, cwd, &environment(service, row)?, None)?;
    if config.project_root != current_config.project_root {
        return Err(ReadFailure::Project(Why::Unsupported));
    }
    if config != current_config {
        return Err(Why::Unsupported.into());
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

fn catalogue_version(
    observed: Option<String>,
    probe: bool,
    qualify: impl FnOnce() -> Local<String>,
) -> SourceRead<String> {
    match observed {
        Some(version) => Ok(version),
        None if probe => qualify().map_err(ReadFailure::Source),
        None => Err(ReadFailure::UnobservedVersion),
    }
}

fn environment(service: &Service, row: &AccountRecord) -> Local<Environment> {
    let mut env = crate::pty::terminal_environment(service).map_err(|_| Why::Unsupported)?;
    let home = row.canonical.as_path();
    if row.account.home.location == HomeLocation::ClientDefault {
        let paths = service.platform.paths.as_ref();
        check_owner_environment(paths, &env)?;
        let selected = paths
            .canonicalize(&paths.home().join(".codex"))
            .map_err(|_| Why::Unsupported)?;
        if selected != row.canonical {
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

fn check_owner_environment(paths: &dyn Paths, env: &Environment) -> Local<()> {
    let directory = |path: &Path| {
        if !path.is_absolute() || !path.is_dir() {
            return Err(Why::Unsupported);
        }
        paths.canonicalize(path).map_err(|_| Why::Unsupported)
    };
    let owner = directory(paths.home())?;
    for hint in ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|name| env.get(OsStr::new(name)))
        .filter(|value| !value.is_empty())
    {
        if directory(Path::new(hint))? != owner {
            return Err(Why::Unsupported);
        }
    }
    Ok(())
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
    project_root: Option<PathBuf>,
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
) -> SourceRead<Configuration> {
    let root = cwd
        .map(|cwd| reject_project_layers(paths, home, cwd, evidence.as_deref_mut()))
        .transpose()
        .map_err(ReadFailure::Project)?;
    let mut absent = |path: PathBuf| -> Local<()> {
        reject_layer(&path)?;
        watch_absence(evidence.as_deref_mut(), &path);
        Ok(())
    };
    for path in codex_system_layers(env)
        .into_iter()
        .chain(codex_home_layers(home, host_os()).map_err(|_| Why::Unsupported)?)
    {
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
    let mut configuration = selected_config(home, &raw)?;
    configuration.project_root = root.map(Path::to_path_buf);
    Ok(configuration)
}

fn reject_project_layers<'a>(
    paths: &dyn Paths,
    home: &Path,
    cwd: &'a Path,
    mut evidence: Option<&mut CatalogueFiles>,
) -> Local<&'a Path> {
    // Match billing_route::project_ancestors: the nearest .git file or .git
    // directory containing HEAD defines the root. Outside a repo use only cwd.
    let mut root = cwd;
    for dir in cwd.ancestors() {
        let marker = dir.join(".git");
        match fs::metadata(&marker) {
            Ok(meta) if meta.is_dir() => {
                let head = marker.join("HEAD");
                let has_head = head.exists();
                if let Some(files) = evidence.as_deref_mut() {
                    files.watch_directory(paths, &marker)?;
                    if has_head {
                        watch_file(Some(files), paths, &head, true)?;
                    } else {
                        watch_absence(Some(files), &head);
                    }
                }
                if !has_head {
                    continue;
                }
            }
            Ok(_) => watch_file(evidence.as_deref_mut(), paths, &marker, true)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                watch_absence(evidence.as_deref_mut(), &marker);
                continue;
            }
            Err(_) => return Err(Why::Unsupported),
        }
        root = dir;
        break;
    }
    for ancestor in cwd.ancestors().take_while(|dir| dir.starts_with(root)) {
        let layer = ancestor.join(".codex");
        if layer != home {
            let config = layer.join("config.toml");
            reject_layer(&config)?;
            watch_absence(evidence.as_deref_mut(), &config);
        }
    }
    Ok(root)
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
        CODEX_INCLUDE,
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
        || raw.get("project_root_markers").is_some_and(|value| {
            !value.as_array().is_some_and(
                |markers| matches!(markers.as_slice(), [marker] if marker.as_str() == Some(".git")),
            )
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
        project_root: None,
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
    codex_catalogue(&raw, kind, Source::Configured, None)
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
        codex_catalogue(raw, kind, Source::VendorCache, fetched_at)?,
        &raw["identity"],
    ))
}

fn codex_catalogue(
    raw: &Value,
    kind: AccountKind,
    source: Source,
    fetched_at: Option<i64>,
) -> Local<Snapshot> {
    let mut codex_image_input = HashMap::new();
    let rows = parse_rows(&raw["models"], |entry| {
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
        if let Some(modalities) = entry["input_modalities"].as_array() {
            let image = modalities
                .iter()
                .any(|value| value.as_str() == Some("image"));
            let text_only = !modalities.is_empty()
                && modalities
                    .iter()
                    .all(|value| value.as_str() == Some("text"));
            if image || text_only {
                codex_image_input.insert(id.clone(), image);
            }
        }
        Ok(Some(model(id, label(&entry["display_name"]), efforts)))
    })?;
    Ok(Snapshot {
        rows,
        codex_image_input,
        source,
        fetched_at,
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

    fn vendor_read(version: &str, time: &str, slug: &str) -> LocalRead {
        let binding = AccountBinding {
            path: serde_json::from_value(json!("/fixture/account")).unwrap(),
            home: serde_json::from_value(json!("fixture-home-id")).unwrap(),
            kind: AccountKind::Subscription,
            location: HomeLocation::Ade,
            sign_in: SignInState::SignedIn,
            identity: None,
            method: Some("chatgpt".into()),
        };
        let binary = Binary {
            path: PathBuf::from("fixture-codex"),
            file: serde_json::from_value(json!("fixture-binary-id")).unwrap(),
            len: 1,
            modified: None,
        };
        LocalRead {
            default: Some(slug.into()),
            scope: Scope {
                binding,
                auth_store: None,
                source: SelectedSource::Vendor(binary, version.into()),
            },
            source: Reading::Vendor(cache_read(
                Ok(cache(version, time, json!([row(slug)]))),
                version,
                AccountKind::Subscription,
                millis(time),
            )),
        }
    }

    #[test]
    fn project_layers_stop_at_repository_and_linked_worktree_roots() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let owner = paths.home();
        let home = owner.join("alternate-account");
        let repo = owner.join("project").join("app");
        let cwd = repo.join("src");
        for dir in [&owner.join(".codex"), &home, &repo.join(".git"), &cwd] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(
            owner.join(".codex").join("config.toml"),
            "model = 'owner-fixture'",
        )
        .unwrap();
        fs::write(home.join("config.toml"), "model = 'alternate-fixture'").unwrap();
        let head = repo.join(".git").join("HEAD");
        fs::write(&head, "ref: refs/heads/main\n").unwrap();
        let mut files = CatalogueFiles::default();
        assert_eq!(
            reject_project_layers(paths, &home, &cwd, Some(&mut files)),
            Ok(repo.as_path())
        );
        assert!(files.is_current(paths));

        let project_layer = repo.join(".codex");
        fs::create_dir(&project_layer).unwrap();
        fs::write(
            project_layer.join("config.toml"),
            "model = 'project-fixture'",
        )
        .unwrap();
        assert!(!files.is_current(paths));
        assert_eq!(
            reject_project_layers(paths, &home, &cwd, None),
            Err(Why::Unsupported)
        );

        let marker = cwd.join(".git");
        fs::create_dir(&marker).unwrap();
        assert_eq!(
            reject_project_layers(paths, &home, &cwd, None),
            Err(Why::Unsupported)
        );
        fs::remove_dir(&marker).unwrap();
        fs::write(&marker, "gitdir: fixture\n").unwrap();
        let mut files = CatalogueFiles::default();
        assert_eq!(
            reject_project_layers(paths, &home, &cwd, Some(&mut files)),
            Ok(cwd.as_path())
        );
        assert!(files.is_current(paths));
        fs::remove_file(&marker).unwrap();
        assert!(!files.is_current(paths));

        for markers in [
            "[]",
            "['project.marker']",
            "['.git', 'project.marker']",
            "'.git'",
        ] {
            let raw = toml::from_str(&format!("project_root_markers = {markers}")).unwrap();
            assert!(matches!(
                selected_config(&home, &raw),
                Err(Why::Unsupported)
            ));
        }
        let raw =
            toml::from_str("project_root_markers = ['.git']\nmodel = 'alternate-fixture'").unwrap();
        assert_eq!(
            selected_config(&home, &raw).unwrap().default.as_deref(),
            Some("alternate-fixture")
        );
    }

    #[test]
    fn default_home_requires_existing_matching_owner_directories() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let owner = paths.home();
        let mut env = Environment::new();
        env.set("HOME", owner.as_os_str());
        assert_eq!(check_owner_environment(paths, &env), Err(Why::Unsupported));
        fs::create_dir_all(owner).unwrap();
        assert_eq!(check_owner_environment(paths, &env), Ok(()));
        let different = owner.join("different");
        env.set("USERPROFILE", different.as_os_str());
        assert_eq!(check_owner_environment(paths, &env), Err(Why::Unsupported));
        fs::create_dir(&different).unwrap();
        assert_eq!(check_owner_environment(paths, &env), Err(Why::Unsupported));
        env.set("USERPROFILE", owner.as_os_str());
        assert_eq!(check_owner_environment(paths, &env), Ok(()));
    }

    #[test]
    fn source_changes_and_project_errors_keep_the_account_fence() {
        let mut state = State::default();
        let id = "fixture";
        let initial = state.begin(id);
        let first = state
            .finish(id, &initial, Ok(vendor_read("0.178.0", FIRST, "first")))
            .unwrap();
        let blocked = state.begin(id);
        assert!(matches!(
            state.finish(id, &blocked, Err(ReadFailure::Project(Why::Unsupported))),
            Err(Why::Unsupported)
        ));
        assert!(!first.evidence.load(Ordering::Acquire));
        let clean = state.begin(id);
        let same = state
            .finish(id, &clean, Ok(vendor_read("0.178.0", FIRST, "first")))
            .unwrap();
        assert_eq!(same.default.as_deref(), Some("first"));
        assert!(Arc::ptr_eq(&first.evidence, &same.evidence));

        let malformed = state.begin(id);
        assert!(matches!(
            state.finish(id, &malformed, Err(Why::InvalidCatalog.into())),
            Err(Why::InvalidCatalog)
        ));
        assert!(same.evidence.load(Ordering::Acquire));
        let upgraded = state.begin(id);
        let new = state
            .finish(id, &upgraded, Ok(vendor_read("0.179.0", SECOND, "second")))
            .unwrap();
        assert_eq!(
            new.catalogue.snapshot.unwrap().fetched_at,
            Some(millis(SECOND))
        );
        assert!(state.current(id, &first.fence));

        let mut configured = vendor_read("0.179.0", SECOND, "configured");
        configured.scope.source =
            SelectedSource::Configured(PathBuf::from("fixture-configured.json"));
        configured.scope.auth_store = Some(AuthStore::Keyring);
        configured.source = Reading::Configured(Ok(Snapshot {
            rows: vec![model("configured".into(), None, None)],
            codex_image_input: HashMap::new(),
            source: Source::Configured,
            fetched_at: None,
        }));
        let configured_ticket = state.begin(id);
        let configured = state
            .finish(id, &configured_ticket, Ok(configured))
            .unwrap();
        assert_eq!(configured.default.as_deref(), Some("configured"));
        assert!(new.evidence.load(Ordering::Acquire));
        let back = state.begin(id);
        let vendor = state
            .finish(id, &back, Ok(vendor_read("0.179.0", SECOND, "second")))
            .unwrap();
        assert_eq!(vendor.default.as_deref(), Some("second"));
        assert!(configured.evidence.load(Ordering::Acquire));
        assert!(state.current(id, &first.fence));
    }

    #[test]
    fn overlapping_cold_and_updated_reads_keep_newest_evidence() {
        let mut state = State::default();
        let id = "fixture";
        let cold_a = state.begin(id);
        let cold_b = state.begin(id);
        let cold = state
            .finish(id, &cold_b, Ok(vendor_read("0.179.0", FIRST, "first")))
            .unwrap();
        let shared = state
            .finish(id, &cold_a, Ok(vendor_read("0.179.0", FIRST, "first")))
            .unwrap();
        assert_eq!(shared.default.as_deref(), Some("first"));
        assert!(Arc::ptr_eq(&cold.evidence, &shared.evidence));

        let old = state.begin(id);
        let update_a = state.begin(id);
        let update_b = state.begin(id);
        let update = state
            .finish(id, &update_a, Ok(vendor_read("0.179.0", SECOND, "second")))
            .unwrap();
        let coalesced = state
            .finish(id, &update_b, Ok(vendor_read("0.179.0", SECOND, "second")))
            .unwrap();
        assert_eq!(coalesced.default.as_deref(), Some("second"));
        assert!(cold.evidence.load(Ordering::Acquire));
        assert!(state.current(id, &cold.fence));
        assert!(Arc::ptr_eq(&update.evidence, &coalesced.evidence));
        let late = state
            .finish(id, &old, Ok(vendor_read("0.179.0", FIRST, "first")))
            .unwrap();
        assert_eq!(late.default.as_deref(), Some("second"));
        assert_eq!(
            late.catalogue.snapshot.unwrap().fetched_at,
            Some(millis(SECOND))
        );
        assert!(late.evidence.load(Ordering::Acquire));
        let superseded = state.begin(id);
        assert!(matches!(
            state.finish(id, &superseded, Err(ReadFailure::Superseded)),
            Err(Why::InvalidCatalog)
        ));
        assert!(!update.evidence.load(Ordering::Acquire));

        let late = state.begin(id);
        state.0.get_mut(id).unwrap().invalidate(millis(SECOND));
        assert!(matches!(
            state.finish(id, &late, Ok(vendor_read("0.179.0", SECOND, "second"))),
            Err(Why::AuthRequired)
        ));
        assert!(update.evidence.load(Ordering::Acquire));
        let changed = state.begin(id);
        let stale = state
            .finish(id, &changed, Ok(vendor_read("0.179.0", SECOND, "second")))
            .unwrap();
        assert_eq!(stale.catalogue.error, Some(Why::AuthRequired));
        let fresh = state.begin(id);
        let fresh = state
            .finish(
                id,
                &fresh,
                Ok(vendor_read(
                    "0.179.0",
                    "2026-12-21T14:02:00Z",
                    "new-binding",
                )),
            )
            .unwrap();
        assert_eq!(fresh.default.as_deref(), Some("new-binding"));
        assert!(!fresh.evidence.load(Ordering::Acquire));

        let pending = state.begin(id);
        let changed = state.begin(id);
        let mut observed = vendor_read("0.179.0", "2026-12-21T14:02:00Z", "new-binding");
        observed.scope.binding.identity = Some("changed-account-binding".into());
        let changed = state.finish(id, &changed, Ok(observed)).unwrap();
        assert_eq!(changed.catalogue.error, Some(Why::AuthRequired));
        assert!(fresh.evidence.load(Ordering::Acquire));
        assert!(!state.current(id, &fresh.fence));
        assert!(matches!(
            state.finish(
                id,
                &pending,
                Ok(vendor_read(
                    "0.179.0",
                    "2026-12-21T14:02:00Z",
                    "new-binding"
                ))
            ),
            Err(Why::AuthRequired)
        ));
    }

    #[test]
    fn passive_version_miss_leaves_pending_cold_and_upgrade_reads_eligible() {
        let id = "fixture";
        for previous_version in [None, Some("0.178.0")] {
            let mut state = State::default();
            let previous = previous_version.map(|version| {
                let ticket = state.begin(id);
                state
                    .finish(id, &ticket, Ok(vendor_read(version, FIRST, "old-model")))
                    .unwrap()
            });
            let foreground = state.begin(id);
            let version = catalogue_version(None, true, || {
                let settled = state.0[id].settled;
                let evidence = state.0[id].evidence.clone();
                let passive = state.begin(id);
                let miss =
                    catalogue_version(None, false, || panic!("passive read tried to qualify"))
                        .expect_err("passive read has no observed version");
                assert!(matches!(miss, ReadFailure::UnobservedVersion));
                assert!(matches!(
                    state.finish(id, &passive, Err(miss)),
                    Err(Why::Unsupported)
                ));
                assert_eq!(state.0[id].settled, settled);
                assert!(Arc::ptr_eq(&evidence, &state.0[id].evidence));
                assert!(!evidence.load(Ordering::Acquire));
                Ok("0.179.0".to_owned())
            })
            .unwrap();
            let published = state
                .finish(
                    id,
                    &foreground,
                    Ok(vendor_read(&version, SECOND, "new-model")),
                )
                .unwrap();
            assert!(matches!(
                state.0[id].scope.as_ref().map(|scope| &scope.source),
                Some(SelectedSource::Vendor(_, version)) if version == "0.179.0"
            ));
            assert_eq!(published.default.as_deref(), Some("new-model"));
            assert_eq!(
                published.catalogue.snapshot.unwrap().fetched_at,
                Some(millis(SECOND))
            );
            assert!(!published.evidence.load(Ordering::Acquire));
            if let Some(previous) = previous {
                assert!(previous.evidence.load(Ordering::Acquire));
            }
        }
        assert!(matches!(
            catalogue_version(None, true, || Err(Why::Unsupported)),
            Err(ReadFailure::Source(Why::Unsupported))
        ));
    }

    #[test]
    fn changed_cache_revision_refuses_a_pending_foreground_observation() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let path = root.path().join(CACHE_FILE);
        fs::write(
            &path,
            cache("0.178.0", FIRST, json!([row("old-model")])).to_string(),
        )
        .unwrap();
        let mut observed = CatalogueFiles::default();
        watch_file(Some(&mut observed), paths, &path, true).unwrap();
        let mut state = State::default();
        let id = "fixture";
        let initial = state.begin(id);
        let previous = state
            .finish_observed(
                id,
                &initial,
                Ok(vendor_read("0.178.0", FIRST, "old-model")),
                &observed,
                paths,
            )
            .unwrap();
        let foreground = state.begin(id);
        let stale = vendor_read("0.178.0", FIRST, "old-model");
        let replacement = root.path().join("cache-replacement.json");
        fs::write(
            &replacement,
            cache("0.179.0", SECOND, json!([row("replacement-model")])).to_string(),
        )
        .unwrap();
        fs::rename(replacement, &path).unwrap();

        observed.codex = Some(previous.evidence.clone());
        assert!(!observed.is_current(paths));
        assert!(matches!(
            state.finish_observed(id, &foreground, Ok(stale), &observed, paths),
            Err(Why::InvalidCatalog)
        ));
        assert_eq!(state.0[id].settled, initial.order);
        assert_eq!(state.0[id].default.as_deref(), Some("old-model"));

        let mut observed = CatalogueFiles::default();
        watch_file(Some(&mut observed), paths, &path, true).unwrap();
        let current = state.begin(id);
        let published = state
            .finish_observed(
                id,
                &current,
                Ok(vendor_read("0.179.0", SECOND, "replacement-model")),
                &observed,
                paths,
            )
            .unwrap();
        assert_eq!(published.default.as_deref(), Some("replacement-model"));
        assert!(previous.evidence.load(Ordering::Acquire));
        assert!(!published.evidence.load(Ordering::Acquire));
    }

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
        state.begin("fixture");
        let mut files = CatalogueFiles {
            codex: Some(state.0["fixture"].evidence.clone()),
            ..Default::default()
        };
        state.invalidate("fixture");
        let temp = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(temp.path())).unwrap();
        assert!(!files.is_current(platform.paths.as_ref()));
        files.codex = Some(state.0["fixture"].evidence.clone());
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
            state.finish("fixture", &previous, Err(Why::SourceFailed.into())),
            Err(Why::AuthRequired)
        ));
        assert!(!Arc::ptr_eq(&previous.fence, &state.begin("fixture").fence));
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
