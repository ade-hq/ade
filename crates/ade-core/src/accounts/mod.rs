//! Accounts registry and launch resolution (accounts.md sections 1–3).

pub(crate) mod agy_usage;
pub(crate) mod billing_route;
mod claude_introduction;
mod claude_key;
pub(crate) mod claude_question;
pub(crate) mod claude_usage;
pub mod codex;
#[allow(
    dead_code,
    reason = "The reset service awaits its approved IPC and schema join"
)]
mod codex_reset;
pub(crate) mod departure;
mod detection;
pub(crate) mod display_limits;
pub(crate) mod extra_usage;
pub(crate) mod gate;
mod generator;
mod generator_choices;
mod home_binding;
#[cfg(test)]
mod home_settle_tests;
pub(crate) mod icons;
pub(crate) mod import;
pub(crate) mod install;
mod key_store;
mod keys;
mod launch;
pub(crate) mod limit_policy;
pub(crate) mod model_catalog;
mod models;
#[cfg(test)]
mod own_home_tests;
mod own_skills;
mod plan_editor;
mod profile_recovery;
mod spending;
pub(crate) use launch::{
    CLAUDE_OVERRIDES, CODEX_OVERRIDES, CODEX_SQLITE_VARIABLE, QWEN_RUNTIME_VARIABLE,
    is_account_variable, plain_home,
};
pub(crate) use models::{model_id, valid_effort};
pub(crate) use profile_recovery::ProfileRoleChoice;
pub(crate) mod limits;
pub(crate) mod moves;
mod pace;
pub(crate) mod probe;
mod projection;
pub(crate) mod qwen_console;
pub(crate) mod recovery_payer;
pub(crate) mod restore_proof;
pub mod scan;
use home_binding::HomeBindingError;
use probe::vendor_output;
mod sign_in;
pub(crate) mod sign_in_mark;
mod versions;
pub(crate) mod whole_run;
pub(crate) use sign_in::{SIGN_IN_MARK, is_account_login};

use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ade_platform::{CanonicalPath, Environment, FileId, PlatformError};
use serde_json::json;
use uuid::Uuid;

use crate::{
    ipc::{Fault, Receipt, error, internal, not_found, object, operation_view},
    store::{
        AccountRecord, Change, Completion, OperationLookup, OperationProgress, OperationTarget,
        Store, StoreError,
    },
    supervisor::{Service, now, timestamp},
    wire::{
        JsonObject,
        accounts::{
            Account, AccountBinding, AccountClient, AccountHome, AccountKind, AccountOverage,
            AccountProjectResult, AccountProjectSettings, AccountResult, CreateArgs, DetectArgs,
            DetectResult, HomeLocation, HomeOrigin, HomeState, ListResult, Projection,
            RegisterArgs, RegisterOutcome, RegisterResult, RemoveResult, ResolveArgs,
            ResolveResult, ResolvedBy, SetDefaultResult, SignInState, UpdateArgs,
        },
        common::{Error, ErrorCode, Principal},
        events::SubscriptionData,
        terminals::Survivors,
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

pub(crate) mod unknown_limit;

pub(crate) struct Registry {
    pub(crate) vendor_timeout: Duration,
    pub(crate) limits: limits::Policy,
    pub(crate) unknown_limits: unknown_limit::Offers,
    pub(crate) moves: moves::Policy,
    // The latest install of each client (accounts.md 2.7), in memory.
    pub(crate) installs: install::Installs,
    // The folders in which Claude Code runs now for a reading or a check (accounts.md 1.5).
    pub(crate) folders: Arc<whole_run::Folders>,
    pub(crate) proofs: claude_question::Proofs,
    restore_proofs: restore_proof::RestoreProofs,
    pub(crate) answers: claude_question::Answers,
    imports: import::Previews,
    profile_reviews: profile_recovery::Reviews,
    homes: home_binding::Homes,
    generator: generator_choices::Choices,
    // The journal is instance-local, so remember the last observed state in the same scope.
    observed: Mutex<HashMap<String, SeenHome>>,
    // The last scan for homes (accounts.md 2.2): reused for `scan_reuse`, and
    // always the list `account.probe_home` accepts paths from.
    scan: Mutex<Option<ScanMemory>>,
    versions: versions::Cache,
    pub(crate) model_catalogs: model_catalog::Catalogs,
    key_mutation: Mutex<()>,
    key_access: Mutex<keys::KeyAccess>,
    #[cfg(feature = "test-loopback")]
    pub(crate) key_cleanup_delays: std::sync::OnceLock<[Duration; 4]>,
    pub(crate) projections: projection::Projections,
}

/// What a page shows of a folder besides what the record stores.
#[derive(Eq, PartialEq)]
struct SeenHome {
    state: HomeState,
    changed: bool,
    signed_in_as: Option<String>,
    antigravity_google_cloud: bool,
}

impl SeenHome {
    const USABLE: Self = Self {
        state: HomeState::Ok,
        changed: false,
        signed_in_as: None,
        antigravity_google_cloud: false,
    };

    fn of(account: &Account) -> Self {
        Self {
            state: account.home.state,
            changed: account.home.changed,
            signed_in_as: account.home.signed_in_as.clone(),
            antigravity_google_cloud: account.antigravity_google_cloud,
        }
    }
}

/// How long a scan result answers `account.detect` without walking again.
const SCAN_REUSE: Duration = Duration::from_secs(10 * 60);

struct ScanMemory {
    at: Instant,
    roots: Vec<PathBuf>,
    result: scan::Scan,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            vendor_timeout: Duration::from_secs(15),
            limits: limits::Policy::default(),
            unknown_limits: unknown_limit::Offers::default(),
            moves: moves::Policy::default(),
            installs: install::Installs::default(),
            folders: Arc::default(),
            proofs: claude_question::Proofs::default(),
            restore_proofs: restore_proof::RestoreProofs::default(),
            answers: claude_question::Answers::default(),
            imports: import::Previews::default(),
            profile_reviews: profile_recovery::Reviews::default(),
            homes: home_binding::Homes::default(),
            generator: generator_choices::Choices::default(),
            observed: Mutex::default(),
            scan: Mutex::default(),
            versions: versions::Cache::default(),
            model_catalogs: model_catalog::Catalogs::default(),
            key_mutation: Mutex::default(),
            key_access: Mutex::default(),
            #[cfg(feature = "test-loopback")]
            key_cleanup_delays: std::sync::OnceLock::new(),
            projections: projection::Projections::default(),
        }
    }
}

struct Home {
    path: String,
    canonical: CanonicalPath,
    file_id: FileId,
    location: HomeLocation,
}

impl Service {
    /// The selected launcher, or the program found by account detection.
    fn codex_check_program(&self, env: &Environment) -> Option<PathBuf> {
        self.preferred_codex_launcher()
            .or_else(|| detection::program(&self.platform, AccountClient::Codex, env))
    }

