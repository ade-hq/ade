//! One-shot Antigravity reads: `agy usage --json` gives the sign-in check and the limit reading
//! (accounts.md 1.5 and 4.1), and the CLI's `settings.json` gives the credits evidence (1.4).
//!
//! The command prints one JSON envelope on stdout. Its shape was recorded on this workstation
//! (`tests/fixtures/antigravity/README.md`, ADE-106): `status`, `num_turns`, `usage`, and
//! `command.data.groups[].buckets[]` with `window`, `remaining_fraction` and `reset_time`. No
//! failure was recorded. The documented `authentication required` error leaves the sign-in
//! unknown. Other failures give no answer (accounts.md 1.5).

use std::{
    ffi::OsStr,
    fs::{self, Metadata},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use ade_platform::{CanonicalPath, Environment, FileId, LaunchSpec, Platform, same_file_revision};
use chrono::DateTime;
use serde::Deserialize;
use serde_json::Number;

use super::{detection, home_state, launch::apply_environment, vendor_output};
use crate::{
    agents::{antigravity, claude::version_at_least},
    store::AccountRecord,
    supervisor::timestamp,
    wire::accounts::{AccountClient, AccountKind, AccountLimitWindow, HomeState},
};

/// The first version with `agy usage` (the [/usage](https://antigravity.google/docs/cli/commands/usage)
/// page: "In Antigravity CLI `v1.5.22` and later").
const MIN_VERSION: (u32, u32, u32) = (1, 5, 22);
const OUTPUT_BYTES: u64 = 256 * 1024;
const MAX_WINDOWS: usize = 32;
const MAX_NAME_CHARS: usize = 64;
const WEEK_MINUTES: u64 = 10_080;
const FIVE_HOURS_MINUTES: u64 = 300;

#[derive(Deserialize)]
struct Envelope {
    status: String,
    error: Option<String>,
    num_turns: Option<u64>,
    usage: Option<Tokens>,
    command: Option<Command>,
}

#[derive(Deserialize)]
struct Tokens {
    total_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct Command {
    name: String,
    data: Option<Data>,
}

#[derive(Deserialize)]
struct Data {
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    name: String,
    buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
struct Bucket {
    window: String,
    remaining_fraction: Number,
    reset_time: Option<String>,
}

pub(super) enum Answer {
    Windows(Vec<AccountLimitWindow>),
    AuthenticationRequired,
}

/// One in-flight start can keep the quota answer it asked for. Nothing of this proof is stored.
pub(crate) struct Proof {
    account: String,
    home: CanonicalPath,
    home_file: FileId,
    program: CanonicalPath,
    program_file: FileId,
    revision: Metadata,
    env: Environment,
    version: String,
    windows: Vec<AccountLimitWindow>,
}

/// The adapter can read its capabilities from the same version check as billing.
pub(crate) struct LaunchVersion {
    program: CanonicalPath,
    file: FileId,
    revision: Metadata,
    version: String,
}

impl LaunchVersion {
    pub(super) fn supports_subscription_proof(&self) -> bool {
        antigravity::supported(Some(self.version.trim_start_matches('v')))
    }

    pub(crate) fn for_program(&self, platform: &Platform, program: &Path) -> Option<String> {
        let program = platform.paths.canonicalize(program).ok()?;
        let path = program.as_path();
        (program == self.program
            && platform.paths.file_id(path).ok().as_ref() == Some(&self.file)
            && fs::metadata(path)
                .is_ok_and(|revision| same_file_revision(&revision, &self.revision)))
        .then(|| self.version.clone())
    }
}

impl Proof {
    pub(super) fn windows_for<'a>(
        &'a self,
        platform: &Platform,
        row: &AccountRecord,
        program: &CanonicalPath,
        env: &Environment,
    ) -> Option<&'a [AccountLimitWindow]> {
        (self.account == row.account.id
            && self.home == row.canonical
            && self.home_file == row.file_id
            && self.program == *program
            && platform.paths.file_id(program.as_path()).ok().as_ref() == Some(&self.program_file)
            && fs::metadata(program.as_path())
                .is_ok_and(|revision| same_file_revision(&revision, &self.revision))
            && self.env.len() == env.len()
            && self
                .env
                .iter()
                .all(|(name, value)| env.get(name) == Some(value))
            && antigravity::supported(Some(self.version.trim_start_matches('v'))))
        .then_some(&self.windows)
    }
}

/// One run of `agy usage --json` gives the sign-in and the reading together (accounts.md 1.5).
/// A missing or old client, a failed run or an incomplete report gives no answer.
/// The command runs from an empty directory, in the base environment minus the variables
/// that send the CLI to a key or to Cloud credentials (accounts.md 1.7): it is the Google
/// sign-in that is being asked.
#[derive(Default)]
pub(super) struct LaunchInspection {
    pub proof: Option<Proof>,
    pub version: Option<LaunchVersion>,
    pub unanswered: bool,
}

#[cfg_attr(test, track_caller)]
pub(super) fn read_for_check(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
    keep: Option<&mut Option<Proof>>,
) -> Option<Answer> {
    inspect(platform, row, timeout, keep, None, true)
}

#[cfg_attr(test, track_caller)]
pub(super) fn inspect(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
    keep: Option<&mut Option<Proof>>,
    adapter_version: Option<&mut Option<LaunchVersion>>,
    read_quota: bool,
) -> Option<Answer> {
    let (env, program) = command_environment(platform, row)?;
    let until = Instant::now() + timeout;
    let inspected = || {
        let path = platform.paths.canonicalize(&program).ok()?;
        let file = platform.paths.file_id(path.as_path()).ok()?;
        let revision = fs::metadata(path.as_path()).ok()?;
        Some((path, file, revision))
    };
    let identity = (keep.is_some() || adapter_version.is_some())
        .then(inspected)
        .flatten();
    let proof_env = keep.as_ref().map(|_| env.clone());
    let version = detection::version(platform, &env, &program, timeout)?;
    if let (Some(version_slot), Some((program, file, revision))) = (adapter_version, &identity) {
        *version_slot = Some(LaunchVersion {
            program: program.clone(),
            file: file.clone(),
            revision: revision.clone(),
            version: version.clone(),
        });
    }
    if !read_quota || !version_at_least(version.trim_start_matches('v'), MIN_VERSION) {
        return None;
    }
    let answer = read_usage(platform, env, program, until)?;
    if let (
        Some(keep),
        Some((program, program_file, revision)),
        Some(env),
        Answer::Windows(windows),
    ) = (keep, identity, proof_env, &answer)
    {
        *keep = Some(Proof {
            account: row.account.id.clone(),
            home: row.canonical.clone(),
            home_file: row.file_id.clone(),
            program,
            program_file,
            revision,
            env,
            version,
            windows: windows.clone(),
        });
    }
    Some(answer)
}

pub(super) fn command_environment(
    platform: &Platform,
    row: &AccountRecord,
) -> Option<(Environment, PathBuf)> {
    if !eligible(row) {
        return None;
    }
    let mut env = platform.shells.base_environment(false).ok()?.env;
    let program = detection::program(platform, AccountClient::Antigravity, &env)?;
    let program = platform.paths.canonicalize(&program).ok()?;
    command_overrides(&mut env);
    apply_environment(&mut env, row);
    Some((env, program.as_path().to_owned()))
}

pub(super) fn command_overrides(env: &mut Environment) {
    for variable in antigravity::KEY_AND_ADC_VARIABLES {
        env.remove(OsStr::new(variable));
    }
    // ADE adds these for the interactive terminal, not for choosing a vendor account.
    let terminal: Vec<_> = env
        .names()
        .filter(|name| Environment::is_reserved(name))
        .map(OsStr::to_owned)
        .collect();
    for variable in terminal {
        env.remove(&variable);
    }
    for variable in ["TERM", "COLORTERM", "TERM_PROGRAM", "DISABLE_UPDATES"] {
        env.remove(OsStr::new(variable));
    }
    env.set("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
}

/// Use the quota command without saving a sign-in or giving out launch proof.
pub(super) fn display_usage(
    service: &crate::supervisor::Service,
    row: &AccountRecord,
) -> Option<Answer> {
    let (env, program) = command_environment(&service.platform, row)?;
    let program = service
        .platform
        .paths
        .canonicalize(&program)
        .ok()?
        .as_path()
        .to_owned();
    let timeout = service.accounts.vendor_timeout;
    let until = Instant::now() + timeout;
    let version = super::versions::verified_program(
        service,
        AccountClient::Antigravity,
        program.clone(),
        &env,
        timeout,
    )?;
    if !version_at_least(version.trim_start_matches('v'), MIN_VERSION) {
        return None;
    }
    if !service.usage.visible.wants(&row.account.id) || service.require_account_home(row).is_err() {
        return None;
    }
    read_usage(&service.platform, env, program, until)
}

#[cfg_attr(test, track_caller)]
pub(super) fn read_usage(
    platform: &Platform,
    env: Environment,
    program: PathBuf,
    until: Instant,
) -> Option<Answer> {
    let spec = launch_spec(platform, env, program, ["usage", "--json"], "agy_usage")?;
    let timeout = until.checked_duration_since(Instant::now())?;
    #[cfg(test)]
    if std::env::var_os("ADE_TEST_TRACE_WAKE_1170").is_some() {
        eprintln!(
            "ADE1170 wake agy_command probe={} caller={} thread={:?} asked_at={}",
            spec.tag,
            std::panic::Location::caller(),
            std::thread::current().id(),
            chrono::Utc::now().timestamp_millis(),
        );
    }
    let (code, bytes) = vendor_output(platform, &spec, timeout, OUTPUT_BYTES)?;
    answer(code, &bytes)
}

pub(super) fn launch_spec<const N: usize>(
    platform: &Platform,
    env: Environment,
    program: PathBuf,
    args: [&str; N],
    operation: &str,
) -> Option<LaunchSpec> {
    Some(LaunchSpec {
        program,
        args: args.map(Into::into).to_vec(),
        cwd: platform.paths.empty_dir().ok()?,
        env,
        tag: format!("account.{operation}:{}", uuid::Uuid::now_v7()),
        sandbox: None,
    })
}

/// A Gemini API key account has no `agy usage` (the vendor's page), and a relocated or missing
/// home cannot be asked.
fn eligible(row: &AccountRecord) -> bool {
    row.account.client == AccountClient::Antigravity
        && row.account.kind == AccountKind::Subscription
        && home_state(row.canonical.as_path()) == HomeState::Ok
}

pub(super) fn credits_at(home: &Path) -> std::io::Result<bool> {
    if home_state(home) != HomeState::Ok {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Antigravity account home unavailable",
        ));
    }
    antigravity::credits_enabled(home)
}

