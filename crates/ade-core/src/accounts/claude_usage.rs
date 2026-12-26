//! One question to Claude Code about the limits of an account, and what its answer tells.

use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use ade_platform::{CanonicalPath, Environment, FileId, HostOs, LaunchSpec, Platform, host_os};
use chrono::DateTime;
use serde::Deserialize;
use serde_json::{Number, Value};

use super::{
    detection,
    gate::APPS_WEEK,
    home_state,
    launch::apply_environment,
    model_catalog::claude_list,
    whole_run::{After, FollowUp, Output, Proof},
};
use crate::{
    agents::claude::version_at_least,
    store::AccountRecord,
    supervisor::{now, timestamp},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitWindow, HomeState, LimitSource, SignInState,
            parse_limit_timestamp,
        },
        usage::UsageNoneWhy,
    },
};

const CONTROL_MIN: (u32, u32, u32) = (2, 1, 318);
// Open only after a real signed-in Windows reading has been accepted (ADE-473).
const WINDOWS_PROBE_ENABLED: bool = false;
const WINDOWS_MANAGED_SETTINGS: &str = r"C:\Program Files\ClaudeCode";
const CONTROL_ID: &str = "ade-usage";
pub(super) const CONTROL_REQUEST: &[u8] = concat!(
    r#"{"type":"control_request","request_id":"ade-usage","request":{"subtype":"get_usage","skip_behaviors":true}}"#,
    "\n"
).as_bytes();
pub(super) const OUTPUT_BYTES: usize = 1024 * 1024;
/// When the list of models is asked for, after the numbers. The client asks the service for models
/// that it does not know in the background, and has them only if it still runs when they come.
const LIST_AFTER: Duration = Duration::from_secs(3);
/// The client answers from what it has, in well under this.
const LIST_BOUND: Duration = Duration::from_secs(2);
/// Claude Code keeps the state of every project in this file, so it can be long.
const STATE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_WINDOWS: usize = 32;
/// Up to a minute the client gives its own copy back without a word to the service: one of 55 s it
/// gave back, for one of 65 s it asked. Before it asks, it waits for a renewal of the sign-in.
/// Numbers of at most this age also prove that the sign-in was good when they were given, so the
/// core does not ask again while the answer could only be the copy.
pub(crate) const PROOF_MS: i64 = 65_000;

#[cfg(test)]
#[path = "claude_model_window_tests.rs"]
mod model_window_tests;

pub(super) enum Outcome {
    Reading(LimitSource, Vec<AccountLimitWindow>),
    Unavailable(UsageNoneWhy),
    Block(UsageNoneWhy),
}

/// What the client's answer says of the sign-in in the folder (accounts.md 1.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Said {
    /// A personal plan, with numbers that the service gave to this question.
    Fresh,
    /// A personal plan, without such numbers.
    Named,
    /// A plan of an organisation, whose policy can run at every start.
    Organisation,
    /// Nobody is signed in. No sign-in is left that a renewal could lose.
    Nobody,
    /// The service has just refused the saved sign-in, and the client has emptied it. From then on
    /// it says `Nobody`, so this answer comes once.
    Refused,
}

pub(super) struct Answer {
    pub(super) outcome: Outcome,
    /// When the service gave the numbers of `outcome`.
    pub(super) read_at: Option<i64>,
    pub(super) said: Option<Said>,
    /// Numbers of which the client's own copy did not say when they were given.
    pub(super) undated: Option<Vec<AccountLimitWindow>>,
    /// The models, when they were asked for. Kept only of an answer that proves the sign-in.
    pub(super) list: Option<claude_list::List>,
}

impl Answer {
    /// Nothing was asked, or nothing was said.
    pub(super) fn none(why: UsageNoneWhy) -> Self {
        Self {
            outcome: Outcome::Unavailable(why),
            read_at: None,
            said: None,
            undated: None,
            list: None,
        }
    }
}

/// The list of models as one more line to the client of the limits question. `early`: the caller
/// takes the limits at once.
pub(super) fn list_follow_up(early: bool) -> FollowUp {
    FollowUp {
        frame: claude_list::REQUEST,
        answered: claude_list::answered,
        after: LIST_AFTER,
        bound: LIST_BOUND,
        early,
    }
}

/// Whether a policy of an organisation is seen for this folder: its files on this machine, or what
/// the service has saved in the folder. On Windows it also checks the registry. A source that
/// cannot be looked for counts as seen.
fn policy_seen(home: &Path, program_files: Option<&OsStr>, registry_policy: bool) -> bool {
    if registry_policy {
        return true;
    }
    let machine = match host_os() {
        HostOs::Linux => PathBuf::from("/etc/claude-code"),
        HostOs::Macos => PathBuf::from("/Library/Application Support/ClaudeCode"),
        HostOs::Windows => {
            return windows_policy_seen(
                home,
                program_files.map(Path::new),
                Path::new(WINDOWS_MANAGED_SETTINGS),
            );
        }
    };
    machine_policy_seen(&machine)
        || home_policy_seen(home)
        || host_os() == HostOs::Macos
            && !matches!(
                Path::new("/Library/Managed Preferences/com.anthropic.claudecode.plist")
                    .try_exists(),
                Ok(false)
            )
}