    fn client_version_program(&self, client: AccountClient, env: &Environment) -> Option<PathBuf> {
        match client {
            AccountClient::Codex => self.codex_check_program(env),
            _ => detection::program(&self.platform, client, env),
        }
    }

    pub(crate) fn observed_client_version(&self, client: AccountClient) -> Option<String> {
        let env = self.platform.shells.base_environment(false).ok()?;
        let program = self.client_version_program(client, &env.env)?;
        self.accounts
            .versions
            .observed(self.platform.paths.as_ref(), client, &program)
    }

    /// The version of the program a start would take. One ADE has not seen yet is asked for it,
    /// with no account.
    pub(crate) fn installed_client_version(&self, client: AccountClient) -> Option<String> {
        let env = self.platform.shells.base_environment(false).ok()?.env;
        let program = self.client_version_program(client, &env)?;
        let budget = model_catalog::CODEX_VERSION_BUDGET;
        versions::verified_program(self, client, program, &env, budget)
    }

    pub(crate) fn detect_accounts(self: &Arc<Self>, args: &DetectArgs) -> Result<DetectResult> {
        let store = self.store_handle().ok_or_else(internal)?;
        let accounts = store
            .lock()
            .expect("store poisoned")
            .accounts()
            .map_err(store_error)?;
        let env = self
            .platform
            .shells
            .base_environment(false)
            .map_err(|cause| platform_error(&cause, "account.detect"))?;
        let rescan = args.rescan == Some(true);
        let roots = detection::scan_roots(self.platform.paths.home(), &env.env);
        // The projects folder and ADE's own accounts folder hold no home to
        // find (accounts.md 2.2).
        let skip = [
            self.projects_root().as_path().to_owned(),
            self.accounts_dir(),
        ];
        let walk = || {
            // Held for the walk, so a second detect waits and reuses it.
            let mut memory = self.accounts.scan.lock().expect("scan memory poisoned");
            if !rescan
                && let Some(last) = memory.as_ref()
                && last.roots == roots
                && last.at.elapsed() < SCAN_REUSE
            {
                return last.result.clone();
            }
            let result = scan::scan(&roots, &skip, scan::Limits::default());
            *memory = Some(ScanMemory {
                at: Instant::now(),
                roots: roots.clone(),
                result: result.clone(),
            });
            result
        };
        Ok(detection::detect(
            &self.platform,
            &env.env,
            &accounts,
            |client, program| versions::read(self, client, program, &env.env, rescan),
            walk,
        ))
    }

    /// Whether `canonical` is a home `account.detect` lists for `client`: its
    /// default, the one its home variable names, or one of the last scan.
    pub(crate) fn is_home_candidate(
        &self,
        client: AccountClient,
        canonical: &CanonicalPath,
    ) -> bool {
        let paths = &self.platform.paths;
        let same = |path: &Path| {
            paths
                .canonicalize(path)
                .is_ok_and(|other| &other == canonical)
        };
        let base = self.platform.shells.base_environment(false).ok();
        if client
            .owner_paths(base.as_ref().map(|base| &base.env), paths.home())
            .iter()
            .any(|path| same(path))
        {
            return true;
        }
        self.accounts
            .scan
            .lock()
            .expect("scan memory poisoned")
            .as_ref()
            .is_some_and(|memory| {
                memory
                    .result
                    .homes
                    .iter()
                    .any(|home| home.client == client && same(&home.path))
            })
    }

    pub(crate) fn list_accounts(
        &self,
        store: &Store,
        client: Option<AccountClient>,
    ) -> std::result::Result<ListResult, StoreError> {
        let mut accounts = Vec::new();
        for mut row in store
            .registered_accounts()?
            .into_iter()
            .filter(|row| client.is_none_or(|client| row.account.client == client))
        {
            if let Some(terms) = row.account.spending.as_mut() {
                store.include_spending_totals(&row.account.id, terms, now())?;
            }
            accounts.push(self.account_view(row));
        }
        Ok(ListResult {
            accounts,
            pending_key_adds: self.pending_key_adds(client),
        })
    }

    pub(crate) fn account_project(
        &self,
        store: &Store,
        project: &str,
    ) -> Result<AccountProjectResult> {
        validate_project(store, project)?;
        let settings = store.project_accounts(project).map_err(store_error)?;
        let shares = Some(self.project_shares(store, project).map_err(store_error)?);
        let plan_limits = if store
            .has_managed_account_plan(project)
            .map_err(store_error)?
        {
            let saved = store.project_account_plan(project).map_err(store_error)?;
            let at = now();
            let mut limits = Vec::new();
            for (id, entry) in gate::managed::entries(&saved.plan) {
                let row = store.account(id).map_err(store_error)?;
                let value = match &row {
                    Some(row) => gate::managed::project(
                        store,
                        row,
                        project,
                        entry,
                        at,
                        self.accounts.limits.fresh_ms,
                    ),
                    None => Ok(crate::wire::accounts::AccountPlanLimits {
                        account_id: id.into(),
                        gates: Vec::new(),
                        unavailable: Some(crate::wire::accounts::AccountPlanUnavailable::Removed),
                    }),
                };
                limits.push(value.map_err(store_error)?);
            }
            Some(limits)
        } else {
            None
        };
        Ok(AccountProjectResult {
            settings,
            shares,
            plan_limits,
        })
    }

    pub(crate) fn set_account_project(
        &self,
        store: &mut Store,
        principal: &Principal,
        settings: &AccountProjectSettings,
        knows_limit_policy: bool,
    ) -> Result<AccountProjectResult> {
        validate_project(store, &settings.project_id)?;
        if store
            .has_managed_account_plan(&settings.project_id)
            .map_err(store_error)?
        {
            return Err(error(
                ErrorCode::Conflict,
                "This project requires an account-plan client",
                false,
                json!({"state": "managed_account_plan"}),
            ));
        }
        let saved = store
            .project_accounts(&settings.project_id)
            .map_err(store_error)?;
        let changes_action = settings.auto_move != saved.auto_move;
        let mut settings = settings.clone();
        let mut seen = std::collections::HashSet::new();
        for (index, entry) in settings.allowed.iter_mut().enumerate() {
            let row = get(store, &entry.account_id)?;
            if row.profile_retired
                && !saved
                    .allowed
                    .iter()
                    .any(|entry| entry.account_id == row.account.id)
            {
                return Err(unusable(&row.account.id, "home_missing"));
            }
            let account = row.account;
            if !seen.insert(account.id) {
                return Err(invalid(
                    &format!("/args/allowed/{index}/account_id"),
                    "duplicate_account",
                ));
            }
            if entry.client.is_some_and(|client| client != account.client) {
                return Err(invalid(
                    &format!("/args/allowed/{index}/client"),
                    "client_mismatch",
                ));
            }
            entry.client = Some(account.client);
        }
        if knows_limit_policy && changes_action {
            return Err(limit_policy::legacy_switch("/args/auto_move"));
        }
        if settings != saved {
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            store
                .replace_project_accounts(&settings)
                .map_err(store_error)?;
            if changes_action {
                let project = settings.project_id.as_str();
                let policy = store.limit_policy(Some(project)).map_err(store_error)?;
                self.limit_policy_changed(store, Some(project), &policy, &[project]);
            } else {
                crate::supervisor::duty::look_again_waiting(store, |_, episode| {
                    episode.project_id == settings.project_id
                })
                .map_err(store_error)?;
            }
            self.hub.publish(
                SubscriptionData::AccountProjectUpdated {
                    settings: settings.clone(),
                },
                None,
            );
        }
        Ok(AccountProjectResult {
            settings,
            shares: None,
            plan_limits: None,
        })
    }