fn answer(code: u32, bytes: &[u8]) -> Option<Answer> {
    let envelope = serde_json::from_slice::<Envelope>(bytes).ok()?;
    match (code, envelope.status.as_str(), envelope.error.as_deref()) {
        (0, "SUCCESS", _) => windows(&envelope).map(Answer::Windows),
        (0 | 1, "ERROR", Some("authentication required")) => Some(Answer::AuthenticationRequired),
        _ => None,
    }
}

#[cfg(test)]
fn parse(code: u32, bytes: &[u8]) -> Option<Vec<AccountLimitWindow>> {
    match answer(code, bytes)? {
        Answer::Windows(windows) => Some(windows),
        Answer::AuthenticationRequired => None,
    }
}

fn windows(envelope: &Envelope) -> Option<Vec<AccountLimitWindow>> {
    // A usage report makes no model call: a turn or a token means this is not that report.
    if envelope.num_turns != Some(0)
        || envelope
            .usage
            .as_ref()
            .is_some_and(|usage| usage.total_tokens != Some(0))
    {
        return None;
    }
    let command = envelope.command.as_ref()?;
    if command.name != "usage" {
        return None;
    }
    let groups = &command.data.as_ref()?.groups;
    let mut windows = Vec::new();
    for group in groups {
        for bucket in &group.buckets {
            let name = format!("{}.{}", group.name, bucket.window);
            if windows.len() == MAX_WINDOWS
                || name.chars().count() > MAX_NAME_CHARS
                || windows
                    .iter()
                    .any(|seen: &AccountLimitWindow| seen.name == name)
            {
                return None;
            }
            let left = bucket.remaining_fraction.as_f64()?;
            if !(0.0..=1.0).contains(&left) {
                return None;
            }
            // Two decimals: the fraction is a float, the owner reads a percentage.
            let used = ((1.0 - left) * 10_000.0).round() / 100.0;
            let resets_at = match &bucket.reset_time {
                Some(value) => Some(timestamp(
                    DateTime::parse_from_rfc3339(value).ok()?.timestamp_millis(),
                )),
                None => None,
            };
            windows.push(AccountLimitWindow {
                model: None,
                name,
                used_percent: Some(Number::from_f64(used)?),
                resets_at,
                window_minutes: match bucket.window.as_str() {
                    "weekly" => Some(WEEK_MINUTES),
                    "5h" => Some(FIVE_HOURS_MINUTES),
                    _ => None,
                },
                reached: left == 0.0,
            });
        }
    }
    (!windows.is_empty()).then_some(windows)
}

