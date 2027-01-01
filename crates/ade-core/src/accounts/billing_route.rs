//! File and environment checks for the route a subscription move would launch.

use std::{
    ffi::OsStr,
    io::{self, ErrorKind},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use ade_platform::{
    CanonicalPath, Environment, FileId, Paths, host_os, is_link, same_file_revision,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};

use crate::{
    agents::{
        antigravity, claude,
        claude::LaunchPlan,
        policy_files::{
            CODEX_INCLUDE, CODEX_UNIX_CONFIG, claude_preferences, claude_registry_policy,
            codex_home_layers, codex_system_layers, policy_user,
        },
    },
    homes::{HomeFs, StdFs, fs::EntryKind, guard::Guard},
    store::AccountRecord,
    supervisor::Service,
    wire::{
        accounts::{
            AccountClient, AccountLimitWindow, AccountOverage, AccountSignIn, PaidElsewhere,
            PaidElsewhereKind as Kind, SignInState, parse_limit_timestamp,
        },
        common::{Error, ErrorCode},
    },
};

#[cfg(test)]
mod tests;

use super::{
    agy_usage::{self, Answer},
    codex::linked_directory,
    detection,
    launch::{CLAUDE_OVERRIDES, CODEX_OVERRIDES, CODEX_SQLITE_VARIABLE},
    moves::Whose,
    versions,
};

const CONFIG_LIMIT: u64 = 1024 * 1024;
const CODEX_STATE_DB: &str = "state_5.sqlite";
const CODEX_PAYER_BUSY_WAIT: Duration = Duration::from_millis(200);
const CODEX_PAYER_BUSY_RETRY: Duration = Duration::from_millis(10);
/// The token of a subscription, which `claude setup-token` makes.
const CLAUDE_TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
const CLAUDE_KEY: &str = "ANTHROPIC_API_KEY";
const CLAUDE_ADDRESS: &str = "ANTHROPIC_BASE_URL";
const CLAUDE_ORIGIN: &str = "https://api.anthropic.com";
const CLAUDE_PIN_EMPTY: &[&str] = &[
    "ANTHROPIC_AUTH_TOKEN",
    CLAUDE_KEY,
    CLAUDE_TOKEN,
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
];
/// Whole names: others with the same beginnings have nothing to do with who pays.
const CLAUDE_ROUTE: &[&str] = &[
    CLAUDE_ADDRESS,
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_SKIP_BEDROCK_AUTH",
    "CLAUDE_CODE_SKIP_VERTEX_AUTH",
    "CLAUDE_CODE_SKIP_FOUNDRY_AUTH",
];
/// These stand above a claude.ai sign-in and below a key: a federation rule, and the folder whose
/// active profile can be one.
const CLAUDE_FEDERATION: &[&str] = &["ANTHROPIC_FEDERATION_RULE_ID", "ANTHROPIC_CONFIG_DIR"];
/// What a launch takes out of the environment before Codex starts is not here.
const CODEX_ROUTE: &[&str] = &["OPENAI_BASE_URL", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"];
const CODEX_OWNED_OVERRIDES: &[&str] = &["OPENAI_API_KEY", "CODEX_PROFILE", "CODEX_CONFIG"];
const CODEX_OWNED_PROVIDER: &str = "adehq_key";
pub(crate) const OWNED_KEY_REFRESH_MS: i64 = 60_000;
pub(crate) const CLAUDE_KEY_REFRESH_ENV: &str = "CLAUDE_CODE_API_KEY_HELPER_TTL_MS";

/// Why the plan is not shown to pay for a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoPlan {
    /// The settings source and, for an address, its host without the rest of the URL.
    Named(PaidElsewhere, Option<String>),
    /// It could not be shown, and there is no file or variable to name.
    Unproven,
}

type Shown = Result<(), NoPlan>;

#[derive(Clone, Copy)]
enum ClaudeSettingsUse {
    Existing,
    OwnedKeyPersonal,
    OwnedKeyManaged,
}

#[derive(Clone, Copy)]
pub(crate) enum CodexBilling<'a> {
    New,
    Resume {
        id: &'a str,
        store: CodexResumeStore,
    },
    Move {
        openai: bool,
    },
}

#[derive(Clone, Copy)]
pub(crate) enum CodexResumeStore {
    /// The launch sets CODEX_SQLITE_HOME to ADE's shared directory.
    Assigned,
    /// In the absence of an explicit location, verify against the prior shared history.
    Legacy,
    /// The thread on an adopted account is verified in that account's own history.
    Adopted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AntigravityRefusal {
    Key,
    ExtraCharges,
    Version,
    Settings,
    GoogleCloud,
    Limit,
    Ceiling,
    SubscriptionUnverified,
    SignInChanged,
}

impl AntigravityRefusal {
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::Key => "paid_key",
            Self::ExtraCharges => "metered",
            Self::Version => "antigravity_version",
            Self::Settings => "antigravity_settings",
            Self::GoogleCloud => "antigravity_adc",
            Self::Limit => "vendor_limit_reached",
            Self::Ceiling => "ceiling_reached",
            Self::SubscriptionUnverified => "antigravity_subscription_unverified",
            Self::SignInChanged => "pick_state_changed",
        }
    }

    pub(crate) fn error(self, account: &str) -> super::Error<super::ErrorCode> {
        use crate::wire::common::ErrorCode;
        let (code, message) = if self == Self::SignInChanged {
            (
                ErrorCode::Conflict,
                "The account's sign-in was checked again during this start. Nothing was started; try again now.",
            )
        } else {
            (
                ErrorCode::AccountUnusable,
                "Antigravity subscription billing could not be verified",
            )
        };
        super::error(
            code,
            message,
            true,
            serde_json::json!({"reason": self.reason(), "account_id": account}),
        )
    }
}

/// Refusals already known to the core. A stopped tab can consider a possible retry without
/// opening settings files or asking the vendor under the store lock.
pub(crate) fn antigravity_candidate(row: &AccountRecord) -> Result<(), AntigravityRefusal> {
    antigravity_recorded_account(row)?;
    if row.account.overage == AccountOverage::Possible {
        return Err(AntigravityRefusal::ExtraCharges);
    }
    Ok(())
}

/// A fresh check can supersede the last program answer on extra charges, but never the person's.
fn antigravity_recorded_account(row: &AccountRecord) -> Result<(), AntigravityRefusal> {
    use AntigravityRefusal::*;

    if row.account.has_no_plan() {
        return Err(Key);
    }
    if matches!(
        row.account.sign_in.state,
        SignInState::SignedOut | SignInState::Expired
    ) {
        return Err(SubscriptionUnverified);
    }
    if row.charges.person(&row.account) == AccountOverage::Possible {
        return Err(ExtraCharges);
    }
    Ok(())
}

/// Off is the client's answer on extra charges. This check alone says nothing about the
/// signed-in subscription.
pub(crate) fn antigravity_settings(
    service: &Service,
    row: &AccountRecord,
) -> Result<(), AntigravityRefusal> {
    use AntigravityRefusal::*;

    antigravity_recorded_account(row)?;
    service.require_account_home(row).map_err(|_| Settings)?;
    if agy_usage::credits_at(row.canonical.as_path()).map_err(|_| Settings)? {
        return Err(ExtraCharges);
    }
    if antigravity::adc_enabled(service.platform.paths.home()).map_err(|_| Settings)? {
        return Err(GoogleCloud);
    }
    Ok(())
}

/// Eligibility for an automatic choice. The launch still needs its own quota proof.
pub(crate) fn antigravity_can_prove_at_start(
    service: &Service,
    row: &AccountRecord,
    env: &Environment,
) -> bool {
    antigravity_settings(service, row).is_ok() && antigravity_version(service, env, None).is_ok()
}