    /// The selection used by both account.resolve and the agent launch path.
    pub(crate) fn resolve_account(&self, args: &ResolveArgs) -> Result<ResolveResult> {
        self.resolve_account_gated(args, gate::Gates::Strict, false)
    }

    /// `Gates::Skipped` passes by the ceiling and the share: a move's rollback goes
    /// back to the account it left (accounts.md 5.4). A managed Claude launch
    /// resolves its executable separately from the account.
    pub(crate) fn resolve_account_gated(
        &self,
        args: &ResolveArgs,
        gates: gate::Gates,
        managed_claude: bool,
    ) -> Result<ResolveResult> {
        self.resolve_account_after_read(args, gates, managed_claude, None)
    }

    pub(crate) fn resolve_account_after_read(
        &self,
        args: &ResolveArgs,
        gates: gate::Gates,
        managed_claude: bool,
        prior_read: Option<gate::StartLimitCheck<'_>>,
    ) -> Result<ResolveResult> {
        require_launch_available(args.client, "account.resolve")?;
        let store = self.store_handle().ok_or_else(internal)?;
        let (id, resolved_by) = {
            let store = store.lock().expect("store poisoned");
            match select(&store, args) {
                Ok(selected) => selected,
                Err(mut refusal) => {
                    drop(store);
                    if gates.direct_press()
                        && refusal.code == ErrorCode::NoAccount
                        && refusal
                            .details
                            .get("reason")
                            .and_then(serde_json::Value::as_str)
                            == Some("no_default")
                    {
                        self.offer_full_without_default(
                            args,
                            &mut refusal,
                            prior_read.unwrap_or_default(),
                        )?;
                    }
                    return Err(refusal);
                }
            }
        };
        // The key store is asked with the store lock let go; the account is then read anew.
        self.refresh_account_key(&store, &id).map_err(store_error)?;
        let account = {
            let store = store.lock().expect("store poisoned");
            let row = get(&store, &id)?;
            if row.account.client != args.client {
                return Err(invalid("/args/account_id", "client_mismatch"));
            }
            self.require_start_key(&row)?;
            self.require_account_home(&row)?;
            let account = self.account_view(row);
            if let Some(reason) = unusable_reason(&account) {
                return Err(unusable(&id, reason));
            }
            ResolveResult {
                binding: AccountBinding {
                    client: args.client,
                    account_id: id,
                    resolved_by,
                },
                account,
                paid_elsewhere: None,
            }
        };
        if !managed_claude {
            let env = self
                .platform
                .shells
                .base_environment(false)
                .map_err(|cause| platform_error(&cause, "account.resolve"))?;
            let installed = match args.client {
                AccountClient::OpenCode2 => true,
                AccountClient::Codex => self.codex_check_program(&env.env).is_some(),
                _ => detection::program(&self.platform, args.client, &env.env).is_some(),
            };
            if !installed {
                return Err(unusable(&account.account.id, "client_not_installed"));
            }
        }
        // The owner's ceiling and the project's share come after the rule that
        // named the account, with no fall-through (accounts.md 4.4).
        if gates != gate::Gates::Skipped {
            let project = args.project_id.as_deref();
            let id = account.binding.account_id.as_str();
            self.check_start_gates_with_read(id, project, gates, prior_read.unwrap_or_default())?;
        }
        Ok(account)
    }