#[cfg(test)]
mod tests {
    use super::parse;

    /// Recorded on 2026-12-11 10:51 UTC: stdout of `agy usage --json`, exit 0, stderr empty.
    const RECORDED: &str = include_str!("../../tests/fixtures/antigravity/usage/recorded.json");
    /// Derived from the headless page: the error envelope of a run that is not signed in.
    const AUTH_REQUIRED: &str =
        include_str!("../../tests/fixtures/antigravity/usage/derived-auth-required.json");
    /// Derived from the headless page: the error envelope of another failure.
    const OTHER_ERROR: &str =
        include_str!("../../tests/fixtures/antigravity/usage/derived-other-error.json");

    fn names(bytes: &[u8]) -> Vec<(String, Option<f64>, bool)> {
        parse(0, bytes)
            .expect("a reading was expected")
            .into_iter()
            .map(|window| {
                (
                    window.name,
                    window.used_percent.as_ref().and_then(|used| used.as_f64()),
                    window.reached,
                )
            })
            .collect()
    }

    enum DifferentAttempt {
        Account,
        Executable,
        Environment,
    }

    /// A successful quota reply belongs to one selected account and one exact process route.
    fn proof_rejects(change: DifferentAttempt) {
        use super::*;
        use crate::accounts::{Home, new_account};
        use crate::wire::accounts::HomeLocation;
        use ade_platform::fake::{FakeConfig, platform};

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let home = root.path();
        let canonical = platform.paths.canonicalize(home).unwrap();
        let mut account = new_account(
            AccountClient::Antigravity,
            "subscription".into(),
            AccountKind::Subscription,
            Home {
                path: canonical.as_str().into(),
                file_id: platform.paths.file_id(home).unwrap(),
                canonical,
                location: HomeLocation::ClientDefault,
            },
            0,
        );
        let signed_in = home.join("signed-in-agy");
        fs::write(&signed_in, "first binary").unwrap();
        let mut program = platform.paths.canonicalize(&signed_in).unwrap();
        let mut env = Environment::new();
        env.set("HOME", home);
        let proof = Proof {
            account: account.account.id.clone(),
            home: account.canonical.clone(),
            home_file: account.file_id.clone(),
            program: program.clone(),
            program_file: platform.paths.file_id(&signed_in).unwrap(),
            revision: fs::metadata(&signed_in).unwrap(),
            env: env.clone(),
            version: "1.5.32".into(),
            windows: parse(0, RECORDED.as_bytes()).unwrap(),
        };
        assert!(
            proof
                .windows_for(&platform, &account, &program, &env)
                .is_some()
        );
        match change {
            DifferentAttempt::Account => account.account.id = "another-account".into(),
            DifferentAttempt::Executable => {
                let alternate = home.join("another-agy");
                fs::write(&alternate, "second binary").unwrap();
                program = platform.paths.canonicalize(&alternate).unwrap();
            }
            DifferentAttempt::Environment => env.set("HOME", home.join("another-home")),
        }
        assert!(
            proof
                .windows_for(&platform, &account, &program, &env)
                .is_none(),
            "a reply from another attempt does not prove this launch"
        );
    }