/// An actual move may ask a cold executable. Passive choices only use an observation.
pub(super) fn antigravity_version(
    service: &Service,
    env: &Environment,
    budget: Option<Duration>,
) -> Result<(), AntigravityRefusal> {
    use AntigravityRefusal::*;

    let client = AccountClient::Antigravity;
    let program = detection::program(&service.platform, client, env).ok_or(Version)?;
    // The model list records its version under the canonical executable path.
    let program = service
        .platform
        .paths
        .canonicalize(&program)
        .map_err(|_| Version)?
        .as_path()
        .to_owned();
    let observed =
        service
            .accounts
            .versions
            .observed(service.platform.paths.as_ref(), client, &program);
    let version = observed
        .or_else(|| {
            let budget = budget.filter(|budget| !budget.is_zero())?;
            versions::verified_program(service, client, program, env, budget)
        })
        .ok_or(SubscriptionUnverified)?;
    antigravity::supported(Some(version.trim_start_matches('v')))
        .then_some(())
        .ok_or(Version)
}

#[derive(Clone)]
pub(crate) enum AntigravityReading {
    FreshUntil(Instant),
    Proof {
        proof: Arc<agy_usage::Proof>,
        until: Instant,
        preflight_sign_in: Option<AccountSignIn>,
    },
    UnansweredPress,
}

/// Ask once for this recovery or move, before it holds the launch locks.
pub(crate) fn read_antigravity_for_recovery(
    service: &Service,
    row: &AccountRecord,
) -> Result<AntigravityReading, AntigravityRefusal> {
    antigravity_settings(service, row)?;
    let mut proof = None;
    let _ = agy_usage::read_for_check(
        &service.platform,
        row,
        service.accounts.vendor_timeout,
        Some(&mut proof),
    );
    let proof = proof.ok_or(AntigravityRefusal::SubscriptionUnverified)?;
    Ok(AntigravityReading::Proof {
        proof: Arc::new(proof),
        until: Instant::now() + Duration::from_millis(super::claude_usage::PROOF_MS as u64),
        preflight_sign_in: None,
    })
}

pub(crate) struct WindowAntigravityProof {
    pub(crate) version: agy_usage::LaunchVersion,
    pub(crate) reading: AntigravityReading,
}

/// Keep the version as well as the payer proof so the window plan can use both without asking
/// the client after it takes the launch locks.
pub(crate) fn read_antigravity_for_window_retry(
    service: &Service,
    row: &AccountRecord,
) -> Result<WindowAntigravityProof, AntigravityRefusal> {
    antigravity_settings(service, row)?;
    let (mut proof, mut version) = (None, None);
    let _ = agy_usage::inspect(
        &service.platform,
        row,
        service.accounts.vendor_timeout,
        Some(&mut proof),
        Some(&mut version),
        true,
    );
    let version = version.ok_or(AntigravityRefusal::SubscriptionUnverified)?;
    if !version.supports_subscription_proof() {
        return Err(AntigravityRefusal::Version);
    }
    let proof = proof.ok_or(AntigravityRefusal::SubscriptionUnverified)?;
    Ok(WindowAntigravityProof {
        version,
        reading: AntigravityReading::Proof {
            proof: Arc::new(proof),
            until: Instant::now() + Duration::from_millis(super::claude_usage::PROOF_MS as u64),
            preflight_sign_in: Some(row.account.sign_in.clone()),
        },
    })
}

pub(crate) struct LaunchAnswer {
    pub version: Option<agy_usage::LaunchVersion>,
    pub fresh: Option<String>,
    pub reading: Result<AntigravityReading, AntigravityRefusal>,
    pub unanswered: bool,
}

/// Read the version and quota once, and keep the answer under the same rules as a limits read.
pub(crate) fn read_launch_antigravity(
    service: &Service,
    row: &mut AccountRecord,
) -> super::Result<LaunchAnswer> {
    let lock = service.accounts.limits.probe_lock(&row.account.id);
    let _probe = lock.lock().expect("account probe poisoned");
    let mut inspection = agy_usage::LaunchInspection::default();
    let mut fresh = None;
    let account = service.probe_sign_in_keeping_agy(
        row.clone(),
        None,
        super::sign_in::After::Request,
        Some(&mut inspection),
        &mut fresh,
    )?;
    row.account.sign_in = account.account.sign_in;
    let reading = antigravity_settings(service, row).and_then(|()| {
        let proof = inspection
            .proof
            .ok_or(AntigravityRefusal::SubscriptionUnverified)?;
        Ok(AntigravityReading::Proof {
            proof: Arc::new(proof),
            until: Instant::now() + Duration::from_millis(super::claude_usage::PROOF_MS as u64),
            preflight_sign_in: Some(row.account.sign_in.clone()),
        })
    });
    Ok(LaunchAnswer {
        version: inspection.version,
        fresh,
        unanswered: inspection.unanswered
            && matches!(&reading, Err(AntigravityRefusal::SubscriptionUnverified)),
        reading,
    })
}

/// Kept only until this launch commits. Checking it cannot ask the vendor or read the store.
pub(crate) struct AntigravityPin {
    account: String,
    home: CanonicalPath,
    home_file: FileId,
    sign_in: AccountSignIn,
    preflight: bool,
    program_file: FileId,
    program_revision: std::fs::Metadata,
    env: Environment,
}

impl AntigravityPin {
    /// A handover proved this launch before the stop. Pack creation does not spend its proof budget.
    pub(crate) fn carry(
        self,
        service: &Service,
        row: &AccountRecord,
        plan: &mut LaunchPlan,
    ) -> Result<(), AntigravityRefusal> {
        self.recheck(service, row, &plan.spec.program)?;
        let mut env = plan.spec.env.clone();
        agy_usage::command_overrides(&mut env);
        if self.env.len() != env.len()
            || self
                .env
                .iter()
                .any(|(name, value)| env.get(name) != Some(value))
        {
            return Err(AntigravityRefusal::SubscriptionUnverified);
        }
        let settings = plan.settings.as_mut().ok_or(AntigravityRefusal::Version)?;
        settings["modelProvider"] = Value::String(String::new());
        settings["useG1Credits"] = Value::Bool(false);
        plan.antigravity_pin = Some(self);
        Ok(())
    }

    pub(crate) fn recheck(
        &self,
        service: &Service,
        row: &AccountRecord,
        program: &Path,
    ) -> Result<(), AntigravityRefusal> {
        use AntigravityRefusal::*;

        if row.account.id != self.account
            || row.canonical != self.home
            || row.file_id != self.home_file
        {
            return Err(SubscriptionUnverified);
        }
        if self.preflight && row.account.sign_in != self.sign_in {
            return Err(SignInChanged);
        }
        if !same_antigravity_sign_in(&row.account.sign_in, &self.sign_in) {
            return Err(SubscriptionUnverified);
        }
        antigravity_settings(service, row)?;
        if service.platform.paths.file_id(program).ok().as_ref() != Some(&self.program_file)
            || !std::fs::metadata(program)
                .is_ok_and(|current| same_file_revision(&self.program_revision, &current))
        {
            return Err(Version);
        }
        Ok(())
    }
}

fn same_antigravity_sign_in(a: &AccountSignIn, b: &AccountSignIn) -> bool {
    a.state == b.state && a.identity == b.identity && a.method == b.method
}

