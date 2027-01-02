//! Moving a session to another account (accounts.md section 5).
//!
//! Admission records the move. Manual and automatic moves continue on their
//! own thread, while a relaunch waits for the outcome. The
//! project and tab locks are released between steps and during confirmation.
//! A step never calls `terminal.close`.

mod relaunch;
pub(super) use relaunch::{RelaunchSource, RelaunchTarget};

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde_json::json;
use uuid::Uuid;

use crate::{
    accounts::{
        billing_route,
        gate::Gates,
        moves::{BillingCheck, Payers, PaysNow, TargetRequest, no_plan_pays, skipped},
    },
    agents::{
        codex::resume_rights::ResumeRights, codex_binding, continuation::Cut, turn_end::OwnWork,
    },
    claude::{Confirmation, Generation, StartSource, Transcript, carry},
    homes::codex_process::Recorded,
    notifications::Stopped,
    store::{
        CarriedFile, Departure, MoveBilling, MoveCoverage, MoveLetter, MoveRecord, MoveSkipBilling,
    },
    tasks::ended::MoveDecision,
    wire::{
        accounts::{
            AccountBinding, AccountLimitReading, AccountMoveBlocked, AccountMoveEvidence,
            AccountMoveSkip, LimitSource, LimitVerdict, MoveArgs, MoveLoss, MoveOutcome,
            MoveResult, MoveSignal, MoveSkipReason, MoveState, MoveTrigger, PaidElsewhere,
            ResolveArgs, parse_limit_timestamp,
        },
        agents::{
            AdapterLimitKind, AdapterNote, AdapterSessionMode, AdapterState, AdapterVerification,
        },
        projects::ProjectOrigin,
        terminals::Survivors,
    },
};

use super::{managed_plan::Apart, roles::*, *};
use crate::pty::managed::{Package, fetch_missing};
use crate::wire::accounts::{MovePreviewArgs, MovePreviewResult};
use crate::wire::{
    accounts::ResolvedBy,
    agents::{AccountClient, AdapterSession},
};

/// Why the steps stopped before `done`.
enum Exit {
    /// A close marked the move: it ends `interrupted` and starts nothing.
    Interrupted,
    /// The core is stopping: recovery settles the move at the next start.
    Shutdown,
    /// Nothing was changed past what the step reports; no outcome.
    Failed(Failure),
    /// Entered from `preparing`, `starting` or `verifying`: roll back.
    Rollback(Failure),
}

type Step<T = ()> = std::result::Result<T, Exit>;

enum MoveStop {
    Source(AccountClient),
    RollbackTarget,
}

fn move_stop_proved(
    store: &Store,
    terminal: &str,
    generation: u64,
    stop: MoveStop,
) -> std::result::Result<bool, crate::store::StoreError> {
    // A launch refused before its generation was recorded left nothing.
    let Some(record) = store.generation(terminal, generation)? else {
        return Ok(true);
    };
    if record.ended_at.is_none() {
        return Ok(false);
    }
    if record.survivors == Survivors::None {
        return Ok(true);
    }
    match stop {
        MoveStop::Source(client) => store.has_session_end_proof(terminal, generation, client),
        MoveStop::RollbackTarget => Ok(false),
    }
}

pub(super) fn unsupported(reason: &str) -> Failure {
    error(
        ErrorCode::MoveNotSupported,
        "This session cannot be moved now",
        false,
        json!({"reason": reason}),
    )
}

fn limit_prompt_evidence(
    resets: Option<String>,
    reading: Option<AccountLimitReading>,
) -> (AccountMoveEvidence, Option<i64>) {
    let until = resets.as_deref().and_then(parse_limit_timestamp);
    let (signal, detail) = match resets {
        Some(resets) => (
            MoveSignal::ClaudeStopFailureRateLimit,
            format!("status line: a usage limit window at 100%, resets {resets}"),
        ),
        None => (
            MoveSignal::QwenQuotaExhausted,
            "the subscription's quota error (402); no input since".into(),
        ),
    };
    (
        AccountMoveEvidence {
            signal,
            detail,
            reading,
            gate_stop: None,
        },
        until,
    )
}

fn timeout(what: &str, after: Duration) -> Failure {
    error(
        ErrorCode::Timeout,
        "The move timed out",
        true,
        json!({"what": what, "after_ms": after.as_millis()}),
    )
}

/// A role request or a second move on a tab that is moving (accounts.md 5.4).
pub(super) fn refuse_moving(session: &Session) -> Result<()> {
    session.refuse_moving()
}

/// What a session idle at the limit looks like (accounts.md 5.2). `Ok` holds the reset time the
/// limit has, if it has one (Claude Code's status line does; Qwen Code's 402 does not); `Err`
/// the refusal reason.
fn idle_at_limit(
    adapter: &Generation,
    running: bool,
    last_write: Option<i64>,
    at: i64,
) -> std::result::Result<Option<String>, &'static str> {
    match adapter.binding.client {
        AccountClient::Codex if running => {
            codex_binding::idle_at_limit(adapter, last_write, at).map(|()| None)
        }
        AccountClient::Codex => Err("not_at_limit"),
        AccountClient::QwenCode => qwen_idle_at_limit(adapter, running, last_write),
        _ => claude_idle_at_limit(adapter, running, last_write, at).map(Some),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PromptKey {
    at: i64,
    pub(super) input: Option<i64>,
    /// Claude Code may be waiting for the reset by itself: it has not said that it is idle.
    may_wait: bool,
}

/// The automatic moves of one generation. Each stop at a limit gives one try, and more of them only
/// while an account is left out because its client did not answer.
#[derive(Default)]
pub(super) struct LimitTries {
    last: Option<PromptKey>,
    trying: bool,
    /// The last try found no account and left the agent running, so only another stop is new.
    stays: bool,
    unanswered: bool,
    ended_at: i64,
    again: usize,
    until: Option<i64>,
    retried_copy_approval: Option<String>,
}

/// When such an account is asked again, counted from the stop (accounts.md 5.3). A return takes the
/// same steps, each from the last try, and stays at the last one (pick.md, "Failback").
pub(super) const AGAIN_MS: [i64; 3] = if cfg!(test) {
    [3_000, 6_000, 9_000]
} else {
    [60_000, 300_000, 900_000]
};

impl LimitTries {
    /// `apart`: how long after a question the core puts the next one to the same client.
    fn due(&self, prompt: PromptKey, at: i64, apart: i64) -> bool {
        let Some(last) = self.last else {
            return true;
        };
        if !(self.stays && last.at == prompt.at && prompt.may_wait) {
            return last != prompt;
        }
        let after = AGAIN_MS.get(self.again).filter(|_| self.unanswered);
        after.is_some_and(|after| {
            at.saturating_sub(prompt.at) >= *after && at.saturating_sub(self.ended_at) >= apart
        })
    }

    fn begin(&mut self, prompt: PromptKey, until: Option<i64>) {
        if self.last.is_none_or(|last| last.at != prompt.at) {
            self.again = 0;
        } else if self.stays {
            self.again += 1;
        }
        self.last = Some(prompt);
        self.until = until;
        self.trying = true;
        self.stays = false;
    }
}

pub(super) const CLAUDE_COPY_APPROVAL: &str = "claude_copy_approval";

pub(super) fn copy_approval_refusal(account: &str) -> Failure {
    error(
        ErrorCode::NotReady,
        "The move is waiting for permission to copy the conversation",
        true,
        json!({"reason": CLAUDE_COPY_APPROVAL, "account_id": account}),
    )
}

fn waits_for_copy_approval(moved: &MoveRecord, generation: u64) -> bool {
    moved.generation == generation
        && moved.client == AccountClient::ClaudeCode
        && moved.trigger == MoveTrigger::LimitPrompt
        && moved.state == MoveState::Failed
        && moved.failure.as_ref().is_some_and(|failure| {
            failure
                .details
                .get("reason")
                .and_then(|reason| reason.as_str())
                == Some(CLAUDE_COPY_APPROVAL)
        })
}

pub(super) fn prompt_key(adapter: &Generation, process: &Running, at: i64) -> Option<PromptKey> {
    if adapter.binding.session.verification != AdapterVerification::Verified
        || adapter.binding.session.id.is_none()
    {
        return None;
    }
    let input = process.writer.last_write();
    let may_wait = may_wait(adapter, input);
    let prompt_at = if adapter.binding.client == AccountClient::Codex {
        codex_binding::limit_prompt_at(adapter, input, at).ok()?
    } else {
        idle_at_limit(adapter, true, input, at).ok()?;
        // Nobody asked for this end, so it leaves an unsent line alone (control.md 7.1).
        if adapter.binding.client == AccountClient::ClaudeCode && process.writer.line_stands() {
            return None;
        }
        if may_wait {
            let writer = &process.writer;
            if adapter.person_chose_at_limit(writer.typed()) || writer.message_queued() {
                return None;
            }
            adapter.limit_stop.as_ref()?.at
        } else {
            parse_limit_timestamp(&adapter.binding.state_since)?
        }
    };
    Some(PromptKey {
        at: prompt_at,
        input,
        may_wait,
    })
}

pub(super) fn codex_openai_thread(service: &Service, adapter: &Generation) -> bool {
    adapter
        .binding
        .session
        .id
        .as_deref()
        .is_some_and(|id| billing_route::codex_saved_openai(service, id))
}

/// The verified subscription route applied to the launch itself (accounts.md
/// 5.3): the billing preparation edits the spawn's own environment, and a
/// Codex launch keeps the checked provider even if resume reads a newer
/// thread setting. False when the route cannot be proven for this spawn.
pub(super) fn pin_billing_route(
    service: &Service,
    target: &crate::store::AccountRecord,
    plan: &mut LaunchPlan,
    codex_openai_thread: bool,
) -> bool {
    pin_plan_billing_route(
        service,
        target,
        plan,
        billing_route::CodexBilling::Move {
            openai: codex_openai_thread,
        },
        false,
    )
}

fn pin_provider(target: &crate::store::AccountRecord, plan: &mut LaunchPlan) {
    if target.account.client == AccountClient::Codex {
        let provider = ["-c", "model_provider=\"openai\""];
        plan.spec.args.splice(0..0, provider.map(Into::into));
        if let Some(args) = plan
            .recorded
            .get_mut("args")
            .and_then(serde_json::Value::as_array_mut)
        {
            args.splice(0..0, provider.map(serde_json::Value::from));
        }
        plan.recorded["env_names"] = json!(
            plan.spec
                .env
                .names()
                .map(|name| name.to_string_lossy())
                .collect::<Vec<_>>()
        );
    }
}

pub(super) fn pin_plan_billing_route(
    service: &Service,
    account: &crate::store::AccountRecord,
    plan: &mut LaunchPlan,
    codex: billing_route::CodexBilling<'_>,
    own: bool,
) -> bool {
    if account.account.client == AccountClient::Antigravity {
        return billing_route::pin_antigravity_subscription(service, account, plan, None).is_ok();
    }
    let proven =
        service.prepare_plan_billing(account, &plan.spec.cwd, &mut plan.spec.env, codex, own);
    if proven {
        pin_provider(account, plan);
    }
    proven
}

pub(super) fn pin_window_retry_billing_route(
    service: &Service,
    account: &crate::store::AccountRecord,
    plan: &mut LaunchPlan,
    codex: billing_route::CodexBilling<'_>,
) -> bool {
    if !service.prepare_window_retry_billing(account, &plan.spec.cwd, &mut plan.spec.env, codex) {
        return false;
    }
    pin_provider(account, plan);
    true
}

pub(super) fn billing_environment(service: &Service, client: AccountClient) -> Result<Environment> {
    let mut env = terminal_environment(service)?;
    billing_route::subscription_environment(client, &mut env);
    Ok(env)
}

/// Whether the plan pays for the session on the account it is on, before a start that nobody pressed
/// (accounts.md 5.3): the settings of the account and of the project and the environment name no key,
/// and neither does the client, which is asked now. Called with no store lock held.
pub(in crate::pty) fn check_own_account_pays(
    service: &Service,
    row: &crate::store::AccountRecord,
    session: &str,
    cwd: &Path,
) -> Result<()> {
    let client = row.account.client;
    // These have no report of who pays, and go by the kind that the person gave them.
    if matches!(
        client,
        AccountClient::Antigravity | AccountClient::OpenCode2
    ) {
        return Ok(());
    }
    let env = billing_environment(service, client)?;
    if client == AccountClient::Codex {
        return service.check_own_codex_payer(row, cwd, &env, session);
    }
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: false,
    };
    service.check_own_payer(row, cwd, billing)
}

/// Who pays for the next turn of an agent of Claude Code on its own account. Its client is asked now,
/// so this is called with no store lock held. It refuses no account for what it may charge extra, as
/// `check_own_account_pays` does before a start.
pub(in crate::pty) fn pays_now(
    service: &Service,
    row: &crate::store::AccountRecord,
    cwd: &Path,
) -> PaysNow {
    billing_environment(service, row.account.client).map_or(PaysNow::Untold(None), |env| {
        service.pays_now(row, cwd, &env)
    })
}

/// What adehq itself reads of who pays in place of the plan for the session that is open on the
/// agent's own account. No client is asked and nothing here takes the store, so it may run with the
/// store held.
pub(crate) fn paid_elsewhere(
    service: &Service,
    row: &crate::store::AccountRecord,
    session: Option<&str>,
    cwd: &Path,
) -> Option<PaidElsewhere> {
    let client = row.account.client;
    // These have no settings that adehq reads for it, and go by the kind that the person gave them.
    if matches!(
        client,
        AccountClient::Antigravity | AccountClient::OpenCode2
    ) {
        return row.account.has_no_plan().then(PaidElsewhere::by_key);
    }
    let env = billing_environment(service, client).ok()?;
    service.paid_elsewhere(row, session, cwd, &env)
}

/// Whether the client need not be asked before a turn on the agent's own account, since the plan does
/// not pay there whatever it says. As `paid_elsewhere`, it asks nobody and does not take the store.
pub(in crate::pty) fn has_another_payer(
    service: &Service,
    row: &crate::store::AccountRecord,
    cwd: &Path,
) -> bool {
    billing_environment(service, row.account.client)
        .map_or(true, |env| service.has_another_payer(row, cwd, &env))
}

/// All that names another payer than the plan there, by the settings and by the client. As
/// `paid_elsewhere`, it asks nobody and does not take the store.
pub(in crate::pty) fn payers(
    service: &Service,
    row: &crate::store::AccountRecord,
    cwd: &Path,
) -> Payers {
    let client = row.account.client;
    if matches!(
        client,
        AccountClient::Antigravity | AccountClient::OpenCode2
    ) {
        return if row.account.has_no_plan() {
            Payers::by_kind()
        } else {
            Payers::default()
        };
    }
    billing_environment(service, client)
        .map(|env| service.payers(row, cwd, &env))
        .unwrap_or_default()
}

/// Whether a move by hand to `target` is known to be paid by its subscription: what the form
/// shows before the press, and what the admission compares with it.
fn billing_by_hand(
    service: &Service,
    adapter: &Generation,
    target: &crate::store::AccountRecord,
    cwd: &Path,
) -> Result<bool> {
    let client = adapter.binding.client;
    let env = billing_environment(service, client)?;
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: client == AccountClient::Codex
            && codex_openai_thread(service, adapter),
    };
    Ok(service.move_billing_verified(target, cwd, billing))
}

/// The form showed the billing route as verified, and it no longer is (accounts.md 5.1).
fn billing_changed(account: &str) -> Failure {
    error(
        ErrorCode::Conflict,
        "The account's subscription billing is no longer verified, as it was when shown",
        true,
        json!({
            "reason": "billing_changed",
            "account_id": account,
            "billing_route_verified": false,
        }),
    )
}

/// A move that nobody pressed has no word for a key of its own: no subscription is known to pay
/// there (accounts.md 5.1).
fn unproven_payer(account: &str, refusal: Failure) -> Failure {
    if no_plan_pays(&refusal) {
        skipped(account, MoveSkipReason::BillingRouteUnknown)
    } else {
        refusal
    }
}

fn skip_for(
    service: &Service,
    store: &Store,
    account_id: String,
    error: &Failure,
    billing: &mut MoveBilling,
) -> AccountMoveSkip {
    let why = (error.code == ErrorCode::MeteredTarget)
        .then(|| managed_plan::move_skip_billing(service, store, &account_id))
        .flatten();
    let reason = match error.code {
        ErrorCode::MeteredTarget
            if no_plan_pays(error)
                || matches!(why, Some(MoveSkipBilling::Key(AccountClient::Codex))) =>
        {
            MoveSkipReason::BillingRouteUnknown
        }
        ErrorCode::MeteredTarget => MoveSkipReason::Metered,
        ErrorCode::MoveNotSupported
            if error
                .details
                .get("reason")
                .and_then(|reason| reason.as_str())
                == Some("codex_trust_pending") =>
        {
            MoveSkipReason::CodexTrustPending
        }
        ErrorCode::NoMoveTarget => error
            .details
            .get("skipped")
            .and_then(|skip| skip.get("reason"))
            .and_then(|reason| serde_json::from_value(reason.clone()).ok())
            .unwrap_or(MoveSkipReason::Unavailable),
        ErrorCode::AccountUnusable
            if error.details.get("reason") == Some(&json!("account_held")) =>
        {
            MoveSkipReason::AccountHeld
        }
        _ => MoveSkipReason::Unavailable,
    };
    let until = error
        .details
        .get("until")
        .filter(|_| reason == MoveSkipReason::AccountHeld)
        .and_then(|until| until.as_str().map(str::to_owned));
    billing.remove(&account_id);
    if let Some(reason) = why {
        billing.insert(account_id.clone(), reason);
    }
    AccountMoveSkip {
        account_id,
        reason,
        until,
        unanswered: None,
        asked: None,
        client_version: None,
        unread_since: None,
    }
}

/// A refusal is complete only when the choice ran and covers every spare the agent can use.
fn move_coverage(spares: Option<&[String]>, skips: &[AccountMoveSkip]) -> MoveCoverage {
    let Some(spares) = spares else {
        return MoveCoverage::Unknown;
    };
    if spares.is_empty() {
        MoveCoverage::NoSpare
    } else if spares
        .iter()
        .all(|id| skips.iter().any(|skip| &skip.account_id == id))
    {
        MoveCoverage::Weighed
    } else {
        MoveCoverage::Unknown
    }
}

fn unavailable_skip(account_id: String) -> AccountMoveSkip {
    AccountMoveSkip {
        account_id,
        reason: MoveSkipReason::Unavailable,
        until: None,
        unanswered: None,
        asked: None,
        client_version: None,
        unread_since: None,
    }
}

/// Corroborate Codex's completed turn with the source account's own reached window.
pub(super) fn codex_limit_reset(
    reading: Option<&AccountLimitReading>,
    at: i64,
    fresh_ms: i64,
) -> std::result::Result<Option<i64>, &'static str> {
    let reading = reading
        .filter(|reading| {
            reading.source == LimitSource::CodexAppServer
                && reading
                    .age_ms(at)
                    .is_some_and(|age| (0..=fresh_ms).contains(&age))
        })
        .ok_or("not_at_limit")?;
    reading
        .windows
        .iter()
        .filter(|window| {
            window.reached
                || window
                    .used_percent
                    .as_ref()
                    .and_then(serde_json::Number::as_f64)
                    .is_some_and(|used| used >= 100.0)
        })
        .filter_map(|window| match window.resets_at.as_deref() {
            Some(reset) => parse_limit_timestamp(reset)
                .filter(|reset| *reset > at)
                .map(Some),
            None => Some(None),
        })
        .max()
        .ok_or("not_at_limit")
}

