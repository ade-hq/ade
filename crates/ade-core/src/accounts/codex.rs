//! Codex account storage and one-shot app-server reads.

use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use ade_platform::{LaunchSpec, Paths, PipedStdio, Platform, PlatformError, Signal, is_link};
use chrono::{DateTime, Datelike};
use serde::Deserialize;
use serde_json::{Number, Value, json};

use super::{detection, home_binding, launch::apply_environment, probe::STOP_GRACE};
pub(crate) mod reset;
use crate::{
    store::AccountRecord,
    supervisor::{now, timestamp},
    wire::accounts::{
        AccountClient, AccountLimitWindow, AccountSignIn, CodexCredits, CodexResetGrants,
        SignInSource, SignInState,
    },
};

const INITIALIZE: &str = concat!(
    r#"{"id":0,"method":"initialize","params":{"clientInfo":{"name":"ade","title":"ADE","version":""#,
    env!("CARGO_PKG_VERSION"),
    "\"}}}\n",
);
const INITIALIZED: &str = "{\"method\":\"initialized\"}\n";
const ACCOUNT_READ: &str =
    "{\"id\":1,\"method\":\"account/read\",\"params\":{\"refreshToken\":false}}\n";
const LIMITS_READ: &str = "{\"id\":1,\"method\":\"account/rateLimits/read\"}\n";
const OUTPUT_BYTES: usize = 1024 * 1024;

/// Resolves a storage link to the same-named directory directly in the default home.
pub(crate) fn linked_directory(paths: &dyn Paths, home: &Path, name: &str) -> io::Result<PathBuf> {
    let link = home.join(name);
    if !is_link(&link.symlink_metadata()?) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Platform canonicalization can accept missing path components.
    link.metadata()?;
    let target = paths.canonicalize(&link).map_err(storage_path_error)?;
    let owner = paths
        .canonicalize(paths.home())
        .map_err(storage_path_error)?;
    let target = target.as_path();
    if target != owner.as_path().join(".codex").join(name) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let metadata = target.symlink_metadata()?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(target.to_owned())
}

fn storage_path_error(error: PlatformError) -> io::Error {
    match error {
        PlatformError::Io { source, .. } => source,
        PlatformError::NotFound { .. } => io::ErrorKind::NotFound.into(),
        PlatformError::PermissionDenied { .. } => io::ErrorKind::PermissionDenied.into(),
        error => io::Error::new(io::ErrorKind::InvalidInput, error),
    }
}

#[cfg(test)]
#[path = "codex_kept_home.rs"]
mod kept_home;

#[cfg(test)]
#[path = "codex_credit_tests.rs"]
mod credit_tests;

