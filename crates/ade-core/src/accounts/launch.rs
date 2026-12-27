//! Resolve bindings before spawning, then revalidate them at terminal admission.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Mutex,
};

use super::{Result, detection, get, invalid, select, store_error, unusable};
use crate::{
    store::{AccountRecord, Store},
    supervisor::Service,
    wire::{
        accounts::{
            Account, AccountBinding, AccountClient, AccountKind, HomeLocation, HomeOrigin,
            ResolveArgs, ResolvedBy, SignInState,
        },
        common::{ErrorCode, Principal},
    },
};
use ade_platform::{Environment, Stage};

pub(crate) const CLAUDE_OVERRIDES: &[&str] = &[
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_PROFILE",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];
pub(crate) const CODEX_OVERRIDES: &[&str] = &["CODEX_API_KEY", "CODEX_ACCESS_TOKEN"];
/// The one runtime directory of every ADE-created Qwen home (accounts.md 3.2, 5.5).
pub(crate) const QWEN_RUNTIME_VARIABLE: &str = "QWEN_RUNTIME_DIR";
const QWEN_RUNTIME_FOLDER: &str = "qwen_code-runtime";
/// The state database folder every ADE-created Codex home names (accounts.md 2.4, 3.2).
pub(crate) const CODEX_SQLITE_VARIABLE: &str = "CODEX_SQLITE_HOME";
const CODEX_STORE_FOLDER: &str = "codex-shared";
/// The folders of the shared Codex store that a created home links to (accounts.md 2.4).
pub(crate) const CODEX_LINKED: [&str; 2] = ["sessions", "archived_sessions"];
const CODEX_SQLITE_FOLDER: &str = "sqlite";
/// The store's list of the homes that were made with its links, one empty folder per account id
/// (accounts.md 2.4): a home made before the store is not on it.
const CODEX_HOMES_FOLDER: &str = "homes";

/// An account whose sessions stay wherever the owner's environment and the client's own rules put
/// them: every Qwen or Codex home that ADE did not create (accounts.md 5.5). A move from or to
/// such a home is refused from here. A Codex home that ADE made before the shared store has real
/// folders and is plain too; that check needs the file system and is the Codex move's own, which
/// is held (accounts.md 5.1).
pub(crate) fn plain_home(account: &Account) -> bool {
    matches!(
        account.client,
        AccountClient::QwenCode | AccountClient::Codex
    ) && account.home.origin != HomeOrigin::Created
}

pub(crate) fn is_account_variable(name: &str) -> bool {
    AccountClient::ALL
        .into_iter()
        .filter_map(AccountClient::home_variable)
        .chain(CLAUDE_OVERRIDES.iter().copied())
        .chain(CODEX_OVERRIDES.iter().copied())
        .chain([QWEN_RUNTIME_VARIABLE, CODEX_SQLITE_VARIABLE])
        .any(|variable| variable.eq_ignore_ascii_case(name))
}

pub(super) fn apply_environment(env: &mut Environment, row: &AccountRecord) {
    if let Some(variable) = row.account.client.home_variable() {
        if row.account.home.location == HomeLocation::ClientDefault {
            env.remove(OsStr::new(variable));
        } else {
            env.set(variable, row.canonical.as_path().as_os_str());
        }
    }
    if row.account.kind == AccountKind::Subscription {
        let overrides = match row.account.client {
            AccountClient::ClaudeCode => CLAUDE_OVERRIDES,
            AccountClient::Codex => CODEX_OVERRIDES,
            _ => &[],
        };
        for variable in overrides {
            env.remove(OsStr::new(variable));
        }
    }
}

fn validate_sign_in(row: &AccountRecord) -> Result<()> {
    let reason = match row.account.sign_in.state {
        SignInState::SignedOut => Some("signed_out"),
        SignInState::Expired => Some("expired"),
        _ => None,
    };
    if let Some(reason) = reason {
        return Err(unusable(&row.account.id, reason));
    }
    Ok(())
}

fn skip_unusable(binding: &AccountBinding, code: ErrorCode) -> bool {
    binding.resolved_by != ResolvedBy::Explicit
        && matches!(code, ErrorCode::AccountUnusable | ErrorCode::NotFound)
}

impl Service {
    /// A caller's binding is always explicit. An omitted respawn field keeps the
    /// previous generation's bindings, including their original provenance.
    pub(crate) fn shell_bindings(
        &self,
        store: &Store,
        project: Option<&str>,
        explicit: Option<&[AccountBinding]>,
        previous: Option<Vec<AccountBinding>>,
    ) -> Result<Vec<AccountBinding>> {
        let live = store.registered_accounts().map_err(store_error)?;
        let mut bindings = Vec::new();
        for choice in explicit.unwrap_or_default() {
            if bindings
                .iter()
                .any(|binding: &AccountBinding| binding.client == choice.client)
            {
                return Err(invalid("/args/accounts", "duplicate_client"));
            }
            bindings.push(AccountBinding {
                resolved_by: ResolvedBy::Explicit,
                ..choice.clone()
            });
        }
        if let Some(previous) = previous {
            if explicit.is_none() {
                return Ok(previous);
            }
            return Ok(bindings);
        }
        for client in AccountClient::ALL {
            if bindings.iter().any(|binding| binding.client == client)
                || !live.iter().any(|row| row.account.client == client)
            {
                continue;
            }
            let selected = select(
                store,
                &ResolveArgs {
                    client,
                    account_id: None,
                    role_id: None,
                    project_id: project.map(str::to_owned),
                },
            );
            let (account_id, resolved_by) = match selected {
                Err(error) if error.code == ErrorCode::NoAccount => continue,
                result => result?,
            };
            bindings.push(AccountBinding {
                client,
                account_id,
                resolved_by,
            });
        }
        Ok(bindings)
    }

    pub(crate) fn refresh_shell_bindings(
        &self,
        store: &Mutex<Store>,
        env: &Environment,
        bindings: &[AccountBinding],
        principal: &Principal,
    ) -> Result<()> {
        if bindings
            .iter()
            .any(|binding| binding.client == AccountClient::OpenCode2)
        {
            super::versions::opencode_program(
                self,
                env,
                Some(super::model_catalog::CODEX_VERSION_BUDGET),
            );
        }
        let rows = {
            let store = store.lock().expect("store poisoned");
            bindings
                .iter()
                .filter_map(|binding| match self.bound_account(&store, env, binding) {
                    Err(error) if skip_unusable(binding, error.code) => None,
                    result => Some(result.map(|row| (binding, row))),
                })
                .collect::<Result<Vec<_>>>()?
        };
        for (binding, row) in rows {
            match self.refresh_before_launch(row, Some(principal)) {
                Err(error) if skip_unusable(binding, error.code) => {}
                result => result?,
            }
        }
        Ok(())
    }

    pub(crate) fn apply_bindings(
        &self,
        store: &Store,
        env: &mut Environment,
        bindings: Vec<AccountBinding>,
        signing_in: bool,
    ) -> Result<Vec<AccountBinding>> {
        let mut applied = Vec::with_capacity(bindings.len());
        for binding in bindings {
            let result = if signing_in {
                self.sign_in_account(store, &binding.account_id)
            } else {
                self.bound_account(store, env, &binding).and_then(|row| {
                    validate_sign_in(&row)?;
                    Ok(row)
                })
            };
            let result = result.and_then(|row| self.apply_account_environment(env, &row));
            match result {
                Err(error) if skip_unusable(&binding, error.code) => {
                    let reason = if error.code == ErrorCode::NotFound {
                        "account_removed"
                    } else {
                        error.details["reason"].as_str().unwrap_or("unknown")
                    };
                    let tag = serde_json::json!({
                        "account_id": binding.account_id, "reason": reason,
                    });
                    self.platform.trace.emit(
                        &tag.to_string(),
                        None,
                        Stage::Core("account.binding_skipped"),
                    );
                    continue;
                }
                result => result?,
            };
            applied.push(binding);
        }
        Ok(applied)
    }

    pub(crate) fn apply_account_environment(
        &self,
        env: &mut Environment,
        row: &AccountRecord,
    ) -> Result<()> {
        let runtime = self.qwen_runtime(&row.account)?;
        let sqlite = self.codex_sqlite(row)?;
        apply_environment(env, row);
        if let Some(runtime) = runtime {
            env.set(QWEN_RUNTIME_VARIABLE, runtime.as_os_str());
        }
        if let Some(sqlite) = sqlite {
            env.set(CODEX_SQLITE_VARIABLE, sqlite.as_os_str());
        }
        Ok(())
    }

    /// The presence check of a Qwen account before a role starts on it, when the stored check is
    /// older than the freshness period (accounts.md 1.5), run before the launch resolves the
    /// account so that the resolution reads the current state. A failure to pick or read the
    /// account is the resolution's to report.
    pub(crate) fn refresh_role_account(&self, args: &ResolveArgs) {
        if args.client != AccountClient::QwenCode {
            return;
        }
        let Some(store) = self.store_handle() else {
            return;
        };
        let row = {
            let store = store.lock().expect("store poisoned");
            select(&store, args).and_then(|(id, _)| get(&store, &id))
        };
        // A row of another client is the resolution's to refuse (`client_mismatch`), and a probe
        // of it would run that vendor's check and publish its change for a refused request.
        if let Ok(row) = row
            && row.account.client == args.client
            && self.refresh_before_launch(row, None).is_err()
        {
            self.trace("account.sign_in_check_failed");
        }
    }

    /// The shared runtime directory of an ADE-created Qwen home, made ready: private, and below
    /// ADE's accounts folder. `None` for any other account, whose launch leaves the variable
    /// to the owner (accounts.md 3.2).
    pub(crate) fn qwen_runtime(&self, account: &Account) -> Result<Option<PathBuf>> {
        if account.client != AccountClient::QwenCode || plain_home(account) {
            return Ok(None);
        }
        self.ensure_qwen_runtime()
            .map(Some)
            .map_err(|_| unusable(&account.id, "runtime_unavailable"))
    }

    pub(crate) fn ensure_qwen_runtime(
        &self,
    ) -> std::result::Result<PathBuf, ade_platform::PlatformError> {
        let paths = &self.platform.paths;
        let root = self.accounts_dir();
        let runtime = root.join(QWEN_RUNTIME_FOLDER);
        for directory in [&root, &runtime] {
            paths.ensure_private_dir(directory)?;
        }
        Ok(paths.canonicalize(&runtime)?.as_path().to_owned())
    }

    /// Puts the shared runtime directory in the launch environment of a Qwen role's account
    /// (accounts.md 3.2): the agent adapter reads the variable like the client does.
    pub(crate) fn apply_qwen_runtime(&self, env: &mut Environment, account_id: &str) -> Result<()> {
        let store = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let row = get(&store.lock().expect("store poisoned"), account_id)?;
        self.require_account_home(&row)?;
        self.set_qwen_runtime(env, &row.account)
    }

    /// `apply_qwen_runtime` for an account already read, for a caller that
    /// holds the store.
    pub(crate) fn set_qwen_runtime(&self, env: &mut Environment, account: &Account) -> Result<()> {
        if let Some(runtime) = self.qwen_runtime(account)? {
            env.set(QWEN_RUNTIME_VARIABLE, runtime.as_os_str());
        }
        Ok(())
    }

    /// The shared Codex store of ADE-created homes, made ready: private, below ADE's accounts
    /// folder, and with the three folders of accounts.md 2.4. Returns the store's canonical path.
    pub(crate) fn ensure_codex_store(
        &self,
    ) -> std::result::Result<PathBuf, ade_platform::PlatformError> {
        let paths = &self.platform.paths;
        let root = self.accounts_dir();
        let store = root.join(CODEX_STORE_FOLDER);
        paths.ensure_private_dir(&root)?;
        paths.ensure_private_dir(&store)?;
        for folder in CODEX_LINKED.into_iter().chain([CODEX_SQLITE_FOLDER]) {
            paths.ensure_private_dir(&store.join(folder))?;
        }
        Ok(paths.canonicalize(&store)?.as_path().to_owned())
    }

    /// Links the two session folders of a new Codex home to the shared store and lists the home
    /// among the store's homes (accounts.md 2.4).
    pub(crate) fn link_codex_home(
        &self,
        home: &Path,
        account_id: &str,
    ) -> std::result::Result<(), ade_platform::PlatformError> {
        let store = self.ensure_codex_store()?;
        for folder in CODEX_LINKED {
            self.platform
                .paths
                .link_directory(&store.join(folder), &home.join(folder))?;
        }
        let homes = store.join(CODEX_HOMES_FOLDER);
        self.platform.paths.ensure_private_dir(&homes)?;
        self.platform
            .paths
            .ensure_private_dir(&homes.join(account_id))
    }

    /// Whether the account is a Codex home that was made with the store's links: it is on the
    /// store's list, or one of its session folders is a link, so a list entry lost with a
    /// restore does not make a home with links an old one. A home made before the store has
    /// neither and keeps its own folders; any other account is not the store's either. `Err`:
    /// the list cannot be read for a reason other than the entry being absent.
    fn codex_store_home(&self, row: &AccountRecord) -> std::result::Result<bool, ()> {
        let account = &row.account;
        if account.client != AccountClient::Codex || account.home.origin != HomeOrigin::Created {
            return Ok(false);
        }
        let homes = self
            .accounts_dir()
            .join(CODEX_STORE_FOLDER)
            .join(CODEX_HOMES_FOLDER);
        match std::fs::symlink_metadata(homes.join(&account.id)) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(()),
        }
        // ADE-49: an entry under a file is "not a folder" on Linux and macOS but "not found" on
        // Windows, so an absent entry counts as absent only when the list itself is a folder or
        // is not there at all (accounts.md 3.2).
        match std::fs::metadata(&homes) {
            Ok(meta) if meta.is_dir() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(()),
        }
        Ok(CODEX_LINKED.into_iter().any(|folder| {
            std::fs::symlink_metadata(row.canonical.as_path().join(folder))
                .is_ok_and(|meta| meta.file_type().is_symlink())
        }))
    }

    /// Both session links of a store home resolve to the shared folders: a link that is gone,
    /// dangling or replaced by a folder is a damaged home, not an old one.
    fn codex_links_intact(&self, row: &AccountRecord) -> bool {
        let paths = &self.platform.paths;
        let store = self.accounts_dir().join(CODEX_STORE_FOLDER);
        CODEX_LINKED.into_iter().all(|folder| {
            let link = row.canonical.as_path().join(folder);
            std::fs::symlink_metadata(&link).is_ok_and(|meta| meta.file_type().is_symlink())
                && matches!(
                    (paths.canonicalize(&link), paths.canonicalize(&store.join(folder))),
                    (Ok(linked), Ok(shared)) if linked == shared
                )
        })
    }

    /// The shared state database folder of an ADE-created Codex home that was made with the
    /// store's links, made ready; `None` for any other account, whose launch leaves the variable
    /// to the owner (accounts.md 3.2). A store home with a link missing, dangling or replaced is
    /// refused with `store_unavailable`: it would otherwise run on its own database and split
    /// the history.
    pub(crate) fn codex_sqlite(&self, row: &AccountRecord) -> Result<Option<PathBuf>> {
        if row.account.client == AccountClient::Codex {
            self.require_account_home(row)?;
        }
        let unavailable = || unusable(&row.account.id, "store_unavailable");
        if !self.codex_store_home(row).map_err(|()| unavailable())? {
            return Ok(None);
        }
        if !self.codex_links_intact(row) {
            return Err(unavailable());
        }
        self.ensure_codex_store()
            .map(|store| Some(store.join(CODEX_SQLITE_FOLDER)))
            .map_err(|_| unavailable())
    }

    /// Puts the shared database folder in the launch environment of a Codex role's account
    /// (accounts.md 3.2): the agent adapter reads the variable like the client does.
    pub(crate) fn apply_codex_store(&self, env: &mut Environment, account_id: &str) -> Result<()> {
        let store = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let row = get(&store.lock().expect("store poisoned"), account_id)?;
        self.set_codex_store(env, &row)
    }

    pub(crate) fn set_codex_store(&self, env: &mut Environment, row: &AccountRecord) -> Result<()> {
        if let Some(sqlite) = self.codex_sqlite(row)? {
            env.set(CODEX_SQLITE_VARIABLE, sqlite.as_os_str());
        }
        Ok(())
    }

    fn bound_account(
        &self,
        store: &Store,
        env: &Environment,
        binding: &AccountBinding,
    ) -> Result<AccountRecord> {
        super::require_launch_available(binding.client, "terminal.account")?;
        let row = get(store, &binding.account_id)?;
        if row.account.client != binding.client {
            return Err(invalid("/args/accounts", "client_mismatch"));
        }
        let installed = if binding.client == AccountClient::OpenCode2 {
            super::versions::opencode_program(self, env, None).is_some()
        } else {
            detection::program(&self.platform, binding.client, env).is_some()
        };
        if !installed {
            return Err(unusable(&binding.account_id, "client_not_installed"));
        }
        self.require_account_home(&row)?;
        Ok(row)
    }
}