fn windows_policy_seen(home: &Path, program_files: Option<&Path>, documented: &Path) -> bool {
    windows_machine_policy_seen(program_files, documented) || home_policy_seen(home)
}

fn windows_machine_policy_seen(program_files: Option<&Path>, documented: &Path) -> bool {
    let Some(root) = program_files.filter(|root| root.is_absolute()) else {
        return true;
    };
    let profile = root.join("ClaudeCode");
    machine_policy_seen(&profile) || profile != documented && machine_policy_seen(documented)
}

fn machine_policy_seen(root: &Path) -> bool {
    [
        "managed-settings.json",
        "managed-settings.d",
        "managed-mcp.json",
    ]
    .iter()
    .any(|name| !matches!(root.join(name).try_exists(), Ok(false)))
}

pub(super) fn home_policy_seen(home: &Path) -> bool {
    ["remote-settings.json", "remote-settings-consent.json"]
        .iter()
        .any(|name| !matches!(home.join(name).try_exists(), Ok(false)))
}

pub(super) fn windows_machine_managed(platform: &Platform, launch: Option<&Environment>) -> bool {
    platform.shells.claude_registry_policy_seen()
        || windows_machine_policy_seen(
            launch
                .and_then(|env| env.get(OsStr::new("ProgramFiles")))
                .map(Path::new),
            Path::new(WINDOWS_MANAGED_SETTINGS),
        )
}

/// Whether settings that an organisation manages can be in force in this folder.
pub(super) fn managed(home: &Path, platform: &Platform, launch: Option<&Environment>) -> bool {
    policy_seen(
        home,
        launch.and_then(|env| env.get(OsStr::new("ProgramFiles"))),
        platform.shells.claude_registry_policy_seen(),
    )
}

/// Why Claude Code is never asked in this folder, whoever is signed in there.
pub(crate) fn unaskable_cached(
    platform: &Platform,
    cache: &PolicyCache,
    row: &AccountRecord,
) -> Option<UsageNoneWhy> {
    if host_os() == HostOs::Windows {
        return view_refusal(row, || {
            cache.refresh_view(row, || {
                let home = row.canonical.as_path();
                platform.paths.file_id(home).as_ref().ok() != Some(&row.file_id)
                    || probe_policy_seen(platform, home)
            })
        });
    }
    eligibility(row, || policy_seen(row.canonical.as_path(), None, false))
}

/// A fresh policy check. The usage client calls this again under the account-folder turn.
pub(super) fn unaskable(platform: &Platform, row: &AccountRecord) -> Option<UsageNoneWhy> {
    platform_refusal(row).or_else(|| policy_unaskable(platform, row))
}

pub(super) fn eligibility(
    row: &AccountRecord,
    has_policy: impl FnOnce() -> bool,
) -> Option<UsageNoneWhy> {
    platform_refusal(row).or_else(|| policy_unaskable_with(row, has_policy))
}

/// A road has already checked the folder and its policy, outside the store lock.
pub(super) fn eligibility_from_policy(
    row: &AccountRecord,
    managed: Option<bool>,
) -> Option<UsageNoneWhy> {
    platform_refusal(row).or_else(|| {
        policy_refusal(row, || {
            row.account.kind == AccountKind::Subscription && managed == Some(false)
        })
    })
}

pub(super) fn view_refusal(
    row: &AccountRecord,
    managed: impl FnOnce() -> Option<bool>,
) -> Option<UsageNoneWhy> {
    platform_refusal(row).or_else(|| {
        policy_refusal(row, || {
            row.account.kind == AccountKind::Subscription && managed() != Some(true)
        })
    })
}

pub(super) fn platform_refusal(row: &AccountRecord) -> Option<UsageNoneWhy> {
    if host_os() == HostOs::Windows
        && (row.account.client != AccountClient::ClaudeCode
            || !WINDOWS_PROBE_ENABLED
            || windows_system_root(std::env::var_os("SystemRoot")).is_err())
    {
        return Some(UsageNoneWhy::ClaudePlatformUnsupported);
    }
    None
}

fn policy_unaskable(platform: &Platform, row: &AccountRecord) -> Option<UsageNoneWhy> {
    policy_unaskable_with(row, || {
        let home = row.canonical.as_path();
        (host_os() == HostOs::Windows
            && platform.paths.file_id(home).as_ref().ok() != Some(&row.file_id))
            || probe_policy_seen(platform, home)
    })
}

fn policy_unaskable_with(
    row: &AccountRecord,
    has_policy: impl FnOnce() -> bool,
) -> Option<UsageNoneWhy> {
    policy_refusal(row, || {
        row.account.kind == AccountKind::Subscription
            && home_state(row.canonical.as_path()) == HomeState::Ok
            // Safe mode and disableAllHooks can leave managed hooks active.
            && !has_policy()
    })
}

fn policy_refusal(row: &AccountRecord, askable: impl FnOnce() -> bool) -> Option<UsageNoneWhy> {
    if let Some((UsageNoneWhy::ClaudePlanUnsupported, _)) = row.limit_failure {
        return Some(UsageNoneWhy::ClaudePlanUnsupported);
    }
    (!askable()).then_some(UsageNoneWhy::ProbeNotEligible)
}

