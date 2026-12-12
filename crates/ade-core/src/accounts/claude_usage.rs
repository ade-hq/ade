//! One-shot quota reads from Claude Code's structured `/usage` response.

use std::{
    ffi::OsStr,
    path::Path,
    time::{Duration, Instant},
};

use ade_platform::{Environment, HostOs, LaunchSpec, Platform, host_os};
use chrono::DateTime;
use serde::Deserialize;
use serde_json::{Number, Value};

use super::{
    detection, home_state, launch::apply_environment, probe::capture_vendor_output, vendor_output,
};
use crate::{
    store::AccountRecord,
    supervisor::timestamp,
    wire::accounts::{AccountClient, AccountKind, AccountLimitWindow, HomeState, SignInState},
};

pub(super) const VERSION: &str = "2.1.341";
const OUTPUT_BYTES: u64 = 1024 * 1024;
const STATUS_BYTES: u64 = 64 * 1024;
const MAX_WINDOWS: usize = 32;

pub(super) enum Outcome {
    Reading(Option<Vec<AccountLimitWindow>>),
    Block,
}

pub(super) fn eligible(row: &AccountRecord) -> bool {
    host_os() == HostOs::Linux && account_eligible(row)
}

pub(super) fn account_eligible(row: &AccountRecord) -> bool {
    let home = row.canonical.as_path();
    row.account.kind == AccountKind::Subscription
        && row.account.sign_in.state == SignInState::SignedIn
        && row.account.sign_in.method.as_deref() == Some("claude.ai")
        && home_state(home) == HomeState::Ok
        // Safe mode and disableAllHooks can leave managed hooks active.
        && [
            Path::new("/etc/claude-code/managed-settings.json").to_owned(),
            Path::new("/etc/claude-code/managed-settings.d").to_owned(),
            Path::new("/etc/claude-code/managed-mcp.json").to_owned(),
            home.join("remote-settings.json"),
            home.join("remote-settings-consent.json"),
        ]
        .iter()
        .all(|path| matches!(path.try_exists(), Ok(false)))
}

pub(super) fn read_limits(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
) -> Option<Outcome> {
    let base = platform.shells.base_environment(false).ok()?.env;
    let program = detection::program(platform, AccountClient::ClaudeCode, &base)?;
    let program = platform.paths.canonicalize(&program).ok()?;
    let mut env = Environment::new();
    if let Some(path) = base.get(OsStr::new("PATH")) {
        env.set("PATH", path);
    }
    env.set("HOME", platform.paths.home().as_os_str());
    env.set("LANG", "C.UTF-8");
    env.set("CI", "1");
    env.set("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    env.set("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1");
    env.set("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
    apply_environment(&mut env, row);

    let cwd = platform.paths.empty_dir().ok()?;
    let until = Instant::now() + timeout;
    if detection::version(platform, &env, program.as_path(), timeout)?.as_str() != VERSION {
        return None;
    }
    let mut spec = LaunchSpec {
        program: program.as_path().to_owned(),
        args: ["--safe-mode", "auth", "status"].map(Into::into).to_vec(),
        cwd,
        env,
        tag: format!("account.claude_usage:{}", uuid::Uuid::now_v7()),
        sandbox: None,
    };
    // Team and Enterprise policy can load at startup even without a cache.
    let (code, bytes) = vendor_output(
        platform,
        &spec,
        until.checked_duration_since(Instant::now())?,
        STATUS_BYTES,
    )?;
    let status: AuthStatus = serde_json::from_slice(&bytes).ok()?;
    if code != 0
        || status.auth_method != "claude.ai"
        || !matches!(status.subscription_type.as_str(), "pro" | "max" | "ultra")
        || platform
            .paths
            .canonicalize(Path::new(&status.config_directory))
            .ok()?
            != row.canonical
    {
        return None;
    }
    spec.args = [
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
        "/usage",
    ]
    .map(Into::into)
    .to_vec();
    // A spawn failure is retryable. A launch with incomplete capture is unsafe
    // to repeat because the missing records could contain model-call evidence.
    Some(
        capture_vendor_output(
            platform,
            &spec,
            until.checked_duration_since(Instant::now())?,
            OUTPUT_BYTES,
        )
        .map_or(Outcome::Reading(None), |(code, bytes)| parse(code, &bytes)),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    config_directory: String,
    auth_method: String,
    subscription_type: String,
}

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

#[derive(Deserialize)]
struct Assistant {
    model: String,
}

#[derive(Deserialize)]
struct Tokens {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
}

impl Tokens {
    fn is_zero(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.cache_creation_input_tokens == 0
            && self.cache_read_input_tokens == 0
    }
}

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

#[derive(Deserialize)]
struct RateLimits {
    limits: Vec<Window>,
}

#[derive(Deserialize)]
struct Window {
    kind: Kind,
    percent: Number,
    resets_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Session,
    WeeklyAll,
    WeeklyScoped,
}

fn parse(code: Option<u32>, bytes: &[u8]) -> Outcome {
    // Inspect every decodable record before enforcing the quota report shape.
    // An error exit or a malformed neighboring line cannot erase block evidence.
    if code.is_none()
        || bytes
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .any(|event| blocks_probe(&event))
    {
        return Outcome::Block;
    }
    Outcome::Reading((code == Some(0)).then(|| parse_windows(bytes)).flatten())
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
        }
        _ => false,
    }
}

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
    let windows = report?.rate_limits.limits;
    if !complete || windows.is_empty() || windows.len() > MAX_WINDOWS {
        return None;
    }
    let mut session = false;
    let mut weekly = false;
    let mut scoped = 0;
    let mut normalized = Vec::with_capacity(windows.len());
    for window in windows {
        let percent = window.percent.as_f64()?;
        if !(0.0..=100.0).contains(&percent) {
            return None;
        }
        let (name, window_minutes) = match window.kind {
            Kind::Session if !session => {
                session = true;
                ("five_hour".into(), 300)
            }
            Kind::WeeklyAll if !weekly => {
                weekly = true;
                ("seven_day".into(), 10_080)
            }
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
            used_percent: Some(window.percent),
            resets_at,
            window_minutes: Some(window_minutes),
            reached: percent == 100.0,
        });
    }
    (session || weekly).then_some(normalized)
}

#[cfg(test)]
mod tests {
    use super::{Outcome, parse};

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
                Outcome::Reading(None)
            ));
        }

        let Outcome::Reading(Some(windows)) = parse(Some(0), CAPTURE.as_bytes()) else {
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
                Outcome::Block
            ));
        }
        assert!(matches!(
            parse(Some(1), CAPTURE.as_bytes()),
            Outcome::Reading(None)
        ));
    }
}