impl Service {
    pub(crate) fn history_session_allowed(
        &self,
        store: &Store,
        client: AccountClient,
        session: &str,
    ) -> Result<bool> {
        let Some(id) = store
            .history_session_account(client, session)
            .map_err(store_error)?
        else {
            return Ok(true);
        };
        Ok(store.account(&id).map_err(store_error)?.is_some_and(|row| {
            row.account.client == client && self.check_account_home(&row).is_ok()
        }))
    }

    /// Resolve shared history without provisioning folders during discovery.
    pub(crate) fn shared_history(&self, row: &AccountRecord) -> Option<PathBuf> {
        self.require_account_home(row).ok()?;
        let folder = match row.account.client {
            AccountClient::Codex
                if self.codex_store_home(row).ok()? && self.codex_links_intact(row) =>
            {
                CODEX_STORE_FOLDER
            }
            AccountClient::QwenCode if !plain_home(&row.account) => QWEN_RUNTIME_FOLDER,
            _ => return None,
        };
        Some(self.accounts_dir().join(folder))
    }

    /// A plain transcript lookup must not read through a known broken registration.
    /// An independently verified account can still use its own or shared history.
    pub(crate) fn plain_history_allowed(
        &self,
        accounts: &[AccountRecord],
        client: AccountClient,
        home: &Path,
    ) -> bool {
        let paths = self.platform.paths.as_ref();
        let canonical = paths.canonicalize(home).ok();
        let file_id = paths.file_id(home).ok();
        !accounts.iter().any(|row| {
            let same_identity = file_id.as_ref() == Some(&row.file_id);
            if row.profile_retired && same_identity {
                return true;
            }
            if row.account.client != client || (row.removed_at.is_some() && !row.profile_retired) {
                return false;
            }
            let registered_path = Path::new(&row.account.home.path);
            let same_path = registered_path == home
                || row.canonical.as_path() == home
                || canonical.as_ref() == Some(&row.canonical)
                || (canonical.is_some() && paths.canonicalize(registered_path).ok() == canonical);
            if row.profile_retired {
                return same_path && file_id.is_none();
            }
            (same_path || same_identity) && self.check_account_home(row).is_err()
        })
    }
}