    /// Where no account was selected, offer a full account only if nothing can start now.
    fn offer_full_without_default(
        &self,
        args: &ResolveArgs,
        refusal: &mut Error<ErrorCode>,
        prior_read: gate::StartLimitCheck<'_>,
    ) -> Result<()> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut asked = prior_read
            .account
            .map(|id| (id.to_owned(), prior_read.fresh.map(str::to_owned)));
        loop {
            let store = handle.lock().expect("store poisoned");
            let at = now();
            let mut offers = Vec::new();
            for row in store.registered_accounts().map_err(store_error)? {
                if row.account.client != args.client
                    || row.profile_retired
                    || unusable_reason(&row.account).is_some()
                    || gate::refuse_held(&store, &row.account.id).is_err()
                {
                    continue;
                }
                let Some(found) = gate::asked_refusal(
                    self,
                    &store,
                    &row,
                    args.project_id.as_deref(),
                    at,
                    gate::Gates::Pressed,
                )
                .map_err(store_error)?
                else {
                    return Ok(());
                };
                if found.details.contains_key("confirm_full_limit") {
                    offers.push((row, found));
                }
            }
            match offers.as_mut_slice() {
                [] => {}
                [(row, offer)] => {
                    if asked.is_none() && gate::refresh_full_before_press(self, row, at) {
                        let id = row.account.id.clone();
                        drop(store);
                        let read_at = self.read_limits_for_press(&id, prior_read.wait);
                        asked = Some((id, read_at));
                        continue;
                    }
                    if let Some((id, fresh)) = &asked
                        && *id == row.account.id
                    {
                        gate::mark_full_offer_fresh(offer, fresh.as_deref());
                    }
                    gate::copy_full_offer(refusal, args.client, offer);
                }
                [(_, first), (_, second), ..] => gate::note_ambiguous_full(refusal, first, second),
            }
            return Ok(());
        }
    }

    pub(crate) fn register_account(
        &self,
        receipt: &Receipt,
        args: &RegisterArgs,
    ) -> Result<JsonObject> {
        require_launch_available(args.client, "account.register")?;
        let store = self.store_handle().ok_or_else(internal)?;
        let mut store = store.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*store)? {
            return Ok(result);
        }

        let home = self.inspect_home(&args.path, args.client, "account.register")?;
        let live = store.accounts().map_err(store_error)?;
        if let Some(row) = live.iter().find(|row| row.canonical == home.canonical) {
            if row.account.client == args.client {
                return Err(error(
                    ErrorCode::AlreadyExists,
                    "This client home is already registered",
                    false,
                    json!({"kind": "account", "id": row.account.id}),
                ));
            }
            return Err(error(
                ErrorCode::HomeTaken,
                "Another client has this home",
                false,
                json!({"account_id": row.account.id}),
            ));
        }
        if store
            .retired_profile_identity(&home.file_id)
            .map_err(store_error)?
        {
            return Err(error(
                ErrorCode::Conflict,
                "This home belongs to a retired registration",
                false,
                json!({"state": "profile_retired"}),
            ));
        }
        if own_home(args.client, home.location) {
            return Err(invalid("/args/path", "own_home"));
        }
        if args.client == AccountClient::Antigravity {
            if let Some(row) = client_default(&live, args.client)
                .or_else(|| live.iter().find(|row| row.account.client == args.client))
            {
                return Err(error(
                    ErrorCode::SingleAccountClient,
                    "Antigravity supports one account",
                    false,
                    json!({"account_id": row.account.id}),
                ));
            }
            if home.location != HomeLocation::ClientDefault {
                return Err(invalid("/args/path", "home_fixed"));
            }
        }

        let old = store
            .removed_account(args.client, &home.canonical, &home.file_id)
            .map_err(store_error)?;
        if old.as_ref().is_some_and(|row| row.account.key.is_some()) {
            return Err(invalid("/args/path", "owned_key_home"));
        }
        let origin = old
            .as_ref()
            .map_or(HomeOrigin::Adopted, |row| row.account.home.origin);
        let external = origin == HomeOrigin::Adopted
            && self.generator_hint(&live, args.client, &home).is_some();
        if external && args.projection == Some(Projection::Ade) {
            return Err(needs_confirm(json!({"path": args.path})));
        }
        let projection = if external {
            Projection::External
        } else {
            args.projection.unwrap_or(Projection::None)
        };
        let confirm = args.confirm_sole_writer == Some(true);
        if origin == HomeOrigin::Adopted && projection == Projection::Ade && !confirm {
            return Err(needs_confirm(json!({"path": args.path})));
        }

        let count = store.account_count(args.client).map_err(store_error)?;
        let at = now();
        let mut row = new_account(
            args.client,
            args.label
                .clone()
                .unwrap_or_else(|| format!("{} {}", args.client.program(), count + 1)),
            args.kind,
            home,
            at,
        );
        row.account.home.origin = origin;
        row.account.projection = projection;
        row.sole_writer_confirmed_at =
            (origin == HomeOrigin::Adopted && projection == Projection::Ade).then_some(at);
        row.set_person_overage(args.overage.unwrap_or(AccountOverage::Unknown));
        let registered = store.registered_accounts().map_err(store_error)?;
        row.account.is_default = !registered
            .iter()
            .any(|row| row.account.client == args.client)
            || args.make_default == Some(true);
        let outcome = if let Some(old) = old {
            row.account.id = old.account.id;
            row.created_at = old.created_at;
            row.account.created_at = old.account.created_at;
            row.account.limits = old.account.limits;
            if row.account.kind == AccountKind::Subscription {
                row.account.limit_ceiling_percent = old.account.limit_ceiling_percent;
            }
            RegisterOutcome::Restored
        } else {
            RegisterOutcome::Registered
        };
        let previous = clear_previous(&registered, &row, at);
        let progress = progress();
        if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
            return Ok(result);
        }
        let result = object(RegisterResult {
            account: row.account.clone(),
            outcome,
        });
        self.finish_account_write(
            &mut store,
            receipt,
            &progress,
            &result,
            &save_changes(&row, previous.as_ref()),
        )?;
        self.added(&row, previous);
        drop(store);
        self.account_registered(&row.account);
        self.follow_added_limit_account(&row.account.id);
        Ok(result)
    }

    pub(crate) fn create_account(
        &self,
        receipt: &Receipt,
        args: &CreateArgs,
    ) -> Result<JsonObject> {
        require_launch_available(args.client, "account.create")?;
        let store = self.store_handle().ok_or_else(internal)?;
        let mut store = store.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*store)? {
            return Ok(result);
        }
        if args.client == AccountClient::Antigravity {
            return Err(invalid("/args/client", "home_fixed"));
        }
        let live = store.registered_accounts().map_err(store_error)?;
        let progress = progress();
        if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
            return Ok(result);
        }
        let id = Uuid::now_v7().to_string();
        let at = now();
        let home = self.created_account_home(args.client, &id, "account.create");
        let home = match home {
            Ok(home) => home,
            Err(cause) => {
                return Err(self.fail_account_write(&mut store, receipt, &progress, cause));
            }
        };
        let mut row = new_account(args.client, args.label.clone(), args.kind, home, at);
        row.account.id = id;
        row.account.home.origin = HomeOrigin::Created;
        row.account.projection = Projection::Ade;
        row.set_person_overage(args.overage.unwrap_or(AccountOverage::Unknown));
        row.account.is_default = !live.iter().any(|row| row.account.client == args.client)
            || args.make_default == Some(true);
        let previous = clear_previous(&live, &row, at);
        let result = object(AccountResult {
            account: row.account.clone(),
        });
        self.finish_account_write(
            &mut store,
            receipt,
            &progress,
            &result,
            &save_changes(&row, previous.as_ref()),
        )?;
        self.added(&row, previous);
        drop(store);
        self.account_registered(&row.account);
        self.follow_added_limit_account(&row.account.id);
        Ok(result)
    }

    fn created_account_home(&self, client: AccountClient, id: &str, op: &str) -> Result<Home> {
        let root = self.accounts_dir();
        let parent = root.join(client.storage_name());
        let path = parent.join(id);
        for directory in [&root, &parent, &path] {
            self.platform
                .paths
                .ensure_private_dir(directory)
                .map_err(|cause| path_error(cause, directory, op))?;
        }
        // Every created Qwen home shares one runtime directory (accounts.md 2.4).
        if client == AccountClient::QwenCode {
            self.ensure_qwen_runtime()
                .map_err(|cause| path_error(cause, &root, op))?;
        }
        // Every created Codex home links its sessions to one shared store (accounts.md 2.4).
        if client == AccountClient::Codex {
            self.link_codex_home(&path, id)
                .map_err(|cause| path_error(cause, &root, op))?;
        }
        if client == AccountClient::ClaudeCode {
            let settings = path.join("settings.json");
            crate::lan::records::save_json(
                self.platform.paths.as_ref(),
                &settings,
                &json!({"idleCompaction": true, "autoCompactWindow": 400000}),
            )
            .map_err(|_| {
                path_error(
                    PlatformError::Io {
                        op: "write Claude settings",
                        source: std::io::Error::other("could not initialize Claude settings"),
                    },
                    &settings,
                    op,
                )
            })?;
        }
        self.inspect_home(&path.to_string_lossy(), client, op)
    }

    pub(crate) fn update_account(
        &self,
        store: &Mutex<Store>,
        principal: &Principal,
        args: &UpdateArgs,
    ) -> Result<AccountResult> {
        use crate::homes::handover::FirstProjection;
        let lock = args.projection.map(|_| self.account_lock(&args.account_id));
        let projection = lock
            .as_ref()
            .map(|lock| lock.lock().expect("projection poisoned"));
        let mut store = store.lock().expect("store poisoned");
        let mut row = get(&store, &args.account_id)?;
        if row.profile_retired {
            return Err(unusable(&row.account.id, "home_missing"));
        }
        if args.projection.is_some() || args.handover.is_some() {
            self.require_account_home(&row)?;
        }
        let adoption = if let Some(choice) = &args.handover {
            if args.projection != Some(Projection::Ade)
                || args.confirm_sole_writer != Some(true)
                || row.account.home.origin != HomeOrigin::Adopted
                || (row.account.projection == Projection::Ade
                    && self.unwritten_handover(&row)?.is_none())
            {
                return Err(needs_confirm(json!({"account_id": args.account_id})));
            }
            Some(self.approve_generator_handover(&store, &row, choice)?)
        } else {
            None
        };
        if args.handover.is_none()
            && args.projection.is_some_and(|projection| {
                projection != Projection::External && projection != row.account.projection
            })
            && row.account.home.origin == HomeOrigin::Adopted
            && row.account.projection != Projection::Ade
        {
            let home =
                self.inspect_home(&row.account.home.path, row.account.client, "account.update")?;
            let live = store.accounts().map_err(store_error)?;
            if self
                .generator_manifests()
                .read_adoption(&row.account.id)
                .map_err(generator_choices::projection_error)?
                .is_some()
                || self
                    .generator_hint(&live, row.account.client, &home)
                    .is_some()
            {
                return Err(needs_confirm(json!({"account_id": args.account_id})));
            }
        }
        let at = now();
        let mut confirmation = row.sole_writer_confirmed_at;
        if let Some(projection) = args.projection
            && row.account.home.origin == HomeOrigin::Adopted
        {
            if projection == Projection::Ade && args.confirm_sole_writer != Some(true) {
                return Err(needs_confirm(json!({"account_id": args.account_id})));
            }
            confirmation = if projection == Projection::Ade {
                confirmation.or(Some(at))
            } else {
                None
            };
        }
        let original = row.account.clone();
        let original_charges = row.charges.clone();
        if let Some(label) = &args.label {
            row.account.label.clone_from(label);
        }
        if let Some(kind) = args.kind {
            if row.account.key.is_some() && kind != AccountKind::ApiKey {
                return Err(invalid("/args/kind", "owned_key_account"));
            }
            row.account.kind = kind;
        }
        if let Some(ceiling) = args.limit_ceiling_percent {
            if ceiling.is_some() && row.account.kind != AccountKind::Subscription {
                return Err(invalid(
                    "/args/limit_ceiling_percent",
                    "subscription_required",
                ));
            }
            // A ceiling that can never be measured is not set anew: 0 pauses, and one that
            // stands stays until the person removes it (accounts.md 4.4).
            if ceiling.is_some_and(|percent| percent > 0)
                && ceiling != row.account.limit_ceiling_percent
                && gate::unmeasured(&row.account)
            {
                return Err(invalid("/args/limit_ceiling_percent", "not_measured"));
            }
            row.account.limit_ceiling_percent = ceiling;
        }
        if row.account.kind != AccountKind::Subscription {
            row.account.limit_ceiling_percent = None;
        }
        if let Some(overage) = args.overage {
            row.set_person_overage(overage);
        }
        if let Some(answer) = args.codex_top_up {
            if row.account.client != AccountClient::Codex
                || row.account.kind != crate::wire::accounts::AccountKind::Subscription
            {
                return Err(invalid("/args/codex_top_up", "not_a_codex_subscription"));
            }
            row.charges.set_codex_top_up(&row.account, answer);
        }
        if row.account.client == AccountClient::Antigravity
            && row.account.kind == AccountKind::Subscription
        {
            // Off is a condition of the automatic launch, not an answer on the account.
            if agy_usage::credits_at(row.canonical.as_path()).is_ok_and(|on| on) {
                row.charges.evidence.program =
                    Some(extra_usage::Observation::antigravity_credits_on(at));
                row.charges.contradicted = true;
            } else if args.overage.is_some() {
                // A new answer can replace an old contradiction if the settings do not say on.
                row.charges.evidence.program = None;
                row.charges.contradicted = false;
            }
        }
        row.charges
            .reconcile(&mut row.account, at, self.accounts.limits.fresh_ms);
        if let Some(projection) = args.projection {
            row.account.projection = projection;
        }
        // A second handover of the same folder changes nothing in the row itself.
        if row.account != original
            || row.charges != original_charges
            || row.sole_writer_confirmed_at != confirmation
            || adoption.is_some()
        {
            row.sole_writer_confirmed_at = confirmation;
            row.touch(at);
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            // An all-accounts project loses this subscription as soon as the write commits.
            let departing_tabs = if original.kind == AccountKind::Subscription
                && row.account.kind != AccountKind::Subscription
            {
                Some(
                    self.pty
                        .limit_tabs_for_account(&store, &row.account.id)
                        .map_err(store_error)?,
                )
            } else {
                None
            };
            // A row in ADE mode must always have its baseline. If the SQL write
            // fails, the review stays usable and the next attempt appends a baseline.
            let adoption = adoption
                .map(|(baseline, inputs)| {
                    self.queue_handover(baseline, &inputs)
                        .map(|baseline| (baseline, inputs))
                })
                .transpose()?;
            let healed_codex_payer = row.account.client == AccountClient::Codex
                && original_charges.codex_scope_broken()
                && !row.charges.codex_scope_broken();
            if healed_codex_payer {
                store
                    .save_codex_payer(&mut row, true)
                    .map_err(store_error)?;
            } else {
                store
                    .change_accounts(&[Change::PutAccount(&row)])
                    .map_err(store_error)?;
            }
            let canonical = row.canonical.clone();
            let mut account = if let Some(tabs) = departing_tabs {
                let account = self.publish_account(row, false);
                self.pty.refresh_limit_tabs(self, &store, &tabs);
                account
            } else {
                self.publish_account_after_limit_answer(&store, row)
            };
            if adoption.is_some() {
                self.clear_generator_review(&account.id);
            }
            drop(store);
            drop(_pass);
            drop(projection);
            if let Some((baseline, inputs)) = adoption {
                self.start(&baseline, &inputs);
                self.with_projection_state(&mut account, canonical.as_path());
            }
            return Ok(AccountResult { account });
        }
        Ok(AccountResult {
            account: self.account_view(row),
        })
    }

    pub(crate) fn set_default_account(
        &self,
        store: &mut Store,
        principal: &Principal,
        id: &str,
    ) -> Result<SetDefaultResult> {
        let mut row = get(store, id)?;
        if row.profile_retired {
            return Err(unusable(id, "home_missing"));
        }
        if row.account.is_default {
            return Ok(SetDefaultResult {
                account: self.account_view(row),
                previous_default_id: None,
            });
        }
        let at = now();
        row.account.is_default = true;
        row.touch(at);
        let previous = clear_previous(&store.registered_accounts().map_err(store_error)?, &row, at);
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        store
            .change_accounts(&save_changes(&row, previous.as_ref()))
            .map_err(store_error)?;
        let previous_default_id = previous.map(|row| self.publish_account(row, false).id);
        let account = self.publish_account(row, false);
        Ok(SetDefaultResult {
            account,
            previous_default_id,
        })
    }

    pub(crate) fn remove_account(&self, receipt: &Receipt, id: &str) -> Result<JsonObject> {
        let _mutation = self
            .accounts
            .key_mutation
            .lock()
            .expect("key mutation lock");
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut store = handle.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*store)? {
            return Ok(result);
        }
        let mut row = get(&store, id)?;
        let owned_key = row.account.key.is_some();
        let require_idle = |store: &Store| -> Result<()> {
            if owned_key {
                return keys::require_idle_key(store, id);
            }
            let terminals = store.account_live_terminals(id).map_err(store_error)?;
            if !terminals.is_empty() {
                return Err(error(
                    ErrorCode::Conflict,
                    "A terminal still uses this account",
                    false,
                    json!({"state": "in_use", "terminal_ids": terminals}),
                ));
            }
            Ok(())
        };
        require_idle(&store)?;
        let limit_tabs = self
            .pty
            .limit_tabs_for_account(&store, id)
            .map_err(store_error)?;
        let progress = progress();
        let mut receipt = Receipt {
            request: receipt.request.clone(),
        };
        receipt.request.target = Some(OperationTarget {
            kind: "account".into(),
            id: id.into(),
        });
        if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
            return Ok(result);
        }
        let removal = owned_key.then(|| self.block_key_starts(id));
        if removal.is_some() {
            drop(store);
            let deleted = self.delete_owned_key_entries(&handle, &row);
            store = handle.lock().expect("store poisoned");
            row = match deleted.and_then(|()| {
                require_idle(&store)?;
                get(&store, id)
            }) {
                Ok(row) => row,
                Err(failure) => {
                    return Err(self.fail_account_write(&mut store, &receipt, &progress, failure));
                }
            };
            if let Some(key) = &mut row.account.key {
                key.slot = None;
                key.state = crate::wire::account_keys::AccountKeyState::Missing;
                row.account.payer_ref = None;
            }
        }
        let projects = match store.account_affected_projects(id).map_err(store_error) {
            Ok(projects) => projects,
            Err(failure) => {
                return Err(self.fail_account_write(&mut store, &receipt, &progress, failure));
            }
        };
        let refusal_anchors = match store.refusal_anchors_for_account(id).map_err(store_error) {
            Ok(anchors) => anchors,
            Err(failure) => {
                return Err(self.fail_account_write(&mut store, &receipt, &progress, failure));
            }
        };
        let at = now();
        row.account.is_default = false;
        row.removed_at = Some(at);
        row.touch(at);
        let result = object(RemoveResult {
            account_id: id.into(),
        });
        self.finish_account_write(
            &mut store,
            &receipt,
            &progress,
            &result,
            &[
                Change::PutAccount(&row),
                Change::ClearAccountPreferences(id),
            ],
        )?;
        store.discard_account_pace(id);
        self.usage.visible.forget_account(id);
        self.forget_key_access(id);
        self.accounts.model_catalogs.remove(id);
        let paths = self.platform.paths.as_ref();
        self.accounts.model_catalogs.lists.remove(paths, id);
        self.accounts
            .observed
            .lock()
            .expect("account states poisoned")
            .remove(id);
        self.hub.publish(
            SubscriptionData::AccountRemoved {
                account_id: id.into(),
            },
            None,
        );
        for settings in projects {
            self.hub
                .publish(SubscriptionData::AccountProjectUpdated { settings }, None);
        }
        self.pty.refresh_limit_tabs(self, &store, &limit_tabs);
        for role in refusal_anchors {
            self.pty.publish_refusal(self, &store, &role);
        }
        Ok(result)
    }

    fn accounts_dir(&self) -> PathBuf {
        self.platform.paths.dirs().data.join("accounts")
    }

    fn inspect_home(&self, display: &str, client: AccountClient, op: &str) -> Result<Home> {
        self.inspect_home_metadata(display, client, op, true)
    }

    fn inspect_home_metadata(
        &self,
        display: &str,
        client: AccountClient,
        op: &str,
        shell_env: bool,
    ) -> Result<Home> {
        let paths = &self.platform.paths;
        let path = Path::new(display);
        let canonical = paths
            .canonicalize(path)
            .map_err(|cause| path_error(cause, path, op))?;
        let resolved = canonical.as_path();
        let metadata = fs::metadata(resolved).map_err(|source| {
            path_error(
                PlatformError::Io {
                    op: "inspect account home",
                    source,
                },
                path,
                op,
            )
        })?;
        if !metadata.is_dir() {
            return Err(error(
                ErrorCode::HomeNotADirectory,
                "The account home is not a directory",
                false,
                json!({"path": display}),
            ));
        }
        let file_id = paths
            .file_id(resolved)
            .map_err(|cause| path_error(cause, path, op))?;
        let base = (shell_env
            && matches!(
                client.definition().home_layout,
                crate::clients::HomeLayout::Xdg(_)
            ))
        .then(|| self.platform.shells.base_environment(false).ok())
        .flatten();
        let default = client
            .owner_paths(base.as_ref().map(|base| &base.env), paths.home())
            .into_iter()
            .any(|path| paths.canonicalize(&path).ok().as_ref() == Some(&canonical));
        let root = paths.canonicalize(&self.accounts_dir()).ok();
        let location = if default {
            HomeLocation::ClientDefault
        } else if root.is_some_and(|root| root != canonical && paths.is_within(&root, &canonical)) {
            HomeLocation::Ade
        } else {
            HomeLocation::Elsewhere
        };
        Ok(Home {
            path: display.into(),
            canonical,
            file_id,
            location,
        })
    }

    /// A key that the client has named is only remembered (accounts.md 4.4), and what is shown says
    /// so. A lost sign-in stays what it is.
    fn shows_a_key(&self, row: &mut AccountRecord) {
        let lost = matches!(
            row.account.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        );
        if !lost && let Some(live) = self.accounts.proofs.named_key(row) {
            row.account.sign_in = live;
            if row.account.client == AccountClient::Codex
                && let Some(charges) = &mut row.account.extra_charges
            {
                charges.ask_codex_top_up = false;
            }
        }
    }

    fn account_view(&self, mut row: AccountRecord) -> Account {
        let binding = self.check_account_home(&row);
        self.shows_a_key(&mut row);
        self.observe_owned_key(&mut row);
        let mut account = row.account;
        self.show_antigravity_billing(&mut account);
        let at = now();
        // The gate reads the stored verdict, before the view refreshes it.
        account.ceiling = gate::ceiling(account.limit_ceiling_percent, account.limits.as_ref(), at);
        if let Some(reading) = &mut account.limits {
            self.accounts.limits.refresh_verdict(reading, at, false);
        }
        self.show_home(&mut account, &row.canonical, binding);
        let mut observed = self
            .accounts
            .observed
            .lock()
            .expect("account states poisoned");
        let seen = SeenHome::of(&account);
        let news = observed.get(&account.id).unwrap_or(&SeenHome::USABLE) != &seen;
        observed.insert(account.id.clone(), seen);
        if news {
            self.hub.publish(
                SubscriptionData::AccountUpdated {
                    account: account.clone(),
                },
                None,
            );
        }
        account
    }

    fn publish_account_after_limit_answer(&self, store: &Store, row: AccountRecord) -> Account {
        let account = self.publish_account(row, false);
        // The prior answer can age while reading the stored row. Compare the resulting view
        // with the last one the hub sent, not with a newly reconciled account.
        self.pty.follow_limit_account(self, store, &account.id);
        account
    }

    fn publish_account(&self, mut row: AccountRecord, added: bool) -> Account {
        let binding = self.check_account_home(&row);
        self.shows_a_key(&mut row);
        self.observe_owned_key(&mut row);
        let mut account = row.account;
        self.show_antigravity_billing(&mut account);
        account.ceiling = gate::ceiling(
            account.limit_ceiling_percent,
            account.limits.as_ref(),
            now(),
        );
        self.show_home(&mut account, &row.canonical, binding);
        self.publish_account_snapshot(account, added)
    }

    fn notify_extra_charges(&self, previous: AccountOverage, account: &Account) {
        if previous != AccountOverage::Possible && account.overage == AccountOverage::Possible {
            self.notifications
                .extra_usage_enabled(self, &account.id, &account.label);
        }
    }

    fn show_antigravity_billing(&self, account: &mut Account) {
        account.antigravity_google_cloud = account.client == AccountClient::Antigravity
            && account.kind == AccountKind::Subscription
            && crate::agents::antigravity::adc_enabled(self.platform.paths.home())
                .is_ok_and(|enabled| enabled);
    }

    fn show_home(
        &self,
        account: &mut Account,
        canonical: &CanonicalPath,
        binding: std::result::Result<(), HomeBindingError>,
    ) {
        // The registered path counts: behind a link it can lead to another folder, or nowhere,
        // whether or not the former folder still stands.
        account.home.state = match binding {
            Err(HomeBindingError::Replaced) => HomeState::Ok,
            Err(HomeBindingError::Retired | HomeBindingError::Missing) => HomeState::Missing,
            Err(HomeBindingError::NotDirectory) => HomeState::NotADirectory,
            Ok(()) | Err(HomeBindingError::Unreadable) => home_state(canonical.as_path()),
        };
        account.home.changed = binding == Err(HomeBindingError::Replaced);
        if account.home.changed {
            account.home.signed_in_as = self.other_person(&account.id, &account.home.path);
        }
        if account.projection == Projection::Ade && binding.is_ok() {
            self.with_projection_state(account, canonical.as_path());
        }
    }

    fn publish_account_snapshot(&self, account: Account, added: bool) -> Account {
        self.accounts
            .observed
            .lock()
            .expect("account states poisoned")
            .insert(account.id.clone(), SeenHome::of(&account));
        let event = if added {
            SubscriptionData::AccountAdded {
                account: account.clone(),
            }
        } else {
            SubscriptionData::AccountUpdated {
                account: account.clone(),
            }
        };
        self.hub.publish(event, None);
        account
    }

    fn added(&self, row: &AccountRecord, previous: Option<AccountRecord>) {
        if let Some(previous) = previous {
            self.publish_account(previous, false);
        }
        self.publish_account(row.clone(), true);
    }

    // Registration can answer signed out synchronously. Only consider the account
    // for stopped tabs after that answer has been applied, or the probe had no answer.
    fn follow_added_limit_account(&self, id: &str) {
        let Some(store) = self.store_handle() else {
            return;
        };
        let store = store.lock().expect("store poisoned");
        if get(&store, id).is_ok_and(|row| crate::supervisor::duty::limit_successor_eligible(&row))
        {
            self.pty.follow_limit_account(self, &store, id);
        }
    }

    fn finish_account_write(
        &self,
        store: &mut Store,
        receipt: &Receipt,
        progress: &OperationProgress,
        result: &JsonObject,
        changes: &[Change<'_>],
    ) -> Result<()> {
        let completion = Completion::Succeeded(result.clone());
        if let Err(cause) = store.update_operation(
            receipt.request.op_id,
            progress,
            Some(&completion),
            now(),
            changes,
        ) {
            return Err(self.fail_account_write(store, receipt, progress, store_error(cause)));
        }
        self.publish_account_receipt(store, receipt);
        Ok(())
    }

    fn fail_account_write(
        &self,
        store: &mut Store,
        receipt: &Receipt,
        progress: &OperationProgress,
        mut failure: Error<ErrorCode>,
    ) -> Error<ErrorCode> {
        failure.admitted = true;
        let wire = Error {
            code: serde_json::to_value(failure.code)
                .expect("error code serializes")
                .as_str()
                .expect("error code is a string")
                .into(),
            message: failure.message.clone(),
            retryable: failure.retryable,
            admitted: true,
            details: failure.details.clone(),
        };
        if store
            .update_operation(
                receipt.request.op_id,
                progress,
                Some(&Completion::Failed(wire)),
                now(),
                &[],
            )
            .is_ok()
        {
            self.publish_account_receipt(store, receipt);
        }
        failure
    }

    fn publish_account_receipt(&self, store: &Store, receipt: &Receipt) {
        if let Ok(OperationLookup::Found(row)) = store.operation(receipt.request.op_id, now())
            && let Some(operation) = operation_view(*row)
        {
            self.hub
                .publish(SubscriptionData::OperationUpdated { operation }, None);
        }
    }
}