/// Prove the payer for the executable and environment of this launch. The client is asked with
/// no store lock held. Recheck the files and home after it replies and pin credits off only then.
pub(crate) fn pin_antigravity_subscription(
    service: &Service,
    row: &AccountRecord,
    plan: &mut LaunchPlan,
    reading: Option<&AntigravityReading>,
) -> Result<(), AntigravityRefusal> {
    use AntigravityRefusal::*;

    antigravity_settings(service, row)?;
    let settings = plan.settings.as_mut().ok_or(Version)?;
    let platform = &service.platform;
    let program = platform
        .paths
        .canonicalize(&plan.spec.program)
        .map_err(|_| Version)?;
    let file = platform
        .paths
        .file_id(program.as_path())
        .map_err(|_| Version)?;
    let revision = std::fs::metadata(program.as_path()).map_err(|_| Version)?;
    let mut env = plan.spec.env.clone();
    agy_usage::command_overrides(&mut env);
    let fresh;
    let mut preflight = false;
    let windows = match reading {
        Some(AntigravityReading::Proof {
            proof,
            until,
            preflight_sign_in,
        }) => {
            preflight = preflight_sign_in.is_some();
            if preflight_sign_in
                .as_ref()
                .is_some_and(|given| given != &row.account.sign_in)
            {
                return Err(SignInChanged);
            }
            if Instant::now() >= *until {
                return Err(SubscriptionUnverified);
            }
            proof
                .windows_for(platform, row, &program, &env)
                .ok_or(SubscriptionUnverified)?
        }
        Some(AntigravityReading::UnansweredPress) => return Err(SubscriptionUnverified),
        other => {
            let until = match other {
                Some(AntigravityReading::FreshUntil(until)) => *until,
                _ => Instant::now() + service.accounts.vendor_timeout,
            };
            let timeout = until
                .checked_duration_since(Instant::now())
                .ok_or(SubscriptionUnverified)?;
            let version =
                detection::version(platform, &env, program.as_path(), timeout).ok_or(Version)?;
            if !antigravity::supported(Some(version.trim_start_matches('v'))) {
                return Err(Version);
            }
            let Some(Answer::Windows(windows)) =
                agy_usage::read_usage(platform, env.clone(), program.as_path().to_owned(), until)
            else {
                return Err(SubscriptionUnverified);
            };
            fresh = windows;
            &fresh
        }
    };
    let model = plan.generation.binding.model.as_deref();
    let at = crate::supervisor::now();
    antigravity_windows(windows, model, at)?;
    let current = service
        .store_handle()
        .and_then(|store| store.lock().ok()?.account(&row.account.id).ok().flatten())
        .filter(|current| {
            current.account.client == row.account.client
                && current.canonical == row.canonical
                && current.file_id == row.file_id
        })
        .ok_or(SubscriptionUnverified)?;
    if preflight && current.account.sign_in != row.account.sign_in {
        return Err(SignInChanged);
    }
    if !same_antigravity_sign_in(&current.account.sign_in, &row.account.sign_in) {
        return Err(SubscriptionUnverified);
    }
    antigravity_settings(service, &current)?;
    if let Some(ceiling) = current.account.limit_ceiling_percent
        && windows.iter().any(|window| {
            window
                .used_percent
                .as_ref()
                .and_then(serde_json::Number::as_f64)
                .is_some_and(|used| used >= f64::from(ceiling))
        })
    {
        return Err(Ceiling);
    }
    if platform
        .paths
        .canonicalize(&plan.spec.program)
        .ok()
        .as_ref()
        != Some(&program)
        || platform.paths.file_id(program.as_path()).ok().as_ref() != Some(&file)
        || !std::fs::metadata(program.as_path())
            .is_ok_and(|current| same_file_revision(&revision, &current))
    {
        return Err(Version);
    }
    plan.spec.program = program.as_path().to_owned();
    settings["modelProvider"] = Value::String(String::new());
    settings["useG1Credits"] = Value::Bool(false);
    plan.antigravity_pin = Some(AntigravityPin {
        account: current.account.id,
        home: current.canonical,
        home_file: current.file_id,
        sign_in: current.account.sign_in,
        preflight,
        program_file: file,
        program_revision: revision,
        env,
    });
    Ok(())
}

/// Both groups must have current windows. The vendor limit itself binds only the selected model.
fn antigravity_windows(
    windows: &[AccountLimitWindow],
    model: Option<&str>,
    at: i64,
) -> Result<(), AntigravityRefusal> {
    use AntigravityRefusal::*;
    let used_up = |group: &str| {
        ["weekly", "5h"]
            .into_iter()
            .map(|period| {
                windows
                    .iter()
                    .find(|window| window.name.split_once('.') == Some((group, period)))
                    .and_then(|window| {
                        let used = window.used_percent.as_ref()?.as_f64()?;
                        let current = match window.resets_at.as_deref() {
                            Some(reset) => {
                                parse_limit_timestamp(reset).is_some_and(|reset| reset > at)
                            }
                            None => used == 0.0 && !window.reached,
                        };
                        current.then_some(window.reached)
                    })
            })
            .try_fold(false, |reached, window| Some(window? || reached))
            .ok_or(SubscriptionUnverified)
    };
    let gemini = used_up("Gemini Models")?;
    let hosted = used_up("Claude and GPT models")?;
    let reached = match model {
        Some(model) if model.starts_with("gemini-") => gemini,
        Some(model) if model.starts_with("claude-") || model.starts_with("gpt-") => hosted,
        _ => gemini || hosted,
    };
    if reached { Err(Limit) } else { Ok(()) }
}

fn in_file(kind: Kind, path: &Path) -> NoPlan {
    in_file_with_host(kind, path, None)
}

fn in_file_with_host(kind: Kind, path: &Path, host: Option<String>) -> NoPlan {
    NoPlan::Named(
        PaidElsewhere {
            kind,
            path: Some(path.to_string_lossy().into_owned()),
            variable: None,
        },
        host,
    )
}

fn route_host(address: Option<&str>) -> Option<String> {
    url::Url::parse(address?)
        .ok()?
        .host_str()
        .map(str::to_owned)
}

/// The one to tell the person of. While something hides who pays, a key beside it does not say it.
fn first_of(found: impl IntoIterator<Item = Shown>) -> Shown {
    let rank = |found: &NoPlan| match found {
        NoPlan::Named(named, _) => match named.kind {
            Kind::Unreadable => 0,
            Kind::Way => 1,
            Kind::Address => 2,
            Kind::Key => 3,
            Kind::KeyCommand => 4,
        },
        NoPlan::Unproven => 5,
    };
    let found = found.into_iter().filter_map(Result::err);
    found.min_by_key(rank).map_or(Ok(()), Err)
}

/// A move requires the ADE shared store on both sides. Check its rollout as well as the
/// thread metadata so that the file fallback uses the same provider.
pub(crate) fn codex_saved_openai(service: &Service, id: &str) -> bool {
    codex_shared_provider(service, id, Duration::ZERO) == Ok(Some(true))
}

fn codex_shared_provider(
    service: &Service,
    id: &str,
    busy_wait: Duration,
) -> Result<Option<bool>, NoPlan> {
    let store = service.ensure_codex_store().map_err(|_| NoPlan::Unproven)?;
    codex_provider_at(
        service,
        &store.join("sessions"),
        &store.join("sqlite").join(CODEX_STATE_DB),
        id,
        None,
        busy_wait,
    )
}

fn codex_provider_at(
    service: &Service,
    sessions: &Path,
    database: &Path,
    id: &str,
    confined: Option<&dyn Paths>,
    busy_wait: Duration,
) -> Result<Option<bool>, NoPlan> {
    let rollout = rollout_provider(sessions, id, confined)?;
    if rollout != Some(true) {
        return Ok(rollout);
    }
    let openai = match std::fs::symlink_metadata(database) {
        Err(error) if error.kind() == ErrorKind::NotFound => true,
        Ok(meta) if meta.is_file() && !is_link(&meta) => {
            sqlite_provider(service, database, id, busy_wait)?.unwrap_or(true)
        }
        _ => return Err(NoPlan::Unproven),
    };
    Ok(Some(openai))
}

