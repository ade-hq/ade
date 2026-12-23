//! One-shot quota reads from Claude Code's structured usage responses.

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
    detection, home_state,
    launch::apply_environment,
    probe::{capture_vendor_output, capture_with_input},
    vendor_output,
};
use crate::{
    agents::claude::version_at_least,
    store::AccountRecord,
    supervisor::timestamp,
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitWindow, HomeState, LimitSource, SignInState,
        },
        usage::UsageNoneWhy,
    },
};

const CONTROL_MIN: (u32, u32, u32) = (2, 1, 318);
const FALLBACK_MIN: (u32, u32, u32) = (2, 1, 341);
const CONTROL_ID: &str = "ade-usage";
const CONTROL_REQUEST: &[u8] = concat!(
    r#"{"type":"control_request","request_id":"ade-usage","request":{"subtype":"get_usage","skip_behaviors":true}}"#,
    "\n"
).as_bytes();
const OUTPUT_BYTES: u64 = 1024 * 1024;
const STATUS_BYTES: u64 = 64 * 1024;
const MAX_WINDOWS: usize = 32;

#[cfg(test)]
#[path = "claude_model_window_tests.rs"]
mod model_window_tests;

pub(super) enum Outcome {
    Reading(LimitSource, Vec<AccountLimitWindow>),
    Unavailable(UsageNoneWhy),
    Block(UsageNoneWhy),
}

pub(super) fn unavailable(row: &AccountRecord) -> Option<UsageNoneWhy> {
    let managed = Path::new(match host_os() {
        HostOs::Linux => "/etc/claude-code",
        HostOs::Macos => "/Library/Application Support/ClaudeCode",
        // Not built: where Windows keeps the managed settings is not looked up, and the probe's
        // short environment has no SystemRoot.
        HostOs::Windows => return Some(UsageNoneWhy::ClaudePlatformUnsupported),
    });
    let home = row.canonical.as_path();
    let eligible = row.account.kind == AccountKind::Subscription
        && row.account.sign_in.state == SignInState::SignedIn
        && row.account.sign_in.method.as_deref() == Some("claude.ai")
        && home_state(home) == HomeState::Ok
        // Safe mode and disableAllHooks can leave managed hooks active.
        && [
            managed.join("managed-settings.json"),
            managed.join("managed-settings.d"),
            managed.join("managed-mcp.json"),
            home.join("remote-settings.json"),
            home.join("remote-settings-consent.json"),
        ]
        .iter()
        .all(|path| matches!(path.try_exists(), Ok(false)))
        && (host_os() != HostOs::Macos
            || matches!(
                Path::new("/Library/Managed Preferences/com.anthropic.claudecode.plist")
                    .try_exists(),
                Ok(false)
            ));
    (!eligible).then_some(UsageNoneWhy::ProbeNotEligible)
}

pub(super) struct Probe {
    pub(super) version: String,
    spec: LaunchSpec,
    until: Instant,
}

pub(super) fn prepare(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
) -> Result<Probe, UsageNoneWhy> {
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

    let cwd = platform.paths.empty_dir().map_err(|_| unavailable)?;
    let until = Instant::now() + timeout;
    let version =
        detection::version(platform, &env, program.as_path(), timeout).ok_or(unavailable)?;
    if !version_at_least(&version, CONTROL_MIN) {
        return Err(UsageNoneWhy::ClaudeVersionUnsupported);
    }
    let spec = LaunchSpec {
        program: program.as_path().to_owned(),
        args: ["--safe-mode", "auth", "status"].map(Into::into).to_vec(),
        cwd,
        env,
        tag: format!("account.claude_usage:{}", uuid::Uuid::now_v7()),
        sandbox: None,
    };
    Ok(Probe {
        version,
        spec,
        until,
    })
}

impl Probe {
    pub(super) fn read(mut self, platform: &Platform, row: &AccountRecord) -> Outcome {
        if let Err(why) = self.verify_sign_in(platform, row) {
            return Outcome::Unavailable(why);
        }
        self.spec.args = [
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
        .to_vec();
        let can_fallback = version_at_least(&self.version, FALLBACK_MIN);
        let remaining = self.until.saturating_duration_since(Instant::now());
        // Leave time for /usage when the control exchange stalls. The control
        // request carries no prompt, so missing output alone cannot block it.
        let control_timeout = if can_fallback {
            remaining / 2
        } else {
            remaining
        };
        let control = (!control_timeout.is_zero())
            .then(|| {
                capture_with_input(
                    platform,
                    &self.spec,
                    control_timeout,
                    OUTPUT_BYTES,
                    Some(CONTROL_REQUEST),
                )
            })
            .flatten()
            .map_or(
                Outcome::Unavailable(UsageNoneWhy::ClaudeProbeFailed),
                |(code, bytes)| parse_control(code, &bytes),
            );
        if !can_fallback || !matches!(control, Outcome::Unavailable(_)) {
            return control;
        }
        let remaining = self.until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return control;
        }
        self.spec.args.truncate(self.spec.args.len() - 2);
        self.spec.args.push("/usage".into());
        capture_vendor_output(platform, &self.spec, remaining, OUTPUT_BYTES)
            .map_or(control, |(code, bytes)| parse(code, &bytes))
    }

    fn verify_sign_in(&self, platform: &Platform, row: &AccountRecord) -> Result<(), UsageNoneWhy> {
        let failed = UsageNoneWhy::ClaudeAuthUnverified;
        // Team and Enterprise policy can load at startup even without a cache.
        let remaining = self
            .until
            .checked_duration_since(Instant::now())
            .ok_or(failed)?;
        let (code, bytes) =
            vendor_output(platform, &self.spec, remaining, STATUS_BYTES).ok_or(failed)?;
        let status: AuthStatus = serde_json::from_slice(&bytes).map_err(|_| failed)?;
        if code != 0
            || status.auth_method != "claude.ai"
            || platform
                .paths
                .canonicalize(Path::new(&status.config_directory))
                .map_err(|_| failed)?
                != row.canonical
        {
            return Err(failed);
        }
        if !status
            .subscription_type
            .as_deref()
            .is_some_and(personal_plan)
        {
            return Err(UsageNoneWhy::ClaudePlanUnsupported);
        }
        Ok(())
    }
}

fn personal_plan(plan: &str) -> bool {
    matches!(plan, "pro" | "max" | "ultra")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    config_directory: String,
    auth_method: String,
    subscription_type: Option<String>,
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
}

#[derive(Deserialize)]
struct ControlReport {
    session: ControlSession,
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

fn control_windows(bytes: &[u8]) -> Option<Vec<AccountLimitWindow>> {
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
    let report = report?;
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
        (limits.seven_day_oauth_apps, Kind::WeeklyScoped),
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
    use super::{Outcome, UsageNoneWhy, parse};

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