pub(crate) fn select(store: &Store, args: &ResolveArgs) -> Result<(String, ResolvedBy)> {
    if let Some(role) = &args.role_id {
        let project = store
            .live_role_project(role)
            .map_err(store_error)?
            .ok_or_else(|| not_found("role", role))?;
        if args.project_id.as_ref().is_some_and(|id| *id != project) {
            return Err(invalid("/args/role_id", "project_mismatch"));
        }
    }
    if let Some(project) = &args.project_id {
        validate_project(store, project)?;
    }
    if let Some(id) = &args.account_id {
        return Ok((id.clone(), ResolvedBy::Explicit));
    }
    if let Some(role) = &args.role_id
        && let Some(id) = store.role_account(role, args.client).map_err(store_error)?
    {
        return Ok((id, ResolvedBy::Role));
    }
    if let Some(project) = &args.project_id
        && let Some(id) = store
            .preferred_project_account(project, args.client)
            .map_err(store_error)?
    {
        return Ok((id, ResolvedBy::Project));
    }
    let live = store.registered_accounts().map_err(store_error)?;
    client_default(&live, args.client)
        .map(|row| (row.account.id.clone(), ResolvedBy::ClientDefault))
        .ok_or_else(|| {
            let mut details = json!({"client": args.client});
            // Accounts that nobody made the default are not the same as none.
            if (live.iter()).any(|row| row.account.client == args.client && !row.profile_retired) {
                details["reason"] = json!("no_default");
            }
            error(
                ErrorCode::NoAccount,
                "No account was selected for this client",
                false,
                details,
            )
        })
}