impl AccountRecord {
    /// Recheck the recorded identity after selection. Only ADE-managed storage may
    /// extend a writable home. An inherited runtime or SQLite setting is not a grant.
    pub fn sandbox_storage(
        &self,
        paths: &dyn ade_platform::Paths,
        env: &Environment,
        shared_history: Option<&Path>,
    ) -> std::io::Result<Vec<PathBuf>> {
        let moved = || std::io::Error::other("The selected client home or shared storage changed");
        let home = self.canonical.as_path();
        if !paths
            .file_id(home)
            .is_ok_and(|id| id.same_object(&self.file_id))
            || paths
                .canonicalize(Path::new(&self.account.home.path))
                .ok()
                .as_ref()
                != Some(&self.canonical)
        {
            return Err(moved());
        }
        let mut grants = vec![home.to_owned()];
        let Some(store) = shared_history else {
            return Ok(grants);
        };
        // An ancestor such as XDG_DATA_HOME can be a link. The managed
        // directory itself must still be a directory, as at provisioning.
        if !store.symlink_metadata()?.is_dir() {
            return Err(moved());
        }
        let store = store.canonicalize()?;
        let (key, runtime) = match self.account.client {
            AccountClient::Codex => {
                for name in CODEX_LINKED {
                    let expected = store.join(name);
                    if home.join(name).canonicalize()? != expected {
                        return Err(moved());
                    }
                    grants.push(expected);
                }
                (CODEX_SQLITE_VARIABLE, store.join(CODEX_SQLITE_FOLDER))
            }
            AccountClient::QwenCode => (QWEN_RUNTIME_VARIABLE, store),
            _ => return Err(moved()),
        };
        if env.get(OsStr::new(key)) != Some(runtime.as_os_str()) {
            return Err(moved());
        }
        grants.push(runtime);
        Ok(grants)
    }
}