pub(super) fn prompt_gate_stop(
    adapter: &Generation,
    reading: Option<&AccountLimitReading>,
    until: Option<i64>,
) -> crate::wire::accounts::AccountGateStop {
    let resets_at = until.or_else(|| {
        adapter
            .binding
            .limit
            .as_ref()
            .and_then(|limit| limit.resets_at.as_deref())
            .and_then(parse_limit_timestamp)
    });
    let window = reading
        .zip(resets_at)
        .and_then(|(reading, reset)| prompt_reset_window(reading, reset, adapter.binding.client));
    crate::wire::accounts::AccountGateStop {
        gate: crate::wire::accounts::LimitGateKind::VendorLimit,
        limit_percent: 100,
        percent: None,
        window: window.map(str::to_owned),
        resets_at: resets_at.map(crate::supervisor::timestamp),
    }
}

pub(super) fn prompt_reset_window(
    reading: &AccountLimitReading,
    reset: i64,
    client: AccountClient,
) -> Option<&str> {
    let windows = reading.windows.iter().filter_map(|window| {
        if client == AccountClient::ClaudeCode
            && !matches!(window.name.as_str(), "five_hour" | "seven_day")
        {
            return None;
        }
        let end = window
            .resets_at
            .as_deref()
            .and_then(parse_limit_timestamp)?;
        Some((window.name.as_str(), end.abs_diff(reset)))
    });
    if let Some((name, _)) = windows.clone().find(|(_, difference)| *difference == 0) {
        return Some(name);
    }
    if client != AccountClient::ClaudeCode {
        return None;
    }
    windows
        .filter(|(_, difference)| {
            *difference < super::gates::RESET_WINDOW_TOLERANCE_MS.unsigned_abs()
        })
        .min_by_key(|(_, difference)| *difference)
        .map(|(name, _)| name)
}

/// A Qwen Code session idle at the limit (accounts.md 5.2): the subscription's 402 stopped it
/// and nothing has reached it since.
fn qwen_idle_at_limit(
    adapter: &Generation,
    running: bool,
    last_write: Option<i64>,
) -> std::result::Result<Option<String>, &'static str> {
    if !running {
        return Err("not_at_limit");
    }
    match adapter.binding.state {
        AdapterState::Running | AdapterState::WaitingApproval | AdapterState::Starting => {
            return Err("not_idle");
        }
        AdapterState::AtLimit => {}
        _ => return Err("not_at_limit"),
    }
    if adapter
        .binding
        .limit
        .as_ref()
        .is_none_or(|limit| limit.kind != AdapterLimitKind::UsageLimit)
    {
        return Err("not_at_limit");
    }
    if !adapter.quiet_since_limit(last_write) {
        return Err("not_idle");
    }
    Ok(None)
}

/// A Claude Code session idle at the limit prompt (accounts.md 5.2).
fn claude_idle_at_limit(
    adapter: &Generation,
    running: bool,
    last_write: Option<i64>,
    at: i64,
) -> std::result::Result<String, &'static str> {
    if !running {
        return Err("not_at_limit");
    }
    match adapter.binding.state {
        AdapterState::Running | AdapterState::WaitingApproval | AdapterState::Starting => {
            return Err("not_idle");
        }
        AdapterState::AtLimit => {}
        _ => return Err("not_at_limit"),
    }
    let limit = adapter.binding.limit.as_ref();
    let resets = limit
        .filter(|limit| limit.kind == AdapterLimitKind::UsageLimit)
        .and_then(|limit| limit.resets_at.as_deref())
        .filter(|reset| parse_limit_timestamp(reset).is_some_and(|reset| reset > at))
        .ok_or("not_at_limit")?;
    if adapter.confirmed_idle(last_write) {
        return Ok(resets.to_owned());
    }
    match adapter.stood_at_limit(last_write, at) {
        Some(true) => Ok(resets.to_owned()),
        Some(false) => Err("limit_just_reached"),
        None => Err("continuation_pending"),
    }
}

/// Whether the end of the process may cut Claude Code's own wait for the reset: at a limit it tells
/// neither that such a wait runs nor that it does not.
fn may_wait(adapter: &Generation, last_write: Option<i64>) -> bool {
    let limit = adapter.binding.limit.as_ref();
    adapter.binding.client == AccountClient::ClaudeCode
        && adapter.binding.state == AdapterState::AtLimit
        && limit.is_some_and(|limit| limit.kind == AdapterLimitKind::UsageLimit)
        && !adapter.confirmed_idle(last_write)
}