fn validate_project(store: &Store, project: &str) -> Result<()> {
    store
        .project(project)
        .map_err(store_error)?
        .filter(|row| row.removed_at.is_none())
        .map(|_| ())
        .ok_or_else(|| not_found("project", project))
}

fn new_account(
    client: AccountClient,
    label: String,
    kind: crate::wire::accounts::AccountKind,
    home: Home,
    at: i64,
) -> AccountRecord {
    AccountRecord {
        account: Account {
            id: Uuid::now_v7().to_string(),
            client,
            label,
            kind,
            key: None,
            payer_ref: None,
            spending: None,
            limit_ceiling_percent: None,
            overage: AccountOverage::Unknown,
            extra_charges: None,
            antigravity_google_cloud: false,
            home: AccountHome {
                path: home.path,
                canonical_path: Some(home.canonical.as_str().into()),
                location: home.location,
                origin: HomeOrigin::Adopted,
                state: HomeState::Ok,
                changed: false,
                signed_in_as: None,
            },
            is_default: false,
            sign_in: Default::default(),
            limits: None,
            ceiling: None,
            projection: Projection::None,
            projection_state: None,
            created_at: timestamp(at),
            updated_at: timestamp(at),
        },
        charges: Default::default(),
        limit_failure: None,
        canonical: home.canonical,
        file_id: home.file_id,
        sole_writer_confirmed_at: None,
        created_at: at,
        updated_at: at,
        removed_at: None,
        profile_retired: false,
    }
}