#[test]
fn sandbox_storage_checks_canonical_managed_history_and_runtime() {
    use std::fs;
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let paths = ade_platform::fake::test_paths(&root, "storage").unwrap();
    let data = root.join("data");
    let alias = root.join("alias");
    fs::create_dir(&data).unwrap();
    paths.link_directory(&data, &alias).unwrap();
    for (client, folder, variable) in [
        (
            AccountClient::Codex,
            CODEX_STORE_FOLDER,
            CODEX_SQLITE_VARIABLE,
        ),
        (
            AccountClient::QwenCode,
            QWEN_RUNTIME_FOLDER,
            QWEN_RUNTIME_VARIABLE,
        ),
    ] {
        let home = root.join("homes").join(folder);
        let store = data.join(folder);
        fs::create_dir_all(&home).unwrap();
        fs::create_dir(&store).unwrap();
        let mut record = super::new_account(
            client,
            "fixture".into(),
            AccountKind::Subscription,
            super::Home {
                path: home.to_str().unwrap().to_owned(),
                canonical: paths.canonicalize(&home).unwrap(),
                file_id: paths.file_id(&home).unwrap(),
                location: HomeLocation::Ade,
            },
            1,
        );
        record.account.home.origin = HomeOrigin::Created;
        let mut expected = vec![home.clone()];
        let runtime = if client == AccountClient::Codex {
            for name in CODEX_LINKED {
                fs::create_dir(store.join(name)).unwrap();
                paths
                    .link_directory(&store.join(name), &home.join(name))
                    .unwrap();
                expected.push(store.join(name));
            }
            let sqlite = store.join(CODEX_SQLITE_FOLDER);
            fs::create_dir(&sqlite).unwrap();
            sqlite
        } else {
            store
        };
        let mut env = Environment::new();
        env.set(variable, &runtime);
        expected.push(runtime);
        let grants = |env: &Environment| {
            record.sandbox_storage(paths.as_ref(), env, Some(&alias.join(folder)))
        };
        assert_eq!(grants(&env).unwrap(), expected);
        env.set(variable, &root);
        assert!(grants(&env).is_err());
        env.set(variable, expected.last().unwrap());
        if client == AccountClient::QwenCode {
            let managed = data.join(folder);
            let redirected = managed.with_extension("redirected");
            fs::rename(&managed, &redirected).unwrap();
            paths.link_directory(&redirected, &managed).unwrap();
            env.set(variable, &redirected);
            assert!(grants(&env).is_err());
            fs::remove_file(&managed).unwrap();
            fs::rename(&redirected, &managed).unwrap();
            env.set(variable, expected.last().unwrap());
        }
        fs::rename(&home, home.with_extension("old")).unwrap();
        fs::create_dir(&home).unwrap();
        assert!(grants(&env).is_err());
    }
}