/// Whether an account that the choice left out as unknown has other numbers now than the choice saw.
fn answered_since(
    service: &Service,
    store: &Store,
    skipped: &[AccountMoveSkip],
    seen: &managed_plan::history::Seen,
) -> Result<bool> {
    let seen = seen.lock().expect("seen numbers poisoned");
    for skip in skipped {
        if skip.reason == MoveSkipReason::ReadingUnknown
            && let Some(saw) = seen.get(&skip.account_id)
            && let Some(account) = store.account(&skip.account_id).map_err(store_failure)?
            && account.account.limits != *saw
            && service.recovery_verdict(&account) != LimitVerdict::Unknown
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a move away from this limit still waits for a command of the agent's own: from the first
/// stop there at most as long as for the end of a turn, so that later stops do not add to it.
fn awaits_command(
    service: &Service,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
    at: i64,
) -> bool {
    let bound = service.accounts.moves.turn_wait.as_millis() as i64;
    let within = parse_limit_timestamp(&adapter.binding.state_since)
        .is_some_and(|since| at.saturating_sub(since) < bound);
    // The last look comes first: one of its own at every tick would be too many.
    let seen = adapter.turn.own_work() == OwnWork::GoesOn;
    within && (seen || process.work_since(service, adapter, terminal).is_some())
}

/// The end of the window the departure holds until: the latest of the reset
/// time the adapter reported at admission and the reached windows of the
/// source's reading (accounts.md 5.3). The adapter's limit is cleared when its
/// generation ends, so the move keeps the time it saw.
fn departure_until(limit_until: Option<i64>, evidence: &AccountMoveEvidence) -> Option<i64> {
    let from_reading = evidence.reading.iter().flat_map(|reading| {
        reading
            .windows
            .iter()
            .filter(|window| window.reached)
            .filter_map(|window| window.resets_at.as_deref())
            .filter_map(parse_limit_timestamp)
    });
    limit_until.into_iter().chain(from_reading).max()
}

/// Whether the generation the move verified is still the one running with the
/// moved session (accounts.md 5.4): a `Confirmed` outlives its process.
fn still_moved(
    (running, root_alive): (Option<u64>, bool),
    generation: u64,
    confirmation: Option<&Confirmation>,
    binding: &AdapterSession,
    session_id: &str,
) -> std::result::Result<(), Failure> {
    let confirmed = matches!(
        confirmation,
        Some(Confirmation::Confirmed(evidence))
            if evidence.source == StartSource::Resume && evidence.session_id == session_id
    );
    // The confirmation is history: a later status line can have unverified
    // the binding, and the watcher can keep the slot while the root is gone.
    let bound = binding.verification == AdapterVerification::Verified
        && binding.id.as_deref() == Some(session_id);
    if running == Some(generation) && root_alive && confirmed && bound {
        Ok(())
    } else {
        Err(not_resumable("unverified"))
    }
}

impl Manager {
    /// Route a generation already ended by the gate's input fence, or an
    /// idle generation whose previous account has a verified window reset.
    pub(super) fn move_at_boundary(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        terminal_id: &str,
        generation: u64,
        boundary: ManagedBoundary,
    ) -> Result<bool> {
        self.choose_at_boundary(service, store, terminal_id, generation, boundary, false)
    }

    /// Automatic work waits at the start bound for this generation of an idle agent. Where the project
    /// moves and the plan names another account now, the agent's gates are checked with the word
    /// that the gate may stop it at rest; the gate's own move follows the stop. With no account the
    /// agent stays up and the work waits.
    pub(super) fn move_off_start_bound(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        (role, generation): (&str, u64),
    ) {
        let look = || -> Result<Option<(_, String)>> {
            let (plan, role, row, source) = {
                let db = store.lock().expect("store poisoned");
                let role = live_role(&db, role)?;
                let row = role_terminal(&db, &role)?;
                if row.generation != generation || row.closed_at.is_some() {
                    return Ok(None);
                }
                let Some(plan) = managed_plan::read_for_move(&db, &role.project_id)?
                    .filter(|plan| plan.plan.auto_move)
                else {
                    return Ok(None);
                };
                let Some(source) = db
                    .claude_account(&row.id, generation)
                    .map_err(store_failure)?
                else {
                    return Ok(None);
                };
                (plan, role, row, source)
            };
            // The gate can stop only an agent that runs. For one that has ended the plan is
            // not asked: the queue's own start looks for another account itself.
            let Some(process) = self
                .get(&row.id)
                .and_then(|session| session.running())
                .filter(|process| process.generation == generation)
            else {
                return Ok(None);
            };
            let from = source.account_id.as_str();
            managed_plan::at_limit(service, store, &plan, &role, source.client, from)?.look(
                service,
                store,
                plan,
                row.cwd_canonical.as_path(),
                from,
            )?;
            Ok(Some((process, source.account_id)))
        };
        match look() {
            Ok(Some((process, account))) => {
                process
                    .start_bound_move
                    .store(true, std::sync::atomic::Ordering::Release);
                self.check_gates(service, super::gates::GateScope::Account(account));
            }
            Ok(None) => {}
            Err(_) => service.trace("account.start_bound_successor_unavailable"),
        }
    }

    pub(crate) fn move_after_gate_restart(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        terminal: &str,
        generation: u64,
    ) -> Result<bool> {
        #[cfg(test)]
        self.pass_gate(&format!("{terminal}/gate_restart"));
        self.choose_at_boundary(
            service,
            store,
            terminal,
            generation,
            ManagedBoundary::Gate(Default::default()),
            true,
        )
    }

    fn choose_at_boundary(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        terminal_id: &str,
        generation: u64,
        boundary: ManagedBoundary,
        restart: bool,
    ) -> Result<bool> {
        let at_limit = matches!(boundary, ManagedBoundary::Gate(_));
        let updated = matches!(&boundary, ManagedBoundary::Gate(apart) if apart.updated);
        // A try for another version of the client that ends without a move says where it ended.
        let nobody = |why: &'static str| {
            if updated {
                service.trace(why);
            }
            Ok(false)
        };
        let (row, role, adapter, source, plan, session) = {
            let db = store.lock().expect("store poisoned");
            if restart {
                if !super::gate_restart::still_eligible(service, &db, terminal_id, generation)? {
                    return Ok(false);
                }
            } else if at_limit && service.gate_restart_held(terminal_id, generation) {
                return Ok(false);
            }
            let row = terminal(&db, terminal_id)?;
            if row.generation != generation || row.closed_at.is_some() {
                return nobody("account.updated_try_tab_changed");
            }
            let Some(id) = db.role_id(terminal_id).map_err(store_failure)? else {
                return nobody("account.updated_try_no_role");
            };
            let role = live_role(&db, &id)?;
            let Some(adapter) = db
                .claude_generation(terminal_id, generation)
                .map_err(store_failure)?
            else {
                return nobody("account.updated_try_no_session");
            };
            let binding = &adapter.binding.session;
            let source_generation = db
                .conversation_generation(
                    terminal_id,
                    generation,
                    binding.client,
                    binding.id.as_deref(),
                )
                .map_err(store_failure)?;
            let adapter = if source_generation == generation {
                adapter
            } else {
                db.claude_generation(terminal_id, source_generation)
                    .map_err(store_failure)?
                    .ok_or_else(internal)?
            };
            let Some(source) = db
                .claude_account(terminal_id, source_generation)
                .map_err(store_failure)?
            else {
                return nobody("account.updated_try_no_account");
            };
            use crate::wire::accounts::LimitGateKind;
            let recorded = adapter.binding.gate_stop.as_ref().map(|stop| stop.gate);
            let mut plan = managed_plan::read(&db, &role.project_id)?;
            if at_limit
                && (recorded == Some(LimitGateKind::ProjectThreshold)
                    || recorded == Some(LimitGateKind::StartBound)
                    || recorded == Some(LimitGateKind::VendorLimit) && plan.is_none())
            {
                plan = managed_plan::read_for_move(&db, &role.project_id)?;
            }
            let Some(plan) = plan.filter(|plan| plan.plan.auto_move) else {
                return nobody("account.updated_try_plan_does_not_move");
            };
            if let ManagedBoundary::Failback { checked_return, .. } = &boundary
                && plan.revision() != checked_return.revision
            {
                return Ok(false);
            }
            let session = self.session(&row)?;
            (row, role, adapter, source, plan, session)
        };
        let binding = &adapter.binding.session;
        let Some(id) = binding
            .id
            .as_deref()
            .filter(|_| binding.verification == AdapterVerification::Verified)
        else {
            return nobody("account.updated_try_session_unverified");
        };
        let Apart {
            mut excluded,
            waited,
            mut fetch,
            end_told,
            ..
        } = match &boundary {
            ManagedBoundary::Gate(apart) => apart.clone(),
            ManagedBoundary::Failback { .. } => Apart::default(),
        };
        // The wait for an account that the plan no longer has ends without a word.
        let planned =
            |id: &&String| crate::accounts::gate::managed::entry(&plan.plan, id.as_str()).is_some();
        let left_out: BTreeSet<_> = (excluded.iter())
            .filter(|id| !end_told && planned(id))
            .cloned()
            .collect();
        if at_limit {
            excluded.insert(source.account_id.clone());
        }
        let from = source.account_id.as_str();
        let (trust_pending, review, asked, mut request) = match &boundary {
            ManagedBoundary::Gate(_) => {
                let question =
                    managed_plan::at_limit(service, store, &plan, &role, binding.client, from)?;
                (
                    question.trust_pending,
                    question.review,
                    question.asked,
                    question.request,
                )
            }
            ManagedBoundary::Failback { checked_return, .. } => {
                let trust_pending: BTreeSet<_> =
                    managed_plan::needing_person(service, store, &plan)?
                        .into_iter()
                        .collect();
                let (kind, review) = managed_plan::active_route(store, &role)?;
                let db = store.lock().expect("store poisoned");
                let to = (checked_return.account.as_str(), checked_return.left);
                let back = managed_plan::failback(&db, &plan, &role, kind, from, to)?;
                let Some((mut request, others)) = back else {
                    return Ok(false);
                };
                excluded.extend(others);
                if plan.source == crate::store::account_plan::AccountPlanSource::Legacy
                    && let crate::pick::Intent::Successor(successor) = &mut request.intent
                {
                    successor.client = Some(binding.client);
                }
                let asked = managed_plan::history::Asked::core(&db, &role)?;
                (trust_pending, review, asked, request)
            }
        };
        excluded.extend(trust_pending.iter().cloned());
        // Left out after the choice, since the client did not say who is signed in. `true`: it gets
        // no more than one further question.
        let mut silent = BTreeMap::new();
        let mut refused: BTreeMap<String, AccountMoveSkip> = BTreeMap::new();
        let mut billing_reasons = MoveBilling::new();
        loop {
            let pick = match managed_plan::choose(
                service,
                store,
                plan.clone(),
                request.clone(),
                review.clone(),
                row.cwd_canonical.as_path(),
                (excluded.clone(), Some(asked.clone()), &mut billing_reasons),
            ) {
                Ok(pick) => Arc::new(pick),
                Err(cause) if cause.code == ErrorCode::NoAccount && !at_limit => {
                    if let ManagedBoundary::Failback { checked_return, .. } = &boundary {
                        let db = store.lock().expect("store poisoned");
                        let reason = super::gates::refusal(&cause, &checked_return.account);
                        self.show_return_refusal(
                            service,
                            &db,
                            &session,
                            generation,
                            checked_return,
                            reason,
                        );
                    }
                    return Ok(false);
                }
                // The stop of the core cut this try off, so what a client did not say by now is no
                // silence. The record keeps who asked and when, and the next core asks once more.
                Err(cause) if at_limit && self.check_stopping().is_err() => return Err(cause),
                Err(cause) => {
                    let mut skipped = Vec::new();
                    managed_plan::move_skips(&cause, &excluded, &waited, &mut skipped);
                    managed_plan::name_causes(
                        &store.lock().expect("store poisoned"),
                        &mut skipped,
                    )?;
                    let waits = managed_plan::waits_for(&skipped).is_some();
                    let used_up = cause.code == ErrorCode::NoAccount
                        && adapter.binding.gate_stop.as_ref().is_some_and(|stop| {
                            stop.gate == crate::wire::accounts::LimitGateKind::VendorLimit
                        });
                    let mut db = store.lock().expect("store poisoned");
                    // Another move has the agent, as one that a person has asked for: what this try
                    // found is no end. If that move fails, a later look goes on from the times that
                    // still stand.
                    if at_limit && self.moves(terminal_id) {
                        return Err(cause);
                    }
                    if restart
                        && !super::gate_restart::still_eligible(
                            service,
                            &db,
                            terminal_id,
                            generation,
                        )?
                    {
                        return Ok(false);
                    }
                    let from = source.account_id.as_str();
                    let keys = managed_plan::kept_off::named_keys(
                        service, &db, from, &excluded, &skipped,
                    )?;
                    billing_reasons.extend(
                        keys.iter()
                            .map(|(id, client)| (id.clone(), MoveSkipBilling::Key(*client))),
                    );
                    if at_limit {
                        let tab = (terminal_id, generation);
                        managed_plan::kept_off::tell(service, &db, &role, tab, &keys, &skipped)?;
                    }
                    let core = service.status_data().core.instance_id;
                    let over = at_limit
                        && managed_plan::silence::mark(
                            &db,
                            &role.id,
                            (terminal_id, generation),
                            silent,
                            &keys,
                            (&left_out, end_told, core.as_str()),
                            &mut skipped,
                        )?;
                    if over {
                        managed_plan::silence::end(
                            service,
                            &mut db,
                            &role,
                            generation,
                            from,
                            (skipped, &billing_reasons),
                        )?;
                        return Err(cause);
                    }
                    let waits = waits || managed_plan::waits_for(&skipped).is_some();
                    let spares = managed_plan::ranked_spares(&plan.plan, from, &cause);
                    let final_skips = (used_up && !waits).then(|| {
                        let mut final_skips = skipped.clone();
                        // A target already tried can be excluded from the final choice. Its key
                        // is known if the person was told, even if the last choice had no row.
                        for id in excluded.iter().filter(planned) {
                            if id == from || final_skips.iter().any(|skip| &skip.account_id == id) {
                                continue;
                            }
                            let named_key = keys.contains_key(id);
                            if let Some(mut skip) = refused.remove(id) {
                                if named_key {
                                    skip.reason = MoveSkipReason::BillingRouteUnknown;
                                }
                                final_skips.push(skip);
                                continue;
                            }
                            final_skips.push(AccountMoveSkip {
                                account_id: id.clone(),
                                reason: if named_key {
                                    MoveSkipReason::BillingRouteUnknown
                                } else if trust_pending.contains(id) {
                                    MoveSkipReason::CodexTrustPending
                                } else {
                                    MoveSkipReason::Unavailable
                                },
                                until: None,
                                unanswered: None,
                                asked: None,
                                client_version: None,
                                unread_since: None,
                            });
                        }
                        if let Some(spares) = &spares {
                            final_skips.retain(|skip| spares.contains(&skip.account_id));
                        }
                        final_skips
                    });
                    managed_plan::wait_for_account(
                        service,
                        &mut db,
                        &role,
                        generation,
                        from,
                        managed_plan::Looked::AtStop(None),
                        (skipped, &billing_reasons),
                    )?;
                    // Without a hold, an overloaded model or a kept reserve the stopped agent has
                    // no wait that could tell it.
                    if let Some(skipped) = &final_skips {
                        let letter = MoveLetter {
                            coverage: Some(move_coverage(spares.as_deref(), skipped)),
                            billing: billing_reasons,
                        };
                        crate::tasks::ended::no_account(
                            service,
                            &mut db,
                            &role.id,
                            (terminal_id, generation),
                            MoveDecision::GateNoWait(skipped, &letter),
                            false,
                            now(),
                        )?;
                    }
                    return Err(cause);
                }
            };
            let candidate = &pick.selected.account_id;
            if let ManagedBoundary::Failback { checked_return, .. } = &boundary
                && candidate != &checked_return.account
            {
                let db = store.lock().expect("store poisoned");
                let reason = pick
                    .return_skip(&checked_return.account)
                    .filter(|skip| skip.reason != MoveSkipReason::Unavailable)
                    .map(|skip| super::gates::blocked(skip.reason, skip.until));
                self.show_return_refusal(
                    service,
                    &db,
                    &session,
                    generation,
                    checked_return,
                    reason,
                );
                return Ok(false);
            }
            // Without the package an agent that still runs stays where it is.
            let client = pick.selected.tuple.client;
            let tab = (terminal_id, generation);
            match fetch_missing(service, store, &mut fetch, client, tab)? {
                Package::There => {}
                Package::Fetched => continue,
                Package::Missing => {
                    excluded.insert(candidate.clone());
                    continue;
                }
            }
            // The agent runs well where it is. Another one may have stopped at the limit there since
            // the room was read, so the account is asked before this one is sent back.
            if let ManagedBoundary::Failback { checked_return, .. } = &boundary
                && let Err(cause) = service.check_start_gates(
                    candidate,
                    Some(&role.project_id),
                    Gates::StrictHandover,
                )
            {
                let here = (generation, source.account_id.as_str());
                self.return_later(service, store, &session, here, checked_return, &cause)?;
                return Ok(false);
            }
            let admitted = can_resume_on(binding, client).then(|| {
                service.admit_managed_move_target(&TargetRequest {
                    role_key: &role.id,
                    source: &source.account_id,
                    target: candidate,
                    client: binding.client,
                    cwd: row.cwd_canonical.as_path(),
                    project: Some(&role.project_id),
                    confirm_spend: false,
                    billing: None,
                    permission: role.permission(),
                    by_hand: false,
                    by_agent: false,
                })
            });
            // The agent runs well where it is, and its session can still go back later. A new one
            // there would leave the conversation behind.
            if let (ManagedBoundary::Failback { checked_return, .. }, Some(Err(cause))) =
                (&boundary, &admitted)
                && cause.code != ErrorCode::MoveNotSupported
            {
                let here = (generation, source.account_id.as_str());
                self.return_later(service, store, &session, here, checked_return, cause)?;
                return Ok(false);
            }
            // A new session there would go by the stored sign-in, which does not speak for a client
            // that has just been asked. Its first word counts for the whole try.
            if at_limit
                && let Some(Err(cause)) = &admitted
                && let Some(no_answer) = crate::accounts::moves::asked_alone(cause)
            {
                if no_answer {
                    silent.insert(candidate.clone(), true);
                } else {
                    let db = store.lock().expect("store poisoned");
                    refused.insert(
                        candidate.clone(),
                        skip_for(service, &db, candidate.clone(), cause, &mut billing_reasons),
                    );
                }
                excluded.insert(candidate.clone());
                continue;
            }
            let same = matches!(&admitted, Some(Ok(target))
                if check_resume_history(service, &adapter, target, id).is_ok());
            if !same {
                if managed_plan::start_fresh_on(&mut request, &pick) {
                    continue;
                }
                let handover_source = match boundary {
                    ManagedBoundary::Gate(_) if restart => {
                        super::handovers::ManagedSource::GateRestart
                    }
                    ManagedBoundary::Gate(_) => super::handovers::ManagedSource::Gate,
                    ManagedBoundary::Failback { input, .. } => {
                        super::handovers::ManagedSource::Idle(input)
                    }
                };
                let result = self.managed_handover(
                    service,
                    store,
                    super::handovers::ManagedHandover {
                        role_id: &role.id,
                        generation,
                        source: handover_source,
                        pick: pick.clone(),
                        recovery: None,
                        recovery_receipt: None,
                        recovery_op_id: None,
                    },
                );
                if result.is_ok() {
                    return Ok(true);
                }
                if terminal(&store.lock().expect("store poisoned"), terminal_id)?.generation
                    != generation
                {
                    return nobody("account.updated_try_started_elsewhere");
                }
                // The agent still stands: the new one could not start there, or a person or a turn
                // came first.
                if let (ManagedBoundary::Failback { checked_return, .. }, Err(cause)) =
                    (&boundary, &result)
                    && super::handovers::may_pass(cause)
                {
                    let here = (generation, source.account_id.as_str());
                    self.return_later(service, store, &session, here, checked_return, cause)?;
                    return Ok(false);
                }
                if at_limit
                    && matches!(&result, Err(cause) if crate::accounts::moves::no_answer(cause))
                {
                    silent.insert(candidate.clone(), false);
                }
                // One held since the choice stays in the plan, so the next choice names its hold.
                if let Err(cause) = &result
                    && !managed_plan::held_since_choice(cause)
                {
                    let db = store.lock().expect("store poisoned");
                    refused.insert(
                        candidate.clone(),
                        skip_for(service, &db, candidate.clone(), cause, &mut billing_reasons),
                    );
                    excluded.insert(candidate.clone());
                }
                continue;
            }
            let operations = self.project_role_operations(&role.project_id);
            let _order = operations.lock().expect("role operations poisoned");
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            let mut db = store.lock().expect("store poisoned");
            if restart
                && !super::gate_restart::still_eligible(service, &db, terminal_id, generation)?
            {
                return Ok(false);
            }
            super::handovers::refuse(&db, &role.id)?;
            refuse_moving(&session)?;
            let current = terminal(&db, terminal_id)?;
            expect_generation(current.generation, Some(generation))?;
            match pick.recheck(service, &db, None) {
                Err(cause) if managed_plan::held_since_choice(&cause) => continue,
                checked => checked?,
            };
            let (hold, until) = match &boundary {
                ManagedBoundary::Gate(_) => {
                    check_respawn(&current, generation)?;
                    if !managed_plan::source_blocked(
                        service,
                        &db,
                        (&role.project_id, &role.id),
                        &source.account_id,
                        (terminal_id, generation),
                    )? {
                        return nobody("account.updated_try_not_at_limit");
                    }
                    if session.running().is_some() {
                        return nobody("account.updated_try_still_runs");
                    }
                    if !db
                        .generation(terminal_id, generation)
                        .map_err(store_failure)?
                        .is_some_and(|record| {
                            record.ended_at.is_some() && record.survivors == Survivors::None
                        })
                    {
                        return nobody("account.updated_try_end_unproved");
                    }
                    let until =
                        adapter.binding.gate_stop.as_ref().and_then(|stop| {
                            stop.resets_at.as_deref().and_then(parse_limit_timestamp)
                        });
                    (None, until)
                }
                ManagedBoundary::Failback { input, .. } => {
                    let Some(process) = session
                        .running()
                        .filter(|process| process.generation == generation)
                    else {
                        return Ok(false);
                    };
                    let adapter = db
                        .claude_generation(terminal_id, generation)
                        .map_err(store_failure)?
                        .ok_or_else(internal)?;
                    if !managed_idle(self, &session, &process, &adapter, *input)
                        || !process.writer.check_handover_idle(*input, true)
                    {
                        return Ok(false);
                    }
                    (Some(relaunch::InputHold::new(process)), None)
                }
            };
            if db
                .return_stop(terminal_id, generation)
                .map_err(store_failure)?
                .is_some()
                || db
                    .recovery_mark(terminal_id, generation)
                    .map_err(store_failure)?
                    .stop
                    .is_some()
            {
                return nobody("account.updated_try_stopped_by_hand");
            }
            check_lease(&db, &role, &current, binding, !at_limit)?;
            let at = now();
            let record = MoveRecord {
                move_id: Uuid::now_v7().to_string(),
                op_id: None,
                terminal_id: terminal_id.into(),
                role_key: role.id.clone(),
                has_role: true,
                generation,
                client: binding.client,
                from_account_id: source.account_id.clone(),
                to_account_id: candidate.clone(),
                trigger: MoveTrigger::Relaunch,
                evidence: adapter
                    .binding
                    .gate_stop
                    .as_ref()
                    .filter(|stop| {
                        at_limit
                            && stop.gate == crate::wire::accounts::LimitGateKind::ProjectThreshold
                    })
                    .map(|stop| AccountMoveEvidence {
                        signal: MoveSignal::ProjectThreshold,
                        detail: "The project reached its subscription usage threshold".into(),
                        reading: None,
                        gate_stop: Some(stop.clone()),
                    }),
                vendor_session_id: id.into(),
                // An agent that its gate has stopped has nothing left to stop.
                state: if at_limit {
                    MoveState::Preparing
                } else {
                    MoveState::Stopping
                },
                outcome: None,
                lost: Vec::new(),
                carried: None,
                failure: None,
                created_at: at,
                updated_at: at,
                finished_at: None,
            };
            let decision = pick.admitted(Some(&record.move_id), generation + 1);
            let mut changes = vec![Change::PutMove(&record)];
            changes.extend(managed_plan::history::changes(decision.as_ref()));
            db.apply(&changes).map_err(store_failure)?;
            publish_move(service, &record, &row.project_id);
            session.begin_move(&record.move_id);
            let run = Run {
                service: service.clone(),
                store: store.clone(),
                session: session.clone(),
                record,
                project: role.project_id.clone(),
                binding: binding.clone(),
                limit_until: until,
                spawned: None,
                stopped_source: at_limit,
                _replacing: None,
                relaunch: None,
                automatic: None,
                plan_pick: Some(pick),
                billing_shown: false,
                copy_approved_by_press: false,
                returning_home: false,
                codex_rights: CodexRights::default(),
            };
            drop(db);
            drop(_fence);
            drop(_order);
            let tried = run.record.to_account_id.clone();
            if run.drive_with_hold(hold) {
                return Ok(true);
            }
            if !at_limit
                || terminal(&store.lock().expect("store poisoned"), terminal_id)?.generation
                    != generation
            {
                return nobody("account.updated_try_start_not_finished");
            }
            excluded.insert(tried);
        }
    }

    /// Look for a verified prompt after the adapter watcher commits its state.
    /// A prompt is tried once, also when every target is skipped, but for `LimitTries`.
    pub(super) fn observe_automatic_move(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        session: &Session,
        process: &Running,
        shared: &Arc<Mutex<LimitTries>>,
    ) {
        let mut tries = shared.lock().expect("limit tries poisoned");
        if tries.trying
            || session.moving().is_some()
            || process
                .launch
                .lock()
                .expect("PTY launch poisoned")
                .is_none()
        {
            return;
        }
        let at = now();
        let (adapter, newly_approved) = {
            let store = store.lock().expect("store poisoned");
            let Ok(Some(row)) = store.terminal(&session.id) else {
                return;
            };
            if row.generation != process.generation || row.state != State::Running {
                return;
            }
            if tries.stays
                && let Ok(Some(adapter)) = store.claude_generation(&session.id, process.generation)
                && (adapter.binding.state == AdapterState::WaitingInput
                    || tries.until.is_some_and(|until| until <= at))
            {
                *tries = LimitTries::default();
                if matches!(store.clear_move_block(&row.id, at), Ok(true))
                    && self.publish_updated(service, &store, row.clone()).is_err()
                {
                    service.trace("account.move_block_end_failed");
                }
            }
            if !matches!(store.return_stop(&row.id, row.generation), Ok(None)) {
                return;
            }
            let Some(project) = row.project_id else {
                return;
            };
            let Ok(Some(adapter)) = store.claude_generation(&session.id, process.generation) else {
                return;
            };
            if adapter.binding.state != AdapterState::AtLimit
                || !matches!(store.moves_from_limit_prompt(&project), Ok(true))
            {
                return;
            }
            let approved =
                if tries.last.is_some() && adapter.binding.client == AccountClient::ClaudeCode {
                    store
                        .latest_account_move(&row.id)
                        .ok()
                        .flatten()
                        .filter(|moved| {
                            waits_for_copy_approval(moved, row.generation)
                                && tries.retried_copy_approval.as_ref() != Some(&moved.move_id)
                                && store
                                    .allows_claude_copy(&project, &moved.to_account_id)
                                    .unwrap_or(false)
                        })
                        .map(|moved| moved.move_id)
                } else {
                    None
                };
            (adapter, approved)
        };
        let Some(prompt) = prompt_key(&adapter, process, at) else {
            return;
        };
        if (newly_approved.is_none()
            && !tries.due(prompt, at, service.accounts.limits.min_interval_ms))
            || prompt.may_wait && awaits_command(service, &session.id, process, &adapter, at)
        {
            return;
        }
        let limit = adapter.binding.limit.as_ref();
        let until = limit.and_then(|limit| limit.resets_at.as_deref());
        if let Some(id) = newly_approved {
            tries.retried_copy_approval = Some(id);
        }
        tries.begin(prompt, until.and_then(parse_limit_timestamp));
        drop(tries);
        let shared = shared.clone();
        let service = service.clone();
        let store = store.clone();
        let id = session.id.clone();
        let generation = process.generation;
        drop(tokio::task::spawn_blocking(move || {
            let apart = Apart::default();
            let unanswered = apart.unanswered.clone();
            let automatic = Some((prompt, apart));
            let deciding = service.pty.gate_move(&id);
            let result =
                (service.pty).move_from_prompt(&service, &store, &id, generation, None, automatic);
            drop(deciding);
            {
                let mut tries = shared.lock().expect("limit tries poisoned");
                tries.trying = false;
                tries.ended_at = now();
                // Nothing began, and no refusal says that something had changed meanwhile.
                tries.stays = prompt.may_wait && result.as_ref().is_ok_and(JsonObject::is_empty);
                tries.unanswered = unanswered.load(std::sync::atomic::Ordering::Acquire);
            }
            if result.is_err_and(|error| error.code == ErrorCode::Internal) {
                service.trace("account.auto_move_failed");
            }
            service.pty.stays_down(&service, &store, &id);
        }));
    }

    /// One more try for an agent whose account has a model with capacity again or keeps no reserve
    /// any more, or whose person gave its client back to the plan: at its prompt, or already
    /// stopped by ADE. `apart`: the accounts that the try is for, and those that it leaves out.
    pub(super) fn move_once_more(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        row: &TerminalRecord,
        apart: Apart,
    ) -> bool {
        let Ok(session) = self.session(row) else {
            return false;
        };
        let process = session.running();
        let prompt = {
            let store = store.lock().expect("store poisoned");
            let Ok(Some(adapter)) = store.claude_generation(&row.id, row.generation) else {
                return false;
            };
            let recovers = || !matches!(store.open_episode(&adapter.binding.role_id), Ok(None));
            // The person has stopped it since: nothing starts it but the person.
            let ordered = || !matches!(store.recovery_mark(&row.id, row.generation), Ok(mark) if mark.stop.is_none());
            match process {
                // A line that stands unsent is left alone, and its limit gets a try of its own.
                Some(process) => match prompt_key(&adapter, &process, now()) {
                    Some(prompt) => Some(prompt),
                    None => return false,
                },
                // A recovery that is open looks for an account by itself.
                None if !adapter.stopped_by_plan() || recovers() || ordered() => return false,
                None => None,
            }
        };
        let service = service.clone();
        let store = store.clone();
        let id = row.id.clone();
        let generation = row.generation;
        // A stopped agent is on its way from here, before its move is written: the client is asked
        // first.
        let moving = prompt.is_none().then(|| self.gate_move(&id));
        drop(tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            service.pty.pass_gate(&format!("{id}/tries"));
            let tried = match prompt {
                Some(prompt) => {
                    let _deciding = service.pty.gate_move(&id);
                    let automatic = Some((prompt, apart));
                    (service.pty)
                        .move_from_prompt(&service, &store, &id, generation, None, automatic)
                        .map(drop)
                }
                None => {
                    let updated = apart.updated;
                    let boundary = ManagedBoundary::Gate(apart);
                    (service.pty)
                        .move_at_boundary(&service, &store, &id, generation, boundary)
                        .and_then(|moved| {
                            if updated && !moved {
                                let tab = (id.as_str(), generation);
                                managed_plan::kept_off::without_a_word(&service, &store, tab)?;
                            }
                            Ok(())
                        })
                }
            };
            if tried.is_err() {
                service.trace("account.managed_successor_unavailable");
            }
            drop(moving);
            service.pty.stays_down(&service, &store, &id);
        }));
        true
    }

    pub(crate) fn preview_account_move(
        &self,
        service: &Service,
        store: &SharedStore,
        args: &MovePreviewArgs,
    ) -> Result<JsonObject> {
        let (row, adapter, target, codex_source) = {
            let store = store.lock().expect("store poisoned");
            let row = terminal(&store, &args.terminal_id)?;
            ensure_open(&row)?;
            expect_generation(row.generation, Some(args.expect_generation))?;
            let adapter = store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?
                .ok_or_else(|| unsupported("no_session_id"))?;
            let binding = &adapter.binding.session;
            let source = store
                .conversation_generation(
                    &row.id,
                    row.generation,
                    binding.client,
                    binding.id.as_deref(),
                )
                .map_err(store_failure)?;
            let adapter = if source == row.generation {
                adapter
            } else {
                store
                    .claude_generation(&row.id, source)
                    .map_err(store_failure)?
                    .ok_or_else(|| unsupported("no_session_id"))?
            };
            let target = store
                .account(&args.to_account_id)
                .map_err(store_failure)?
                .filter(|target| target.account.client == adapter.binding.client)
                .ok_or_else(|| not_found("account", &args.to_account_id))?;
            let mut codex_source = None;
            if adapter.binding.client == AccountClient::Codex
                && let Some(source) = store
                    .claude_account(&row.id, row.generation)
                    .map_err(store_failure)?
            {
                codex_source = store.account(&source.account_id).map_err(store_failure)?;
            }
            (row, adapter, target, codex_source)
        };
        let cwd = row.cwd_canonical.as_path();
        let can_share = adapter.binding.client != AccountClient::Codex
            || (codex_source.is_some_and(|source| service.check_codex_move_home(&source).is_ok())
                && service.check_codex_move_home(&target).is_ok());
        Ok(object(MovePreviewResult {
            billing_route_verified: can_share && billing_by_hand(service, &adapter, &target, cwd)?,
        }))
    }

    /// `account.move`: admit the move, record it, and run its steps on a
    /// thread of their own. The result is the move in `waiting_turn_end`.
    pub(crate) fn move_account(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &MoveArgs,
    ) -> Result<JsonObject> {
        self.move_from_prompt(
            service,
            store,
            &args.terminal_id,
            args.expect_generation,
            Some((receipt, args)),
            None,
        )
    }

    fn move_from_prompt(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        terminal_id: &str,
        generation: u64,
        manual: Option<(&Receipt, &MoveArgs)>,
        automatic: Option<(PromptKey, Apart)>,
    ) -> Result<JsonObject> {
        let (automatic, apart) = automatic.unzip();
        // Without a checked account such an agent stays: it may go on by itself after the reset.
        let stays = automatic.is_some_and(|prompt| prompt.may_wait);
        let Apart {
            mut excluded,
            waited,
            mut fetch,
            unanswered,
            chose_again,
            end_told,
            updated,
        } = apart.unwrap_or_default();
        let left_out = excluded.clone();
        let (row, role, adapter, source, move_source, project, session, resume, restored, managed) = {
            let store = store.lock().expect("store poisoned");
            if let Some((receipt, _)) = manual
                && let Some(result) = receipt.check(&*store)?
            {
                return Ok(result);
            }
            let row = terminal(&store, terminal_id)?;
            ensure_open(&row)?;
            expect_generation(row.generation, Some(generation))?;
            let Some(role_id) = store.role_id(&row.id).map_err(store_failure)? else {
                return Err(unsupported("no_session_id"));
            };
            let role = live_role(&store, &role_id)?;
            super::handovers::refuse(&store, &role.id)?;
            let project = role_project_record(&store, &role.project_id)?;
            let managed = if automatic.is_some() {
                if !store
                    .moves_from_limit_prompt(&project.id)
                    .map_err(store_failure)?
                {
                    return Err(unsupported("not_at_limit"));
                }
                managed_plan::read(&store, &project.id)?
            } else {
                None
            };
            match role.client {
                AccountClient::ClaudeCode | AccountClient::Codex | AccountClient::QwenCode => {}
                AccountClient::Antigravity => return Err(unsupported("single_account")),
                AccountClient::OpenCode2 => return Err(unsupported("client_not_yet")),
            }
            if project.origin == ProjectOrigin::Sandbox {
                return Err(unsupported("no_resume"));
            }
            if let Some(running) = store.running_move(&role.id).map_err(store_failure)? {
                return Err(error(
                    ErrorCode::MoveInProgress,
                    "This role is already moving to another account",
                    true,
                    json!({"move_id": running.move_id}),
                ));
            }
            let resume = role
                .session
                .as_ref()
                .filter(|session| {
                    session.verification == AdapterVerification::Verified && session.id.is_some()
                })
                .cloned()
                .ok_or_else(|| unsupported("no_session_id"))?;
            let session = self.session(&row)?;
            let process = session.running();
            let adapter = store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?;
            let Some(adapter) = adapter else {
                return Err(unsupported("no_session_id"));
            };
            let source_generation = store
                .conversation_generation(
                    &row.id,
                    row.generation,
                    resume.client,
                    resume.id.as_deref(),
                )
                .map_err(store_failure)?;
            let source = store
                .claude_account(&row.id, source_generation)
                .map_err(store_failure)?;
            if managed.is_none()
                && role.client == AccountClient::Codex
                && let Some(source) = &source
                && let Some(row) = store.account(&source.account_id).map_err(store_failure)?
            {
                service.check_codex_move_home(&row)?;
            }
            let running = process
                .as_ref()
                .is_some_and(|process| process.generation == row.generation);
            let restore_limit = match manual {
                Some((receipt, _)) => restore_move_limit(&store, receipt, &row)?,
                None => None,
            };
            if restore_limit.is_none() {
                idle_at_limit(
                    &adapter,
                    running,
                    process.and_then(|process| process.writer.last_write()),
                    now(),
                )
                .map_err(unsupported)?;
            }
            check_lease(&store, &role, &row, &resume, true)?;
            let mode = store
                .generation_sandbox(&row.id, row.generation)
                .map_err(store_failure)?;
            super::roles::sandbox_preflight(service, mode, &store, row.worktree_id.as_deref())?;
            let source = source.ok_or_else(|| unsupported("no_resume"))?;
            // A failed spare can be the window's saved account while the conversation is still
            // at home. Admit the move from the saved account, and read history from home.
            let move_source = if restore_limit.is_some()
                && source_generation != row.generation
                && manual.is_some_and(|(_, args)| args.to_account_id == source.account_id)
            {
                store
                    .claude_account(&row.id, row.generation)
                    .map_err(store_failure)?
                    .map(|account| account.account_id)
                    .ok_or_else(|| unsupported("no_resume"))?
            } else {
                source.account_id.clone()
            };
            let history = if source_generation == row.generation {
                adapter
            } else {
                store
                    .claude_generation(&row.id, source_generation)
                    .map_err(store_failure)?
                    .ok_or_else(|| unsupported("no_session_id"))?
            };
            (
                row,
                role,
                history,
                source,
                move_source,
                project,
                session,
                resume,
                restore_limit.is_some(),
                managed,
            )
        };
        let returning_home = move_source != source.account_id;
        let id = resume.id.clone().ok_or_else(internal)?;
        let check_history = |target: &crate::store::AccountRecord| {
            check_resume_history(service, &adapter, target, &id)
        };
        let managed_transition = managed.is_some();
        let admit = |target: &str, confirm_spend, billing: Option<BillingCheck<'_>>| {
            let request = TargetRequest {
                role_key: &role.id,
                source: &move_source,
                target,
                client: role.client,
                cwd: row.cwd_canonical.as_path(),
                project: Some(&role.project_id),
                confirm_spend,
                billing,
                permission: role.permission(),
                by_hand: manual.is_some_and(|(receipt, _)| {
                    managed_plan::is_person(&receipt.request.principal)
                }),
                by_agent: false,
            };
            if managed_transition {
                service.admit_managed_move_target(&request)
            } else {
                service.admit_move_target(&request)
            }
        };
        // Whether the agent stands at the prompt that this move began from, in the same plan.
        let still_there =
            |plan: &crate::store::account_plan::EffectiveAccountPlan| -> Result<bool> {
                let store = store.lock().expect("store poisoned");
                if managed_plan::read(&store, &project.id)?.as_ref() != Some(plan) {
                    return Ok(false);
                }
                let adapter = store
                    .claude_generation(&row.id, generation)
                    .map_err(store_failure)?;
                let process = session.running();
                let key = adapter
                    .zip(process.filter(|process| process.generation == generation))
                    .and_then(|(adapter, process)| prompt_key(&adapter, &process, now()));
                Ok(key == automatic)
            };
        let mut skipped_targets = Vec::new();
        let mut billing_reasons = MoveBilling::new();
        let mut spares = None;
        let mut silent = false;
        let mut skip = |id: String,
                        error: &Failure,
                        skipped: &mut Vec<AccountMoveSkip>,
                        billing: &mut MoveBilling| {
            let store = store.lock().expect("store poisoned");
            let one = skip_for(service, &store, id, error, billing);
            silent |= matches!(
                crate::accounts::moves::unanswered(&store, &one, Some(error)),
                Ok(true)
            );
            drop(store);
            skipped.push(one);
        };
        let mut settings_at_admission = None;
        let mut plan_pick = None;
        let mut seen = managed_plan::history::Seen::default();
        let target = if let Some((_, args)) = manual {
            if args.to_account_id == move_source {
                return Err(invalid_argument("/args/to_account_id", "same_account"));
            }
            Some(admit(
                &args.to_account_id,
                args.confirm_spend.unwrap_or(false),
                None,
            )?)
        } else {
            let settings = store
                .lock()
                .expect("store poisoned")
                .project_accounts(&project.id)
                .map_err(store_failure)?;
            if !managed
                .as_ref()
                .map_or(settings.auto_move, |plan| plan.plan.auto_move)
            {
                return Err(unsupported("not_at_limit"));
            }
            if role.client == AccountClient::Codex {
                let trace_unverified =
                    |_: &Failure| service.trace("account.auto_move_source_reading_unverified");
                service
                    .read_account_limits(&source.account_id)
                    .inspect_err(trace_unverified)?;
                let at = now();
                let reading = store
                    .lock()
                    .expect("store poisoned")
                    .account(&source.account_id)
                    .map_err(store_failure)?
                    .and_then(|record| record.account.limits);
                codex_limit_reset(reading.as_ref(), at, service.accounts.limits.fresh_ms)
                    .map_err(unsupported)
                    .inspect_err(trace_unverified)?;
            }
            let env = billing_environment(service, role.client)?;
            let billing = BillingCheck {
                env: &env,
                codex_openai_thread: role.client == AccountClient::Codex
                    && codex_openai_thread(service, &adapter),
            };
            let mut target = None;
            if let Some(plan) = managed {
                excluded.insert(source.account_id.clone());
                for account_id in managed_plan::needing_person(service, store, &plan)? {
                    if excluded.insert(account_id.clone()) {
                        skipped_targets.push(AccountMoveSkip {
                            account_id,
                            reason: MoveSkipReason::CodexTrustPending,
                            until: None,
                            unanswered: None,
                            asked: None,
                            client_version: None,
                            unread_since: None,
                        });
                    }
                }
                let (kind, review) = managed_plan::active_route(store, &role)?;
                let (asked, mut request) = {
                    let db = store.lock().expect("store poisoned");
                    (
                        managed_plan::history::Asked::core(&db, &role)?,
                        managed_plan::successor(&db, &role, kind, &source.account_id)?,
                    )
                };
                seen = asked.seen();
                loop {
                    let pick = match managed_plan::choose(
                        service,
                        store,
                        plan.clone(),
                        request.clone(),
                        review.clone(),
                        row.cwd_canonical.as_path(),
                        (excluded.clone(), Some(asked.clone()), &mut billing_reasons),
                    ) {
                        Ok(pick) => pick,
                        Err(error) if error.code == ErrorCode::NoAccount => {
                            spares =
                                managed_plan::ranked_spares(&plan.plan, &source.account_id, &error);
                            managed_plan::move_skips(
                                &error,
                                &excluded,
                                &waited,
                                &mut skipped_targets,
                            );
                            if let Some(spares) = &spares {
                                skipped_targets.retain(|skip| spares.contains(&skip.account_id));
                                for id in left_out.iter().filter(|id| spares.contains(id)) {
                                    if !skipped_targets.iter().any(|skip| &skip.account_id == id) {
                                        skipped_targets.push(unavailable_skip(id.clone()));
                                    }
                                }
                            }
                            managed_plan::name_causes(
                                &store.lock().expect("store poisoned"),
                                &mut skipped_targets,
                            )?;
                            break;
                        }
                        Err(error) => return Err(error),
                    };
                    let account_id = &pick.selected.account_id;
                    let checked = if pick.selected.tuple.client == role.client {
                        admit(account_id, false, Some(billing)).and_then(|account| {
                            check_history(&account)?;
                            Ok(Some(account))
                        })
                    } else if stays {
                        Err(unsupported("no_resume"))
                    } else {
                        Ok(None)
                    };
                    match checked {
                        Ok(Some(account)) => {
                            target = Some(account);
                            plan_pick = Some(Arc::new(pick));
                            break;
                        }
                        Err(error) if error.code == ErrorCode::Internal => return Err(error),
                        // Work that starts anew elsewhere can still be refused after this agent is
                        // stopped, and the agent may go on by itself. So only its session moves.
                        Err(error) if stays => {
                            if !managed_plan::held_since_choice(&error) {
                                skip(
                                    account_id.clone(),
                                    &error,
                                    &mut skipped_targets,
                                    &mut billing_reasons,
                                );
                                excluded.insert(account_id.clone());
                            }
                        }
                        Ok(None) | Err(_) => {
                            if managed_plan::start_fresh_on(&mut request, &pick) {
                                continue;
                            }
                            let account_id = account_id.clone();
                            // The new agent's client has to be there before this one is stopped.
                            let client = pick.selected.tuple.client;
                            let tab = (terminal_id, generation);
                            match fetch_missing(service, store, &mut fetch, client, tab)? {
                                Package::There => {}
                                Package::Fetched => continue,
                                Package::Missing => {
                                    skipped_targets.push(unavailable_skip(account_id.clone()));
                                    excluded.insert(account_id);
                                    continue;
                                }
                            }
                            let result = self.managed_handover(
                                service,
                                store,
                                super::handovers::ManagedHandover {
                                    role_id: &role.id,
                                    generation,
                                    source: super::handovers::ManagedSource::Prompt(
                                        automatic.ok_or_else(internal)?,
                                    ),
                                    pick: Arc::new(pick),
                                    recovery: None,
                                    recovery_receipt: None,
                                    recovery_op_id: None,
                                },
                            );
                            let error = match result {
                                Ok(result) => return Ok(result),
                                Err(error) => error,
                            };
                            fetch.handover_failed(&error);
                            let current =
                                terminal(&store.lock().expect("store poisoned"), &row.id)?;
                            if current.generation != generation || current.closed_at.is_some() {
                                return Err(error);
                            }
                            // A key, a turn or a changed plan came first: the agent goes on as it
                            // is, and no other account is asked for it. Whoever ended it during the
                            // check looks after it.
                            if (current.state == State::Running || !error.admitted)
                                && !still_there(&plan)?
                            {
                                return Err(error);
                            }
                            // One held since the choice is weighed again with its hold.
                            if !managed_plan::held_since_choice(&error) {
                                skip(
                                    account_id.clone(),
                                    &error,
                                    &mut skipped_targets,
                                    &mut billing_reasons,
                                );
                                excluded.insert(account_id);
                            }
                            if current.state == State::Exited {
                                self.move_at_boundary(
                                    service,
                                    store,
                                    &row.id,
                                    generation,
                                    ManagedBoundary::Gate(Apart {
                                        excluded,
                                        waited,
                                        fetch,
                                        unanswered,
                                        chose_again,
                                        end_told,
                                        updated,
                                    }),
                                )?;
                                return Ok(JsonObject::new());
                            }
                        }
                    }
                }
            } else {
                spares = Some(
                    settings
                        .allowed
                        .iter()
                        .filter(|entry| {
                            entry.client == Some(role.client)
                                && entry.account_id != source.account_id
                        })
                        .map(|entry| entry.account_id.clone())
                        .collect(),
                );
                for entry in &settings.allowed {
                    if entry.client != Some(role.client) || entry.account_id == source.account_id {
                        continue;
                    }
                    match admit(&entry.account_id, false, Some(billing)).and_then(|account| {
                        check_history(&account)?;
                        Ok(account)
                    }) {
                        Ok(account) => {
                            target = Some(account);
                            break;
                        }
                        Err(error) if error.code == ErrorCode::Internal => return Err(error),
                        Err(error) => {
                            skip(
                                entry.account_id.clone(),
                                &error,
                                &mut skipped_targets,
                                &mut billing_reasons,
                            );
                        }
                    }
                }
            }
            settings_at_admission = Some(settings);
            target
        };
        if role.client == AccountClient::Codex && manual.is_some() && !restored {
            service.read_account_limits(&source.account_id)?;
        }
        let billing_shown =
            manual.is_some_and(|(_, args)| args.expect_billing_route_verified == Some(true));
        if manual.is_some()
            && let Some(target) = &target
        {
            check_history(target)?;
            // Last: the reads above take seconds, and nothing is recorded or stopped yet.
            let cwd = row.cwd_canonical.as_path();
            if billing_shown && !billing_by_hand(service, &adapter, target, cwd)? {
                return Err(billing_changed(&target.account.id));
            }
        }
        if target.is_some()
            && role.client == AccountClient::ClaudeCode
            && adapter
                .binding
                .notes
                .contains(&AdapterNote::ManagedDialogue)
        {
            crate::claude::managed_package::prepare(service)?;
        }
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| internal())?;
        #[cfg(test)]
        if target.is_none() {
            self.pass_gate(&format!("{}/left-out", row.id));
        }
        let operations = self.project_role_operations(&project.id);
        let _order = operations.lock().expect("role operations poisoned");
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let shared_store = store;
        let limit_until: Option<i64>;
        let client = role.client;
        let record = {
            let mut store = store.lock().expect("store poisoned");
            // The window is closing: the move would stop the agent and get no start.
            if service.window_close_pending() {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            // The tab can change while the target is read: look again, now
            // that no other role operation or step can run.
            let current = terminal(&store, &row.id)?;
            super::handovers::refuse(&store, &role.id)?;
            ensure_open(&current)?;
            expect_generation(current.generation, Some(generation))?;
            if let Some(running) = store.running_move(&role.id).map_err(store_failure)? {
                return Err(error(
                    ErrorCode::MoveInProgress,
                    "This role is already moving to another account",
                    true,
                    json!({"move_id": running.move_id}),
                ));
            }
            let process = session.running();
            let adapter = store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?
                .ok_or_else(internal)?;
            if client == AccountClient::Codex && adapter.binding.session.id.as_deref() != Some(&id)
            {
                return Err(unsupported("no_session_id"));
            }
            let running = process
                .as_ref()
                .is_some_and(|process| process.generation == row.generation);
            let at = now();
            if let Some(pick) = &plan_pick
                && let Err(cause) = pick.recheck(service, &store, None)
            {
                if !managed_plan::held_since_choice(&cause) {
                    return Err(cause);
                }
                // This prompt is tried once: choose again here.
                drop(store);
                drop(_fence);
                drop(_order);
                return self.move_from_prompt(
                    service,
                    shared_store,
                    terminal_id,
                    generation,
                    manual,
                    automatic.map(|key| {
                        let apart = Apart {
                            excluded,
                            waited,
                            fetch,
                            unanswered,
                            chose_again,
                            end_told,
                            updated,
                        };
                        (key, apart)
                    }),
                );
            }
            if let Some(expected) = automatic
                && (self.stopping.load(std::sync::atomic::Ordering::Acquire)
                    || !running
                    || store
                        .return_stop(&row.id, row.generation)
                        .map_err(store_failure)?
                        .is_some()
                    || process
                        .as_ref()
                        .and_then(|process| prompt_key(&adapter, process, at))
                        != Some(expected)
                    || adapter.binding.session.id.as_deref() != Some(&id)
                    || !store
                        .moves_from_limit_prompt(&project.id)
                        .map_err(store_failure)?
                    || settings_at_admission.as_ref()
                        != Some(&store.project_accounts(&project.id).map_err(store_failure)?)
                    || managed_transition != managed_plan::read(&store, &project.id)?.is_some())
            {
                return Err(unsupported("not_at_limit"));
            }
            let restore_limit = match manual {
                Some((receipt, _)) => restore_move_limit(&store, receipt, &current)?,
                None => None,
            };
            if restored != restore_limit.is_some() {
                return Err(unsupported("not_at_limit"));
            }
            if returning_home {
                let source_generation = store
                    .conversation_generation(&row.id, generation, client, Some(&id))
                    .map_err(store_failure)?;
                if source_generation == generation
                    || !store
                        .claude_account(&row.id, source_generation)
                        .map_err(store_failure)?
                        .is_some_and(|binding| binding.account_id == source.account_id)
                    || !store
                        .claude_account(&row.id, generation)
                        .map_err(store_failure)?
                        .is_some_and(|binding| binding.account_id == move_source)
                {
                    return Err(unsupported("no_resume"));
                }
            }
            let resets = if restored {
                None
            } else {
                idle_at_limit(
                    &adapter,
                    running,
                    process
                        .as_ref()
                        .and_then(|process| process.writer.last_write()),
                    at,
                )
                .map_err(unsupported)?
            };
            let reading = store
                .account(&move_source)
                .map_err(store_failure)?
                .and_then(|account| account.account.limits);
            let evidence = if let Some(reset) = restore_limit {
                limit_until = reset.as_deref().and_then(parse_limit_timestamp);
                let signal = match client {
                    AccountClient::Codex => MoveSignal::CodexUsageLimitLine,
                    AccountClient::QwenCode => MoveSignal::QwenQuotaExhausted,
                    _ => MoveSignal::ClaudeUsageLimitLine,
                };
                AccountMoveEvidence {
                    signal,
                    detail: "The window restore stopped at this account's limit".into(),
                    reading,
                    gate_stop: None,
                }
            } else if client == AccountClient::Codex {
                limit_until =
                    codex_limit_reset(reading.as_ref(), at, service.accounts.limits.fresh_ms)
                        .map_err(unsupported)?;
                AccountMoveEvidence {
                    signal: MoveSignal::CodexUsageLimitExceeded,
                    detail:
                        "Codex ended the turn at a usage limit; the account reading corroborates it"
                            .into(),
                    reading,
                    gate_stop: None,
                }
            } else {
                let (evidence, until) = limit_prompt_evidence(resets, reading);
                limit_until = until;
                evidence
            };
            let Some(target) = target else {
                let keys = managed_plan::kept_off::named_keys(
                    service,
                    &store,
                    &source.account_id,
                    &BTreeSet::new(),
                    &skipped_targets,
                )?;
                billing_reasons.extend(
                    keys.iter()
                        .map(|(id, client)| (id.clone(), MoveSkipBilling::Key(*client))),
                );
                let tab = (row.id.as_str(), generation);
                managed_plan::kept_off::tell(service, &store, &role, tab, &keys, &skipped_targets)?;
                let gate_stop = prompt_gate_stop(&adapter, evidence.reading.as_ref(), limit_until);
                // The agent runs, so at the end of the hour its tab only stops naming a time.
                managed_plan::unread::count(&store, &row.id, end_told, &mut skipped_targets)?;
                let block = AccountMoveBlocked {
                    block_id: Uuid::now_v7().to_string(),
                    terminal_id: row.id.clone(),
                    role_id: Some(role.id.clone()),
                    client,
                    from_account_id: source.account_id,
                    evidence,
                    skipped: skipped_targets,
                    created_at: crate::supervisor::timestamp(at),
                };
                let letter = MoveLetter {
                    coverage: Some(move_coverage(spares.as_deref(), &block.skipped)),
                    billing: billing_reasons,
                };
                for skip in &block.skipped {
                    silent |= crate::accounts::moves::unanswered(&store, skip, None)?;
                }
                // An answer that came after the choice has ended the failure for which the account
                // would be asked again, so this try goes by it, also beside a client that is still
                // silent. After another one like that the account is asked again at the usual times.
                let answered = answered_since(service, &store, &block.skipped, &seen)?;
                if answered && !chose_again {
                    drop(store);
                    drop(_fence);
                    drop(_order);
                    let apart = Apart {
                        excluded: left_out,
                        waited,
                        fetch,
                        unanswered,
                        chose_again: true,
                        end_told,
                        updated,
                    };
                    let again = automatic.map(|key| (key, apart));
                    return self.move_from_prompt(
                        service,
                        shared_store,
                        terminal_id,
                        generation,
                        manual,
                        again,
                    );
                }
                unanswered.store(silent || answered, std::sync::atomic::Ordering::Release);
                // Its limit is told once, also when letters begin more turns that stop at it.
                let told = if stays {
                    store.active_move_block(&row.id).map_err(store_failure)?
                } else {
                    None
                };
                if let Some(told) = told {
                    let told = AccountMoveBlocked {
                        skipped: block.skipped.clone(),
                        ..told
                    };
                    store
                        .update_move_block_with_letter(&told, &letter)
                        .map_err(store_failure)?;
                } else if !managed_plan::still_blocked(
                    service,
                    &mut store,
                    &current,
                    &waited,
                    &block.skipped,
                    &letter.billing,
                )? {
                    store
                        .record_move_block_with_letter(&block, &role.id, at, &letter)
                        .map_err(store_failure)?;
                    crate::tasks::ended::no_account(
                        service,
                        &mut store,
                        &role.id,
                        (&row.id, generation),
                        MoveDecision::Waiting(&block, &letter),
                        false,
                        at,
                    )?;
                    service.hub.publish(
                        SubscriptionData::AccountMoveBlocked {
                            block: block.clone(),
                        },
                        row.project_id,
                    );
                }
                self.publish_updated(service, &store, current)?;
                if managed_transition && !stays {
                    let mode = store
                        .generation_sandbox(&row.id, row.generation)
                        .map_err(store_failure)?;
                    super::roles::sandbox_preflight(
                        service,
                        mode,
                        &store,
                        row.worktree_id.as_deref(),
                    )?;
                    let held =
                        process
                            .as_ref()
                            .zip(automatic)
                            .is_some_and(|(running, expected)| {
                                running.writer.stop_if_unchanged(expected.input)
                            });
                    if held {
                        let mut adapter = adapter;
                        adapter.binding.gate_stop = Some(gate_stop);
                        store
                            .save_claude(&row.id, &adapter)
                            .map_err(store_failure)?;
                    }
                    drop(store);
                    if held {
                        self.stop_role_generation(
                            service,
                            shared_store,
                            &session,
                            generation,
                            None,
                        )?;
                        // The stop answered the block above.
                        let waits = managed_plan::wait_for_account(
                            service,
                            &mut shared_store.lock().expect("store poisoned"),
                            &role,
                            generation,
                            &block.from_account_id,
                            managed_plan::Looked::AtStop(Some(block.evidence)),
                            (block.skipped, &letter.billing),
                        );
                        let after = self.told_down(service, shared_store, &row.id, true);
                        if let Some(agent) =
                            process.as_ref().and_then(|running| running.agent.as_ref())
                        {
                            agent.gate_stopped(service, &Stopped::NoSuccessor, &after);
                        }
                        waits?;
                    }
                }
                return Ok(JsonObject::new());
            };
            let record = MoveRecord {
                move_id: Uuid::now_v7().to_string(),
                op_id: manual.map(|(receipt, _)| receipt.request.op_id),
                terminal_id: row.id.clone(),
                role_key: role.id.clone(),
                has_role: true,
                generation: row.generation,
                client,
                from_account_id: move_source.clone(),
                to_account_id: target.account.id.clone(),
                trigger: if manual.is_some() {
                    MoveTrigger::Manual
                } else {
                    MoveTrigger::LimitPrompt
                },
                evidence: Some(evidence),
                vendor_session_id: id,
                state: MoveState::WaitingTurnEnd,
                outcome: None,
                lost: Vec::new(),
                carried: None,
                failure: None,
                created_at: at,
                updated_at: at,
                finished_at: None,
            };
            if let Some((receipt, _)) = manual {
                let receipt = scoped_receipt(receipt, &row, None);
                let progress = progress("waiting_turn_end");
                if let Some(result) =
                    receipt.admit(&mut store, &progress, &[Change::PutMove(&record)])?
                {
                    return Ok(result);
                }
                let result = object(MoveResult {
                    r#move: record.view(),
                });
                settle(
                    &mut store,
                    &receipt,
                    &progress,
                    &Completion::Succeeded(result),
                    &[],
                )?;
                publish_receipt(service, &store, &receipt)?;
            } else {
                let decision = (plan_pick.as_ref())
                    .and_then(|pick| pick.admitted(Some(&record.move_id), generation + 1));
                let mut changes = vec![Change::PutMove(&record)];
                changes.extend(managed_plan::history::changes(decision.as_ref()));
                store.apply(&changes).map_err(store_failure)?;
            }
            publish_move(service, &record, &row.project_id);
            record
        };
        session.begin_move(&record.move_id);
        let result = object(MoveResult {
            r#move: record.view(),
        });
        let run = Run {
            service: service.clone(),
            store: store.clone(),
            session: session.clone(),
            record,
            copy_approved_by_press: !returning_home
                && manual.is_some_and(|(receipt, _)| {
                    managed_plan::is_person(&receipt.request.principal)
                }),
            returning_home,
            project: role.project_id.clone(),
            binding: resume,
            limit_until,
            spawned: None,
            stopped_source: restored,
            _replacing: None,
            relaunch: None,
            automatic,
            plan_pick,
            billing_shown,
            codex_rights: CodexRights::default(),
        };
        // The generation's watcher is a task of the core's runtime, so the
        // move's thread enters it to start one.
        let handle = std::thread::Builder::new()
            .name("account-move".into())
            .spawn(move || {
                let _entered = runtime.enter();
                run.drive()
            })
            .map_err(|_| internal())?;
        let mut threads = self.move_threads.lock().expect("move threads poisoned");
        threads.retain(|thread| !thread.is_finished());
        threads.push(handle);
        Ok(result)
    }
}