fn client_default(rows: &[AccountRecord], client: AccountClient) -> Option<&AccountRecord> {
    rows.iter()
        .find(|row| row.account.client == client && row.account.is_default)
}

fn clear_previous(rows: &[AccountRecord], row: &AccountRecord, at: i64) -> Option<AccountRecord> {
    if !row.account.is_default {
        return None;
    }
    let mut previous = client_default(rows, row.account.client)?.clone();
    previous.account.is_default = false;
    previous.touch(at);
    Some(previous)
}

fn save_changes<'a>(
    row: &'a AccountRecord,
    previous: Option<&'a AccountRecord>,
) -> Vec<Change<'a>> {
    previous
        .into_iter()
        .chain([row])
        .map(Change::PutAccount)
        .collect()
}

fn get(store: &Store, id: &str) -> Result<AccountRecord> {
    store
        .account(id)
        .map_err(store_error)?
        .ok_or_else(|| not_found("account", id))
}

/// The person's own home of a client that ADE starts only in a separate one (accounts.md 2.3).
fn own_home(client: AccountClient, location: HomeLocation) -> bool {
    location == HomeLocation::ClientDefault && !client.definition().home_layout.shares_owner_home()
}

/// Why no launch can use the account as it was last checked.
pub(crate) fn unusable_reason(account: &Account) -> Option<&'static str> {
    use crate::wire::account_keys::AccountKeyState;
    if let Some(key) = &account.key {
        return Some(match key.state {
            AccountKeyState::Missing => "key_missing",
            AccountKeyState::Locked => "key_locked",
            AccountKeyState::Rejected => "key_rejected",
            AccountKeyState::Stored
                if account
                    .spending
                    .as_ref()
                    .is_some_and(|terms| terms.replaced) =>
            {
                "key_spending_replaced"
            }
            AccountKeyState::Stored
                if account
                    .spending
                    .as_ref()
                    .is_some_and(|terms| terms.restored) =>
            {
                "key_spending_restored"
            }
            AccountKeyState::Stored => "key_spending_off",
        });
    }
    if own_home(account.client, account.home.location) {
        return Some("own_home");
    }
    match (account.home.state, account.sign_in.state) {
        (HomeState::Missing | HomeState::NotADirectory, _) => Some("home_missing"),
        _ if account.home.changed => Some("home_changed"),
        (_, SignInState::SignedOut) => Some("signed_out"),
        (_, SignInState::Expired) => Some("expired"),
        _ => None,
    }
}