    #[test]
    fn an_antigravity_reply_cannot_prove_another_account() {
        proof_rejects(DifferentAttempt::Account);
    }

    #[test]
    fn an_antigravity_reply_cannot_prove_another_executable() {
        proof_rejects(DifferentAttempt::Executable);
    }

    #[test]
    fn an_antigravity_reply_cannot_prove_another_environment() {
        proof_rejects(DifferentAttempt::Environment);
    }

    #[test]
    fn the_recorded_report_gives_one_window_per_group_and_limit() {
        assert_eq!(
            names(RECORDED.as_bytes()),
            [
                ("Gemini Models.weekly".to_owned(), Some(99.3), false),
                ("Gemini Models.5h".to_owned(), Some(0.74), false),
                (
                    "Claude and GPT models.weekly".to_owned(),
                    Some(44.95),
                    false
                ),
                ("Claude and GPT models.5h".to_owned(), Some(42.51), false),
            ]
        );
        let windows = parse(0, RECORDED.as_bytes()).unwrap();
        assert_eq!(windows[0].window_minutes, Some(10_080));
        assert_eq!(windows[1].window_minutes, Some(300));
        assert_eq!(
            windows[0].resets_at.as_deref(),
            Some("2026-12-12T21:52:04.000Z")
        );
    }