pub(super) enum ManagedBoundary {
    Gate(Apart),
    Failback {
        checked_return: super::gates::Failback,
        input: Option<i64>,
    },
}

pub(super) fn managed_idle(
    manager: &Manager,
    session: &Session,
    process: &Running,
    adapter: &Generation,
    input: Option<i64>,
) -> bool {
    let idle = match adapter.binding.client {
        AccountClient::Codex => process.turn_ended(input, &adapter.binding.session),
        AccountClient::ClaudeCode => matches!(
            manager.role_rest(&session.id, adapter),
            crate::pty::rest::Rest::Ready { last_write, .. } if last_write == input
        ),
        _ => false,
    };
    idle && !process.managed_busy()
}

impl Manager {
    pub(super) fn join_moves(&self) {
        let threads =
            std::mem::take(&mut *self.move_threads.lock().expect("move threads poisoned"));
        for thread in threads {
            let _ = thread.join();
        }
    }
}

fn restore_move_limit(
    store: &Store,
    receipt: &Receipt,
    row: &TerminalRecord,
) -> Result<Option<Option<String>>> {
    use crate::wire::common::PrincipalKind;
    if !matches!(
        receipt.request.principal.kind,
        PrincipalKind::Owner | PrincipalKind::Phone
    ) || !matches!(row.state, State::Exited | State::Lost)
    {
        return Ok(None);
    }
    let ended = store
        .generation(&row.id, row.generation)
        .map_err(store_failure)?
        .is_some_and(|record| record.ended_at.is_some() && record.survivors == Survivors::None);
    if !ended {
        return Ok(None);
    }
    store
        .restore_limit(&row.id, row.generation)
        .map_err(store_failure)
}