fn rollout_provider(
    sessions: &Path,
    id: &str,
    confined: Option<&dyn Paths>,
) -> Result<Option<bool>, NoPlan> {
    crate::dialogue::codex::find_session_meta(sessions, id, confined)
        .map_err(|_| NoPlan::Unproven)?
        .map(|rollout| {
            rollout["model_provider"]
                .as_str()
                .map(|name| name == "openai")
                .ok_or(NoPlan::Unproven)
        })
        .transpose()
}

fn linked_codex_provider(
    service: &Service,
    home: &Path,
    configured: Option<Result<PathBuf, NoPlan>>,
    id: &str,
    busy_wait: Duration,
) -> Result<Option<bool>, NoPlan> {
    let paths = service.platform.paths.as_ref();
    let sessions = linked_directory(paths, home, "sessions").map_err(|_| NoPlan::Unproven)?;
    // Sandbox launches can write the thread into the account's database while
    // other launches write into the configured one.
    let started = Instant::now();
    let own = linked_sqlite_provider(service, home, id, busy_wait);
    let configured = configured.map_or(Ok(None), |directory| {
        let directory = directory?;
        let remaining = busy_wait.saturating_sub(started.elapsed());
        linked_sqlite_provider(service, &directory, id, remaining)
    });
    if own == Ok(Some(false)) || configured == Ok(Some(false)) {
        return Ok(Some(false));
    }
    let rollout = rollout_provider(&sessions, id, Some(paths))?;
    if rollout == Some(false) {
        return Ok(rollout);
    }
    own?;
    configured?;
    Ok(rollout)
}

fn linked_sqlite_provider(
    service: &Service,
    directory: &Path,
    id: &str,
    busy_wait: Duration,
) -> Result<Option<bool>, NoPlan> {
    match directory.join(CODEX_STATE_DB).symlink_metadata() {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() && !is_link(&meta) => {
            let directory = service
                .platform
                .paths
                .canonicalize(directory)
                .map_err(|_| NoPlan::Unproven)?;
            sqlite_provider(
                service,
                &directory.as_path().join(CODEX_STATE_DB),
                id,
                busy_wait,
            )
        }
        _ => Err(NoPlan::Unproven),
    }
}

fn sqlite_provider(
    _service: &Service,
    path: &Path,
    id: &str,
    busy_wait: Duration,
) -> Result<Option<bool>, NoPlan> {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Err(NoPlan::Unproven);
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| NoPlan::Unproven)?;
    db.busy_timeout(Duration::ZERO)
        .map_err(|_| NoPlan::Unproven)?;
    let deadline = Instant::now() + busy_wait;
    loop {
        let provider = db
            .query_row(
                "SELECT model_provider = 'openai' FROM threads WHERE id = ?1",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .optional();
        match provider {
            Ok(provider) => return Ok(provider),
            Err(error)
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                if busy_wait.is_zero() {
                    return Err(NoPlan::Unproven);
                }
                // The test writer commits at this gate. Retry without counting the gate's pause.
                #[cfg(test)]
                if _service.pty.pass_codex_payer_busy() {
                    continue;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(NoPlan::Unproven);
                }
                std::thread::sleep(remaining.min(CODEX_PAYER_BUSY_RETRY));
                if Instant::now() >= deadline {
                    return Err(NoPlan::Unproven);
                }
            }
            Err(_) => return Err(NoPlan::Unproven),
        }
    }
}

fn sqlite_directory(value: &str, base: &Path, user_home: &Path) -> Option<PathBuf> {
    let value = Path::new(value);
    let path = match value.strip_prefix("~") {
        Ok(suffix) => user_home.join(suffix),
        Err(_) => base.join(value),
    };
    if !path.is_absolute() {
        return None;
    }
    // Codex resolves AbsolutePathBuf lexically before the SQLite open.
    let mut directory = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir if directory.file_name().is_some() => {
                directory.pop();
            }
            Component::ParentDir | Component::CurDir => {}
            part => directory.push(part),
        }
    }
    Some(directory)
}

/// Admission accepts only a proven OpenAI provider. The default history keeps its
/// original `None` for both missing and unreadable evidence.
pub(super) fn resume_codex_provider(
    service: &Service,
    home: &Path,
    cwd: &Path,
    env: &Environment,
    thread: (&str, CodexResumeStore),
) -> Result<Option<bool>, NoPlan> {
    read_resume_codex_provider(
        service,
        home,
        cwd,
        env,
        thread,
        ResumeProviderRead::Admission,
    )
}

