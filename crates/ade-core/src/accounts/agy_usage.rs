//! One-shot Antigravity reads: `agy usage --json` gives the sign-in check and the limit reading
//! (accounts.md 1.5 and 4.1), and the CLI's `settings.json` gives the credits evidence (1.4).
//!
//! The command prints one JSON envelope on stdout. Its shape was recorded on this workstation
//! (`tests/fixtures/antigravity/README.md`, ADE-106): `status`, `num_turns`, `usage`, and
//! `command.data.groups[].buckets[]` with `window`, `remaining_fraction` and `reset_time`. No
//! failure was recorded. The documented `authentication required` error leaves the sign-in
//! unknown. Other failures give no answer (accounts.md 1.5).

use std::{
    fs,
    io::Read,
    time::{Duration, Instant},
};

use ade_platform::{Environment, LaunchSpec, Platform};
use chrono::DateTime;
use serde::Deserialize;
use serde_json::Number;

use super::{detection, home_state, launch::apply_environment, vendor_output};
use crate::{
    agents::{antigravity::KEY_AND_ADC_VARIABLES, claude::version_at_least},
    store::AccountRecord,
    supervisor::timestamp,
    wire::accounts::{AccountClient, AccountKind, AccountLimitWindow, HomeState},
};

/// The first version with `agy usage` (the [/usage](https://antigravity.google/docs/cli/commands/usage)
/// page: "In Antigravity CLI `v1.5.22` and later").
const MIN_VERSION: (u32, u32, u32) = (1, 5, 22);
const OUTPUT_BYTES: u64 = 256 * 1024;
const SETTINGS_BYTES: u64 = 1024 * 1024;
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

/// One run of `agy usage --json` gives the sign-in and the reading together (accounts.md 1.5).
/// A missing or old client, a failed run or an incomplete report gives no answer.
/// The command runs from an empty directory, in the base environment minus the variables
/// that send the CLI to a key or to Cloud credentials (accounts.md 1.7): it is the Google
/// sign-in that is being asked.
pub(super) fn read(platform: &Platform, row: &AccountRecord, timeout: Duration) -> Option<Answer> {
    if !eligible(row) {
        return None;
    }
    let mut env = platform.shells.base_environment(false).ok()?.env;
    let program = detection::program(platform, AccountClient::Antigravity, &env)?;
    let program = platform.paths.canonicalize(&program).ok()?;
    for variable in KEY_AND_ADC_VARIABLES {
        env.remove(std::ffi::OsStr::new(variable));
    }
    apply_environment(&mut env, row);
    let until = Instant::now() + timeout;
    let version = detection::version(platform, &env, program.as_path(), timeout)?;
    if !version_at_least(version.trim_start_matches('v'), MIN_VERSION) {
        return None;
    }
    let spec = launch_spec(platform, env, program.as_path().to_owned())?;
    let (code, bytes) = vendor_output(
        platform,
        &spec,
        until.checked_duration_since(Instant::now())?,
        OUTPUT_BYTES,
    )?;
    answer(code, &bytes)
}

fn launch_spec(
    platform: &Platform,
    env: Environment,
    program: std::path::PathBuf,
) -> Option<LaunchSpec> {
    Some(LaunchSpec {
        program,
        args: ["usage", "--json"].map(Into::into).to_vec(),
        cwd: platform.paths.empty_dir().ok()?,
        env,
        tag: format!("account.agy_usage:{}", uuid::Uuid::now_v7()),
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
                read_at: None,
            });
        }
    }
    (!windows.is_empty()).then_some(windows)
}

/// Whether the CLI's own settings file turns AI credits on: `useG1Credits: true` "Uses your AI
/// credits for model requests after your plan's quota runs out" ([CLI
/// reference](https://antigravity.google/docs/cli/reference)). A setting, not a credential
/// (accounts.md 1.4). Only that one key is kept.
pub(super) fn credits_on(row: &AccountRecord) -> bool {
    if row.account.client != AccountClient::Antigravity {
        return false;
    }
    let Ok(file) = fs::File::open(row.canonical.as_path().join("settings.json")) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > SETTINGS_BYTES
    {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .is_ok_and(|settings| settings.get("useG1Credits") == Some(&serde_json::Value::Bool(true)))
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