fn invalid_argument(pointer: &str, reason: &str) -> Failure {
    error(
        ErrorCode::InvalidArgument,
        "Invalid argument",
        false,
        json!({"pointer": pointer, "reason": reason}),
    )
}

fn publish_move(service: &Service, record: &MoveRecord, project: &Option<String>) {
    service.hub.publish(
        SubscriptionData::AccountMoveUpdated {
            r#move: record.view(),
        },
        project.clone(),
    );
}

/// The steps of one move, on the move's own thread.
struct Run {
    service: Arc<Service>,
    store: SharedStore,
    session: Arc<Session>,
    record: MoveRecord,
    copy_approved_by_press: bool,
    returning_home: bool,
    project: String,
    /// The role's verified session when the move began.
    binding: AdapterSession,
    /// The reset time of the limit the adapter reported at admission, in
    /// milliseconds: the end of the departure (accounts.md 5.3).
    limit_until: Option<i64>,
    /// The latest generation the move itself started. The move ends this one
    /// and no other (accounts.md 5.4).
    spawned: Option<u64>,
    stopped_source: bool,
    _replacing: Option<crate::pty::Replacing>,
    relaunch: Option<relaunch::Launch>,
    automatic: Option<PromptKey>,
    plan_pick: Option<Arc<managed_plan::Pick>>,
    /// The person was shown that the subscription pays, so the target starts only while it does.
    billing_shown: bool,
    codex_rights: CodexRights,
}

/// What Codex said before the source was stopped, on the account of each launch that may follow.
#[derive(Default)]
struct CodexRights {
    target: Option<ResumeRights>,
    /// For the rollback.
    source: Option<ResumeRights>,
}

/// What `verifying` checks the resumed generation against (accounts.md 5.4): the carried file of
/// a Claude Code move.
struct Expected {
    path: PathBuf,
    bytes: u64,
    sha256: String,
}

/// What a move's `preparing` leaves for `verifying`: a carried file (Claude Code), or the shared
/// runtime directory a Qwen Code session is resumed in, with nothing carried (accounts.md 5.5).
enum Verify {
    File(Expected),
    Shared { runtime: PathBuf, id: String },
    CodexShared,
}

impl Run {
    fn manager(&self) -> &Manager {
        &self.service.pty
    }

    fn losses(&self) -> Vec<MoveLoss> {
        let launch = self.relaunch.as_ref();
        launch.map_or_else(|| self.record.lost.clone(), |launch| launch.lost.clone())
    }

    fn drive(self) {
        if self.automatic.is_none() {
            self.drive_on_request(None);
            return;
        }
        let service = self.service.clone();
        let store = self.store.clone();
        let terminal = self.record.terminal_id.clone();
        self.drive_and_retry();
        service.pty.stays_down(&service, &store, &terminal);
    }

    /// A move that somebody asked for. Once it has failed and the agent is down, the stop from before
    /// it stands on the work again (`failed_press`): nobody asks for it later, unlike after a try of
    /// the core (`stays_down`).
    fn drive_on_request(self, hold: Option<relaunch::InputHold>) {
        let service = self.service.clone();
        let store = self.store.clone();
        let terminal = self.record.terminal_id.clone();
        let move_id = self.record.move_id.clone();
        let stood = crate::tasks::ended::stood(&store.lock().expect("store poisoned"), &terminal);
        if self.drive_with_hold(hold) || service.pty.check_stopping().is_err() {
            return;
        }
        let mut store = store.lock().expect("store poisoned");
        crate::tasks::ended::failed_press(&service, &mut store, &terminal, &move_id, stood);
    }

    fn drive_and_retry(self) {
        let retry = self
            .plan_pick
            .as_ref()
            .zip(self.automatic)
            .map(|(pick, prompt)| {
                (
                    self.service.clone(),
                    self.store.clone(),
                    self.record.terminal_id.clone(),
                    self.record.generation,
                    prompt,
                    pick.exclude_selected(),
                )
            });
        if self.drive_with_hold(None) {
            return;
        }
        let Some((service, store, terminal_id, generation, prompt, excluded)) = retry else {
            return;
        };
        let current = {
            let guard = store.lock().expect("store poisoned");
            if guard
                .latest_account_move(&terminal_id)
                .ok()
                .flatten()
                .is_some_and(|moved| waits_for_copy_approval(&moved, generation))
            {
                return;
            }
            terminal(&guard, &terminal_id)
        };
        let Some(row) = current
            .ok()
            .filter(|row| row.generation == generation && row.closed_at.is_none())
        else {
            return;
        };
        let result = if row.state == State::Running {
            service
                .pty
                .move_from_prompt(
                    &service,
                    &store,
                    &terminal_id,
                    generation,
                    None,
                    Some((
                        prompt,
                        Apart {
                            excluded,
                            ..Apart::default()
                        },
                    )),
                )
                .map(|_| ())
        } else {
            service
                .pty
                .move_at_boundary(
                    &service,
                    &store,
                    &terminal_id,
                    generation,
                    ManagedBoundary::Gate(Apart {
                        excluded,
                        ..Apart::default()
                    }),
                )
                .map(|_| ())
        };
        if result.is_err() {
            service.trace("account.managed_successor_unavailable");
        }
    }

    fn drive_with_hold(mut self, hold: Option<relaunch::InputHold>) -> bool {
        let result = self.forward(hold.is_some());
        let result = match result {
            Err(Exit::Rollback(failure)) => self.roll_back(failure),
            other => other,
        };
        let moved = result.is_ok() && self.record.state == MoveState::Done;
        match result {
            Ok(()) | Err(Exit::Shutdown) => {}
            Err(Exit::Interrupted) => self.interrupted(),
            Err(Exit::Failed(failure) | Exit::Rollback(failure)) => self.fail(failure, None),
        }
        drop(hold);
        self.session.end_move();
        moved
    }

    fn forward(&mut self, held: bool) -> Step {
        if !self.stopped_source {
            let _hold = if self.relaunch.is_none() && !held {
                Some(self.wait_turn_end()?)
            } else {
                None
            };
            self.stop()?;
            #[cfg(test)]
            self.manager().pass_gate(&self.record.terminal_id);
        } else if self.requires_copy_approval() {
            let same_organization = self.same_copy_organization()?;
            let store = self.store.lock().expect("store poisoned");
            self.check_copy_approval(&store, same_organization.as_ref())?;
        }
        let carried = self.prepare().map_err(rollback)?;
        let generation = self.start().map_err(rollback)?;
        self.verify(generation, &carried).map_err(rollback)?;
        self.done()
    }

    fn requires_copy_approval(&self) -> bool {
        self.record.client == AccountClient::ClaudeCode
            && !self.returning_home
            && !self.copy_approved_by_press
    }

    fn same_copy_organization(&self) -> Step<Option<crate::store::AccountRecord>> {
        let (state, target, cwd) = {
            let store = self.store.lock().expect("store poisoned");
            if store
                .allows_claude_copy(&self.project, &self.record.to_account_id)
                .map_err(store_failure)
                .map_err(Exit::Failed)?
            {
                return Ok(None);
            }
            let state = self.conversation_adapter(&store)?;
            let target = store
                .account(&self.record.to_account_id)
                .map_err(store_failure)
                .map_err(Exit::Failed)?;
            let row = terminal(&store, &self.record.terminal_id).map_err(Exit::Failed)?;
            (state, target, row.cwd_canonical)
        };
        let Some((state, target)) = state.zip(target) else {
            return Ok(None);
        };
        let Some(original) = state.ownership_organization() else {
            return Ok(None);
        };
        Ok(self
            .service
            .claude_resume_owner(&target, cwd.as_path())
            .is_some_and(|owner| owner.organization == original)
            .then_some(target))
    }

    fn check_copy_approval(
        &self,
        store: &Store,
        same_organization: Option<&crate::store::AccountRecord>,
    ) -> Step {
        let id = &self.record.to_account_id;
        if store
            .allows_claude_copy(&self.project, id)
            .map_err(store_failure)
            .map_err(Exit::Failed)?
        {
            return Ok(());
        }
        if let Some(before) = same_organization
            && store
                .account(id)
                .map_err(store_failure)
                .map_err(Exit::Failed)?
                .is_some_and(|current| same_copy_account(&self.service, &current, before))
        {
            return Ok(());
        }
        Err(Exit::Failed(copy_approval_refusal(id)))
    }