pub(crate) fn home_state(path: &Path) -> HomeState {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => HomeState::Ok,
        Ok(_) => HomeState::NotADirectory,
        Err(_) => HomeState::Missing,
    }
}

fn progress() -> OperationProgress {
    OperationProgress {
        phase: None,
        plan: None,
        trees: Vec::new(),
        unit_kind: None,
        survivors: Survivors::None,
    }
}

fn store_error(_: StoreError) -> Error<ErrorCode> {
    internal()
}

fn unusable(id: &str, reason: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::AccountUnusable,
        "The selected account cannot start",
        false,
        json!({"account_id": id, "reason": reason}),
    )
}

fn needs_confirm(details: serde_json::Value) -> Error<ErrorCode> {
    error(
        ErrorCode::ProjectionNeedsConfirm,
        "Confirm that ADE will be the home's sole writer",
        false,
        details,
    )
}

fn invalid(pointer: &str, reason: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Invalid account argument",
        false,
        json!({"pointer": pointer, "reason": reason}),
    )
}

pub(crate) fn require_launch_available(client: AccountClient, operation: &str) -> Result<()> {
    if client.definition().launch_available {
        return Ok(());
    }
    Err(error(
        ErrorCode::Unsupported,
        "This client is pending qualification",
        false,
        json!({"what": operation, "reason": "qualification_pending"}),
    ))
}

fn platform_error(cause: &PlatformError, op: &str) -> Error<ErrorCode> {
    match cause {
        PlatformError::Unsupported { what } => error(
            ErrorCode::Unsupported,
            "This account operation is unsupported on this platform",
            false,
            json!({"what": what}),
        ),
        _ => error(
            ErrorCode::OsError,
            "The platform could not complete the account operation",
            false,
            json!({"op": op, "platform_code": cause.code()}),
        ),
    }
}

fn path_error(cause: PlatformError, path: &Path, op: &str) -> Error<ErrorCode> {
    let missing = || {
        error(
            ErrorCode::PathNotFound,
            "The account home does not exist",
            false,
            json!({"path": path.to_string_lossy()}),
        )
    };
    match cause {
        PlatformError::NotFound { .. } => missing(),
        PlatformError::Io { ref source, .. } if source.kind() == ErrorKind::NotFound => missing(),
        PlatformError::UnsupportedPath { reason } => reason.wire_reason().map_or_else(
            || invalid("/args/path", "not_absolute"),
            |reason| {
                error(
                    ErrorCode::PathUnsupported,
                    "This path is unsupported",
                    false,
                    json!({"reason": reason}),
                )
            },
        ),
        PlatformError::PathTooLong { len, max } => error(
            ErrorCode::PathTooLong,
            "The account path is too long",
            false,
            json!({"len": len, "max": max}),
        ),
        _ => platform_error(&cause, op),
    }
}