/// For disclosure and the replacement pause, `Ok(None)` means no rollout and
/// `Err` means the provider could not be read. Call with no store lock held.
pub(super) fn conversation_codex_provider(
    service: &Service,
    home: &Path,
    cwd: &Path,
    env: &Environment,
    thread: (&str, CodexResumeStore),
) -> Result<Option<bool>, NoPlan> {
    read_resume_codex_provider(
        service,
        home,
        cwd,
        env,
        thread,
        ResumeProviderRead::Disclosure,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResumeProviderRead {
    Admission,
    Disclosure,
}

fn read_resume_codex_provider(
    service: &Service,
    home: &Path,
    cwd: &Path,
    env: &Environment,
    (id, store): (&str, CodexResumeStore),
    read: ResumeProviderRead,
) -> Result<Option<bool>, NoPlan> {
    let busy_wait = match read {
        ResumeProviderRead::Admission => Duration::ZERO,
        ResumeProviderRead::Disclosure => CODEX_PAYER_BUSY_WAIT,
    };
    let fs = StdFs::new(service.platform.paths.clone());
    for (root, file) in codex_outer_configs(&fs, home, cwd) {
        if read_codex_config(&fs, root, file)?
            .is_some_and(|config| config.contains_key("sqlite_home"))
        {
            // This file may choose a different database from the account's settings.
            return Err(NoPlan::Unproven);
        }
    }
    let config = read_codex_config(&fs, home, "config.toml")?;
    let configured = config.as_ref().and_then(|config| config.get("sqlite_home"));
    let inherited = env
        .get(OsStr::new(CODEX_SQLITE_VARIABLE))
        .and_then(OsStr::to_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let user_home = service.platform.paths.home();
    let user_home = if std::env::consts::OS == "windows" {
        user_home
    } else {
        env.get(OsStr::new("HOME"))
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .unwrap_or(user_home)
    };
    let location = if let Some(value) = configured {
        Some((value.as_str().ok_or(NoPlan::Unproven)?, home))
    } else {
        inherited
            .filter(|_| !matches!(store, CodexResumeStore::Assigned))
            .map(|value| (value, cwd))
    };
    let directory = location
        .map(|(value, base)| sqlite_directory(value, base, user_home).ok_or(NoPlan::Unproven));
    if matches!(store, CodexResumeStore::Adopted) {
        match home.join("sessions").symlink_metadata() {
            Ok(meta) if is_link(&meta) => {
                return linked_codex_provider(service, home, directory, id, busy_wait);
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(NoPlan::Unproven),
        }
    }
    let Some(directory) = directory else {
        let provider = match store {
            CodexResumeStore::Adopted => {
                let paths = service.platform.paths.as_ref();
                let home = paths.canonicalize(home).map_err(|_| NoPlan::Unproven)?;
                let home = home.as_path();
                codex_provider_at(
                    service,
                    &home.join("sessions"),
                    &home.join(CODEX_STATE_DB),
                    id,
                    Some(paths),
                    busy_wait,
                )
            }
            CodexResumeStore::Assigned | CodexResumeStore::Legacy => {
                codex_shared_provider(service, id, busy_wait)
            }
        };
        if read == ResumeProviderRead::Disclosure
            && matches!(store, CodexResumeStore::Legacy)
            && provider == Ok(None)
            && crate::dialogue::codex::find_session_meta(&home.join("sessions"), id, None)
                .map_err(|_| NoPlan::Unproven)?
                .is_some()
        {
            // A legacy home can still resume locally without shared payer evidence.
            return Err(NoPlan::Unproven);
        }
        return match read {
            ResumeProviderRead::Admission => Ok(provider.ok().flatten()),
            ResumeProviderRead::Disclosure => provider,
        };
    };
    let directory = fs.canonicalize(&directory?).map_err(|_| NoPlan::Unproven)?;
    let database = directory.join(CODEX_STATE_DB);
    let provider = sqlite_provider(service, &database, id, busy_wait);
    if provider == Ok(Some(false)) {
        return provider;
    }
    let paths = service.platform.paths.as_ref();
    let (home, confined) = match store {
        CodexResumeStore::Adopted => (
            paths
                .canonicalize(home)
                .map_err(|_| NoPlan::Unproven)?
                .as_path()
                .to_owned(),
            Some(paths),
        ),
        _ => (home.to_owned(), None),
    };
    let rollout = rollout_provider(&home.join("sessions"), id, confined)?;
    if rollout == Some(false) {
        return Ok(rollout);
    }
    let provider = provider?;
    if read == ResumeProviderRead::Disclosure && rollout.is_none() {
        return match store {
            CodexResumeStore::Adopted => Ok(None),
            CodexResumeStore::Assigned | CodexResumeStore::Legacy => Ok(provider),
        };
    }
    provider.map(Some).ok_or(NoPlan::Unproven)
}

/// Set in the per-launch Claude settings so a user or project file cannot replace them.
pub(crate) fn claude_owned_key_pin() -> impl Iterator<Item = (&'static str, &'static str)> {
    std::iter::once((CLAUDE_ADDRESS, CLAUDE_ORIGIN))
        .chain(CLAUDE_PIN_EMPTY.iter().map(|&name| (name, "")))
}

fn claude_pin_covers(name: &str) -> bool {
    claude_owned_key_pin().any(|(pinned, _)| pinned == name)
}

/// The subscription launch strips these shell overrides before applying the settings
/// checks. No credentials or setting values are retained in the result.
pub(crate) fn subscription_environment(client: AccountClient, env: &mut Environment) {
    let names: &[&str] = match client {
        AccountClient::Codex => CODEX_OVERRIDES,
        AccountClient::ClaudeCode => CLAUDE_OVERRIDES,
        _ => &[],
    };
    for name in names {
        env.remove(OsStr::new(name));
    }
}

/// Remove shell settings that could change the vendor or the payer of an owned key.
pub(crate) fn owned_key_environment(client: AccountClient, env: &mut Environment) {
    match client {
        AccountClient::ClaudeCode => {
            for name in claude_names() {
                env.remove(OsStr::new(name));
            }
        }
        AccountClient::Codex => {
            for name in CODEX_ROUTE.iter().chain(CODEX_OWNED_OVERRIDES) {
                env.remove(OsStr::new(*name));
            }
        }
        _ => {}
    }
}

pub(crate) fn require_owned_key_route(
    service: &Service,
    client: AccountClient,
    id: &str,
    home: &Path,
    cwd: &Path,
    env: &Environment,
) -> super::Result<()> {
    let fs = StdFs::new(service.platform.paths.clone());
    let system = match client {
        AccountClient::Codex => codex_system_layers(env),
        AccountClient::ClaudeCode => {
            owned_key_registry_layer(claude_registry_policy())
                .map_err(|cause| owned_key_route_error(client, id, cause))?;
            claude_preferences(host_os(), policy_user(env))
        }
        _ => Vec::new(),
    };
    owned_key_settings(&fs, client, home, cwd, env, &system)
        .map_err(|cause| owned_key_route_error(client, id, cause))
}

fn owned_key_registry_layer(path: Option<&Path>) -> Shown {
    path.map_or(Ok(()), |path| Err(in_file(Kind::Unreadable, path)))
}

fn owned_key_route_error(client: AccountClient, id: &str, cause: NoPlan) -> Error<ErrorCode> {
    let mut details = json!({"account_id": id, "reason": "key_route"});
    let vendor = match client {
        AccountClient::ClaudeCode => Some(("Anthropic", "api.anthropic.com")),
        AccountClient::Codex => Some(("OpenAI", "api.openai.com")),
        _ => None,
    };
    if let Some((name, _)) = vendor {
        details["vendor"] = json!(name);
    }
    if let NoPlan::Named(named, host) = cause {
        if let Some(path) = named.path.or(named.variable) {
            details["path"] = json!(path);
        }
        if let Some(host) = host
            && vendor.is_none_or(|(_, official)| {
                !host.trim_end_matches('.').eq_ignore_ascii_case(official)
            })
        {
            details["host"] = json!(host);
        }
    }
    crate::ipc::error(
        ErrorCode::AccountUnusable,
        "The key cannot start until the settings leave it on its own vendor",
        false,
        details,
    )
}

fn owned_key_settings(
    fs: &dyn HomeFs,
    client: AccountClient,
    home: &Path,
    cwd: &Path,
    env: &Environment,
    system: &[PathBuf],
) -> Shown {
    match client {
        AccountClient::ClaudeCode => {
            let mut found = claude_files(fs, home, cwd, env, ClaudeSettingsUse::OwnedKeyPersonal);
            if ade_platform::host_os() == ade_platform::HostOs::Windows
                && let Some(main) = claude::linked_main_checkout(cwd, env)
            {
                found.push(claude_file(
                    fs,
                    &main,
                    claude::LOCAL_SETTINGS,
                    ClaudeSettingsUse::OwnedKeyPersonal,
                ));
            }
            first_of(
                claude_environment_named(
                    env,
                    claude_names().filter(|name| !claude_pin_covers(name)),
                )
                .into_iter()
                .chain(found.into_iter().map(|says| says.any))
                .chain(system.iter().map(|path| opaque_policy_layer(fs, path))),
            )
        }
        AccountClient::Codex => {
            let home_layers = codex_home_layers(home, host_os())
                .map_err(|path| in_file(Kind::Unreadable, &path))?;
            first_of(
                codex_environment(env, CODEX_OWNED_OVERRIDES)
                    .chain(system.iter().map(|path| owned_key_system_layer(fs, path)))
                    .chain(home_layers.iter().map(|path| opaque_policy_layer(fs, path)))
                    .chain(
                        std::iter::once((home, "config.toml"))
                            .chain(codex_project_configs(fs, home, cwd))
                            .map(|(root, file)| {
                                let Some(config) = read_codex_config(fs, root, file)? else {
                                    return Ok(());
                                };
                                let overrides_provider = config
                                    .get("model_providers")
                                    .and_then(toml::Value::as_table)
                                    .is_some_and(|providers| {
                                        providers.contains_key(CODEX_OWNED_PROVIDER)
                                    });
                                if config.contains_key(CODEX_INCLUDE)
                                    || overrides_provider
                                    || codex_config_shown(
                                        &config,
                                        root,
                                        file,
                                        &mut Vec::new(),
                                        true,
                                    )
                                    .is_err()
                                {
                                    Err(in_file_with_host(
                                        Kind::Way,
                                        &root.join(file),
                                        codex_route_host(&config),
                                    ))
                                } else {
                                    Ok(())
                                }
                            }),
                    ),
            )
        }
        _ => Err(NoPlan::Unproven),
    }
}

fn opaque_policy_layer(fs: &dyn HomeFs, path: &Path) -> Shown {
    match fs.metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err(in_file(Kind::Unreadable, path)),
    }
}

fn owned_key_system_layer(fs: &dyn HomeFs, path: &Path) -> Shown {
    let (Some(root), Some(file)) = (path.parent(), path.file_name().and_then(OsStr::to_str)) else {
        return Err(in_file(Kind::Unreadable, path));
    };
    let Some(config) = read_codex_config(fs, root, file)? else {
        return Ok(());
    };
    // Machine settings can outrank launch arguments. Reading one address is not enough to
    // prove how the client applies the entire layer.
    Err(in_file_with_host(
        Kind::Way,
        path,
        codex_route_host(&config),
    ))
}

/// The provider and command for a Codex account backed by the system key store.
pub(crate) fn owned_codex_provider(forwarder: &Path) -> io::Result<[String; 2]> {
    let command = forwarder
        .to_str()
        .ok_or_else(|| io::Error::other("the account key helper path is not UTF-8"))?;
    let settings = toml::Value::Table(toml::Table::from_iter([
        ("name".into(), "adehq".into()),
        ("base_url".into(), "https://api.openai.com/v1".into()),
        ("wire_api".into(), "responses".into()),
        (
            "auth".into(),
            toml::Value::Table(toml::Table::from_iter([
                ("command".into(), command.into()),
                ("refresh_interval_ms".into(), OWNED_KEY_REFRESH_MS.into()),
                (
                    "args".into(),
                    toml::Value::Array(vec!["--ade-cli".into(), "account-key".into()]),
                ),
            ])),
        ),
    ]));
    Ok([
        format!("model_provider=\"{CODEX_OWNED_PROVIDER}\""),
        format!("model_providers.{CODEX_OWNED_PROVIDER}={settings}"),
    ])
}

/// Whether the plan pays for a session there. Of a refusal it says what names another payer.
pub(super) fn prepare(
    service: &Service,
    client: AccountClient,
    home: &Path,
    cwd: &Path,
    env: &mut Environment,
    codex: CodexBilling<'_>,
    whose: Whose,
) -> Shown {
    let fs = StdFs::new(service.platform.paths.clone());
    match client {
        AccountClient::Codex => {
            prepare_codex(&fs, home, cwd, env, codex)?;
            match codex {
                CodexBilling::New => Ok(()),
                CodexBilling::Resume { id, store } => {
                    (resume_codex_provider(service, home, cwd, env, (id, store))? == Some(true))
                        .then_some(())
                        .ok_or(NoPlan::Unproven)
                }
                CodexBilling::Move { openai } => openai.then_some(()).ok_or(NoPlan::Unproven),
            }
        }
        AccountClient::ClaudeCode => {
            let settings = claude_settings(&fs, home, cwd, env);
            match whose {
                Whose::Any => settings.any,
                Whose::AgentsOwn => settings.beside_a_token,
            }
        }
        AccountClient::QwenCode => first_of(
            crate::agents::qwen::billing_settings(env, cwd, home)
                .iter()
                .map(|path| {
                    let (parent, name) = path
                        .parent()
                        .zip(path.file_name())
                        .ok_or(NoPlan::Unproven)?;
                    json_config(&fs, parent, Path::new(name), |settings| {
                        qwen_subscription(settings)
                            .then_some(())
                            .ok_or((Kind::Way, None))
                    })
                }),
        ),
        AccountClient::Antigravity | AccountClient::OpenCode2 => Err(NoPlan::Unproven),
    }
}

/// Whether the settings that count in this folder name the token of a subscription and no other
/// payer.
pub(super) fn claude_names_only_a_token(
    service: &Service,
    home: &Path,
    cwd: &Path,
    env: &Environment,
) -> bool {
    let fs = StdFs::new(service.platform.paths.clone());
    only_a_token(&fs, home, cwd, env)
}

fn only_a_token(fs: &dyn HomeFs, home: &Path, cwd: &Path, env: &Environment) -> bool {
    let says = claude_settings(fs, home, cwd, env);
    says.beside_a_token.is_ok() && says.any.is_err()
}

/// What names another payer than the sign-in in the folder. Both answers are of one read: where each
/// has a read of its own, a payer that is written between the two looks like a token.
struct Says {
    any: Shown,
    /// The same without the token of a subscription.
    beside_a_token: Shown,
}

/// The environment of a launch and every settings file that counts in `cwd`, each read once.
fn claude_settings(fs: &dyn HomeFs, home: &Path, cwd: &Path, env: &Environment) -> Says {
    let found = claude_files(fs, home, cwd, env, ClaudeSettingsUse::Existing);
    let (any, beside): (Vec<_>, Vec<_>) = (found.into_iter())
        .map(|says| (says.any, says.beside_a_token))
        .unzip();
    let environment = claude_environment(env);
    Says {
        any: first_of(environment.iter().cloned().chain(any)),
        beside_a_token: first_of(environment.iter().cloned().chain(beside)),
    }
}

/// All Claude settings layers, in the same order for subscription and owned-key checks.
fn claude_files(
    fs: &dyn HomeFs,
    home: &Path,
    cwd: &Path,
    env: &Environment,
    usage: ClaudeSettingsUse,
) -> Vec<Says> {
    let check = |root: &Path, file: &str| claude_file(fs, root, file, usage);
    let managed = match usage {
        ClaudeSettingsUse::OwnedKeyPersonal => ClaudeSettingsUse::OwnedKeyManaged,
        _ => usage,
    };
    let mut found = vec![
        check(home, "settings.json"),
        claude_file(fs, home, "remote-settings.json", managed),
    ];
    for root in project_ancestors(cwd) {
        found.push(check(root, ".claude/settings.json"));
        found.push(check(root, claude::LOCAL_SETTINGS));
    }
    if let Some(root) = claude::local_settings_root(cwd, env) {
        found.push(check(&root, claude::LOCAL_SETTINGS));
    }
    found.extend(claude_managed(fs, env, managed));
    found
}

/// What the environment of a launch names in place of the sign-in.
fn claude_environment(env: &Environment) -> Vec<Shown> {
    claude_environment_named(env, claude_names())
}

fn claude_environment_named(
    env: &Environment,
    names: impl Iterator<Item = &'static str>,
) -> Vec<Shown> {
    names
        .filter(|name| env.get(OsStr::new(name)).is_some())
        .map(|name| {
            Err(in_environment_with_host(
                claude_kind(name),
                name,
                env,
                CLAUDE_ADDRESS,
            ))
        })
        .collect()
}

fn in_environment(kind: Kind, name: &str) -> NoPlan {
    NoPlan::Named(
        PaidElsewhere {
            kind,
            path: None,
            variable: Some(name.into()),
        },
        None,
    )
}

fn in_environment_with_host(kind: Kind, name: &str, env: &Environment, address: &str) -> NoPlan {
    let mut failure = in_environment(kind, name);
    if name == address
        && let NoPlan::Named(_, host) = &mut failure
    {
        *host = route_host(env.get(OsStr::new(name)).and_then(OsStr::to_str));
    }
    failure
}

fn codex_environment<'a>(
    env: &'a Environment,
    overrides: &'a [&str],
) -> impl Iterator<Item = Shown> + 'a {
    CODEX_ROUTE
        .iter()
        .chain(overrides)
        .filter(move |name| env.get(OsStr::new(name)).is_some())
        .map(move |name| {
            Err(in_environment_with_host(
                Kind::Way,
                name,
                env,
                "OPENAI_BASE_URL",
            ))
        })
}

fn claude_names() -> impl Iterator<Item = &'static str> {
    CLAUDE_OVERRIDES
        .iter()
        .chain(CLAUDE_ROUTE)
        .chain(CLAUDE_FEDERATION)
        .copied()
}