    fn begin_step(&self) -> Step {
        self.manager()
            .check_stopping()
            .map_err(|_| Exit::Shutdown)?;
        if self
            .session
            .move_cancelled
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Exit::Interrupted);
        }
        Ok(())
    }

    fn enter(&mut self, state: MoveState) -> Step {
        self.record.state = state;
        self.save(&[])
    }

    /// Store the move and tell the subscribers.
    fn save(&mut self, extra: &[Change<'_>]) -> Step {
        self.record.updated_at = now();
        {
            let mut store = self.store.lock().expect("store poisoned");
            let mut changes = vec![Change::PutMove(&self.record)];
            changes.extend_from_slice(extra);
            if let Some(relaunch) = &self.relaunch {
                relaunch.update(&mut store, &self.record, &changes)?;
                let _ = publish_receipt(&self.service, &store, &relaunch.receipt);
            } else {
                store
                    .apply(&changes)
                    .map_err(|cause| Exit::Failed(store_failure(cause)))?;
            }
        }
        self.publish();
        Ok(())
    }

    fn publish(&self) {
        let project = self
            .store
            .lock()
            .expect("store poisoned")
            .terminal(&self.record.terminal_id)
            .ok()
            .flatten()
            .and_then(|row| row.project_id);
        publish_move(&self.service, &self.record, &project);
    }

    fn adapter(&self, generation: u64) -> Step<Generation> {
        self.store
            .lock()
            .expect("store poisoned")
            .claude_generation(&self.record.terminal_id, generation)
            .map_err(|_| Exit::Failed(internal()))?
            .ok_or(Exit::Failed(internal()))
    }

    fn conversation_adapter(&self, store: &Store) -> Step<Option<Generation>> {
        let terminal = &self.record.terminal_id;
        let generation = store
            .conversation_generation(
                terminal,
                self.record.generation,
                self.binding.client,
                self.binding.id.as_deref(),
            )
            .map_err(store_failure)
            .map_err(Exit::Failed)?;
        store
            .claude_generation(terminal, generation)
            .map_err(store_failure)
            .map_err(Exit::Failed)
    }

    /// `waiting_turn_end`: a session at the limit prompt has ended its turn.
    /// The step ends by holding the tab's input.
    fn wait_turn_end(&mut self) -> Step<relaunch::InputHold> {
        let deadline = Instant::now() + self.service.accounts.moves.turn_wait;
        loop {
            self.begin_step()?;
            {
                let operations = self.manager().project_role_operations(&self.project);
                let _order = operations.lock().expect("role operations poisoned");
                let _fence = self
                    .session
                    .lifecycle
                    .lock()
                    .expect("PTY lifecycle poisoned");
                let process = self.session.running();
                let Some(process) =
                    process.filter(|process| process.generation == self.record.generation)
                else {
                    return Err(Exit::Failed(unsupported("not_at_limit")));
                };
                let adapter = self.adapter(self.record.generation)?;
                if self.record.client == AccountClient::Codex {
                    if adapter.binding.session.id.as_deref()
                        != Some(self.record.vendor_session_id.as_str())
                    {
                        return Err(Exit::Failed(unsupported("no_session_id")));
                    }
                    codex_limit_reset(
                        self.record
                            .evidence
                            .as_ref()
                            .and_then(|evidence| evidence.reading.as_ref()),
                        now(),
                        self.service.accounts.limits.fresh_ms,
                    )
                    .map_err(|reason| Exit::Failed(unsupported(reason)))?;
                }
                let last_write = process.writer.last_write();
                if let Some(expected) = self.automatic
                    && (prompt_key(&adapter, &process, now()) != Some(expected)
                        || adapter.binding.session.id.as_deref()
                            != Some(&self.record.vendor_session_id))
                {
                    return Err(Exit::Failed(unsupported("not_at_limit")));
                }
                self.check_automatic_setting()?;
                // Keep the return acceptance and an automatic move's writer fence ordered.
                let mut automatic_store = self
                    .automatic
                    .map(|_| self.store.lock().expect("store poisoned"));
                if let Some(store) = &automatic_store
                    && store
                        .return_stop(&self.record.terminal_id, process.generation)
                        .map_err(|cause| Exit::Failed(store_failure(cause)))?
                        .is_some()
                {
                    return Err(Exit::Failed(unsupported("not_idle")));
                }
                // An automatic move saves `cut` below, so it goes on with the record as it is under
                // this hold: a writer that does not wait for the tab may have saved since the read.
                let adapter = match &automatic_store {
                    Some(store) => {
                        let fresh = store
                            .claude_generation(&self.record.terminal_id, self.record.generation)
                            .map_err(|_| Exit::Failed(internal()))?
                            .ok_or(Exit::Failed(internal()))?;
                        if prompt_key(&fresh, &process, now()) != self.automatic
                            || fresh.binding.session.id.as_deref()
                                != Some(&self.record.vendor_session_id)
                        {
                            return Err(Exit::Failed(unsupported("not_idle")));
                        }
                        fresh
                    }
                    None => adapter,
                };
                if idle_at_limit(&adapter, true, last_write, now()).is_ok()
                    && process.writer.check_handover_idle(last_write, true)
                {
                    if may_wait(&adapter, last_write)
                        && !crate::pty::managed::writes_in_dialogue(&adapter)
                    {
                        self.record.lost.push(MoveLoss::PendingContinuation);
                    }
                    // The person asked for this move, so it names the line that goes with it.
                    // Codex reports no prompt that would tell a sent line from this one.
                    if self.record.client != AccountClient::Codex && process.writer.line_stands() {
                        self.record.lost.push(MoveLoss::PromptInput);
                    }
                    if let Some((prompt, store)) = self.automatic.zip(automatic_store.as_mut()) {
                        let id = &self.record.terminal_id;
                        let work = || process.work_since(&self.service, &adapter, id);
                        let cut = Cut {
                            turn: prompt.may_wait,
                            command: prompt.may_wait && work().is_some(),
                        };
                        if adapter.cut != cut {
                            let mut adapter = adapter;
                            adapter.cut = cut;
                            store
                                .save_claude(id, &adapter)
                                .map_err(|cause| Exit::Failed(store_failure(cause)))?;
                        }
                    }
                    return Ok(relaunch::InputHold::new(process));
                }
                if self.automatic.is_some() {
                    return Err(Exit::Failed(unsupported("not_idle")));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Exit::Failed(timeout(
                    "turn_end",
                    self.service.accounts.moves.turn_wait,
                )));
            }
            std::thread::sleep(remaining.min(MONITOR_INTERVAL));
        }
    }

    /// `stopping`: the orderly exit, without `terminal.close`.
    fn stop(&mut self) -> Step {
        self.begin_step()?;
        if self.record.state != MoveState::Stopping {
            self.enter(MoveState::Stopping)?;
        }
        // The start would refuse this too, but then the agent has already ended.
        crate::agents::own_program::forwarder(&self.service).map_err(Exit::Failed)?;
        self.codex_rights = self.read_codex_rights().map_err(Exit::Failed)?;
        // Input or a report can have made this move wait for minutes since the target was asked.
        // From the stop on, a client is asked only for its version (accounts.md 5.4).
        if self.record.trigger == MoveTrigger::Manual {
            self.recheck_target(false)?;
        }
        let same_organization = if self.requires_copy_approval() {
            #[cfg(test)]
            self.manager()
                .pass_gate(&format!("{}/move_copy_approval", self.record.terminal_id));
            self.same_copy_organization()?
        } else {
            None
        };
        let operations = self.manager().project_role_operations(&self.project);
        let _order = operations.lock().expect("role operations poisoned");
        let _fence = self
            .session
            .lifecycle
            .lock()
            .expect("PTY lifecycle poisoned");
        self.begin_step()?;
        let started = Instant::now();
        {
            let db = self.store.lock().expect("store poisoned");
            if self.requires_copy_approval() {
                self.check_copy_approval(&db, same_organization.as_ref())?;
            }
            if !self.by_person() {
                managed_plan::refuse_paused(&self.service, &db, &self.project)
                    .map_err(Exit::Failed)?;
            }
            let mut role = live_role(&db, &self.record.role_key).map_err(Exit::Failed)?;
            let row = role_terminal(&db, &role).map_err(Exit::Failed)?;
            let mode = if let Some(relaunch) = &self.relaunch {
                relaunch.preferences(&mut role, false);
                if self.plan_pick.is_none() && !self.by_person() {
                    managed_plan::Launching::read(
                        &db,
                        &role,
                        &row.id,
                        Some(&self.record.to_account_id),
                        AdapterSessionMode::Resume,
                    )
                    .and_then(|launching| launching.check(&self.service, &db))
                    .map_err(Exit::Failed)?;
                }
                let approval = relaunch
                    .approval
                    .as_ref()
                    .ok_or_else(|| Exit::Failed(internal()))?;
                approval
                    .recheck(&self.service, &db, &role, &row)
                    .map_err(Exit::Failed)?;
                approval.sandbox(&db, &role).map_err(Exit::Failed)?.mode
            } else {
                db.generation_sandbox(&row.id, self.record.generation)
                    .map_err(store_failure)
                    .map_err(Exit::Failed)?
            };
            super::roles::sandbox_preflight(&self.service, mode, &db, row.worktree_id.as_deref())
                .map_err(Exit::Failed)?;
            super::roles::sandbox_account_preflight(
                &self.service,
                mode,
                &db,
                self.record.client,
                Some(&self.record.to_account_id),
            )
            .map_err(Exit::Failed)?;
            check_lease(&db, &role, &row, &self.binding, true).map_err(Exit::Failed)?;
        }
        if let Some(pick) = &self.plan_pick
            && self.automatic.is_some()
        {
            let mut db = self.store.lock().expect("store poisoned");
            let mut adapter = db
                .claude_generation(&self.record.terminal_id, self.record.generation)
                .map_err(store_failure)
                .map_err(Exit::Failed)?
                .ok_or(Exit::Failed(internal()))?;
            adapter.binding.gate_stop = Some(prompt_gate_stop(
                &adapter,
                self.record
                    .evidence
                    .as_ref()
                    .and_then(|evidence| evidence.reading.as_ref()),
                self.limit_until,
            ));
            adapter.failback_plan = Some(pick.plan().revision());
            db.save_claude(&self.record.terminal_id, &adapter)
                .map_err(store_failure)
                .map_err(Exit::Failed)?;
        }
        self._replacing = self.session.replace_running(&self.store);
        self.manager()
            .stop_role_generation(
                &self.service,
                &self.store,
                &self.session,
                self.record.generation,
                self.relaunch.as_ref().and_then(|launch| launch.grace_ms),
            )
            .map_err(|_| Exit::Failed(timeout("stop", started.elapsed())))?;
        self.ended(
            self.record.generation,
            started,
            MoveStop::Source(self.record.client),
        )
        .map_err(Exit::Failed)
    }

    /// What a Codex session goes on with on the target, and on the source if the move fails.
    fn read_codex_rights(&self) -> Result<CodexRights> {
        let (role, project, location) = {
            let store = self.store.lock().expect("store poisoned");
            let role = live_role(&store, &self.record.role_key)?;
            let row = role_terminal(&store, &role)?;
            let project = role_project_record(&store, &self.project)?;
            let location = role_location(&self.service, &store, &self.project, &role_cwd(&row))?;
            (role, project, location)
        };
        let read = |account: &str| {
            codex_rights::read_on_account(&self.service, &role, account, &location, &project)
        };
        let target = read(&self.record.to_account_id)?;
        // The plan does not start the source again.
        if self.unattended_pick() {
            return Ok(CodexRights {
                target,
                source: None,
            });
        }
        let source = match read(&self.record.from_account_id) {
            Err(failure) if codex_rights::unanswered(&failure) => return Err(failure),
            // The source could not go on with the session anyway: its settings mark the folder
            // untrusted, for example. That must not keep the agent from the target.
            answer => answer.unwrap_or_default(),
        };
        Ok(CodexRights { target, source })
    }

    fn ended(
        &self,
        generation: u64,
        started: Instant,
        stop: MoveStop,
    ) -> std::result::Result<(), Failure> {
        let store = self.store.lock().expect("store poisoned");
        if !move_stop_proved(&store, &self.record.terminal_id, generation, stop)
            .map_err(store_failure)?
        {
            return Err(timeout("stop", started.elapsed()));
        }
        Ok(())
    }

    /// `preparing`: check shared history or carry it into the target home.
    fn prepare(&mut self) -> Step<Verify> {
        self.begin_step()?;
        if self.record.state != MoveState::Preparing {
            self.enter(MoveState::Preparing)?;
        }
        if self.record.client == AccountClient::Codex {
            codex_shared_session(&self.service, &self.record.vendor_session_id)
                .map_err(Exit::Failed)?;
            return Ok(Verify::CodexShared);
        }
        if self.record.client == AccountClient::QwenCode {
            let id = self.record.vendor_session_id.clone();
            let runtime = shared_session(&self.service, &id).map_err(Exit::Failed)?;
            return Ok(Verify::Shared { runtime, id });
        }
        let adapter = self
            .conversation_adapter(&self.store.lock().expect("store poisoned"))?
            .ok_or(Exit::Failed(internal()))?;
        let target = self
            .store
            .lock()
            .expect("store poisoned")
            .account(&self.record.to_account_id)
            .map_err(|_| Exit::Failed(internal()))?
            .ok_or(Exit::Failed(internal()))?;
        let target_home = self
            .service
            .account_home(&target)
            .ok_or(Exit::Failed(internal()))?;
        let route = carry::route(&adapter.home, &target_home, &self.record.vendor_session_id)
            .map_err(carry_failure)
            .map_err(Exit::Failed)?;
        if self.returning_home {
            if route.source != route.target {
                return Err(Exit::Failed(not_resumable("unverified")));
            }
            let path = route
                .source
                .canonicalize()
                .map_err(|_| Exit::Failed(not_resumable("missing")))?;
            let (bytes, sha256) =
                carry::digest(&path).map_err(|_| Exit::Failed(not_resumable("missing")))?;
            return Ok(Verify::File(Expected {
                path,
                bytes,
                sha256,
            }));
        }
        let carried = carry::carry(&route)
            .map_err(carry_failure)
            .map_err(Exit::Failed)?;
        // Stored with the next state: every write waits for the disk under the store's lock.
        self.record.carried = Some(vec![CarriedFile {
            path: carried.path.to_string_lossy().into_owned(),
            bytes: carried.bytes,
            sha256: carried.sha256.clone(),
        }]);
        Ok(Verify::File(Expected {
            path: carried.path,
            bytes: carried.bytes,
            sha256: carried.sha256,
        }))
    }

    /// `starting`: generation n+1 in the same tab, resumed on the target.
    fn start(&mut self) -> Step<u64> {
        self.begin_step()?;
        self.enter(MoveState::Starting)?;
        #[cfg(test)]
        self.manager()
            .pass_gate(&format!("{}/carried", self.record.terminal_id));
        let account = self.record.to_account_id.clone();
        self.launch(&account, false)
    }

    /// Start the tab's next generation on `account`, resuming the move's
    /// session. The role's saved account stays as it is (accounts.md 5.4).
    fn launch(&mut self, account: &str, rollback: bool) -> Step<u64> {
        let operations = self.manager().project_role_operations(&self.project);
        let _order = operations.lock().expect("role operations poisoned");
        let service = self.service.clone();
        let turn = repository_turn(&service, &self.store, &self.project).map_err(Exit::Failed)?;
        let _fence = self
            .session
            .lifecycle
            .lock()
            .expect("PTY lifecycle poisoned");
        // A close sets its mark under this same lock, so the mark read here
        // holds until the spawn (accounts.md 5.4).
        self.begin_step()?;
        let target = if rollback {
            None
        } else {
            let target = self.recheck_target(true);
            Some(target.map_err(|exit| self.by_payer(account, exit))?)
        };
        // The planning resolves the account through the store: it runs
        // without the store's lock held.
        let (mut role, row, binding, project, location, source_sandbox) = {
            let store = self.store.lock().expect("store poisoned");
            if !rollback
                && self.stopped_source
                && self.plan_pick.is_some()
                && service.gate_restart_held(&self.record.terminal_id, self.record.generation)
                && !super::gate_restart::still_eligible(
                    &service,
                    &store,
                    &self.record.terminal_id,
                    self.record.generation,
                )
                .map_err(Exit::Failed)?
            {
                return Err(Exit::Failed(not_resumable("gate_stop_changed")));
            }
            let role = live_role(&store, &self.record.role_key).map_err(Exit::Failed)?;
            let row = role_terminal(&store, &role).map_err(Exit::Failed)?;
            // A rollback resumes the binding the move began with: the target's
            // generation may have unverified the role's current one.
            let binding = if rollback {
                self.binding.clone()
            } else {
                verified_binding(&role).map_err(Exit::Failed)?.clone()
            };
            if binding.id.as_deref() != Some(self.record.vendor_session_id.as_str()) {
                return Err(Exit::Failed(not_resumable("unverified")));
            }
            let project = role_project_record(&store, &self.project).map_err(Exit::Failed)?;
            let location = role_location(&self.service, &store, &self.project, &role_cwd(&row))
                .map_err(Exit::Failed)?;
            let source_sandbox = store
                .generation_sandbox(&row.id, self.record.generation)
                .map_err(store_failure)
                .map_err(Exit::Failed)?;
            (role, row, binding, project, location, source_sandbox)
        };
        let plan_pick = self.plan_pick.as_ref().filter(|_| !rollback);
        let saved_preferences = self
            .relaunch
            .as_ref()
            .map(|relaunch| {
                let preferences = (role.model.clone(), role.effort.clone());
                relaunch.preferences(&mut role, rollback);
                preferences
            })
            .or_else(|| {
                plan_pick.map(|pick| {
                    let preferences = (role.model.clone(), role.effort.clone());
                    pick.apply(&mut role);
                    preferences
                })
            });
        let own = self.relaunch.is_none() && (self.automatic.is_some() || self.unattended_pick());
        let line = if own && !rollback {
            let left = self.adapter(self.record.generation)?;
            left.cut.launch_line()
        } else {
            None
        };
        let gated = !rollback || self.unattended_pick();
        if gated {
            service.refresh_role_account(&ResolveArgs {
                client: self.record.client,
                account_id: Some(account.to_owned()),
                role_id: None,
                project_id: None,
            });
        }
        let mut launch = plan_role(
            &self.service,
            role,
            row,
            location,
            &project,
            LaunchOptions {
                managed: None,
                account_id: Some(account),
                registered_role: false,
                prompt: self
                    .relaunch
                    .as_ref()
                    .filter(|_| !rollback)
                    .and_then(|launch| launch.prompt.as_deref())
                    .or(line.as_deref()),
                mail: if rollback {
                    super::roles::LaunchMail::None
                } else if self.relaunch.as_ref().is_some_and(|launch| {
                    managed_plan::is_person(&launch.receipt.request.principal)
                }) {
                    super::roles::LaunchMail::FirstPrompt
                } else {
                    super::roles::LaunchMail::WithPrompt
                },
                resume: Some(&binding),
                // A gate that is unknown is read here, which can take the client's whole time. The
                // agent has been stopped, so only the look right before the spawn is left.
                gated: false,
                gates_judged: false,
                start_bound: crate::accounts::gate::start_bound::StartBound::Open,
                limit_check: None,
                gates: Gates::Strict,
                codex_rights: if rollback {
                    self.codex_rights.source.as_ref()
                } else {
                    self.codex_rights.target.as_ref()
                },
            },
        )
        .map_err(Exit::Failed)?;
        if let Some(target) = target
            .as_ref()
            .filter(|_| self.automatic.is_some() || self.plan_pick.is_some())
            && !pin_billing_route(
                &service,
                target,
                &mut launch.plan,
                self.codex_target_uses_openai(),
            )
        {
            return Err(Exit::Failed(skipped(
                account,
                MoveSkipReason::BillingRouteUnknown,
            )));
        }
        if let Some(target) = target.as_ref().filter(|_| self.billing_shown) {
            let spec = &launch.plan.spec;
            let billing = BillingCheck {
                env: &spec.env,
                codex_openai_thread: self.codex_target_uses_openai(),
            };
            if !service.move_billing_verified(target, &spec.cwd, billing) {
                return Err(Exit::Failed(billing_changed(account)));
            }
        }
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Move;
        launch.admitted_prompt = target.is_some() && line.is_some();
        launch.person_stop_release = self
            .relaunch
            .as_ref()
            .and_then(|launch| launch.person_stop_release.clone());
        launch.saves_account = false;
        launch.by_person = self.by_person();
        launch.rollback = rollback;
        launch.gated = gated;
        launch.non_metered = !rollback;
        launch.move_preferences = saved_preferences;
        launch.account_pick = plan_pick.cloned();
        launch.sandbox = source_sandbox;
        if !rollback {
            launch.approval = self
                .relaunch
                .as_ref()
                .and_then(|launch| launch.approval.clone());
        }
        let generation = launch.row.generation;
        self.manager()
            .launch_role(
                &self.service,
                &self.store,
                None,
                &self.session,
                (launch, turn),
                true,
            )
            .map_err(|cause| self.by_payer(account, Exit::Failed(cause)))?;
        if !rollback
            && self.record.client == AccountClient::ClaudeCode
            && self.copy_approved_by_press
            && let Some(process) = self
                .session
                .running()
                .filter(|process| process.generation == generation)
        {
            process
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned")
                .owner_selected_account = true;
        }
        self.spawned = Some(generation);
        Ok(generation)
    }

    /// The person asked for this move, by `account.move` or by a relaunch on another account.
    fn by_person(&self) -> bool {
        match &self.relaunch {
            Some(relaunch) => managed_plan::is_person(&relaunch.receipt.request.principal),
            None => self.record.trigger == MoveTrigger::Manual,
        }
    }

    /// The plan moves the session with nobody there. A person's relaunch by the plan goes back to
    /// the source when it fails, as any relaunch on another account does.
    fn unattended_pick(&self) -> bool {
        self.plan_pick.is_some() && self.relaunch.is_none()
    }

    fn codex_target_uses_openai(&self) -> bool {
        self.record.client == AccountClient::Codex
            && billing_route::codex_saved_openai(&self.service, &self.record.vendor_session_id)
    }

    fn check_automatic_setting(&self) -> Step {
        if let Some(pick) = &self.plan_pick {
            let store = self.store.lock().expect("store poisoned");
            pick.recheck_admitted(&self.service, &store, None)
                .map_err(Exit::Failed)?;
            return Ok(());
        }
        if self.automatic.is_none() {
            return Ok(());
        }
        let settings = self
            .store
            .lock()
            .expect("store poisoned")
            .project_accounts(&self.project)
            .map_err(|cause| Exit::Failed(store_failure(cause)))?;
        if !settings.auto_move
            || !settings
                .allowed
                .iter()
                .any(|entry| entry.account_id == self.record.to_account_id)
        {
            return Err(Exit::Failed(skipped(
                &self.record.to_account_id,
                MoveSkipReason::Unavailable,
            )));
        }
        Ok(())
    }

    /// A key that became known between the admission and the start (accounts.md 5.1).
    fn by_payer(&self, account: &str, exit: Exit) -> Exit {
        match exit {
            Exit::Failed(cause) if self.automatic.is_some() || self.plan_pick.is_some() => {
                Exit::Failed(unproven_payer(account, cause))
            }
            exit => exit,
        }
    }

    /// The whole rule of accounts.md 5.3 again, since the account may have changed since
    /// admission. Once the agent has `stopped`, only by what the core knows.
    fn recheck_target(&self, stopped: bool) -> Step<crate::store::AccountRecord> {
        self.check_automatic_setting()?;
        let (row, permission) = {
            let store = self.store.lock().expect("store poisoned");
            let row = store
                .terminal(&self.record.terminal_id)
                .map_err(|_| Exit::Failed(internal()))?
                .ok_or(Exit::Failed(internal()))?;
            let mut role = live_role(&store, &self.record.role_key).map_err(Exit::Failed)?;
            if let Some(relaunch) = &self.relaunch {
                relaunch.preferences(&mut role, false);
            }
            (row, role.permission())
        };
        let env = if self.automatic.is_some() || self.plan_pick.is_some() {
            Some(billing_environment(&self.service, self.record.client).map_err(Exit::Failed)?)
        } else {
            None
        };
        let billing = env.as_ref().map(|env| BillingCheck {
            env,
            codex_openai_thread: self.codex_target_uses_openai(),
        });
        let request = TargetRequest {
            role_key: &self.record.role_key,
            source: &self.record.from_account_id,
            target: &self.record.to_account_id,
            client: self.record.client,
            cwd: row.cwd_canonical.as_path(),
            project: Some(&self.project),
            confirm_spend: false,
            billing,
            permission,
            by_hand: self.by_person(),
            by_agent: false,
        };
        if self
            .relaunch
            .as_ref()
            .is_some_and(|launch| launch.requested_plan_resume)
        {
            self.service.check_plan_resume_target(&request, stopped)
        } else if stopped {
            self.service.recheck_move_target(&request)
        } else if self.plan_pick.is_some() {
            self.service.admit_managed_move_target(&request)
        } else {
            self.service.admit_move_target(&request)
        }
        .map_err(Exit::Failed)
    }

    /// `verifying`: wait for evidence of the resumed generation without
    /// holding the tab's lifecycle lock, which the adapter's report needs.
    fn verify(&mut self, generation: u64, expected: &Verify) -> Step {
        self.begin_step()?;
        if self.record.state != MoveState::RollingBack {
            self.enter(MoveState::Verifying)?;
        }
        #[cfg(test)]
        self.manager()
            .pass_gate(&format!("{}/check", self.record.terminal_id));
        let mut deadline = Instant::now() + self.service.accounts.moves.confirm;
        loop {
            self.begin_step()?;
            if self.record.client == AccountClient::ClaudeCode
                && self.waiting_for_ownership(generation)?
            {
                // An old-id SessionStart can arrive while Claude is still
                // asking which account may receive the conversation.
                deadline = Instant::now() + self.service.accounts.moves.confirm;
                std::thread::sleep(MONITOR_INTERVAL);
                continue;
            }
            let adapter = self.adapter(generation)?;
            if self.resume_ready(generation, &adapter, expected)? {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Exit::Failed(timeout(
                    "confirm",
                    self.service.accounts.moves.confirm,
                )));
            }
            std::thread::sleep(MONITOR_INTERVAL);
        }
    }

    fn waiting_for_ownership(&self, generation: u64) -> Step<bool> {
        {
            let mut streams = self.session.lock_streams();
            self.manager()
                .render(&self.service, &self.session, &mut streams);
        }
        let Some(process) = self
            .session
            .running()
            .filter(|process| process.generation == generation && process.ownership_waits())
        else {
            return Ok(false);
        };
        if !matches!(process.tree.try_wait(), Ok(None)) {
            return Err(Exit::Failed(not_resumable("unverified")));
        }
        // The person may answer directly if the version's dialogue or the
        // current ownership evidence cannot be confirmed.
        // A rollback never uses the permission of the move that failed.
        if self.record.state != MoveState::RollingBack {
            let _ = answer_ownership(
                &self.service,
                &self.store,
                &self.session,
                &process,
                &self.project,
                &self.record.to_account_id,
                self.copy_approved_by_press,
            );
        }
        Ok(true)
    }

    fn resume_ready(&self, generation: u64, adapter: &Generation, expected: &Verify) -> Step<bool> {
        if matches!(expected, Verify::CodexShared) {
            return self.codex_resume_ready(generation, adapter);
        }
        let evidence = match &adapter.confirmation {
            Some(Confirmation::Confirmed(evidence)) if evidence.source == StartSource::Resume => {
                evidence
            }
            Some(_) => return Err(Exit::Failed(not_resumable("unverified"))),
            None => return Ok(false),
        };
        self.target_is_live(generation, adapter)?;
        let reported = evidence.transcript_path.as_deref();
        match expected {
            Verify::File(expected) => check_transcript(reported, expected),
            Verify::Shared { runtime, id } => check_shared(reported, runtime, id),
            Verify::CodexShared => unreachable!("Codex uses the native process and rollout"),
        }
        .map(|()| true)
        .map_err(Exit::Failed)
    }

    // Codex runs SessionStart during its first turn. An idle resume can finish
    // the move while the trusted hook still has to verify the binding.
    fn codex_resume_ready(&self, generation: u64, adapter: &Generation) -> Step<bool> {
        let id = &self.record.vendor_session_id;
        let invalid = || Exit::Failed(not_resumable("unverified"));
        let binding = &adapter.binding;
        let running = self.session.running().ok_or_else(invalid)?;
        if running.generation != generation
            || !matches!(running.tree.try_wait(), Ok(None))
            || binding.session_mode != AdapterSessionMode::Resume
            || binding.session.id.as_ref() != Some(id)
            || binding.state == AdapterState::Ended
        {
            return Err(invalid());
        }
        match (&adapter.confirmation, binding.session.verification) {
            (None, AdapterVerification::Pending) => {}
            (Some(Confirmation::Confirmed(evidence)), AdapterVerification::Verified)
                if evidence.source == StartSource::Resume && &evidence.session_id == id => {}
            _ => return Err(invalid()),
        }
        let native = match running.codex_native.get() {
            Some(Recorded::Native(native)) => *native,
            Some(Recorded::LaunchShape) => return Err(invalid()),
            None => return Ok(false),
        };
        if !self.service.codex_processes().runs(native) {
            return Err(invalid());
        }
        codex_shared_session(&self.service, id)
            .map(|()| true)
            .map_err(Exit::Failed)
    }

    /// The generation is the one running, with the moved session.
    fn target_is_live(&self, generation: u64, adapter: &Generation) -> Step {
        // The platform's exit state of the root, not the generation slot, which
        // stays while the watcher drains the output.
        let running = self.session.running();
        let root_alive = running
            .as_ref()
            .is_some_and(|process| matches!(process.tree.try_wait(), Ok(None)));
        if adapter.ownership_copied_from.as_ref() == Some(&self.record.vendor_session_id)
            && adapter.binding.session.verification == AdapterVerification::Verified
            && adapter.binding.state != AdapterState::Ended
            && running
                .as_ref()
                .is_some_and(|running| running.generation == generation)
            && root_alive
        {
            return Ok(());
        }
        still_moved(
            (running.map(|process| process.generation), root_alive),
            generation,
            adapter.confirmation.as_ref(),
            &adapter.binding.session,
            &self.record.vendor_session_id,
        )
        .map_err(Exit::Failed)
    }

    /// `done`: one transaction moves the binding, the role's saved account
    /// and the departure.
    fn done(&mut self) -> Step {
        self.begin_step()?;
        let operations = self.manager().project_role_operations(&self.project);
        let _order = operations.lock().expect("role operations poisoned");
        let _fence = self
            .session
            .lifecycle
            .lock()
            .expect("PTY lifecycle poisoned");
        self.begin_step()?;
        // The binding moves only while the generation that was verified still
        // runs with the moved session; otherwise the move rolls back.
        let target = self.spawned.ok_or(Exit::Failed(internal()))?;
        let adapter = self.adapter(target)?;
        if self.record.client == AccountClient::Codex {
            if !self
                .codex_resume_ready(target, &adapter)
                .map_err(rollback)?
            {
                return Err(Exit::Rollback(not_resumable("unverified")));
            }
        } else {
            self.target_is_live(target, &adapter).map_err(rollback)?;
        }
        let (row, role) = {
            let mut store = self.store.lock().expect("store poisoned");
            let row = terminal(&store, &self.record.terminal_id).map_err(Exit::Failed)?;
            let mut role = live_role(&store, &self.record.role_key).map_err(Exit::Failed)?;
            let release = self
                .relaunch
                .as_ref()
                .and_then(|launch| launch.person_stop_release.as_deref());
            let release = super::roles::person_stop::check_release(&store, &role, release)
                .map_err(Exit::Rollback)?;
            let binding = AccountBinding {
                account_id: self.record.to_account_id.clone(),
                client: self.record.client,
                resolved_by: ResolvedBy::Explicit,
            };
            let mut bindings = store
                .terminal_accounts(&row.id)
                .map_err(|_| Exit::Failed(internal()))?;
            bindings.retain(|existing| existing.client != binding.client);
            bindings.push(binding.clone());
            let until = if self.record.client == AccountClient::Codex
                || self.plan_pick.is_some()
                    && self
                        .record
                        .evidence
                        .as_ref()
                        .is_none_or(|evidence| evidence.signal == MoveSignal::ProjectThreshold)
            {
                self.limit_until
            } else {
                self.record
                    .evidence
                    .as_ref()
                    .and_then(|evidence| departure_until(self.limit_until, evidence))
            };
            let at = now();
            self.record.state = MoveState::Done;
            self.record.outcome = Some(MoveOutcome::Moved);
            self.record.lost = self.losses();
            self.record.updated_at = at;
            self.record.finished_at = Some(at);
            if let Some(relaunch) = &self.relaunch {
                relaunch.preferences(&mut role, false);
            } else if let Some(pick) = &self.plan_pick {
                pick.apply(&mut role);
            }
            let departure = (!self.returning_home
                && (self.record.evidence.is_some() || self.limit_until.is_some()))
            .then_some(Departure {
                role_key: &self.record.role_key,
                account_id: &self.record.from_account_id,
                until,
            });
            let mut changes = vec![
                Change::SetTerminalAccounts(&row.id, &bindings),
                Change::PutMove(&self.record),
            ];
            if let Some(relaunch) = &self.relaunch {
                let (choice, saves) = relaunch.saved;
                changes.extend(choice.change(&role.id, Some(&binding), saves));
            } else if self.plan_pick.is_some() {
                changes.push(Change::PutRole(&role, at));
            } else {
                // `account.move` is the person's own; an automatic move chooses for nobody.
                let choice = if self.record.trigger == MoveTrigger::Manual {
                    managed_plan::route::Choice::Person
                } else {
                    managed_plan::route::Choice::Keep
                };
                changes.extend(choice.change(&role.id, Some(&binding), true));
            }
            changes.extend(departure.map(Change::PutDeparture));
            if self.stopped_source && self.plan_pick.is_some() {
                changes.push(Change::SettleLiveGateContinuation(
                    &row.id,
                    self.record.generation,
                ));
            }
            if let Some(operation) = &release {
                changes.push(Change::ClearPersonStop(&role.id, operation));
            }
            if let Some(relaunch) = &self.relaunch {
                let sandbox = relaunch
                    .approval
                    .as_ref()
                    .filter(|approval| approval.sandbox_override.is_some())
                    .map(|approval| {
                        approval.recheck(&self.service, &store, &role, &row)?;
                        approval.sandbox(&store, &role)
                    })
                    .transpose()
                    .map_err(Exit::Rollback)?;
                if let Some(sandbox) = &sandbox {
                    changes.push(Change::SetRoleSandbox(&role.id, sandbox, at));
                }
                if relaunch.profile.is_some() {
                    changes.push(Change::SetRoleProfile(
                        &role.id,
                        role.profile.unwrap_or_default(),
                        at,
                    ));
                }
                changes.push(Change::PutRole(&role, at));
                store
                    .complete_operation(
                        relaunch.receipt.request.op_id,
                        &relaunch::move_progress(&self.record),
                        at,
                        &changes,
                        |store| {
                            let mut role = store.role(&role.id)?.ok_or(
                                crate::store::StoreError::InvalidData("move role is missing"),
                            )?;
                            self.manager().live_role_view(store, &mut role);
                            let generations = store.generations(Some(&row.id))?;
                            Ok(object(LaunchResult {
                                role,
                                terminal: self.manager().view(
                                    &self.service,
                                    store,
                                    row.clone(),
                                    &generations,
                                )?,
                                r#move: Some(self.record.view()),
                                handover: None,
                                assignment_id: None,
                                unread_dispatch_after_reset: None,
                            }))
                        },
                    )
                    .map_err(|cause| Exit::Rollback(store_failure(cause)))?;
                let _ = publish_receipt(&self.service, &store, &relaunch.receipt);
            } else {
                store
                    .apply(&changes)
                    .map_err(|_| Exit::Failed(internal()))?;
            }
            (row, role)
        };
        self.publish();
        let store = self.store.lock().expect("store poisoned");
        let _ = self
            .manager()
            .publish_updated(&self.service, &store, row.clone());
        publish_role(&self.service, &store, row.project_id.as_deref(), &role.id);
        Ok(())
    }

    /// `rolling_back`: end the target's generation if one started, then
    /// start the source's again with the same session id and verify it the
    /// same way. A rollback is never reported as success.
    fn roll_back(&mut self, failure: Failure) -> Step {
        let mut failure = failure;
        failure.admitted = true;
        self.record.failure = Some(wire_failure(failure));
        self.record.outcome = None;
        self.record.finished_at = None;
        self.begin_step()?;
        self.enter(MoveState::RollingBack)?;
        let restored = match self.restore() {
            Ok(generation) => Ok(generation),
            Err(error @ (Exit::Interrupted | Exit::Shutdown)) => return Err(error),
            Err(error) => Err(error),
        };
        if restored.is_err() {
            // The old binding stays and the tab ends `exited`: a generation
            // nobody confirmed is not left running (accounts.md 5.4).
            let operations = self.manager().project_role_operations(&self.project);
            let _order = operations.lock().expect("role operations poisoned");
            let _fence = self
                .session
                .lifecycle
                .lock()
                .expect("PTY lifecycle poisoned");
            if let Some(generation) = self.spawned {
                let _ = self.manager().stop_role_generation(
                    &self.service,
                    &self.store,
                    &self.session,
                    generation,
                    None,
                );
            }
        }
        let at = now();
        self.record.state = MoveState::Failed;
        self.record.outcome = Some(if restored.is_ok() {
            MoveOutcome::RolledBack
        } else {
            MoveOutcome::OldLost
        });
        self.record.lost = self.losses();
        self.record.updated_at = at;
        self.record.finished_at = Some(at);
        let release = self
            .relaunch
            .as_ref()
            .and_then(|launch| launch.person_stop_release.clone());
        if let (Ok(Some(generation)), Some(operation)) = (restored, release) {
            let operations = self.manager().project_role_operations(&self.project);
            let _order = operations.lock().expect("role operations poisoned");
            let session = self.session.clone();
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            self.begin_step()?;
            let role = self.record.role_key.clone();
            let adapter = self.adapter(generation)?;
            if self.target_is_live(generation, &adapter).is_ok() {
                self.save(&[Change::ClearPersonStop(&role, &operation)])?;
                let store = self.store.lock().expect("store poisoned");
                publish_role(&self.service, &store, Some(&self.project), &role);
            } else {
                self.save(&[])?;
            }
        } else {
            self.save(&[])?;
        }
        let store = self.store.lock().expect("store poisoned");
        if let Ok(Some(row)) = store.terminal(&self.record.terminal_id) {
            let _ = self.manager().publish_updated(&self.service, &store, row);
        }
        Ok(())
    }

    fn restore(&mut self) -> Step<Option<u64>> {
        if let Some(generation) = self.spawned {
            let operations = self.manager().project_role_operations(&self.project);
            let _order = operations.lock().expect("role operations poisoned");
            let _fence = self
                .session
                .lifecycle
                .lock()
                .expect("PTY lifecycle poisoned");
            let started = Instant::now();
            self.manager()
                .stop_role_generation(&self.service, &self.store, &self.session, generation, None)
                .map_err(Exit::Failed)?;
            self.ended(generation, started, MoveStop::RollbackTarget)
                .map_err(Exit::Failed)?;
        }
        self.begin_step()?;
        if self.unattended_pick() {
            // The verified limit stopped this managed source. Let R6 use the
            // settled generation and current gates before any further launch.
            return Err(Exit::Failed(unsupported("managed_source_stopped")));
        }
        if self.stopped_source {
            return Ok(None);
        }
        let expected = if self.record.client == AccountClient::Codex {
            Verify::CodexShared
        } else if self.record.client == AccountClient::QwenCode {
            let id = self.record.vendor_session_id.clone();
            let runtime = shared_session(&self.service, &id).map_err(Exit::Failed)?;
            Verify::Shared { runtime, id }
        } else {
            let adapter = self
                .conversation_adapter(&self.store.lock().expect("store poisoned"))?
                .ok_or(Exit::Failed(internal()))?;
            let source = Transcript::find(&adapter.home, &self.record.vendor_session_id)
                .ok()
                .flatten()
                .ok_or(Exit::Failed(not_resumable("missing")))?
                .path;
            let path = source
                .canonicalize()
                .map_err(|_| Exit::Failed(not_resumable("missing")))?;
            let (bytes, sha256) =
                carry::digest(&path).map_err(|_| Exit::Failed(not_resumable("missing")))?;
            Verify::File(Expected {
                path,
                bytes,
                sha256,
            })
        };
        let account = self.record.from_account_id.clone();
        let generation = self.launch(&account, true)?;
        self.verify(generation, &expected)?;
        Ok(Some(generation))
    }

    /// `failed` with no outcome and no rollback (accounts.md 5.4).
    fn fail(&mut self, mut failure: Failure, outcome: Option<MoveOutcome>) {
        failure.admitted = true;
        let at = now();
        self.record.failure = Some(wire_failure(failure));
        self.record.state = MoveState::Failed;
        self.record.outcome = outcome;
        self.record.updated_at = at;
        self.record.finished_at = Some(at);
        let _ = self.save(&[]);
    }

    fn interrupted(&mut self) {
        let phase = serde_json::to_value(self.record.state)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        let failure = error(
            ErrorCode::Interrupted,
            "The move was interrupted",
            true,
            json!({"phase": phase}),
        );
        self.fail(failure, None);
    }
}