// The sole writer sends less than the minimum pipe capacity in total, even if
// the server never reads stdin; `config/read` adds one folder's path to that.
// Only the stdout reader needs a separate thread.
const _: () =
    assert!(INITIALIZE.len() + INITIALIZED.len() + ACCOUNT_READ.len() + LIMITS_READ.len() <= 512);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountStatus {
    requires_openai_auth: bool,
    account: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    #[serde(rename = "type")]
    method: String,
    email: Option<String>,
    plan_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimits {
    rate_limits: Bucket,
    rate_limits_by_limit_id: Option<BTreeMap<String, Bucket>>,
    account_id: Option<Value>,
    ordinary_usage_allowed: Option<Value>,
    rate_limit_reset_credits: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bucket {
    limit_id: String,
    primary: Option<Window>,
    secondary: Option<Window>,
    rate_limit_reached_type: Option<String>,
    credits: Option<Value>,
    plan_type: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    used_percent: Option<Number>,
    window_duration_mins: Option<u64>,
    resets_at: Option<i64>,
}

pub(super) fn sign_in(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
    at: i64,
) -> Option<AccountSignIn> {
    sign_in_at(platform, row, row.canonical.as_path(), timeout, at)
}

/// The same for a start in `cwd`. `None`: Codex said nothing. `Unknown` is an answer: another provider
/// works there without an account.
pub(super) fn sign_in_at(
    platform: &Platform,
    row: &AccountRecord,
    cwd: &Path,
    timeout: Duration,
    at: i64,
) -> Option<AccountSignIn> {
    read_sign_in(platform, row, cwd, ProbeWait::Vendor(timeout), at)
}

pub(super) fn sign_in_until(
    platform: &Platform,
    row: &AccountRecord,
    cwd: &Path,
    until: Instant,
    at: i64,
) -> Option<AccountSignIn> {
    read_sign_in(platform, row, cwd, ProbeWait::Press(until), at)
}

fn read_sign_in(
    platform: &Platform,
    row: &AccountRecord,
    cwd: &Path,
    wait: ProbeWait,
    at: i64,
) -> Option<AccountSignIn> {
    let answer = probe_waiting(platform, row, cwd, wait, ACCOUNT_READ, None)?;
    let status: AccountStatus = serde_json::from_value(answer).ok()?;
    let checked_at = Some(timestamp(at));
    if status.account.is_null() {
        // Another provider can work without an OpenAI account. This is an answer even
        // though it supplies no identity, and the previous account's reading must go.
        if !status.requires_openai_auth {
            return Some(AccountSignIn {
                checked_at,
                ..AccountSignIn::default()
            });
        }
        return Some(AccountSignIn {
            state: SignInState::SignedOut,
            source: SignInSource::VendorStatus,
            checked_at,
            ..AccountSignIn::default()
        });
    }
    let identity: Identity = serde_json::from_value(status.account).ok()?;
    Some(AccountSignIn {
        state: SignInState::SignedIn,
        source: SignInSource::VendorStatus,
        method: Some(identity.method),
        identity: identity.email,
        plan: identity.plan_type,
        checked_at,
        ..AccountSignIn::default()
    })
}

pub(super) struct Reading {
    pub windows: Vec<AccountLimitWindow>,
    pub credits: Option<CodexCredits>,
    pub reset_grants: Option<CodexResetGrants>,
    pub reset_inventory: Option<reset::Inventory>,
    pub usage_account_id: Option<String>,
    pub ordinary_usage_allowed: Option<bool>,
    pub plan_type: Option<String>,
}

/// Read what Codex reports. The caller owns caching and the room verdict.
pub fn read_limits(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
) -> Option<Vec<AccountLimitWindow>> {
    read_report(platform, row, timeout, None)
        .0
        .map(|report| report.windows)
}

/// Whether the question was sent and brought no result. A result can arrive but fail to parse.
pub(super) fn read_report(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
    sent: Option<&AtomicBool>,
) -> (Option<Reading>, bool) {
    let local = AtomicBool::new(false);
    let sent = sent.unwrap_or(&local);
    let answer = probe(
        platform,
        row,
        row.canonical.as_path(),
        timeout,
        LIMITS_READ,
        Some(SendMark::Flushed(sent)),
    );
    let unanswered = answer.is_none() && sent.load(Ordering::Relaxed);
    (answer.and_then(parse_limits), unanswered)
}

fn parse_limits(value: Value) -> Option<Reading> {
    let result: RateLimits = serde_json::from_value(value).ok()?;
    let usage_account_id = result
        .account_id
        .as_ref()
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned);
    let ordinary_usage_allowed = result
        .ordinary_usage_allowed
        .as_ref()
        .and_then(Value::as_bool);
    let plan_type = result
        .rate_limits_by_limit_id
        .as_ref()
        .and_then(|buckets| buckets.get("codex"))
        .and_then(|bucket| bucket.plan_type.as_ref())
        .or(result.rate_limits.plan_type.as_ref())
        .and_then(Value::as_str)
        .map(str::to_owned);
    let credits = result.rate_limits.credits.as_ref().and_then(credits);
    let reset_grants = result
        .rate_limit_reset_credits
        .as_ref()
        .and_then(reset_grants);
    let reset_inventory = result
        .rate_limit_reset_credits
        .as_ref()
        .zip(reset_grants.as_ref())
        .map(|(value, summary)| {
            reset::Inventory::read(value, summary.available_count, now().div_euclid(1000))
        });
    let mut buckets = result.rate_limits_by_limit_id.unwrap_or_default();
    buckets
        .entry(result.rate_limits.limit_id.clone())
        .or_insert(result.rate_limits);
    let mut windows = Vec::new();
    for (id, bucket) in buckets {
        for (side, window) in [("primary", bucket.primary), ("secondary", bucket.secondary)] {
            let Some(window) = window else { continue };
            if window
                .used_percent
                .as_ref()
                .and_then(Number::as_f64)
                .is_some_and(|used| !(0.0..=100.0).contains(&used))
            {
                return None;
            }
            let resets_at = match window.resets_at {
                Some(seconds) => Some(timestamp(
                    DateTime::from_timestamp(seconds, 0)?.timestamp_millis(),
                )),
                None => None,
            };
            windows.push(AccountLimitWindow {
                name: format!("{id}.{side}"),
                model: None,
                used_percent: window.used_percent,
                resets_at,
                window_minutes: window.window_duration_mins,
                reached: bucket.rate_limit_reached_type.is_some(),
            });
        }
    }
    Some(Reading {
        windows,
        credits,
        reset_grants,
        reset_inventory,
        usage_account_id,
        ordinary_usage_allowed,
        plan_type,
    })
}

fn credits(value: &Value) -> Option<CodexCredits> {
    let balance = value["balance"]
        .as_number()
        .cloned()
        .or_else(|| value["balance"].as_str()?.parse::<Number>().ok());
    let unlimited = value["unlimited"].as_bool();
    let has_credits = value["hasCredits"].as_bool();
    (balance.is_some() || unlimited.is_some() || has_credits.is_some()).then_some(CodexCredits {
        has_credits,
        balance,
        unlimited,
    })
}

fn reset_grants(value: &Value) -> Option<CodexResetGrants> {
    let available_count = u32::try_from(value["availableCount"].as_u64()?).ok()?;
    let earliest_reported_expires_at = value["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|grant| grant["status"] == "available" && grant["resetType"] == "codexRateLimits")
        .filter_map(|grant| DateTime::from_timestamp(grant["expiresAt"].as_i64()?, 0))
        .filter(|expiry| (1970..=9999).contains(&expiry.year()))
        .min()
        .filter(|_| available_count > 0)
        .map(|expiry| timestamp(expiry.timestamp_millis()));
    Some(CodexResetGrants {
        available_count,
        earliest_reported_expires_at,
    })
}

#[derive(Clone, Copy)]
enum SendMark<'a> {
    Begun(&'a AtomicBool),
    Flushed(&'a AtomicBool),
}

#[derive(Clone, Copy)]
enum ProbeWait {
    Vendor(Duration),
    Press(Instant),
}

fn probe(
    platform: &Platform,
    row: &AccountRecord,
    cwd: &Path,
    timeout: Duration,
    request: &str,
    sent: Option<SendMark<'_>>,
) -> Option<Value> {
    probe_waiting(
        platform,
        row,
        cwd,
        ProbeWait::Vendor(timeout),
        request,
        sent,
    )
}

fn probe_waiting(
    platform: &Platform,
    row: &AccountRecord,
    cwd: &Path,
    wait: ProbeWait,
    request: &str,
    sent: Option<SendMark<'_>>,
) -> Option<Value> {
    if let ProbeWait::Press(until) = wait
        && Instant::now() >= until
    {
        return None;
    }
    if row.account.client != AccountClient::Codex {
        return None;
    }
    home_binding::check(platform.paths.as_ref(), row).ok()?;
    let mut env = platform.shells.base_environment(false).ok()?.env;
    let program = detection::program(platform, AccountClient::Codex, &env)?;
    apply_environment(&mut env, row);
    let spec = LaunchSpec {
        program,
        args: vec!["app-server".into()],
        cwd: cwd.to_owned(),
        env,
        tag: format!("account.codex_probe:{}", uuid::Uuid::now_v7()),
        sandbox: None,
    };
    let until = match wait {
        ProbeWait::Vendor(timeout) => Instant::now() + timeout,
        ProbeWait::Press(until) => until,
    };
    home_binding::check(platform.paths.as_ref(), row).ok()?;
    let bound_cleanup = matches!(wait, ProbeWait::Press(_));
    let result = ask(platform, &spec, request, until, sent, bound_cleanup);
    home_binding::check(platform.paths.as_ref(), row).ok()?;
    result
}

/// The settings that a new session of the Codex in `spec` would start from in its folder.
/// `config/read` loads them and starts no thread, so no hook and no MCP server runs
/// (homes.md 3.2).
pub(crate) fn read_settings(
    platform: &Platform,
    mut spec: LaunchSpec,
    timeout: Duration,
) -> Option<Value> {
    spec.args.push("app-server".into());
    let params = json!({"cwd": spec.cwd.to_str()?});
    let request = json!({"id": 1, "method": "config/read", "params": params});
    ask(
        platform,
        &spec,
        &format!("{request}\n"),
        Instant::now() + timeout,
        None,
        false,
    )?
    .as_object_mut()?
    .remove("config")
    .filter(Value::is_object)
}

/// List only the definitions in the disposable ADE home constructed by the hook proof.
pub(crate) fn list_hooks_in_probe_home(
    platform: &Platform,
    mut spec: LaunchSpec,
    timeout: Duration,
) -> Option<Vec<crate::homes::codex_hooks::HookRecord>> {
    spec.args.push("app-server".into());
    let params = json!({"cwds": [spec.cwd.to_str()?]});
    let request = json!({"id": 1, "method": "hooks/list", "params": params});
    let result = ask(
        platform,
        &spec,
        &format!("{request}\n"),
        Instant::now() + timeout,
        None,
        false,
    )?;
    crate::homes::codex_trust::listed_records(&result)
}

/// Start the app-server of `spec` for one question and stop it again.
fn ask(
    platform: &Platform,
    spec: &LaunchSpec,
    request: &str,
    until: Instant,
    sent: Option<SendMark<'_>>,
    bound_cleanup: bool,
) -> Option<Value> {
    let spec = crate::clients::start::expand(platform, spec).ok()?;
    if bound_cleanup && Instant::now() >= until {
        return None;
    }
    let mut child = platform
        .processes
        .spawn_piped(
            &spec,
            PipedStdio {
                stdin: true,
                stdout: true,
                stderr: false,
            },
        )
        .ok()?;
    let result = child
        .stdin
        .take()
        .zip(child.stdout.take())
        .and_then(|(input, output)| exchange_recording(input, output, request, until, sent));
    let grace = if bound_cleanup {
        STOP_GRACE.min(until.saturating_duration_since(Instant::now()))
    } else {
        STOP_GRACE
    };
    let _ = child.tree.stop(Signal::Terminate, grace);
    result
}

#[cfg(test)]
fn exchange(
    input: Box<dyn Write + Send>,
    output: Box<dyn Read + Send>,
    request: &str,
    until: Instant,
) -> Option<Value> {
    exchange_recording(input, output, request, until, None)
}

fn exchange_recording(
    mut input: Box<dyn Write + Send>,
    output: Box<dyn Read + Send>,
    request: &str,
    until: Instant,
    sent: Option<SendMark<'_>>,
) -> Option<Value> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("ade-codex-probe".into())
        .spawn(move || {
            let mut output = BufReader::new(output.take(OUTPUT_BYTES as u64 + 1));
            let mut budget = OUTPUT_BYTES;
            for id in [0, 1] {
                let Some(result) = response(&mut output, id, &mut budget) else {
                    break;
                };
                if tx.send(result).is_err() {
                    break;
                }
            }
        })
        .ok()?;
    let receive = || {
        let result = rx
            .recv_timeout(until.checked_duration_since(Instant::now())?)
            .ok()?;
        (Instant::now() < until).then_some(result)
    };
    if Instant::now() >= until {
        return None;
    }
    input.write_all(INITIALIZE.as_bytes()).ok()?;
    input.flush().ok()?;
    receive()?;
    input.write_all(INITIALIZED.as_bytes()).ok()?;
    if let Some(SendMark::Begun(sent)) = sent {
        sent.store(true, Ordering::Relaxed);
    }
    input.write_all(request.as_bytes()).ok()?;
    input.flush().ok()?;
    if let Some(SendMark::Flushed(sent)) = sent {
        sent.store(true, Ordering::Relaxed);
    }
    receive()
}

fn response(output: &mut impl BufRead, id: u64, budget: &mut usize) -> Option<Value> {
    let mut line = Vec::new();
    loop {
        let bytes = output.read_until(b'\n', &mut line).ok()?;
        if bytes == 0 || line.last() != Some(&b'\n') {
            return None;
        }
        *budget = budget.checked_sub(bytes)?;
        let mut message: Value = serde_json::from_slice(&line).ok()?;
        if message.get("method").is_none() && message["id"].as_u64() == Some(id) {
            if message.get("error").is_some() {
                return None;
            }
            return message
                .as_object_mut()?
                .remove("result")
                .filter(Value::is_object);
        }
        line.clear();
    }
}