fn claude_kind(name: &str) -> Kind {
    match name {
        CLAUDE_KEY => Kind::Key,
        CLAUDE_ADDRESS => Kind::Address,
        _ => Kind::Way,
    }
}

fn prepare_codex(
    fs: &dyn HomeFs,
    home: &Path,
    cwd: &Path,
    env: &mut Environment,
    codex: CodexBilling<'_>,
) -> Shown {
    let mut found: Vec<Shown> = codex_environment(env, &[]).collect();
    let mut names = Vec::new();
    let check = |root: &Path, file, names: &mut Vec<String>, allow_sqlite| {
        if allow_sqlite {
            codex_config(fs, root, file, names)
        } else {
            check_codex_config(fs, root, file, names, false)
        }
    };
    found.push(check(
        home,
        "config.toml",
        &mut names,
        !matches!(codex, CodexBilling::Move { .. }),
    ));
    let allow_sqlite = !matches!(codex, CodexBilling::Move { .. });
    for (root, file) in codex_outer_configs(fs, home, cwd) {
        found.push(check(root, file, &mut names, allow_sqlite));
    }
    first_of(found)?;
    // Only the automatic target spawn uses this environment. Keep the verified
    // subscription route free of a fallback key even if the client reauthenticates.
    env.remove(OsStr::new("OPENAI_API_KEY"));
    for name in names {
        env.remove(OsStr::new(&name));
    }
    Ok(())
}