fn probe_policy_seen(platform: &Platform, home: &Path) -> bool {
    if host_os() != HostOs::Windows {
        return policy_seen(home, None, false);
    }
    let base = platform.shells.base_environment(false).ok();
    managed(home, platform, base.as_ref().map(|base| &base.env))
}

/// Reuse only absence. The display can keep its last answer while a refresh is underway.
#[derive(Default)]
pub(crate) struct PolicyCache {
    absent: Mutex<HashMap<CanonicalPath, (FileId, Instant)>>,
    views: Mutex<HashMap<CanonicalPath, PolicyView>>,
    next_read: AtomicU64,
}

#[derive(Default)]
struct PolicyView {
    shown: Option<(FileId, bool)>,
    reading: bool,
    updated_from: u64,
}

impl PolicyView {
    fn shown(&self, row: &AccountRecord) -> Option<bool> {
        let (id, seen) = self.shown.as_ref()?;
        (*id == row.file_id).then_some(*seen)
    }
}

struct RefreshingView<'a> {
    cache: &'a PolicyCache,
    home: &'a CanonicalPath,
    started: u64,
    finished: bool,
}

impl Drop for RefreshingView<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut views = self
            .cache
            .views
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let view = views.get_mut(self.home).expect("policy view missing");
        view.reading = false;
        if self.started > view.updated_from {
            view.updated_from = self.started;
            if view.shown.as_ref().is_some_and(|(_, seen)| !*seen) {
                view.shown = None;
            }
            self.cache
                .absent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(self.home);
        }
    }
}

impl PolicyCache {
    #[cfg(test)]
    fn read(&self, row: &AccountRecord, has_policy: impl FnOnce() -> bool) -> bool {
        self.refresh_view(row, has_policy).expect("policy was read")
    }

    /// Concurrent views of the same home keep the last displayed answer while one view reads.
    /// Only an unexpired absence can skip a new read once that work has finished.
    pub(super) fn refresh_view(
        &self,
        row: &AccountRecord,
        has_policy: impl FnOnce() -> bool,
    ) -> Option<bool> {
        let mut refresh = {
            let mut views = self.views.lock().expect("Claude policy views poisoned");
            if self.kept_absence(row) {
                return Some(false);
            }
            let view = views.entry(row.canonical.clone()).or_default();
            if view.reading {
                return view.shown(row);
            }
            view.reading = true;
            RefreshingView {
                cache: self,
                home: &row.canonical,
                started: self.begin_read(),
                finished: false,
            }
        };
        let before = Instant::now();
        let seen = has_policy();
        let mut views = self.views.lock().expect("Claude policy views poisoned");
        let view = views.get_mut(&row.canonical).expect("policy view missing");
        view.reading = false;
        refresh.finished = true;
        if refresh.started < view.updated_from {
            return view.shown(row);
        }
        view.updated_from = refresh.started;
        view.shown = Some((row.file_id.clone(), seen));
        let mut absent = self.absent.lock().expect("Claude policy cache poisoned");
        if seen {
            absent.remove(&row.canonical);
        } else {
            absent.insert(row.canonical.clone(), (row.file_id.clone(), before));
        }
        Some(seen)
    }

    pub(super) fn shown(&self, row: &AccountRecord) -> Option<bool> {
        self.views
            .lock()
            .expect("Claude policy views poisoned")
            .get(&row.canonical)?
            .shown(row)
    }

    /// Read without touching the account folder, profile, registry or policy files.
    pub(super) fn kept_absence(&self, row: &AccountRecord) -> bool {
        const MAX_AGE: Duration = Duration::from_secs(60);
        let mut absent = self.absent.lock().expect("Claude policy cache poisoned");
        let before = Instant::now();
        absent.retain(|_, (_, seen)| before.duration_since(*seen) < MAX_AGE);
        absent
            .get(&row.canonical)
            .is_some_and(|(id, _)| *id == row.file_id)
    }