/// A client can wait until its first message to show the ownership question.
pub(super) fn same_copy_account(
    service: &Service,
    current: &crate::store::AccountRecord,
    before: &crate::store::AccountRecord,
) -> bool {
    current.account.id == before.account.id
        && current.canonical == before.canonical
        && current.file_id.same_object(&before.file_id)
        && current.account.sign_in == before.account.sign_in
        && service.require_account_home(current).is_ok()
}

pub(super) fn answer_waiting_ownership(
    service: &Service,
    db: &SharedStore,
    session: &Session,
    process: &Running,
) -> Option<()> {
    if session.moving().is_some() || !process.ownership_waits() {
        return None;
    }
    let (id, by_person, project) = {
        let store = db.lock().expect("store poisoned");
        let project = store.terminal(&session.id).ok()??.project_id?;
        let ownership = process
            .ownership_dialog
            .lock()
            .expect("ownership dialog poisoned");
        if ownership.unattended {
            let binding = store
                .claude_account(&session.id, process.generation)
                .ok()??;
            (binding.account_id, false, project)
        } else {
            let moved = store.latest_account_move(&session.id).ok()??;
            if moved.state != MoveState::Done
                || moved.client != AccountClient::ClaudeCode
                || moved.generation.checked_add(1) != Some(process.generation)
            {
                return None;
            }
            (
                moved.to_account_id,
                ownership.owner_selected_account,
                project,
            )
        }
    };
    answer_ownership(service, db, session, process, &project, &id, by_person)
}