    #[test]
    fn a_window_with_nothing_left_is_reached() {
        let seen = names(RECORDED.replace("0.007009710650891066", "0").as_bytes());
        assert_eq!(
            seen[0],
            ("Gemini Models.weekly".to_owned(), Some(100.0), true)
        );
        assert!(!seen[1].2);
    }

    #[test]
    fn a_report_that_is_not_complete_or_not_a_usage_report_is_no_reading() {
        for broken in [
            RECORDED.replace("\"status\":\"SUCCESS\"", "\"status\":\"ERROR\""),
            RECORDED.replace("\"num_turns\":0", "\"num_turns\":1"),
            RECORDED.replace("\"total_tokens\":0", "\"total_tokens\":5"),
            RECORDED.replace("\"name\":\"usage\"", "\"name\":\"model\""),
            RECORDED.replace("0.007009710650891066", "1.5"),
            RECORDED.replace("0.007009710650891066", "-0.1"),
            RECORDED.replace("2026-12-12T21:52:04Z", "tomorrow"),
            RECORDED.replace("\"remaining_fraction\":0.5748507976531982,", ""),
            RECORDED.replace("\"id\":\"3p-5h\",\"name\":\"Five Hour Limit Remaining\",\"description\":\"You have used some of your 5-hour limit, it will fully refresh in 29 minutes.\",\"window\":\"5h\"", "\"window\":\"weekly\""),
            RECORDED.replace("\"groups\":[", "\"groups\":[],\"unused\":["),
            "not json".to_owned(),
            String::new(),
        ] {
            assert_ne!(broken, RECORDED);
            assert_eq!(parse(0, broken.as_bytes()), None, "{broken}");
        }
        // A failure exit with the report, and a zero exit with a failure envelope, are no reading.
        assert_eq!(parse(1, RECORDED.as_bytes()), None);
        assert_eq!(parse(0, AUTH_REQUIRED.as_bytes()), None);
    }

    /// Review B1: no failure text, `authentication required` included, is a reading or a sign-in
    /// state of its own: the reader has nothing to give for it.
    #[test]
    fn every_failure_envelope_is_no_reading_whatever_the_exit_code() {
        for body in [AUTH_REQUIRED, OTHER_ERROR] {
            for code in [0, 1, 2, 255] {
                assert_eq!(parse(code, body.as_bytes()), None, "{code} {body}");
            }
        }
        assert_eq!(parse(1, b"authentication required"), None);
    }
}