    /// Order the results by when each read began, including a road's shared machine read.
    pub(super) fn begin_read(&self) -> u64 {
        self.next_read.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// A road updates the display without starting the view's absence lifetime.
    pub(super) fn record_road(&self, row: &AccountRecord, started: u64, shown: Option<bool>) {
        let mut views = self.views.lock().expect("Claude policy views poisoned");
        let view = views.entry(row.canonical.clone()).or_default();
        if started < view.updated_from {
            return;
        }
        view.updated_from = started;
        view.shown = shown.map(|seen| (row.file_id.clone(), seen));
        let mut absent = self.absent.lock().expect("Claude policy cache poisoned");
        if shown != Some(false)
            || absent
                .get(&row.canonical)
                .is_some_and(|(id, _)| *id != row.file_id)
        {
            absent.remove(&row.canonical);
        }
    }
}

/// Whether Claude Code is not asked about the account, whatever its folder holds: on Windows, for a
/// plan of an organisation, or with a version that is refused or blocked.
pub(super) fn not_asked(platform: &Platform, cache: &PolicyCache, row: &AccountRecord) -> bool {
    unaskable_cached(platform, cache, row).is_some() || probe_failure(row)
}

pub(super) fn probe_failure(row: &AccountRecord) -> bool {
    row.limit_failure.is_some_and(|(why, _)| {
        matches!(
            why,
            UsageNoneWhy::ClaudeVersionUnsupported
                | UsageNoneWhy::ClaudeModelCall
                | UsageNoneWhy::ClaudeCaptureIncomplete
                | UsageNoneWhy::ProbeBlocked
        )
    })
}

/// Whether the client of the account was found older than the question.
pub(super) fn version_refused(row: &AccountRecord) -> bool {
    let refused = UsageNoneWhy::ClaudeVersionUnsupported;
    row.limit_failure.is_some_and(|(why, _)| why == refused)
}

/// Why the account gets no reading while no session runs on it.
pub(super) fn unavailable(
    platform: &Platform,
    cache: &PolicyCache,
    row: &AccountRecord,
) -> Option<UsageNoneWhy> {
    unavailable_with(row, unaskable_cached(platform, cache, row))
}

pub(super) fn unavailable_with(
    row: &AccountRecord,
    unaskable: Option<UsageNoneWhy>,
) -> Option<UsageNoneWhy> {
    unaskable.or_else(|| {
        let sign_in = &row.account.sign_in;
        (sign_in.state != SignInState::SignedIn || sign_in.method.as_deref() != Some("claude.ai"))
            .then_some(UsageNoneWhy::ProbeNotEligible)
    })
}

pub(super) struct Question {
    pub(super) version: String,
    pub(super) spec: LaunchSpec,
}

fn windows_system_root(root: Option<OsString>) -> Result<OsString, UsageNoneWhy> {
    root.filter(|root| !root.is_empty())
        .ok_or(UsageNoneWhy::ClaudePlatformUnsupported)
}

pub(super) fn prepare(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
) -> Result<Question, UsageNoneWhy> {
    prepare_with_system_root(platform, row, timeout, || std::env::var_os("SystemRoot"))
}

fn prepare_with_system_root(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
    system_root: impl FnOnce() -> Option<OsString>,
) -> Result<Question, UsageNoneWhy> {
    let mut env = Environment::new();
    if host_os() == HostOs::Windows {
        let root = windows_system_root(system_root())?;
        env.set("SystemRoot", root);
        let home = platform.paths.home();
        let app_data = home.join("AppData");
        let local = app_data.join("Local");
        let temp = local.join("Temp");
        env.set("USERPROFILE", home.as_os_str());
        env.set("APPDATA", app_data.join("Roaming").as_os_str());
        env.set("LOCALAPPDATA", local.as_os_str());
        env.set("TEMP", temp.as_os_str());
        env.set("TMP", temp.as_os_str());
    }
    let unavailable = UsageNoneWhy::ClaudeProbeFailed;
    let base = platform
        .shells
        .base_environment(false)
        .map_err(|_| unavailable)?
        .env;
    let program = detection::program(platform, AccountClient::ClaudeCode, &base)
        .ok_or(UsageNoneWhy::ClaudeClientMissing)?;
    let program = platform
        .paths
        .canonicalize(&program)
        .map_err(|_| unavailable)?;
    if let Some(path) = base.get(OsStr::new("PATH")) {
        env.set("PATH", path);
    }
    env.set("HOME", platform.paths.home().as_os_str());
    env.set("LANG", "C.UTF-8");
    env.set("CI", "1");
    // Not CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: with it the client never asks the service for
    // the limits, and gives the copy it has kept as if it were new.
    for switch in [
        "DISABLE_AUTOUPDATER",
        "DISABLE_TELEMETRY",
        "DISABLE_ERROR_REPORTING",
    ] {
        env.set(switch, "1");
    }
    env.set("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1");
    env.set("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
    apply_environment(&mut env, row);

    let cwd = platform.paths.empty_dir().map_err(|_| unavailable)?;
    let version =
        detection::version(platform, &env, program.as_path(), timeout).ok_or(unavailable)?;
    if !version_at_least(&version, CONTROL_MIN) {
        return Err(UsageNoneWhy::ClaudeVersionUnsupported);
    }
    let spec = LaunchSpec {
        program: program.as_path().to_owned(),
        args: [
            "--safe-mode",
            "--setting-sources",
            "",
            "--settings",
            r#"{"disableAllHooks":true}"#,
            "--strict-mcp-config",
            "--tools",
            "",
            "--print",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--input-format",
            "stream-json",
        ]
        .map(Into::into)
        .to_vec(),
        cwd,
        env,
        tag: format!("account.claude_usage:{}", uuid::Uuid::now_v7()),
        sandbox: None,
    };
    Ok(Question { version, spec })
}

/// Whether a renewal of the sign-in can still be under way when the client has answered the question
/// of `asked`. `None`: the output has no answer yet, or it has numbers whose time the client has not
/// saved, unless this is the `last` look for it. Numbers from the client's own copy leave a renewal
/// possible, and so do numbers without a time that can be right.
pub(super) fn after_answer(output: &[u8], state: &Path, asked: i64, last: bool) -> Option<After> {
    let lines = &output[..=output.iter().rposition(|byte| *byte == b'\n')?];
    events(lines).find(|event| event["type"] == "control_response")?;
    let nothing = control_report(lines)
        .is_some_and(|report| report.subscription_type.is_none() || report.rate_limits.is_none());
    let windows = control_windows(lines);
    let given = windows
        .as_ref()
        .and_then(|windows| given_at(state, windows));
    // The client saves its copy only after the answer.
    if windows.is_some() && given.is_none() && !last {
        return None;
    }
    Some(match given {
        _ if nothing => After::Leaves,
        Some(given) if (asked..=now()).contains(&given) => After::Proved(given),
        Some(given) if asked - given > PROOF_MS => After::Leaves,
        given => After::CanRenew(given),
    })
}

/// Reads the answer to the question of `asked`. `state` is the client's own file with the limits it
/// was given last: the answer does not say when its numbers were given, and only that file tells.
pub(super) fn answer(output: Option<Output>, state: &Path, asked: i64) -> Answer {
    answer_given(output, asked, |windows| given_at(state, windows))
}

/// The same for a run that may have proved the sign-in and then asked for more.
pub(super) fn answer_after(
    output: Option<Output>,
    proof: Option<Proof>,
    state: &Path,
    asked: i64,
) -> Answer {
    match proof {
        None => answer(output, state, asked),
        Some(proof) => judged(output, proof.length, asked, |_| Some(proof.given)),
    }
}

/// The same when `given` tells the time of the numbers.
pub(super) fn answer_given(
    output: Option<Output>,
    asked: i64,
    given: impl FnOnce(&[AccountLimitWindow]) -> Option<i64>,
) -> Answer {
    judged(output, usize::MAX, asked, given)
}

/// The answer about the limits stands in the first `length` bytes of the output. A model call
/// counts wherever it stands.
fn judged(
    output: Option<Output>,
    length: usize,
    asked: i64,
    given: impl FnOnce(&[AccountLimitWindow]) -> Option<i64>,
) -> Answer {
    let Some(Output { code, bytes }) = output else {
        return Answer::none(UsageNoneWhy::ClaudeProbeFailed);
    };
    let first = &bytes[..length.min(bytes.len())];
    let mut answer = Answer {
        outcome: match parse_control(code, &bytes) {
            block @ Outcome::Block(_) => block,
            _ => parse_control(code, first),
        },
        ..Answer::none(UsageNoneWhy::ClaudeProbeFailed)
    };
    let report = control_report(first)
        .filter(|_| code == Some(0) && !matches!(answer.outcome, Outcome::Block(_)));
    let Some(report) = report else {
        return answer;
    };
    let nothing = |why, said| Answer {
        said: Some(said),
        ..Answer::none(why)
    };
    match report.subscription_type.as_deref() {
        // Only a client with a saved sign-in asks the service at all.
        None if report.rate_limits_available => {
            return nothing(UsageNoneWhy::ClaudeAuthUnverified, Said::Refused);
        }
        None => return nothing(UsageNoneWhy::ClaudeAuthUnverified, Said::Nobody),
        Some(plan) if !personal_plan(plan) => {
            return nothing(UsageNoneWhy::ClaudePlanUnsupported, Said::Organisation);
        }
        // The service gave none, or the client did not wait for them.
        Some(_) if report.rate_limits.is_none() => {
            return nothing(UsageNoneWhy::ClaudeProbeFailed, Said::Named);
        }
        Some(_) => answer.said = Some(Said::Named),
    }
    if let Outcome::Reading(_, windows) = &answer.outcome {
        answer.read_at = given(windows).filter(|given| *given <= now());
        match answer.read_at {
            Some(given) if given >= asked => {
                answer.said = Some(Said::Fresh);
                let client = AccountClient::ClaudeCode.definition();
                answer.list = claude_list::parse(&bytes, client.capabilities.effort_options);
            }
            Some(_) => {}
            None => {
                answer.undated = Some(windows.clone());
                answer.outcome = Outcome::Unavailable(UsageNoneWhy::ClaudeOutputUnrecognised);
            }
        }
    }
    answer
}

/// The one field of the client's file that the core reads, with the numbers beside it.
#[derive(Deserialize)]
struct State {
    #[serde(rename = "cachedUsageUtilization")]
    kept: Kept,
}

#[derive(Deserialize)]
struct Kept {
    #[serde(rename = "fetchedAtMs")]
    fetched_at: i64,
    utilization: KeptLimits,
}

#[derive(Deserialize)]
struct KeptLimits {
    five_hour: Option<ControlWindow>,
    seven_day: Option<ControlWindow>,
}

/// When the service gave `windows`, if the client's copy holds the same numbers.
fn given_at(state: &Path, windows: &[AccountLimitWindow]) -> Option<i64> {
    let file = File::open(state).ok()?.take(STATE_BYTES);
    let State { kept } = serde_json::from_reader(std::io::BufReader::new(file)).ok()?;
    [
        ("five_hour", kept.utilization.five_hour),
        ("seven_day", kept.utilization.seven_day),
    ]
    .into_iter()
    .all(|(name, kept)| {
        let answered = windows.iter().find(|window| window.name == name);
        match (answered, kept) {
            (None, None) => true,
            (Some(answered), Some(kept)) => same_window(answered, &kept),
            _ => false,
        }
    })
    .then_some(kept.fetched_at)
}

fn same_window(answered: &AccountLimitWindow, kept: &ControlWindow) -> bool {
    let used = |number: &Option<Number>| number.as_ref().and_then(Number::as_f64);
    let reset = |time: &Option<String>| time.as_deref().and_then(parse_limit_timestamp);
    let same_use = match (used(&answered.used_percent), used(&kept.utilization)) {
        // One of the two can be rounded.
        (Some(answered), Some(kept)) => (answered - kept).abs() < 1.0,
        (answered, kept) => answered == kept,
    };
    same_use && reset(&answered.resets_at) == reset(&kept.resets_at)
}

fn personal_plan(plan: &str) -> bool {
    matches!(plan, "pro" | "max" | "ultra")
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    System,
    Assistant {
        message: Assistant,
        usage_report: UsageReport,
    },
    Result {
        subtype: String,
        is_error: bool,
        num_turns: u64,
        duration_api_ms: u64,
        total_cost_usd: f64,
        usage: Tokens,
    },
}

#[cfg(test)]
#[derive(Deserialize)]
struct Assistant {
    model: String,
}

#[cfg(test)]
#[derive(Deserialize)]
struct Tokens {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
}

#[cfg(test)]
impl Tokens {
    fn is_zero(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.cache_creation_input_tokens == 0
            && self.cache_read_input_tokens == 0
    }
}

#[cfg(test)]
#[derive(Deserialize)]
struct UsageReport {
    session: Session,
    rate_limits: RateLimits,
}

#[derive(Deserialize)]
struct Session {
    total_cost_usd: f64,
    total_api_duration_ms: u64,
}

#[cfg(test)]
#[derive(Deserialize)]
struct RateLimits {
    limits: Vec<Window>,
}

#[derive(Deserialize)]
struct Window<P = Number> {
    kind: Kind,
    percent: P,
    resets_at: Option<String>,
    scope: Option<Value>,
    #[serde(skip)]
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Session,
    WeeklyAll,
    WeeklyScoped,
    #[serde(skip)]
    WeeklyApps,
}

#[derive(Deserialize)]
struct ControlReport {
    session: ControlSession,
    /// Null when nobody is signed in. Without the field the answer is not recognised.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    subscription_type: Option<String>,
    rate_limits_available: bool,
    rate_limits: Option<ControlLimits>,
}

#[derive(Deserialize)]
struct ControlSession {
    #[serde(flatten)]
    totals: Session,
    model_usage: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
struct ControlLimits {
    five_hour: Option<ControlWindow>,
    seven_day: Option<ControlWindow>,
    seven_day_oauth_apps: Option<ControlWindow>,
    seven_day_opus: Option<ControlWindow>,
    seven_day_sonnet: Option<ControlWindow>,
    model_scoped: Option<Vec<ControlWindow>>,
}

#[derive(Deserialize)]
struct ControlWindow {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    utilization: Option<Number>,
    resets_at: Option<String>,
    display_name: Option<Value>,
}

impl ControlWindow {
    fn into_window(self, kind: Kind, legacy_model: Option<&str>) -> Window<Option<Number>> {
        Window {
            kind,
            percent: self.utilization,
            resets_at: self.resets_at,
            scope: None,
            model: model_name(
                self.display_name
                    .as_ref()
                    .and_then(Value::as_str)
                    .or(legacy_model),
            ),
        }
    }
}

fn parse_control(code: Option<u32>, bytes: &[u8]) -> Outcome {
    if events(bytes).any(|event| {
        blocks_probe(&event)
            || (event["type"] == "control_response"
                && event["response"]["request_id"] == CONTROL_ID
                && control_model_usage(&event["response"]["response"]["session"]))
    }) {
        return Outcome::Block(UsageNoneWhy::ClaudeModelCall);
    }
    if code != Some(0) {
        return Outcome::Unavailable(UsageNoneWhy::ClaudeProbeFailed);
    }
    control_windows(bytes).map_or(
        Outcome::Unavailable(UsageNoneWhy::ClaudeOutputUnrecognised),
        |windows| Outcome::Reading(LimitSource::ClaudeUsageControl, windows),
    )
}

fn control_model_usage(session: &Value) -> bool {
    session["total_cost_usd"]
        .as_f64()
        .is_some_and(|cost| cost != 0.0)
        || session["total_api_duration_ms"]
            .as_u64()
            .is_some_and(|time| time != 0)
        || session["model_usage"]
            .as_object()
            .is_some_and(|models| !models.is_empty())
}

fn control_report(bytes: &[u8]) -> Option<ControlReport> {
    let mut report = None;
    for line in std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let event: Value = serde_json::from_str(line).ok()?;
        let response = &event["response"];
        if event["type"] != "control_response" || response["request_id"] != CONTROL_ID {
            continue;
        }
        if report.is_some() || response["subtype"] != "success" {
            return None;
        }
        report = Some(serde_json::from_value::<ControlReport>(response["response"].clone()).ok()?);
    }
    report
}

fn control_windows(bytes: &[u8]) -> Option<Vec<AccountLimitWindow>> {
    let report = control_report(bytes)?;
    if !report.rate_limits_available
        || !report
            .subscription_type
            .as_deref()
            .is_some_and(personal_plan)
        || report.session.totals.total_cost_usd != 0.0
        || report.session.totals.total_api_duration_ms != 0
        || !report.session.model_usage.is_empty()
    {
        return None;
    }
    let limits = report.rate_limits?;
    let mut windows = Vec::new();
    for (window, kind) in [
        (limits.five_hour, Kind::Session),
        (limits.seven_day, Kind::WeeklyAll),
        (limits.seven_day_oauth_apps, Kind::WeeklyApps),
    ] {
        windows.extend(window.map(|window| window.into_window(kind, None)));
    }
    if let Some(scoped) = limits.model_scoped {
        windows.extend(
            scoped
                .into_iter()
                .map(|window| window.into_window(Kind::WeeklyScoped, None)),
        );
    } else {
        for (window, model) in [
            (limits.seven_day_opus, "Opus"),
            (limits.seven_day_sonnet, "Sonnet"),
        ] {
            windows
                .extend(window.map(|window| window.into_window(Kind::WeeklyScoped, Some(model))));
        }
    }
    normalize(windows)
}

fn events(bytes: &[u8]) -> impl Iterator<Item = Value> {
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
}

#[cfg(test)]
fn parse(code: Option<u32>, bytes: &[u8]) -> Outcome {
    // A failed exit or a malformed neighboring line cannot erase model-call evidence.
    if events(bytes).any(|event| blocks_probe(&event)) {
        return Outcome::Block(UsageNoneWhy::ClaudeModelCall);
    }
    match code {
        None => Outcome::Block(UsageNoneWhy::ClaudeCaptureIncomplete),
        Some(0) => parse_windows(bytes).map_or(
            Outcome::Unavailable(UsageNoneWhy::ClaudeOutputUnrecognised),
            |windows| Outcome::Reading(LimitSource::ClaudeUsageCommand, windows),
        ),
        _ => Outcome::Unavailable(UsageNoneWhy::ClaudeProbeFailed),
    }
}

fn blocks_probe(event: &Value) -> bool {
    const TOKEN_FIELDS: [&str; 4] = [
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ];
    let nonzero = |value: &Value| value.as_f64().is_some_and(|number| number != 0.0);
    let tokens = |usage: &Value| TOKEN_FIELDS.iter().any(|field| nonzero(&usage[*field]));
    match event["type"].as_str() {
        Some("system") => event["subtype"].as_str() == Some("api_retry"),
        Some("assistant") => {
            let message = &event["message"];
            let session = &event["usage_report"]["session"];
            message["model"]
                .as_str()
                .is_some_and(|model| model != "<synthetic>")
                || tokens(&message["usage"])
                || nonzero(&session["total_cost_usd"])
                || nonzero(&session["total_api_duration_ms"])
        }
        Some("result") => {
            event["num_turns"].as_f64().is_some_and(|turns| turns > 0.0)
                || nonzero(&event["duration_api_ms"])
                || nonzero(&event["total_cost_usd"])
                || tokens(&event["usage"])
                || event["modelUsage"]
                    .as_object()
                    .is_some_and(|models| !models.is_empty())
        }
        Some("stream_event") => {
            let stream = &event["event"];
            let message = &stream["message"];
            message["model"]
                .as_str()
                .is_some_and(|model| model != "<synthetic>")
                || tokens(&message["usage"])
                || tokens(&stream["usage"])
        }
        _ => false,
    }
}

#[cfg(test)]
fn parse_windows(bytes: &[u8]) -> Option<Vec<AccountLimitWindow>> {
    let mut report = None;
    let mut complete = false;
    for line in std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        if complete {
            return None;
        }
        match serde_json::from_str(line).ok()? {
            Event::System => {}
            Event::Assistant {
                message,
                usage_report,
            } if message.model == "<synthetic>"
                && usage_report.session.total_api_duration_ms == 0
                && usage_report.session.total_cost_usd == 0.0
                && report.is_none() =>
            {
                report = Some(usage_report);
            }
            Event::Result {
                subtype,
                is_error: false,
                num_turns: 0,
                duration_api_ms: 0,
                total_cost_usd,
                usage,
            } if subtype == "success" && total_cost_usd == 0.0 && usage.is_zero() => {
                complete = true;
            }
            _ => return None,
        }
    }
    if !complete {
        return None;
    }
    normalize(report?.rate_limits.limits)
}

fn normalize<P: Into<Option<Number>>>(windows: Vec<Window<P>>) -> Option<Vec<AccountLimitWindow>> {
    if windows.is_empty() || windows.len() > MAX_WINDOWS {
        return None;
    }
    let mut session = false;
    let mut weekly = false;
    let mut scoped = 0;
    let mut normalized = Vec::with_capacity(windows.len());
    for window in windows {
        let used_percent = window.percent.into();
        let percent = used_percent.as_ref().and_then(Number::as_f64);
        if used_percent.is_some() && percent.is_none_or(|value| !(0.0..=100.0).contains(&value)) {
            return None;
        }
        let model = if matches!(&window.kind, Kind::WeeklyScoped) {
            window
                .model
                .or_else(|| model_name(window.scope.as_ref()?["model"]["display_name"].as_str()))
        } else {
            None
        };
        let (name, window_minutes) = match window.kind {
            Kind::Session if !session => {
                session = true;
                ("five_hour".into(), 300)
            }
            Kind::WeeklyAll if !weekly => {
                weekly = true;
                ("seven_day".into(), 10_080)
            }
            // No agent runs under it, so it has a name of its own and no judgement counts it.
            Kind::WeeklyApps => (APPS_WEEK.into(), 10_080),
            Kind::WeeklyScoped => {
                scoped += 1;
                (format!("seven_day_scoped.{scoped}"), 10_080)
            }
            _ => return None,
        };
        let resets_at = match window.resets_at {
            Some(value) => Some(timestamp(
                DateTime::parse_from_rfc3339(&value)
                    .ok()?
                    .timestamp_millis(),
            )),
            None => None,
        };
        normalized.push(AccountLimitWindow {
            name,
            model,
            used_percent,
            resets_at,
            window_minutes: Some(window_minutes),
            reached: percent == Some(100.0),
            read_at: None,
        });
    }
    (session || weekly).then_some(normalized)
}

fn model_name(value: Option<&str>) -> Option<String> {
    let name = value?.trim();
    (!name.is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Outcome, Output, Path, Said, UsageNoneWhy, answer, parse};

    const CAPTURE: &str = include_str!("../../tests/fixtures/claude/idle-usage.jsonl");

    #[test]
    fn recorded_usage_report_requires_complete_zero_usage_output() {
        let (without_result, _) = CAPTURE.trim_end().rsplit_once('\n').unwrap();
        for output in [
            without_result.to_owned(),
            CAPTURE.replace("\"percent\":25", "\"percent\":101"),
            CAPTURE.replace("2030-01-01T00:00:00Z", "unrecognized"),
            CAPTURE.replace("\"kind\":\"weekly_scoped\"", "\"kind\":\"unrecognized\""),
        ] {
            assert_ne!(output, CAPTURE);
            assert!(matches!(
                parse(Some(0), output.as_bytes()),
                Outcome::Unavailable(UsageNoneWhy::ClaudeOutputUnrecognised)
            ));
        }

        let Outcome::Reading(_, windows) = parse(Some(0), CAPTURE.as_bytes()) else {
            panic!("the complete zero-use report must yield quota windows");
        };
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].name, "five_hour");
        assert_eq!(windows[1].name, "seven_day");
        assert_eq!(windows[2].name, "seven_day_scoped.1");
        assert_eq!(windows[2].used_percent.as_ref().unwrap().as_u64(), Some(0));
        assert_eq!(
            windows[2].resets_at.as_deref(),
            Some("2030-01-01T00:00:00.000Z")
        );
    }

    #[test]
    fn only_a_null_plan_says_that_nobody_is_signed_in() {
        const ANSWER: &str = include_str!("../../tests/fixtures/claude/get-usage.jsonl");
        let said = |output: &str| {
            let output = Output {
                code: Some(0),
                bytes: output.as_bytes().to_vec(),
            };
            answer(Some(output), Path::new("/no/state"), 0).said
        };
        let plan = r#""subscription_type":"pro""#;
        assert!(ANSWER.contains(plan));
        assert_eq!(said(ANSWER), Some(Said::Named));
        let changed = |to: &str| said(&ANSWER.replace(plan, to));
        assert_eq!(changed(r#""subscription_type":null"#), Some(Said::Refused));
        let available = r#""rate_limits_available":true"#;
        assert!(ANSWER.contains(available));
        let nobody = ANSWER
            .replace(plan, r#""subscription_type":null"#)
            .replace(available, r#""rate_limits_available":false"#);
        assert_eq!(said(&nobody), Some(Said::Nobody));
        assert_eq!(
            changed(r#""subscription_type":"team""#),
            Some(Said::Organisation)
        );
        // A renamed field is no loss of the sign-in.
        assert_eq!(changed(r#""plan":"pro""#), None);
        assert_eq!(said(""), None);
    }

    #[test]
    fn model_evidence_survives_a_failed_or_incomplete_report() {
        for output in [
            r#"{"type":"assistant","message":{"model":"fixture-model"}}"#.to_owned(),
            CAPTURE.replace("\"num_turns\":0", "\"num_turns\":1"),
            CAPTURE.replace("\"input_tokens\":0", "\"input_tokens\":1"),
            CAPTURE.replace("\"duration_api_ms\":0", "\"duration_api_ms\":1"),
            CAPTURE.replacen("\"total_cost_usd\":0", "\"total_cost_usd\":0.01", 1),
            CAPTURE.replace("\"total_api_duration_ms\":0", "\"total_api_duration_ms\":1"),
            r#"{"type":"result","total_cost_usd":0.01}"#.to_owned(),
        ] {
            assert_ne!(output, CAPTURE);
            let malformed = format!("invalid JSON\n{output}\n{{");
            assert!(matches!(
                parse(Some(1), malformed.as_bytes()),
                Outcome::Block(UsageNoneWhy::ClaudeModelCall)
            ));
        }
        assert!(matches!(
            parse(Some(1), CAPTURE.as_bytes()),
            Outcome::Unavailable(UsageNoneWhy::ClaudeProbeFailed)
        ));
    }
}

#[cfg(test)]
mod windows_tests;