fn codex_outer_configs<'a>(
    fs: &dyn HomeFs,
    home: &Path,
    cwd: &'a Path,
) -> Vec<(&'a Path, &'static str)> {
    let mut files = codex_project_configs(fs, home, cwd);
    if std::env::consts::OS == "linux" {
        let file = Path::new(CODEX_UNIX_CONFIG);
        files.extend(file.parent().zip(file.file_name().and_then(OsStr::to_str)));
    }
    files
}

fn codex_project_configs<'a>(
    fs: &dyn HomeFs,
    home: &Path,
    cwd: &'a Path,
) -> Vec<(&'a Path, &'static str)> {
    let canonical_home = fs.canonicalize(home).ok();
    let mut files = Vec::new();
    for root in project_ancestors(cwd) {
        let dot_codex = root.join(".codex");
        let of_account = dot_codex == home
            || canonical_home.as_ref().is_some_and(|home| {
                fs.canonicalize(&dot_codex)
                    .as_ref()
                    .is_ok_and(|dir| dir == home)
            });
        if !of_account {
            files.push((root, ".codex/config.toml"));
        }
    }
    files
}

/// Match the default vendor root search, including .git files in linked worktrees.
pub(crate) fn project_ancestors(cwd: &Path) -> impl Iterator<Item = &Path> {
    let root = cwd
        .ancestors()
        .find(|dir| {
            let marker = dir.join(".git");
            std::fs::metadata(&marker)
                .is_ok_and(|meta| !meta.is_dir() || marker.join("HEAD").exists())
        })
        .unwrap_or(cwd);
    cwd.ancestors().take_while(move |dir| dir.starts_with(root))
}

fn config_bytes(fs: &dyn HomeFs, root: &Path, file: &Path) -> io::Result<Option<Vec<u8>>> {
    let path = root.join(file);
    match fs.metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        result => {
            result?;
            let resolved = Guard::new(fs, root)
                .admit(&path)
                .map_err(|_| ErrorKind::InvalidData)?;
            if fs.metadata(&resolved)?.kind != EntryKind::File {
                return Err(ErrorKind::InvalidData.into());
            }
            fs.read(&resolved, CONFIG_LIMIT).map(Some)
        }
    }
}

/// A file that is not there names nothing. What a reader or a parser says of one that cannot be
/// read is dropped: it can quote the file.
fn json_config(
    fs: &dyn HomeFs,
    root: &Path,
    file: &Path,
    check: impl FnOnce(&Value) -> Result<(), (Kind, Option<String>)>,
) -> Shown {
    let settings = match config_bytes(fs, root, file) {
        Ok(None) => return Ok(()),
        Ok(Some(bytes)) => serde_json::from_slice::<Value>(&bytes).ok(),
        Err(_) => None,
    };
    settings
        .filter(Value::is_object)
        .ok_or((Kind::Unreadable, None))
        .and_then(|settings| check(&settings))
        .map_err(|(kind, host)| in_file_with_host(kind, &root.join(file), host))
}

fn codex_config(fs: &dyn HomeFs, root: &Path, file: &str, names: &mut Vec<String>) -> Shown {
    check_codex_config(fs, root, file, names, true)
}

fn read_codex_config(
    fs: &dyn HomeFs,
    root: &Path,
    file: &str,
) -> Result<Option<toml::Table>, NoPlan> {
    let path = root.join(file);
    let config = match config_bytes(fs, root, Path::new(file)) {
        Ok(None) => return Ok(None),
        Ok(Some(bytes)) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| toml::from_str::<toml::Table>(text).ok()),
        Err(_) => None,
    };
    config
        .map(Some)
        .ok_or_else(|| in_file(Kind::Unreadable, &path))
}

/// Either side of a move must use the shared store assigned by ADE.
pub(super) fn codex_uses_shared_store(service: &Service, home: &Path) -> bool {
    let fs = StdFs::new(service.platform.paths.clone());
    read_codex_config(&fs, home, "config.toml")
        .is_ok_and(|config| config.is_none_or(|config| !config.contains_key("sqlite_home")))
}

fn check_codex_config(
    fs: &dyn HomeFs,
    root: &Path,
    file: &str,
    names: &mut Vec<String>,
    allow_sqlite: bool,
) -> Shown {
    let Some(config) = read_codex_config(fs, root, file)? else {
        return Ok(());
    };
    codex_config_shown(&config, root, file, names, allow_sqlite)
}

fn codex_config_shown(
    config: &toml::Table,
    root: &Path,
    file: &str,
    names: &mut Vec<String>,
    allow_sqlite: bool,
) -> Shown {
    if codex_plan(config, names) {
        return if allow_sqlite || !config.contains_key("sqlite_home") {
            Ok(())
        } else {
            Err(NoPlan::Unproven)
        };
    }
    // The other keys are refused because a move cannot follow them, not because somebody else pays.
    let elsewhere = config
        .get("model_provider")
        .is_some_and(|value| value.as_str() != Some("openai"))
        || config
            .get("forced_login_method")
            .is_some_and(|value| value.as_str() != Some("chatgpt"))
        || ["openai_base_url", "chatgpt_base_url"]
            .iter()
            .any(|key| config.contains_key(*key))
        || selected_profile(config).is_some_and(|profile| {
            // Codex reads no other key of a profile that says who pays.
            profile
                .get("model_provider")
                .is_some_and(|value| value.as_str() != Some("openai"))
                || profile.contains_key("chatgpt_base_url")
        });
    Err(match elsewhere {
        true => in_file(Kind::Way, &root.join(file)),
        false => NoPlan::Unproven,
    })
}

/// The profile that this file selects and holds. Codex reads one up to 0.133.0; since 0.134.0 it does
/// not start with such a file (`core/src/config/mod.rs`). A profile in a file of its own is selected
/// on the command line alone, where adehq names none.
fn selected_profile(config: &toml::Table) -> Option<&toml::Table> {
    let name = config.get("profile")?.as_str()?;
    config.get("profiles")?.as_table()?.get(name)?.as_table()
}

fn codex_route_host(config: &toml::Table) -> Option<String> {
    let profile = selected_profile(config);
    let provider = profile
        .and_then(|profile| profile.get("model_provider"))
        .or_else(|| config.get("model_provider"));
    let address = if let Some(provider) = provider.filter(|value| value.as_str() != Some("openai"))
    {
        config
            .get("model_providers")?
            .as_table()?
            .get(provider.as_str()?)?
            .as_table()?
            .get("base_url")
    } else {
        profile
            .and_then(|profile| profile.get("chatgpt_base_url"))
            .or_else(|| config.get("openai_base_url"))
            .or_else(|| config.get("chatgpt_base_url"))
    };
    route_host(address.and_then(toml::Value::as_str))
}

