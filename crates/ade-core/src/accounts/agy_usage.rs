//! One-shot Antigravity reads: `agy usage --json` gives the sign-in check and the limit reading
//! (accounts.md 1.5 and 4.1), and the CLI's `settings.json` gives the credits evidence (1.4).
//!
//! The command prints one JSON envelope on stdout. Its shape was recorded on this workstation
//! (`tests/fixtures/antigravity/README.md`, ADE-106): `status`, `num_turns`, `usage`, and
//! `command.data.groups[].buckets[]` with `window`, `remaining_fraction` and `reset_time`. The
//! failure envelope is not recorded: the headless page documents a non-zero exit with `status`
//! `ERROR` and an `error` text, and the `authentication required` error for a run that is not
//! signed in. A reader that sees anything else leaves the state `unknown`.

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

#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    /// Exit 0 and a complete zero-turn quota report: the home is signed in.
    Reading(Vec<AccountLimitWindow>),
    /// The documented `authentication required` failure: the home is signed out.
    SignedOut,
    /// Anything else: no state, no reading.
    Failed,
}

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

/// The sign-in and the limit reading from one run of `agy usage --json`, or `None` when it could
/// not be run (the client is missing or older than `MIN_VERSION`, the home is gone, the spawn
/// failed). The command runs from an empty directory, in the base environment minus the variables
/// that send the CLI to a key or to Cloud credentials (accounts.md 1.7): it is the Google
/// sign-in that is being asked.
pub(super) fn read(platform: &Platform, row: &AccountRecord, timeout: Duration) -> Option<Outcome> {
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
    Some(parse(code, &bytes))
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

pub(super) fn parse(code: u32, bytes: &[u8]) -> Outcome {
    let Ok(envelope) = serde_json::from_slice::<Envelope>(bytes) else {
        return Outcome::Failed;
    };
    match (code, envelope.status.as_str()) {
        (0, "SUCCESS") => windows(&envelope).map_or(Outcome::Failed, Outcome::Reading),
        (1.., "ERROR")
            if envelope.error.as_deref().is_some_and(|error| {
                error
                    .to_ascii_lowercase()
                    .contains("authentication required")
            }) =>
        {
            Outcome::SignedOut
        }
        _ => Outcome::Failed,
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
    use super::{Outcome, parse};

    /// Recorded on 2026-12-11 10:51 UTC: stdout of `agy usage --json`, exit 0, stderr empty.
    const RECORDED: &str = include_str!("../../tests/fixtures/antigravity/usage/recorded.json");
    /// Derived from the headless page: the error envelope of a run that is not signed in.
    const AUTH_REQUIRED: &str =
        include_str!("../../tests/fixtures/antigravity/usage/derived-auth-required.json");
    /// Derived from the headless page: the error envelope of another failure.
    const OTHER_ERROR: &str =
        include_str!("../../tests/fixtures/antigravity/usage/derived-other-error.json");

    fn names(outcome: &Outcome) -> Vec<(&str, Option<f64>, bool)> {
        let Outcome::Reading(windows) = outcome else {
            panic!("a reading was expected: {outcome:?}");
        };
        windows
            .iter()
            .map(|window| {
                (
                    window.name.as_str(),
                    window.used_percent.as_ref().and_then(|used| used.as_f64()),
                    window.reached,
                )
            })
            .collect()
    }

    #[test]
    fn the_recorded_report_gives_one_window_per_group_and_limit() {
        let outcome = parse(0, RECORDED.as_bytes());
        assert_eq!(
            names(&outcome),
            [
                ("Gemini Models.weekly", Some(99.3), false),
                ("Gemini Models.5h", Some(0.74), false),
                ("Claude and GPT models.weekly", Some(44.95), false),
                ("Claude and GPT models.5h", Some(42.51), false),
            ]
        );
        let Outcome::Reading(windows) = outcome else {
            unreachable!()
        };
        assert_eq!(windows[0].window_minutes, Some(10_080));
        assert_eq!(windows[1].window_minutes, Some(300));
        assert_eq!(
            windows[0].resets_at.as_deref(),
            Some("2026-12-12T21:52:04.000Z")
        );
    }

    #[test]
    fn a_window_with_nothing_left_is_reached() {
        let outcome = parse(0, RECORDED.replace("0.007009710650891066", "0").as_bytes());
        let seen = names(&outcome);
        assert_eq!(seen[0], ("Gemini Models.weekly", Some(100.0), true));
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
            assert_eq!(parse(0, broken.as_bytes()), Outcome::Failed, "{broken}");
        }
        // A zero exit with the failure envelope, and a failure exit with the report, are neither.
        assert_eq!(parse(1, RECORDED.as_bytes()), Outcome::Failed);
        assert_eq!(parse(0, AUTH_REQUIRED.as_bytes()), Outcome::Failed);
    }

    #[test]
    fn only_the_documented_authentication_error_means_signed_out() {
        assert_eq!(parse(1, AUTH_REQUIRED.as_bytes()), Outcome::SignedOut);
        // The exit code is the vendor's, whatever number it is.
        assert_eq!(parse(2, AUTH_REQUIRED.as_bytes()), Outcome::SignedOut);
        assert_eq!(parse(1, OTHER_ERROR.as_bytes()), Outcome::Failed);
        assert_eq!(
            parse(1, br#"{"status":"ERROR","response":""}"#),
            Outcome::Failed
        );
        assert_eq!(parse(1, b"authentication required"), Outcome::Failed);
    }
}