fn answer_ownership(
    service: &Service,
    db: &SharedStore,
    session: &Session,
    process: &Running,
    project: &str,
    id: &str,
    by_person: bool,
) -> Option<()> {
    let (target, cwd, screen) = {
        let store = db.lock().expect("store poisoned");
        if !by_person && !store.allows_claude_copy(project, id).ok()? {
            return None;
        }
        let target = store.account(id).ok()??;
        let row = store.terminal(&session.id).ok()??;
        let screen = process
            .ownership_dialog
            .lock()
            .expect("ownership dialog poisoned")
            .begin_owner_check(Instant::now())?;
        (target, row.cwd_canonical, screen)
    };
    let owner = service.claude_resume_owner(&target, cwd.as_path());
    if !process
        .ownership_dialog
        .lock()
        .expect("ownership dialog poisoned")
        .finish_owner_check(
            owner.as_ref().map(|owner| owner.login.as_str()),
            Instant::now(),
        )
    {
        return None;
    }
    let _lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
    let store = db.lock().expect("store poisoned");
    let fresh = store.account(id).ok()??;
    let row = store.terminal(&session.id).ok()??;
    let binding = store.claude_account(&row.id, row.generation).ok()??;
    if row.generation != process.generation
        || binding.account_id != id
        || fresh.canonical != target.canonical
        || !fresh.file_id.same_object(&target.file_id)
        || fresh.account.sign_in != target.account.sign_in
        || service.require_account_home(&fresh).is_err()
        || (!by_person && !store.allows_claude_copy(project, id).ok()?)
        || session
            .move_cancelled
            .load(std::sync::atomic::Ordering::Acquire)
        || service.pty.check_stopping().is_err()
    {
        return None;
    }
    let mut streams = session.lock_streams();
    service.pty.render(service, session, &mut streams);
    if streams.generation != process.generation {
        return None;
    }
    let mut ownership = process
        .ownership_dialog
        .lock()
        .expect("ownership dialog poisoned");
    let key = ownership.copy_key(&screen)?;
    let _written = process
        .writer
        .reserve_input(key.len())
        .ok()?
        .submit(key.to_vec())
        .ok()?;
    ownership.sent_automatic_key(key);
    Some(())
}

fn rollback(exit: Exit) -> Exit {
    match exit {
        Exit::Failed(failure) => Exit::Rollback(failure),
        other => other,
    }
}

pub(super) fn carry_failure(cause: carry::CarryError) -> Failure {
    match cause {
        carry::CarryError::Missing => not_resumable("missing"),
        carry::CarryError::Conflict => unsupported("history_conflict"),
        carry::CarryError::Changed => not_resumable("changed"),
        carry::CarryError::Io(_) => internal(),
    }
}

/// The transcript the resumed generation uses is the one that was carried,
/// and it still begins with the carried bytes (accounts.md 5.4).
fn check_transcript(
    reported: Option<&Path>,
    expected: &Expected,
) -> std::result::Result<(), Failure> {
    let Some(reported) = reported.and_then(|path| path.canonicalize().ok()) else {
        return Err(not_resumable("unverified"));
    };
    if reported != expected.path
        || !carry::begins_with(&reported, expected.bytes, &expected.sha256).unwrap_or(false)
    {
        return Err(not_resumable("unverified"));
    }
    Ok(())
}

/// The shared runtime directory of ADE-created Qwen homes, when it holds the session's record
/// (accounts.md 5.4, 5.5). A session that is not there cannot be resumed on the target.
fn shared_session(service: &Service, id: &str) -> std::result::Result<PathBuf, Failure> {
    let runtime = service.ensure_qwen_runtime().map_err(|_| internal())?;
    match Transcript::find_for(AccountClient::QwenCode, &runtime, id) {
        Ok(Some(_)) => Ok(runtime),
        Ok(None) => Err(not_resumable("missing")),
        Err(_) => Err(internal()),
    }
}

pub(super) fn codex_shared_session(service: &Service, id: &str) -> Result<()> {
    let shared = service.ensure_codex_store().map_err(|_| internal())?;
    match crate::dialogue::codex::find(&shared.join("sessions"), id) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(not_resumable("missing")),
        Err(_) => Err(internal()),
    }
}

pub(super) fn prepare_recovery_resume(
    service: &Service,
    adapter: &Generation,
    target: &crate::store::AccountRecord,
    id: &str,
) -> Result<()> {
    match adapter.binding.client {
        AccountClient::Codex if billing_route::codex_saved_openai(service, id) => {
            codex_shared_session(service, id)
        }
        AccountClient::Codex => Err(not_resumable("billing_route")),
        AccountClient::QwenCode => shared_session(service, id).map(|_| ()),
        AccountClient::ClaudeCode => {
            let home = service.account_home(target).ok_or_else(internal)?;
            let route = carry::route(&adapter.home, &home, id).map_err(carry_failure)?;
            carry::carry(&route).map_err(carry_failure)?;
            Ok(())
        }
        _ => Err(unsupported("no_resume")),
    }
}

/// Whether a move can try the live session on the destination's client.
pub(super) fn can_resume_on(session: &AdapterSession, client: AccountClient) -> bool {
    session.resumable && session.client == client
}

pub(super) fn check_resume_history(
    service: &Service,
    adapter: &Generation,
    target: &crate::store::AccountRecord,
    id: &str,
) -> Result<()> {
    match adapter.binding.client {
        AccountClient::Codex => codex_shared_session(service, id),
        AccountClient::QwenCode => shared_session(service, id).map(|_| ()),
        AccountClient::ClaudeCode => {
            let home = service.account_home(target).ok_or_else(internal)?;
            carry::route(&adapter.home, &home, id).map_err(carry_failure)?;
            Ok(())
        }
        _ => Err(unsupported("no_resume")),
    }
}

/// The resumed Qwen Code generation uses the session's record in the shared runtime directory
/// (accounts.md 5.4): the one regular file `<runtime>/projects/<project>/chats/<session id>.jsonl`
/// that the usage reader finds there. The reported path must be that very file, by canonical
/// path, and the file must lie under the canonical runtime root: a directory with the file's name, a same-named file under a nested `projects` folder, or
/// a path outside the runtime directory is not.
fn check_shared(
    reported: Option<&Path>,
    runtime: &Path,
    id: &str,
) -> std::result::Result<(), Failure> {
    let expected = Transcript::find_for(AccountClient::QwenCode, runtime, id)
        .ok()
        .flatten()
        .and_then(|found| found.path.canonicalize().ok());
    let reported = reported.and_then(|path| path.canonicalize().ok());
    // The file must also lie under the canonical runtime root: a `projects` folder that is a
    // link to somewhere else resolves both paths to the same outside file.
    match (reported, expected, runtime.canonicalize()) {
        (Some(reported), Some(expected), Ok(root))
            if reported == expected && reported.starts_with(&root) && reported.is_file() =>
        {
            Ok(())
        }
        _ => Err(not_resumable("unverified")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOVED: &str = "018f0000-0000-7000-8000-000000000001";

    #[test]
    fn a_failed_move_target_with_possible_survivors_keeps_rollback_held() {
        use crate::store::{AfterExit, SessionEndProof};

        let root = tempfile::tempdir().unwrap();
        let service = super::super::session_end_tests::fixture(root.path());
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut target = store.generation("t", 1).unwrap().unwrap();
        target.n = 2;
        target.state = GenerationState::Ended;
        target.ended_at = Some(3);
        target.end_reason = Some(EndReason::Closed);
        store
            .apply(&[Change::EndGeneration(
                &target,
                AfterExit::Stays,
                Some(SessionEndProof::Tab),
            )])
            .unwrap();
        assert!(move_stop_proved(&store, "t", 2, MoveStop::Source(AccountClient::Codex)).unwrap());
        assert!(!move_stop_proved(&store, "t", 2, MoveStop::RollbackTarget).unwrap());
    }

    fn confirmed(source: StartSource, session_id: &str) -> Confirmation {
        Confirmation::Confirmed(crate::claude::SessionStartEvidence {
            generation: 2,
            source,
            session_id: session_id.to_owned(),
            transcript_path: None,
        })
    }

    fn binding(verification: AdapterVerification, id: &str) -> AdapterSession {
        AdapterSession {
            client: AccountClient::ClaudeCode,
            id: Some(id.to_owned()),
            bound_by: None,
            verification,
            resumable: true,
            bound_at: None,
        }
    }

    #[test]
    fn a_confirmation_counts_only_for_the_running_generation_with_the_moved_session() {
        let resumed = confirmed(StartSource::Resume, MOVED);
        let bound = binding(AdapterVerification::Verified, MOVED);
        let alive = (Some(2), true);
        assert!(still_moved(alive, 2, Some(&resumed), &bound, MOVED).is_ok());
        // The generation exited, or another one runs: a confirmation outlives its process.
        assert!(still_moved((None, true), 2, Some(&resumed), &bound, MOVED).is_err());
        assert!(still_moved((Some(3), true), 2, Some(&resumed), &bound, MOVED).is_err());
        // Another session, a start that was not a resume, or no confirmation at all.
        let other = confirmed(StartSource::Resume, "018f0000-0000-7000-8000-000000000002");
        assert!(still_moved(alive, 2, Some(&other), &bound, MOVED).is_err());
        let fresh = confirmed(StartSource::Startup, MOVED);
        assert!(still_moved(alive, 2, Some(&fresh), &bound, MOVED).is_err());
        assert!(still_moved(alive, 2, None, &bound, MOVED).is_err());
        let ended = Confirmation::Ended {
            generation: 2,
            input_seen: false,
        };
        assert!(still_moved(alive, 2, Some(&ended), &bound, MOVED).is_err());
    }

    #[test]
    fn a_dead_root_or_an_unverified_binding_does_not_keep_a_historic_confirmation_valid() {
        let resumed = confirmed(StartSource::Resume, MOVED);
        let bound = binding(AdapterVerification::Verified, MOVED);
        // The watcher keeps the slot while it drains the output of a root that has exited.
        assert!(still_moved((Some(2), false), 2, Some(&resumed), &bound, MOVED).is_err());
        // A status line of another session unverified the binding after the hook.
        let unverified = binding(AdapterVerification::Unverified, MOVED);
        assert!(still_moved((Some(2), true), 2, Some(&resumed), &unverified, MOVED).is_err());
        let pending = binding(AdapterVerification::Pending, MOVED);
        assert!(still_moved((Some(2), true), 2, Some(&resumed), &pending, MOVED).is_err());
        // A verified binding of another session is not the moved one.
        let other = binding(
            AdapterVerification::Verified,
            "018f0000-0000-7000-8000-000000000002",
        );
        assert!(still_moved((Some(2), true), 2, Some(&resumed), &other, MOVED).is_err());
    }

    #[test]
    fn a_qwen_transcript_counts_only_as_the_moved_sessions_file_in_the_shared_directory() {
        let root = tempfile::tempdir().unwrap();
        let runtime = root.path().join("runtime");
        let elsewhere = root.path().join("other");
        let layout = |base: &Path, folder: &str, name: &str| {
            let path = base.join("projects/-work").join(folder).join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "{}\n").unwrap();
            path
        };
        let id = "00000000-0000-4000-8000-000000000001";
        let name = format!("{id}.jsonl");
        let good = layout(&runtime, "chats", &name);
        assert!(check_shared(Some(&good), &runtime, id).is_ok());
        // No path reported, a file that is not there, or another session.
        assert!(check_shared(None, &runtime, id).is_err());
        assert!(
            check_shared(
                Some(&runtime.join("projects/-work/chats/none.jsonl")),
                &runtime,
                id
            )
            .is_err()
        );
        let other = "00000000-0000-4000-8000-000000000002";
        assert!(check_shared(Some(&good), &runtime, other).is_err());
        // The same layout in another folder is not the shared one.
        let outside = layout(&elsewhere, "chats", &name);
        assert!(check_shared(Some(&outside), &runtime, id).is_err());
        // The shared folder's own files that are not a session record of the layout.
        let wrong_folder = layout(&runtime, "logs", &name);
        assert!(check_shared(Some(&wrong_folder), &runtime, id).is_err());
        let wrong_name = layout(&runtime, "chats", "notes.jsonl");
        assert!(check_shared(Some(&wrong_name), &runtime, id).is_err());
        // A path that leaves the shared folder through `..` is judged by where it lands.
        let sneaky = runtime
            .join("projects/-work/chats/../../../../other/projects/-work/chats")
            .join(&name);
        assert!(check_shared(Some(&sneaky), &runtime, id).is_err());
    }

    /// ADE-95 review 2 B3: a `projects` folder linked to another disk resolves lookup and hook
    /// to the same file outside the runtime root, which is not the shared record.
    #[test]
    fn a_qwen_transcript_behind_a_linked_projects_folder_is_outside_the_runtime_root() {
        let root = tempfile::tempdir().unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        let moved = root.path().join("other-disk/projects/-work/chats");
        std::fs::create_dir_all(&moved).unwrap();
        let file = moved.join(format!("{id}.jsonl"));
        std::fs::write(&file, "{}\n").unwrap();
        let runtime = root.path().join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        let (platform, _) =
            ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(root.path())).unwrap();
        platform
            .paths
            .link_directory(
                &root.path().join("other-disk/projects"),
                &runtime.join("projects"),
            )
            .unwrap();
        let through_link = runtime
            .join("projects/-work/chats")
            .join(format!("{id}.jsonl"));
        assert!(through_link.is_file());
        assert!(check_shared(Some(&through_link), &runtime, id).is_err());
        assert!(check_shared(Some(&file), &runtime, id).is_err());
    }

    /// ADE-95 review B4: the hook path must be the one regular file at the runtime root.
    #[test]
    fn a_qwen_transcript_must_be_the_one_regular_file_at_the_runtime_root() {
        let root = tempfile::tempdir().unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        let name = format!("{id}.jsonl");
        // A directory with the file's name is no record, with or without the real one beside it.
        let runtime = root.path().join("directory");
        let directory = runtime.join("projects/-work/chats").join(&name);
        std::fs::create_dir_all(&directory).unwrap();
        assert!(check_shared(Some(&directory), &runtime, id).is_err());
        let real = runtime.join("projects/-other/chats").join(&name);
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "{}\n").unwrap();
        assert!(check_shared(Some(&directory), &runtime, id).is_err());
        assert!(check_shared(Some(&real), &runtime, id).is_ok());
        // A same-named file under a nested `projects` tree below the runtime is not the record
        // the usage reader finds, even though its trailing names have the layout.
        let runtime = root.path().join("nested");
        let real = runtime.join("projects/-work/chats").join(&name);
        let nested = runtime
            .join("projects/-work/projects/-inner/chats")
            .join(&name);
        let deeper = runtime
            .join("projects/-work/chats/x/projects/-inner/chats")
            .join(&name);
        for path in [&real, &nested, &deeper] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "{}\n").unwrap();
        }
        assert!(check_shared(Some(&real), &runtime, id).is_ok());
        assert!(check_shared(Some(&nested), &runtime, id).is_err());
        assert!(check_shared(Some(&deeper), &runtime, id).is_err());
    }
}