fn codex_plan(config: &toml::Table, names: &mut Vec<String>) -> bool {
    let selected = config
        .get("model_provider")
        .is_none_or(|value| value.as_str() == Some("openai"));
    if !selected
        || ["profile", "openai_base_url", "chatgpt_base_url"]
            .iter()
            .any(|key| config.contains_key(*key))
        || config
            .get("sqlite_home")
            .is_some_and(|value| !value.is_str())
        || config.get("project_root_markers").is_some_and(|value| {
            !value.as_array().is_some_and(
                |markers| matches!(markers.as_slice(), [marker] if marker.as_str() == Some(".git")),
            )
        })
        || config
            .get("forced_login_method")
            .is_some_and(|value| value.as_str() != Some("chatgpt"))
    {
        return false;
    }
    config.get("model_providers").is_none_or(|providers| {
        providers.as_table().is_some_and(|providers| {
            !providers.contains_key("openai")
                && providers.values().all(|provider| {
                    provider.as_table().is_some_and(|provider| {
                        provider.get("env_key").is_none_or(|name| {
                            provider
                                .get("requires_openai_auth")
                                .is_none_or(|value| value.as_bool() == Some(false))
                                && name.as_str().is_some_and(|name| {
                                    if !name
                                        .bytes()
                                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                                        || name.is_empty()
                                    {
                                        return false;
                                    }
                                    if [
                                        "HOME",
                                        "USERPROFILE",
                                        "PATH",
                                        "CODEX_HOME",
                                        "CODEX_SQLITE_HOME",
                                    ]
                                    .iter()
                                    .any(|key| name.eq_ignore_ascii_case(key))
                                        || name.to_ascii_uppercase().starts_with("ADE_")
                                    {
                                        return false;
                                    }
                                    names.push(name.to_owned());
                                    true
                                })
                        })
                    })
                })
        })
    })
}

/// Whether the settings leave the sign-in of the folder to pay.
fn claude_file(fs: &dyn HomeFs, root: &Path, file: &str, usage: ClaudeSettingsUse) -> Says {
    let personal_pin = matches!(usage, ClaudeSettingsUse::OwnedKeyPersonal);
    let mut token = false;
    let beside_a_token = json_config(fs, root, Path::new(file), |settings| {
        let env = match settings.get("env") {
            None => None,
            Some(env) => Some(env.as_object().ok_or((Kind::Unreadable, None))?),
        };
        let named = |name: &&str| {
            env.is_some_and(|env| {
                env.keys().any(|key| {
                    key.eq_ignore_ascii_case(name) && !(personal_pin && claude_pin_covers(key))
                })
            })
        };
        let names: Vec<_> = claude_names().filter(named).collect();
        token = names.contains(&CLAUDE_TOKEN);
        let others = names.into_iter().filter(|name| *name != CLAUDE_TOKEN);
        let kinds: Vec<_> = others.map(claude_kind).collect();
        // While another address or provider stands there, a key beside it does not say who pays.
        if let Some(kind) = [Kind::Way, Kind::Address, Kind::Key]
            .into_iter()
            .find(|kind| kinds.contains(kind))
        {
            let address = env
                .and_then(|env| {
                    env.iter().find(|(key, _)| {
                        key.eq_ignore_ascii_case(CLAUDE_ADDRESS)
                            && !(personal_pin && claude_pin_covers(key))
                    })
                })
                .and_then(|(_, value)| value.as_str());
            return Err((kind, route_host(address)));
        }
        if matches!(usage, ClaudeSettingsUse::OwnedKeyManaged)
            && settings.get("policyHelper").is_some()
        {
            return Err((Kind::Way, None));
        }
        match settings.get("apiKeyHelper") {
            Some(_) if !personal_pin => Err((Kind::KeyCommand, None)),
            _ => Ok(()),
        }
    });
    let any = if token {
        let token = Err(in_file(claude_kind(CLAUDE_TOKEN), &root.join(file)));
        match usage {
            ClaudeSettingsUse::Existing => token,
            _ => first_of([token, beside_a_token.clone()]),
        }
    } else {
        beside_a_token.clone()
    };
    Says {
        any,
        beside_a_token,
    }
}

pub(super) fn claude_api_settings(
    service: &Service,
    home: &Path,
    env: &Environment,
) -> Result<Value, crate::wire::accounts::ModelCatalogError> {
    use crate::wire::accounts::ModelCatalogError::{InvalidCatalog, Unsupported};

    let fs = StdFs::new(service.platform.paths.clone());
    let route_override = |name: &str| {
        !name.eq_ignore_ascii_case(CLAUDE_KEY)
            && CLAUDE_OVERRIDES
                .iter()
                .chain(CLAUDE_ROUTE)
                .any(|variable| name.eq_ignore_ascii_case(variable))
    };
    if CLAUDE_OVERRIDES
        .iter()
        .chain(CLAUDE_ROUTE)
        .any(|name| route_override(name) && env.get(OsStr::new(name)).is_some())
        || claude_managed(&fs, env, ClaudeSettingsUse::Existing)
            .iter()
            .any(|says| says.any.is_err())
    {
        return Err(Unsupported);
    }
    let settings: Value = match config_bytes(&fs, home, Path::new("settings.json")) {
        Ok(None) => return Ok(Value::Null),
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).map_err(|_| InvalidCatalog)?,
        Err(_) => return Err(InvalidCatalog),
    };
    if !settings.is_object()
        || settings.get("apiKeyHelper").is_some()
        || settings.get("env").is_some_and(|value| {
            value.as_object().is_none_or(|vars| {
                vars.keys().any(|name| {
                    route_override(name)
                        || (name.eq_ignore_ascii_case(CLAUDE_KEY) && name != CLAUDE_KEY)
                }) || vars.get(CLAUDE_KEY).is_some_and(|key| !key.is_string())
            })
        })
    {
        return Err(Unsupported);
    }
    Ok(settings)
}

fn claude_managed(fs: &dyn HomeFs, env: &Environment, usage: ClaudeSettingsUse) -> Vec<Says> {
    let unshown = |why: NoPlan| Says {
        any: Err(why.clone()),
        beside_a_token: Err(why),
    };
    let root = match std::env::consts::OS {
        "linux" => Path::new("/etc/claude-code").to_owned(),
        "macos" => Path::new("/Library/Application Support/ClaudeCode").to_owned(),
        "windows" => {
            let Some(program_files) = env.get(OsStr::new("ProgramFiles")) else {
                return vec![unshown(
                    if matches!(usage, ClaudeSettingsUse::OwnedKeyManaged) {
                        in_environment(Kind::Unreadable, "ProgramFiles")
                    } else {
                        NoPlan::Unproven
                    },
                )];
            };
            Path::new(program_files).join("ClaudeCode")
        }
        _ => return vec![unshown(NoPlan::Unproven)],
    };
    let drop_ins = root.join("managed-settings.d");
    let mut found = vec![claude_file(fs, &root, "managed-settings.json", usage)];
    match fs.read_dir(&drop_ins) {
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => found.push(unshown(in_file(Kind::Unreadable, &drop_ins))),
        Ok(entries) => found.extend(entries.iter().filter_map(|entry| {
            let Some(name) = entry.name.to_str() else {
                let path = drop_ins.join(&entry.name);
                return Some(unshown(in_file(Kind::Unreadable, &path)));
            };
            (!name.starts_with('.') && name.ends_with(".json"))
                .then(|| claude_file(fs, &drop_ins, name, usage))
        })),
    }
    found
}

fn qwen_subscription(settings: &Value) -> bool {
    let Some(auth) = settings
        .get("security")
        .and_then(|security| security.get("auth"))
    else {
        return true;
    };
    auth.is_object()
        && ["selectedType", "enforcedType"].iter().all(|key| {
            auth.get(key)
                .is_none_or(|value| value.as_str() == Some("qwen-subscription"))
        })
}
