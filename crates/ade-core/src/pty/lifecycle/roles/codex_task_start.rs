use std::{
    path::Path,
    sync::Weak,
    time::{Duration, Instant},
};

use super::*;
use crate::{
    homes::codex_hooks::task_start as proof,
    ipc::Caller,
    store::{
        OperationRequest, OperationTarget,
        codex_task_starts::{HeldStart, PromptSource, State as HeldState},
        hash_arguments,
    },
    wire::agents::{CodexTaskStartAction, CodexTaskStartActionArgs, CodexTaskStartView},
};

const WAITING: &str = "codex_hooks_pending";
const PROOF_DEADLINE: Duration = Duration::from_secs(5);
const PROOF_RETRY_DEADLINE: Duration = Duration::from_secs(10);
const RETRY_PAUSE: Duration = Duration::from_secs(2);
const PROOF_BACKGROUND_PAUSE: Duration = Duration::from_secs(30);
const PROOF_UNAVAILABLE: &str = "codex_hook_proof_unavailable";
const PASSED_OVER: &str = "codex_hooks_unapproved_elsewhere";
const PROOF_RETRIES: u8 = 2;
const RELEASE_RETRIES: u8 = 30;
const LIMIT_RETRIES: u8 = 3;
const RELEASE_BACKGROUND_PAUSE: Duration = Duration::from_secs(30);
/// The longest time between looks of an order that waits for room: a raised threshold, another
/// account in the plan or a lifted hold is found by then. Each look asks Codex who is signed in,
/// so it is not more often.
const ROOM_PAUSE: Duration = Duration::from_secs(15 * 60);
/// How often a waiting order reads the store for a newer reading with room.
const ROOM_READING_PAUSE: Duration = Duration::from_secs(30);

pub(crate) async fn watch(service: Weak<Service>) {
    loop {
        let Some(core) = service.upgrade() else {
            break;
        };
        let changed = core.pty.wait_changed.clone();
        let wake = changed.notified();
        tokio::pin!(wake);
        // Register before reading the store, so an order arriving at an empty table wakes us.
        wake.as_mut().enable();
        match tokio::task::spawn_blocking(move || core.pty.advance_codex_task_starts(&core)).await {
            Ok(true) => {
                tokio::select! {
                    () = &mut wake => {}
                    () = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            }
            Ok(false) => wake.await,
            Err(_) => break,
        }
    }
}

#[derive(Default)]
pub(in crate::pty) struct Runtime {
    prompt: Option<String>,
    approval_id: Option<String>,
    next_attempt: Option<Instant>,
    proof_failures: u8,
    last_answered: Option<Vec<String>>,
    release_retry: Option<(ReleaseRetry, u8)>,
    room_wait: Option<RoomWait>,
    #[cfg(test)]
    passes: usize,
}

/// The accounts whose newer reading with room ends the wait before its time.
#[derive(Clone)]
struct RoomWait {
    accounts: Vec<String>,
    since: i64,
    next_read: Instant,
}

impl RoomWait {
    fn of(cause: &Failure, account: Option<&str>) -> Self {
        let mut accounts: Vec<String> = full_candidates(cause).map(str::to_owned).collect();
        if accounts.is_empty() {
            let named = cause.details.get("account_id").and_then(Value::as_str);
            accounts.extend(named.or(account).map(str::to_owned));
        }
        Self {
            accounts,
            since: now(),
            next_read: Instant::now() + ROOM_READING_PAUSE,
        }
    }

    /// The wait that the stored refusal tells of, for the first look after a restart of the core.
    fn stored(start: &HeldStart) -> Option<Self> {
        let blocker = start
            .blocker
            .as_ref()
            .filter(|blocker| stored_room(blocker))?;
        let named = blocker.details.get("account_id").and_then(Value::as_str);
        Some(Self {
            accounts: (named.or(start.account_id.as_deref()).map(str::to_owned))
                .into_iter()
                .collect(),
            since: now(),
            next_read: Instant::now() + ROOM_READING_PAUSE,
        })
    }

    /// Whether one of the accounts was read after the refusal and the reading has room.
    fn room_was_read(&self, service: &Service, store: &SharedStore) -> bool {
        let db = store.lock().expect("store poisoned");
        let at = now();
        self.accounts.iter().any(|id| {
            let Ok(Some(row)) = db.account(id) else {
                return false;
            };
            let reading = row.account.limits.as_ref();
            reading
                .and_then(|reading| parse_limit_timestamp(&reading.read_at))
                .is_some_and(|read| read > self.since)
                && service.accounts.limits.start_verdict_at(
                    reading,
                    at,
                    row.vendor_off(at).is_some(),
                ) == crate::wire::accounts::LimitVerdict::Room
        })
    }
}

#[derive(Clone)]
pub(super) struct Retry {
    role: String,
    account: Option<String>,
    home: String,
    cwd: Cwd,
    program: String,
    scoped: bool,
    staged_role: bool,
    without_trust: bool,
    /// The plan chose the account and the order waits for room there, so this look may find
    /// another account of the plan.
    may_move: bool,
    pub(super) confirmed_payer: Option<route::ConfirmedPayer>,
}

impl Retry {
    pub(super) fn staged(&self) -> bool {
        self.staged_role
    }
}

pub(super) struct HookWait {
    account: Option<String>,
    terms: Option<[u8; 32]>,
    home: String,
    program: String,
    scoped: bool,
    revision: String,
    state: HeldState,
    last_answered: Option<Vec<String>>,
}

pub(super) fn check(
    service: &Service,
    store: &SharedStore,
    launch: &RoleLaunch,
    retry: Option<&Retry>,
) -> Result<Option<HookWait>> {
    let generation = &launch.plan.generation;
    let home = &generation.home;
    let account = launch.account.as_ref().map(|account| &account.account_id);
    let program = launch.plan.spec.program.as_path();
    let scoped = generation.codex_scoped_hooks;
    let gated = launch.task_start.is_some()
        && launch.role.client == AccountClient::Codex
        && generation.binding.session_mode == AdapterSessionMode::New;
    // The plan gives its own order that waits for room to another account that has it. Nothing
    // that was proved or allowed for the first folder holds there.
    let moved = retry.is_some_and(|retry| retry.may_move && retry.account.as_ref() != account);
    if let Some(retry) = retry {
        let same_folder = retry.account.as_ref() == account
            && Path::new(&retry.home) == home.as_path()
            && Path::new(&retry.program) == program
            && retry.scoped == scoped;
        if !gated
            || retry.role != launch.role.id
            || retry.cwd != role_cwd(&launch.row)
            || !(moved || same_folder)
        {
            return Err(changed());
        }
        if retry.without_trust && !moved {
            return Ok(None);
        }
    }
    if !gated {
        return Ok(None);
    }

    let revision = proof::revision(&service.platform).ok_or_else(internal)?;
    let terms = {
        let db = store.lock().expect("store poisoned");
        payment_terms(service, &db, account.map(String::as_str))?
    };
    let (state, last_answered) = match service.pty.codex_hook_proof.current(
        &service.platform,
        proof::Target {
            program,
            home,
            scoped,
            revision: &revision,
        },
        PROOF_DEADLINE,
        None,
    ) {
        proof::Proof::Current => return Ok(None),
        // ADE's hooks are not approved in the other account's folder. The start passes that
        // account over, and the order keeps its wait for the first one.
        proof::Proof::Different { .. } | proof::Proof::NoAnswer if moved => {
            return Err(passed_over());
        }
        proof::Proof::Different { .. } if retry.is_some() => return Err(pending(None)),
        proof::Proof::NoAnswer if retry.is_some() => return Err(proof_unavailable()),
        proof::Proof::Different { answered } => (HeldState::Waiting, answered),
        proof::Proof::NoAnswer => (HeldState::Checking, None),
    };

    Ok(Some(HookWait {
        account: account.cloned(),
        terms,
        home: home.to_str().ok_or_else(internal)?.into(),
        program: program.to_str().ok_or_else(internal)?.into(),
        scoped,
        revision,
        state,
        last_answered,
    }))
}

pub(super) fn check_held(
    store: &Store,
    receipt: &Receipt,
    args: &StartArgs,
    retry: Option<&Retry>,
) -> Result<()> {
    let held = store
        .codex_task_start_for_role(&args.project_id, &args.role.key)
        .map_err(store_failure)?;
    let Some(held) = held else {
        return if retry.is_some() {
            Err(changed())
        } else {
            Ok(())
        };
    };
    let same_id = held.op_id == receipt.request.op_id.to_string();
    let same_request = same_id
        && held.args_hash == receipt.request.args_hash
        && held.principal == receipt.request.principal;
    if same_id && !same_request {
        return Err(error(
            ErrorCode::OpIdConflict,
            "Operation id was used for another request",
            false,
            json!({"op":"agent.start"}),
        ));
    }
    if let Some(retry) = retry {
        if same_request
            && held.role_id == retry.role
            && held.state != HeldState::Reorder
            && (held.state == HeldState::Proceed) == retry.without_trust
        {
            return Ok(());
        }
        return Err(changed());
    }
    Err(pending(same_request.then_some(&held)))
}

fn pending(start: Option<&HeldStart>) -> Failure {
    if let Some(start) = start.filter(|start| start.state == HeldState::Checking) {
        return error(
            ErrorCode::NotReady,
            "Checking whether adehq has permission in Codex…",
            true,
            json!({"reason":"codex_hook_proof_pending","op_id":start.op_id,"role_id":start.role_id}),
        );
    }
    if let Some(start) = start.filter(|start| start.state == HeldState::Reorder) {
        return error(
            ErrorCode::NotReady,
            "Order this Codex start again",
            false,
            json!({"reason":"codex_hook_start_reorder","op_id":start.op_id,"role_id":start.role_id}),
        );
    }
    error(
        ErrorCode::NotReady,
        "The task is waiting for Codex hook approval",
        true,
        start.map_or_else(
            || json!({"reason":WAITING}),
            |start| json!({"reason":WAITING, "op_id":start.op_id, "role_id":start.role_id}),
        ),
    )
}

pub(in crate::pty::lifecycle) fn changed() -> Failure {
    error(
        ErrorCode::Conflict,
        "The held Codex start has changed",
        false,
        json!({"reason":"codex_hook_start_changed"}),
    )
}

fn proof_unavailable() -> Failure {
    error(
        ErrorCode::NotReady,
        "Codex didn't say whether adehq has permission. adehq will ask again; the start is waiting.",
        true,
        json!({"reason":PROOF_UNAVAILABLE}),
    )
}

fn passed_over() -> Failure {
    error(
        ErrorCode::NotReady,
        "adehq has no permission in the folder of the other account. The start is waiting.",
        true,
        json!({"reason":PASSED_OVER}),
    )
}

/// The plan gave a waiting order an account in whose folder ADE's hooks are not approved.
pub(super) fn passes_over(cause: &Failure) -> bool {
    cause.details.get("reason").and_then(Value::as_str) == Some(PASSED_OVER)
}

pub(in crate::pty::lifecycle) fn has_proof_blocker(start: &HeldStart) -> bool {
    start.blocker.as_ref().is_some_and(|error| {
        error.details.get("reason").and_then(Value::as_str) == Some(PROOF_UNAVAILABLE)
    })
}

fn payment_terms(service: &Service, db: &Store, account: Option<&str>) -> Result<Option<[u8; 32]>> {
    account
        .map(|id| {
            let row = db
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(|| not_found("account", id))?;
            if row.profile_retired {
                return Err(payment_changed(Some(id)));
            }
            let (terms, _) = unknown_limit::terms(service, &row).ok_or_else(internal)?;
            let bound = json!({
                "terms": terms,
                "home": row.canonical,
                "file_id": row.file_id,
                "sign_in_state": row.account.sign_in.state,
                "scope_broken": row.charges.codex_scope_broken(),
            });
            hash_arguments(bound.as_object().ok_or_else(internal)?).map_err(|_| internal())
        })
        .transpose()
}

fn require_payment_terms(
    service: &Service,
    db: &Store,
    account: Option<&str>,
    expected: Option<[u8; 32]>,
) -> Result<()> {
    if payment_terms(service, db, account)? != expected {
        return Err(payment_changed(account));
    }
    Ok(())
}

fn payment_changed(account: Option<&str>) -> Failure {
    error(
        ErrorCode::Conflict,
        "The account’s payment terms changed. Order the start again",
        false,
        json!({"reason":"codex_hook_payment_changed","account_id":account}),
    )
}

#[derive(Debug)]
pub(in crate::pty::lifecycle) struct HeldPayment {
    account: String,
    terms: Option<[u8; 32]>,
    payer_revision: u64,
}

impl HeldPayment {
    /// `launched`: the account of the launch. An order that the plan moved to another account has
    /// no saved terms there, and that account passes the checks of an ordinary start.
    pub(super) fn admitted(db: &Store, start: &HeldStart, launched: Option<&str>) -> Option<Self> {
        let account = start.account_id.clone()?;
        if launched != Some(account.as_str()) {
            return None;
        }
        Some(Self {
            payer_revision: db.codex_payer_revision(&account),
            account,
            terms: start.terms,
        })
    }

    pub(in crate::pty::lifecycle) fn recheck(&self, service: &Service, db: &Store) -> Result<()> {
        if self.payer_revision != db.codex_payer_revision(&self.account) {
            return Err(payment_changed(Some(&self.account)));
        }
        require_payment_terms(service, db, Some(&self.account), self.terms)
    }
}

fn check_live_payment(
    service: &Service,
    store: &SharedStore,
    start: &HeldStart,
) -> Result<Option<route::ConfirmedPayer>> {
    let Some(account) = start.account_id.as_deref() else {
        return Ok(None);
    };
    let (row, cwd, proof) = {
        let db = store.lock().expect("store poisoned");
        check_payment(service, &db, start)?;
        let row = db
            .account(account)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", account))?;
        let sign_in = &row.account.sign_in;
        if sign_in.state != crate::wire::accounts::SignInState::SignedIn
            || sign_in.method.as_deref() != Some("chatgpt")
        {
            // Only an established ChatGPT payer has a live subscription identity to compare.
            // All other routes still pass through the ordinary start and confirmation checks.
            return Ok(None);
        }
        let cwd = role_location(service, &db, &start.args.project_id, &start.cwd)?.cwd;
        let proof = route::ConfirmedPayer::new(&db, row.clone());
        (row, cwd, proof)
    };
    if start.args.confirm_full_limit.is_some() || start.args.confirm_unknown_limit.is_some() {
        let env = super::super::moves::billing_environment(service, AccountClient::Codex)?;
        if !service.pressed_codex_billing_verified(&row, cwd.as_path(), &env) {
            return Err(payment_changed(Some(account)));
        }
    }
    let answer = service.held_codex_payer_matches(&row, cwd.as_path());
    let db = store.lock().expect("store poisoned");
    check_payment(service, &db, start)?;
    match answer {
        Ok(Some(true)) => Ok(Some(proof)),
        Ok(Some(false)) => Err(payment_changed(Some(account))),
        _ => Err(error(
            ErrorCode::NotReady,
            "Codex did not confirm the account’s payer",
            true,
            json!({"reason":"sign_in_check","account_id":account}),
        )),
    }
}

pub(super) fn check_payment(service: &Service, db: &Store, start: &HeldStart) -> Result<()> {
    require_payment_terms(service, db, start.account_id.as_deref(), start.terms)?;
    // A delayed release cannot turn a one-press limit confirmation into standing permission.
    if (start.args.confirm_full_limit.is_some() || start.args.confirm_unknown_limit.is_some())
        && now().saturating_sub(start.created_at)
            >= unknown_limit::OFFER_LIFETIME.as_millis() as i64
    {
        return Err(error(
            ErrorCode::Conflict,
            "The launch confirmation expired. Ask again before starting",
            false,
            json!({"reason":"codex_hook_limit_confirmation_expired","account_id":start.account_id}),
        ));
    }
    Ok(())
}

enum StartFailure {
    Reorder(Failure),
    Release(Failure),
    SilentProof,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReleaseRetry {
    WhileHeld,
    LimitReading,
    Brief,
    /// The account has no room. The order waits for the known reset, and no longer than the long
    /// pause.
    UntilRoom(Option<Duration>),
}

impl ReleaseRetry {
    fn for_failure(cause: &Failure, account: Option<&str>) -> Option<Self> {
        Self::for_failure_at(cause, account, now())
    }

    fn for_failure_at(cause: &Failure, account: Option<&str>, at: i64) -> Option<Self> {
        match cause.details.get("reason").and_then(Value::as_str) {
            Some(super::super::managed_plan::PAUSED | "account_held") => Some(Self::WhileHeld),
            Some("codex_hook_payment_changed" | "unknown_limit_offer_changed") => None,
            Some("sign_in_check") => Some(Self::LimitReading),
            Some(reason) if unread_limit(reason) => Some(Self::LimitReading),
            _ if cause.code == ErrorCode::NoAccount && has_unread_candidate(cause, account) => {
                Some(Self::LimitReading)
            }
            _ if without_room(cause) => Some(Self::UntilRoom(known_time(cause, at))),
            _ if cause.retryable => Some(Self::Brief),
            _ => None,
        }
    }

    fn next(self, order: &mut Runtime, at: Instant) -> bool {
        let (pause, limit) = match self {
            // A wait for room is no failed try: it has no count, and it ends the count of the
            // refusals before it.
            Self::UntilRoom(known) => {
                order.release_retry = None;
                order.next_attempt =
                    Some(at + known.map_or(ROOM_PAUSE, |time| time.min(ROOM_PAUSE)));
                return false;
            }
            Self::WhileHeld => (RELEASE_BACKGROUND_PAUSE, None),
            Self::LimitReading => (RELEASE_BACKGROUND_PAUSE, Some(LIMIT_RETRIES)),
            Self::Brief => (RETRY_PAUSE, Some(RELEASE_RETRIES)),
        };
        let failures = order
            .release_retry
            .filter(|(previous, _)| *previous == self)
            .map_or(1, |(_, failures)| failures.saturating_add(1));
        order.release_retry = Some((self, failures));
        order.next_attempt = Some(at + pause);
        limit.is_some_and(|limit| failures >= limit)
    }
}

fn unread_limit(reason: &str) -> bool {
    matches!(
        reason,
        "limits_unknown"
            | gate::VENDOR_UNKNOWN
            | "ceiling_unknown"
            | "share_unknown"
            | "overflow_maximum_unknown"
    )
}

/// The account is full: at the start bound, at the project's threshold or at the vendor's limit.
fn full(reason: &str) -> bool {
    matches!(
        reason,
        "no_room" | "project_threshold_reached" | "vendor_limit_reached"
    )
}

/// The accounts that a plan's refusal names as full and as nothing else.
fn full_candidates(cause: &Failure) -> impl Iterator<Item = &str> {
    let rows = cause.details.get("candidates").and_then(Value::as_array);
    rows.into_iter().flatten().filter_map(|row| {
        let reasons = row["reasons"].as_array()?;
        (!reasons.is_empty()
            && reasons
                .iter()
                .all(|reason| reason.as_str().is_some_and(full)))
        .then(|| row["account_id"].as_str())
        .flatten()
    })
}

/// The refusal is that the named account is full, or that the plan has no other reason against an
/// account than that it is full. Room comes back by itself, so the order waits.
fn without_room(cause: &Failure) -> bool {
    let reason = cause.details.get("reason").and_then(Value::as_str);
    reason.is_some_and(full)
        || (cause.code == ErrorCode::NoAccount && full_candidates(cause).next().is_some())
}

/// How long until the time that the refusal names, when it names one that has not passed.
fn known_time<C>(cause: &crate::wire::common::Error<C>, at: i64) -> Option<Duration> {
    ["retry_at", "resets_at"]
        .iter()
        .filter_map(|key| cause.details.get(*key).and_then(Value::as_str))
        .filter_map(parse_limit_timestamp)
        .filter_map(|time| u64::try_from(time.saturating_sub(at)).ok())
        .find(|wait| *wait > 0)
        .map(Duration::from_millis)
}

/// Whether a stored refusal is one that an order waits out for room. The row keeps the reason and
/// the time of a refusal and not its candidates, so every passing refusal of the plan for want of
/// an account counts.
fn stored_room(blocker: &crate::wire::common::Error) -> bool {
    let reason = blocker.details.get("reason").and_then(Value::as_str);
    blocker.retryable
        && reason.is_some_and(|reason| full(reason) || reason == crate::pick::NO_ELIGIBLE_OPTION)
}

fn has_unread_candidate(cause: &Failure, account: Option<&str>) -> bool {
    let Some(account) = account else {
        return false;
    };
    cause
        .details
        .get("candidates")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                row["account_id"].as_str() == Some(account)
                    && row["reasons"].as_array().is_some_and(|reasons| {
                        !reasons.is_empty()
                            && reasons
                                .iter()
                                .all(|reason| reason.as_str().is_some_and(unread_limit))
                    })
            })
        })
}

fn check_release_hold(service: &Service, db: &Store, start: &HeldStart) -> Result<()> {
    if start.uses_plan || !is_person(&start.principal) {
        refuse_paused(service, db, &start.args.project_id)?;
    }
    if let Some(account) = &start.account_id {
        gate::refuse_held(db, account)?;
    }
    Ok(())
}

impl Manager {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn hold_codex_task_start(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &StartArgs,
        approval_id: Option<&str>,
        launch: &RoleLaunch,
        registered_role: bool,
        wait: HookWait,
    ) -> Result<JsonObject> {
        let mut db = store.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*db)? {
            return Ok(result);
        }
        check_held(&db, receipt, args, None)?;
        person_stop::check_release(&db, &launch.role, launch.person_stop_release.as_deref())?;
        require_payment_terms(service, &db, wait.account.as_deref(), wait.terms)?;
        launch.approve_replacement(service, &db, launch.approval.as_ref().ok_or_else(internal)?)?;
        check_pause(service, &db, &receipt.request.principal, &args.project_id)?;
        let task = launch.task_start.as_ref().ok_or_else(internal)?;
        let mut saved = args.clone();
        let prompt = saved.prompt.take();
        let prompt_source = match (&prompt, registered_role) {
            (None, _) => PromptSource::None,
            (Some(_), false) => PromptSource::FirstPrompt,
            (Some(_), true) => PromptSource::Memory,
        };
        let scoped = role_receipt(
            receipt,
            &launch.row,
            &launch.role,
            Some(task.args.task_id.clone()),
        );
        let mut scope = scoped.request.scope;
        // The terminal and generation belong to the eventual admission.
        scope.terminal_id = None;
        scope.generation = None;
        let held = HeldStart {
            op_id: receipt.request.op_id.to_string(),
            role_id: launch.role.id.clone(),
            task_id: task.args.task_id.clone(),
            terms: wait.terms,
            person_stop_release: launch.person_stop_release.clone(),
            account_id: wait.account,
            home: wait.home,
            cwd: role_cwd(&launch.row),
            program: wait.program,
            scoped: wait.scoped,
            hook_revision: wait.revision,
            uses_plan: args.by_plan || launch.account_pick.is_some(),
            args: saved,
            args_hash: receipt.request.args_hash,
            principal: receipt.request.principal.clone(),
            scope,
            staged_role: !registered_role,
            prompt_source,
            state: wait.state,
            blocker: None,
            setup_terminal_id: None,
            notified: false,
            proof_notified: false,
            created_at: now(),
        };
        // An operation id can belong to only one order, even before receipt admission.
        if db
            .codex_task_start(&held.op_id)
            .map_err(store_failure)?
            .is_some()
        {
            return Err(error(
                ErrorCode::OpIdConflict,
                "Operation id was used for another request",
                false,
                json!({"op":"agent.start"}),
            ));
        }
        let mut changes = Vec::new();
        if held.staged_role {
            changes.push(Change::PutRole(&launch.role, held.created_at));
        }
        changes.push(Change::PutCodexTaskStart {
            start: &held,
            first_prompt: if prompt_source == PromptSource::FirstPrompt {
                prompt.as_deref()
            } else {
                None
            },
        });
        db.apply(&changes).map_err(store_failure)?;
        self.codex_task_orders
            .lock()
            .expect("Codex starts poisoned")
            .insert(
                held.op_id.clone(),
                Runtime {
                    prompt: prompt.filter(|_| prompt_source == PromptSource::Memory),
                    approval_id: approval_id.map(str::to_owned),
                    last_answered: wait.last_answered,
                    next_attempt: (held.state == HeldState::Checking)
                        .then(|| Instant::now() + RETRY_PAUSE),
                    ..Runtime::default()
                },
            );
        if held.staged_role {
            let role = live_role(&db, &held.role_id)?;
            service.hub.publish(
                SubscriptionData::RoleAdded { role },
                Some(held.args.project_id.clone()),
            );
        }
        self.wait_changed.notify_waiters();
        Err(pending(Some(&held)))
    }

    #[cfg(test)]
    pub(crate) fn test_force_unstamped_codex_hook_proof(&self) {
        self.codex_hook_proof.test_force_unstamped();
    }

    #[cfg(test)]
    pub(crate) fn test_codex_task_attempt(&self, op: Uuid) -> Option<(usize, Option<Instant>)> {
        self.codex_task_orders
            .lock()
            .unwrap()
            .get(&op.to_string())
            .map(|order| (order.passes, order.next_attempt))
    }

    #[cfg(test)]
    pub(crate) fn test_codex_task_failures(&self, op: Uuid) -> (u8, u8) {
        let orders = self.codex_task_orders.lock().unwrap();
        let order = &orders[&op.to_string()];
        (
            order.proof_failures,
            order.release_retry.map_or(0, |(_, count)| count),
        )
    }

    #[cfg(test)]
    pub(crate) fn test_retry_codex_task_start(&self, op: Uuid) {
        self.codex_task_orders
            .lock()
            .unwrap()
            .get_mut(&op.to_string())
            .unwrap()
            .next_attempt = None;
        self.wait_changed.notify_waiters();
    }

    fn advance_codex_task_starts(&self, service: &Arc<Service>) -> bool {
        if self.check_stopping().is_err() || service.status_data().core.state != CoreState::Ready {
            return false;
        }
        let Some(store) = service.store_handle() else {
            return false;
        };
        let starts = {
            let db = store.lock().expect("store poisoned");
            let Ok(starts) = db.codex_task_starts() else {
                return false;
            };
            let ids: std::collections::HashSet<_> =
                starts.iter().map(|start| start.op_id.as_str()).collect();
            self.codex_task_orders
                .lock()
                .expect("Codex starts poisoned")
                .retain(|id, _| ids.contains(id.as_str()));
            starts
        };
        let active = starts.iter().any(|start| start.state != HeldState::Reorder);
        if service.window_close_pending() {
            return active;
        }
        for start in starts {
            let _ = self.advance_codex_task_start(service, &store, start);
        }
        active
    }

    fn advance_codex_task_start(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        mut start: HeldStart,
    ) -> Result<()> {
        if start.state == HeldState::Reorder {
            return Ok(());
        }
        #[cfg(test)]
        if start.state == HeldState::Proceed {
            crate::pty::tests_hook::passes("Codex pass after Proceed", &start.op_id);
        }
        let op = &start.op_id;
        let mut runtime = self
            .codex_task_orders
            .lock()
            .expect("Codex starts poisoned");
        // The core restarted while the order waited for room: the wait is read from the row.
        let restored = (!runtime.contains_key(op))
            .then(|| RoomWait::stored(&start))
            .flatten();
        let order = runtime.entry(op.clone()).or_default();
        if restored.is_some() {
            order.room_wait = restored;
        }
        if order.next_attempt.is_some_and(|at| at > Instant::now()) {
            // An order that waits for room looks sooner only when a newer reading shows room.
            let Some(room) = order
                .room_wait
                .as_mut()
                .filter(|room| room.next_read <= Instant::now())
            else {
                return Ok(());
            };
            room.next_read = Instant::now() + ROOM_READING_PAUSE;
            let room = room.clone();
            drop(runtime);
            if !room.room_was_read(service, store) {
                return Ok(());
            }
            runtime = self
                .codex_task_orders
                .lock()
                .expect("Codex starts poisoned");
            // One reading brings one look, whatever that look ends with.
            if let Some(room) = runtime
                .get_mut(op)
                .and_then(|order| order.room_wait.as_mut())
            {
                room.since = now();
            }
        }
        let order = runtime.entry(op.clone()).or_default();
        #[cfg(test)]
        {
            order.passes += 1;
        }
        let mut args = start.args.clone();
        let waits_for_room = order.room_wait.is_some();
        let approval_id = order.approval_id.clone();
        let mut last_answered = order.last_answered.clone();
        if start.prompt_source == PromptSource::Memory {
            args.prompt = order.prompt.clone();
        }
        drop(runtime);
        if start.prompt_source == PromptSource::FirstPrompt {
            args.prompt = store
                .lock()
                .expect("store poisoned")
                .first_prompt(&start.role_id)
                .map_err(store_failure)?;
        }
        if start.prompt_source != PromptSource::None && args.prompt.is_none() {
            return self.record_blocker(service, store, &start, StartFailure::Reorder(error(
                ErrorCode::NotReady,
                "Order this Codex start again. The prompt was held in memory and adehq restarted.",
                false, json!({"reason":"codex_hook_prompt_lost"}),
            )));
        }

        let hold = {
            let db = store.lock().expect("store poisoned");
            let role = live_role(&db, &start.role_id)?;
            check_payment(service, &db, &start)
                .and_then(|()| {
                    person_stop::check_release(&db, &role, start.person_stop_release.as_deref())
                        .map(|_| ())
                })
                .map(|()| check_release_hold(service, &db, &start))
        };
        match hold {
            Err(cause) => {
                return self.record_blocker(service, store, &start, StartFailure::Reorder(cause));
            }
            Ok(Err(cause)) => {
                return self.record_blocker(service, store, &start, StartFailure::Release(cause));
            }
            Ok(Ok(())) => {}
        }
        let Some(revision) = proof::revision(&service.platform) else {
            return self.record_blocker(service, store, &start, StartFailure::SilentProof);
        };
        if revision != start.hook_revision {
            let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
            let _own_turn = own_turn.lock().expect("role turn poisoned");
            let mut db = store.lock().expect("store poisoned");
            let Some(current) = db.codex_task_start(op).map_err(store_failure)? else {
                return Ok(());
            };
            if current.state != start.state {
                return Ok(());
            }
            start.state = HeldState::Checking;
            start.hook_revision = revision;
            start.notified = false;
            start.proof_notified = false;
            start.blocker = None;
            last_answered = None;
            if let Some(order) = self
                .codex_task_orders
                .lock()
                .expect("Codex starts poisoned")
                .get_mut(op)
            {
                order.last_answered = None;
            }
            db.apply(&[Change::PutCodexTaskStart {
                start: &start,
                first_prompt: None,
            }])
            .map_err(store_failure)?;
        }
        let without_trust = start.state == HeldState::Proceed;
        if !without_trust {
            let outcome = service.pty.codex_hook_proof.current(
                &service.platform,
                proof::Target {
                    program: Path::new(&start.program),
                    home: Path::new(&start.home),
                    scoped: start.scoped,
                    revision: &start.hook_revision,
                },
                PROOF_RETRY_DEADLINE,
                last_answered.as_deref(),
            );
            if let Some(order) = self
                .codex_task_orders
                .lock()
                .expect("Codex starts poisoned")
                .get_mut(op)
            {
                match &outcome {
                    proof::Proof::Current => {
                        order.last_answered = None;
                        order.proof_failures = 0;
                    }
                    proof::Proof::Different { answered } => {
                        order.last_answered.clone_from(answered);
                        order.proof_failures = 0;
                    }
                    proof::Proof::NoAnswer => {}
                }
            }
            match outcome {
                proof::Proof::Current => {}
                proof::Proof::Different { .. } => {
                    if (start.state == HeldState::Checking || start.blocker.is_some())
                        && !self.codex_proof_needs_approval(store, &mut start)?
                    {
                        return Ok(());
                    }
                    if !start.notified {
                        self.notify_codex_task_start(service, store, &start, false)?;
                    }
                    return Ok(());
                }
                proof::Proof::NoAnswer => {
                    return self.record_blocker(service, store, &start, StartFailure::SilentProof);
                }
            }
        }
        let confirmed_payer = match check_live_payment(service, store, &start) {
            Ok(proof) => proof,
            Err(cause) => {
                return self.record_blocker(service, store, &start, StartFailure::Release(cause));
            }
        };
        let receipt = held_receipt(service, &start)?;
        let caller = held_caller(service, &store.lock().expect("store poisoned"), &start);
        let result = caller.and_then(|caller| {
            self.start_role_request(
                service,
                store,
                &receipt,
                &caller,
                &args,
                approval_id.as_deref(),
                Some(Retry {
                    role: start.role_id.clone(),
                    account: start.account_id.clone(),
                    home: start.home.clone(),
                    cwd: start.cwd.clone(),
                    program: start.program.clone(),
                    scoped: start.scoped,
                    staged_role: start.staged_role,
                    without_trust,
                    may_move: start.uses_plan && waits_for_room,
                    confirmed_payer,
                }),
            )
        });
        match result {
            Ok(_) => Ok(()),
            Err(cause)
                if cause.code == ErrorCode::NotReady
                    && cause.details.get("reason").and_then(Value::as_str) == Some(WAITING) =>
            {
                Ok(())
            }
            Err(cause) if passes_over(&cause) => {
                self.keep_room_wait(&start);
                Ok(())
            }
            Err(cause) => self.record_blocker(service, store, &start, StartFailure::Release(cause)),
        }
    }

    /// No account of the plan can take the order at this look. It keeps the reason that it shows
    /// and looks again by the pause of that refusal.
    fn keep_room_wait(&self, start: &HeldStart) {
        let blocker = start.blocker.as_ref();
        let known = blocker.and_then(|blocker| known_time(blocker, now()));
        let mut runtime = self
            .codex_task_orders
            .lock()
            .expect("Codex starts poisoned");
        let order = runtime.entry(start.op_id.clone()).or_default();
        ReleaseRetry::UntilRoom(known).next(order, Instant::now());
    }

    fn delay_codex_proof(&self, op: &str) -> bool {
        let mut runtime = self
            .codex_task_orders
            .lock()
            .expect("Codex starts poisoned");
        let order = runtime.entry(op.into()).or_default();
        order.proof_failures = order.proof_failures.saturating_add(1);
        let exhausted = order.proof_failures >= PROOF_RETRIES;
        let pause = if exhausted {
            PROOF_BACKGROUND_PAUSE
        } else {
            RETRY_PAUSE
        };
        order.next_attempt = Some(Instant::now() + pause);
        exhausted
    }

    fn codex_proof_needs_approval(
        &self,
        store: &SharedStore,
        start: &mut HeldStart,
    ) -> Result<bool> {
        let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let mut db = store.lock().expect("store poisoned");
        let Some(mut current) = db.codex_task_start(&start.op_id).map_err(store_failure)? else {
            return Ok(false);
        };
        if current.state != start.state || current.hook_revision != start.hook_revision {
            return Ok(false);
        }
        if current.state == HeldState::Checking {
            current.state = HeldState::Waiting;
        }
        current.blocker = None;
        db.apply(&[Change::PutCodexTaskStart {
            start: &current,
            first_prompt: None,
        }])
        .map_err(store_failure)?;
        *start = current;
        Ok(true)
    }

    fn notify_codex_task_start(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        start: &HeldStart,
        proof_unavailable: bool,
    ) -> Result<()> {
        let label = {
            let db = store.lock().expect("store poisoned");
            let label = start
                .account_id
                .as_deref()
                .map(|id| db.account(id).map_err(store_failure))
                .transpose()?
                .flatten()
                .map(|row| row.account.label);
            if !db
                .mark_codex_task_notice(start, proof_unavailable)
                .map_err(store_failure)?
            {
                return Ok(());
            }
            label
        };
        service.notifications.codex_task_held(
            service,
            &start.op_id,
            label.as_deref(),
            proof_unavailable,
        );
        Ok(())
    }

    fn record_blocker(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        start: &HeldStart,
        failure: StartFailure,
    ) -> Result<()> {
        #[cfg(test)]
        match &failure {
            StartFailure::Release(_) => {
                crate::pty::tests_hook::passes("Codex release refused", &start.op_id)
            }
            StartFailure::SilentProof => {
                crate::pty::tests_hook::passes("Codex proof unanswered", &start.op_id)
            }
            StartFailure::Reorder(_) => {}
        }
        let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let mut db = store.lock().expect("store poisoned");
        let Some(mut current) = db.codex_task_start(&start.op_id).map_err(store_failure)? else {
            return Ok(());
        };
        if current.state != start.state || current.hook_revision != start.hook_revision {
            return Ok(());
        }
        // Proceed clears the delay. Only a pass for the current order may set it again.
        let (cause, lasting) = match failure {
            StartFailure::Reorder(cause) => (cause, true),
            StartFailure::Release(cause) => {
                let lasting = ReleaseRetry::for_failure(&cause, start.account_id.as_deref())
                    .is_none_or(|retry| {
                        let mut runtime = self
                            .codex_task_orders
                            .lock()
                            .expect("Codex starts poisoned");
                        let order = runtime.entry(start.op_id.clone()).or_default();
                        order.room_wait = matches!(retry, ReleaseRetry::UntilRoom(_))
                            .then(|| RoomWait::of(&cause, start.account_id.as_deref()));
                        retry.next(order, Instant::now())
                    });
                (cause, lasting)
            }
            StartFailure::SilentProof => {
                if !self.delay_codex_proof(&start.op_id) {
                    return Ok(());
                }
                self.save_blocker(service, &mut db, &mut current, proof_unavailable(), false)?;
                drop(db);
                if !current.notified && !current.proof_notified {
                    self.notify_codex_task_start(service, store, &current, true)?;
                }
                return Ok(());
            }
        };
        self.save_blocker(service, &mut db, &mut current, cause, lasting)
    }

    fn save_blocker(
        &self,
        service: &Service,
        db: &mut Store,
        current: &mut HeldStart,
        mut cause: Failure,
        lasting: bool,
    ) -> Result<()> {
        // Keep the reason and account for the existing page action. Do not persist request
        // details, expiring approval material or the original launch prompt in this table.
        cause.details.retain(|key, _| {
            matches!(
                key.as_str(),
                "reason" | "account_id" | "until" | "resets_at" | "retry_at"
            )
        });
        cause.admitted = false;
        cause.retryable = !lasting;
        let blocker = wire_failure(cause);
        if current.blocker.as_ref() == Some(&blocker) && !lasting {
            return Ok(());
        }
        let mail = if lasting {
            current.state = HeldState::Reorder;
            letter(
                current,
                &format!(
                    "{} Order the Codex start again, or cancel it.",
                    blocker.message
                ),
            )
        } else {
            None
        };
        current.blocker = Some(blocker);
        let mut changes = vec![Change::PutCodexTaskStart {
            start: current,
            first_prompt: None,
        }];
        changes.extend(mail.as_ref().map(Change::PutMail));
        db.apply(&changes).map_err(store_failure)?;
        if mail.is_some() {
            crate::tasks::mail::flush(service, db);
        }
        self.wait_changed.notify_waiters();
        Ok(())
    }

    fn finish_codex_task_start(
        &self,
        service: &Service,
        db: &mut Store,
        receipt: &Receipt,
        start: &HeldStart,
        mut cause: Failure,
    ) -> Result<()> {
        let mut changes = vec![Change::RemoveCodexTaskStart(&start.op_id)];
        let staged = start.staged_role
            && db
                .role(&start.role_id)
                .map_err(store_failure)?
                .is_some_and(|role| role.terminal_id.is_none() && role.removed_at.is_none());
        if staged {
            changes.push(Change::RemoveWaitingRole {
                role: &start.role_id,
                by: None,
                at: now(),
            });
        }
        let mail = letter(start, &cause.message);
        changes.extend(mail.as_ref().map(Change::PutMail));
        cause.admitted = true;
        let completion = receipt.admit_completed(
            db,
            &progress("finished"),
            &changes,
            &Completion::Failed(wire_failure(cause)),
        );
        match completion {
            Ok(_) => publish_receipt(service, db, receipt)?,
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::OpIdExpired | ErrorCode::CapabilityRevoked
                ) =>
            {
                db.apply(&changes).map_err(store_failure)?;
            }
            Err(error) => return Err(error),
        }
        if mail.is_some() {
            crate::tasks::mail::flush(service, db);
        }
        if staged {
            service.hub.publish(
                SubscriptionData::RoleRemoved {
                    role_id: start.role_id.clone(),
                    project_id: start.args.project_id.clone(),
                },
                Some(start.args.project_id.clone()),
            );
        }
        self.wait_changed.notify_waiters();
        Ok(())
    }

    pub(crate) fn codex_task_start_action(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        args: &CodexTaskStartActionArgs,
        principal: &Principal,
    ) -> Result<()> {
        let start = store
            .lock()
            .expect("store poisoned")
            .codex_task_start(&args.start_id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("Codex start", &args.start_id))?;
        let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let mut db = store.lock().expect("store poisoned");
        let mut start = db
            .codex_task_start(&args.start_id)
            .map_err(store_failure)?
            .ok_or_else(changed)?;
        match args.action {
            CodexTaskStartAction::Cancel => {
                if !service.lan.fence.allows(principal) {
                    return Err(crate::ipc::Fault::CapabilityRevoked.into_error());
                }
                let receipt = held_receipt(service, &start)?;
                let cancelled = error(
                    ErrorCode::Conflict,
                    "Start cancelled. The task was not sent to the agent.",
                    false,
                    json!({"reason":"codex_hook_start_cancelled"}),
                );
                return self.finish_codex_task_start(service, &mut db, &receipt, &start, cancelled);
            }
            CodexTaskStartAction::Decline if start.state == HeldState::Waiting => {
                start.state = HeldState::Declined;
            }
            CodexTaskStartAction::Proceed
                if start.state == HeldState::Declined
                    || (start.state != HeldState::Reorder && has_proof_blocker(&start)) =>
            {
                start.state = HeldState::Proceed;
                start.blocker = None;
                if let Some(order) = self
                    .codex_task_orders
                    .lock()
                    .expect("Codex starts poisoned")
                    .get_mut(&start.op_id)
                {
                    order.next_attempt = None;
                }
            }
            CodexTaskStartAction::Decline if start.state == HeldState::Declined => return Ok(()),
            CodexTaskStartAction::Proceed if start.state == HeldState::Proceed => return Ok(()),
            _ => return Err(changed()),
        }
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        db.apply(&[Change::PutCodexTaskStart {
            start: &start,
            first_prompt: None,
        }])
        .map_err(store_failure)?;
        self.wait_changed.notify_waiters();
        Ok(())
    }
}

pub(crate) fn list(store: &Store) -> Result<Vec<CodexTaskStartView>> {
    Ok(store
        .codex_task_starts()
        .map_err(store_failure)?
        .into_iter()
        .map(|start| CodexTaskStartView {
            start_id: start.op_id,
            role_id: start.role_id,
            task_id: start.task_id,
            project_id: start.args.project_id,
            account_id: start.account_id,
            setup_terminal_id: start.setup_terminal_id,
            blocker: start.blocker,
            state: match start.state {
                HeldState::Checking => crate::wire::agents::CodexTaskStartState::Checking,
                HeldState::Waiting => crate::wire::agents::CodexTaskStartState::Waiting,
                HeldState::Declined => crate::wire::agents::CodexTaskStartState::Declined,
                HeldState::Proceed => crate::wire::agents::CodexTaskStartState::Starting,
                HeldState::Reorder => crate::wire::agents::CodexTaskStartState::Reorder,
            },
        })
        .collect())
}

fn held_receipt(service: &Service, start: &HeldStart) -> Result<Receipt> {
    Ok(Receipt {
        request: OperationRequest {
            op_id: Uuid::parse_str(&start.op_id).map_err(|_| internal())?,
            op: "agent.start".into(),
            args_hash: start.args_hash,
            target: Some(OperationTarget {
                kind: "role".into(),
                id: start.role_id.clone(),
            }),
            scope: start.scope.clone(),
            principal: start.principal.clone(),
            core_instance: service.status_data().core.instance_id,
        },
    })
}

pub(super) fn held_caller(service: &Service, db: &Store, start: &HeldStart) -> Result<Caller> {
    let revoked = || crate::ipc::Fault::CapabilityRevoked.into_error();
    let principal = &start.principal;
    let project = &start.args.project_id;
    match principal.kind {
        PrincipalKind::Owner => Ok(Caller::Owner),
        PrincipalKind::Phone => {
            if service
                .lan
                .devices()
                .devices
                .iter()
                .any(|device| Some(&device.id) == principal.device_id.as_ref())
            {
                Ok(Caller::Owner)
            } else {
                Err(revoked())
            }
        }
        PrincipalKind::Role if principal.project_id.as_deref() == Some(project) => {
            let role = principal.role_id.as_deref().ok_or_else(revoked)?;
            let (terminal_id, generation) = db
                .live_generation(role)
                .map_err(store_failure)?
                .filter(|(_, generation)| Some(*generation) == principal.generation)
                .ok_or_else(revoked)?;
            let current = crate::ipc::control::grants::current_set(db, principal)?;
            Ok(Caller::Role {
                role_id: role.into(),
                terminal_id,
                generation,
                seat: current.set.ok_or_else(revoked)?,
            })
        }
        PrincipalKind::Cli if principal.project_id.as_deref() == Some(project) => {
            let session = principal.session.as_deref().ok_or_else(revoked)?;
            let seat = db
                .task_session_seat(project, session, now())
                .map_err(store_failure)?
                .ok_or_else(revoked)?;
            Ok(Caller::Cli {
                project_id: Some(project.clone()),
                seat: Some(seat),
                session: Some(session.into()),
            })
        }
        _ => Err(revoked()),
    }
}

fn letter(start: &HeldStart, text: &str) -> Option<NewMail> {
    let to = if let Some(role_id) = &start.principal.role_id {
        TaskMailbox::Role {
            role_id: role_id.clone(),
        }
    } else {
        TaskMailbox::Cli {
            session: start.principal.session.clone()?,
        }
    };
    Some(NewMail {
        id: Uuid::now_v7().to_string(),
        project_id: start.args.project_id.clone(),
        task_id: Some(start.task_id.clone()),
        from: TaskActor::Core,
        owner_source: None,
        to,
        kind: TaskMailKind::Notice,
        text: text.into(),
        reply_to: None,
        sent_at: now(),
    })
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn held_starts_keep_waiting_and_unknown_limits_get_only_three_tries() {
        let mut order = Runtime::default();
        let at = Instant::now();
        for pass in 0..40 {
            let tick = at + Duration::from_secs(30 * pass);
            assert!(!ReleaseRetry::WhileHeld.next(&mut order, tick));
            assert_eq!(order.next_attempt, Some(tick + Duration::from_secs(30)));
        }

        for pass in 0..3 {
            let tick = at + Duration::from_secs(1_200 + 30 * pass);
            assert_eq!(ReleaseRetry::LimitReading.next(&mut order, tick), pass == 2);
            assert_eq!(order.next_attempt, Some(tick + Duration::from_secs(30)));
        }

        for pass in 0..30 {
            let tick = at + Duration::from_secs(1_300 + 2 * pass);
            assert_eq!(ReleaseRetry::Brief.next(&mut order, tick), pass == 29);
            assert_eq!(order.next_attempt, Some(tick + Duration::from_secs(2)));
        }
    }

    fn refusal(code: ErrorCode, retryable: bool, details: Value) -> Failure {
        error(code, "refused", retryable, details)
    }

    #[test]
    fn an_order_without_room_waits_for_the_known_time_and_is_never_counted_out() {
        let mut order = Runtime::default();
        let at = Instant::now();
        let quarter = Duration::from_secs(15 * 60);
        let soon = Duration::from_secs(7 * 60);
        for pass in 0..300 {
            let tick = at + Duration::from_secs(pass);
            // A reset that is hours away is looked at after a quarter of an hour at the latest.
            let far = Some(Duration::from_secs(5 * 60 * 60));
            assert!(!ReleaseRetry::UntilRoom(far).next(&mut order, tick));
            assert_eq!(order.next_attempt, Some(tick + quarter));
            assert!(!ReleaseRetry::UntilRoom(Some(soon)).next(&mut order, tick));
            assert_eq!(order.next_attempt, Some(tick + soon));
            assert!(!ReleaseRetry::UntilRoom(None).next(&mut order, tick));
            assert_eq!(order.next_attempt, Some(tick + quarter));
            assert!(
                order.release_retry.is_none(),
                "a wait for room has no count"
            );
        }
    }

    #[test]
    fn a_wait_for_room_ends_the_count_of_the_refusals_before_it() {
        let mut order = Runtime::default();
        let at = Instant::now();
        for _ in 0..29 {
            assert!(!ReleaseRetry::Brief.next(&mut order, at));
        }
        assert!(!ReleaseRetry::UntilRoom(None).next(&mut order, at));
        assert!(order.release_retry.is_none());
        // The count of brief tries starts again: the thirtieth in a row is the lasting one.
        for pass in 0..30 {
            assert_eq!(ReleaseRetry::Brief.next(&mut order, at), pass == 29);
        }
    }

    #[test]
    fn only_a_refusal_for_room_waits_for_the_reset() {
        let at = 1_800_000_000_000;
        let reset = crate::supervisor::timestamp(at + 3_600_000);
        let hour = Some(ReleaseRetry::UntilRoom(Some(Duration::from_secs(3_600))));
        let plan = |reasons: Value, retry_at: Value| {
            refusal(
                ErrorCode::NoAccount,
                true,
                json!({"reason":"no_eligible_option", "retry_at":retry_at,
                    "candidates":[{"account_id":"a", "reasons":reasons}]}),
            )
        };
        let waits = |cause: &Failure| ReleaseRetry::for_failure_at(cause, Some("a"), at);

        assert!(waits(&plan(json!(["no_room"]), json!(reset))) == hour);
        assert!(waits(&plan(json!(["project_threshold_reached"]), json!(reset))) == hour);
        let named = refusal(
            ErrorCode::NoAccount,
            false,
            json!({"reason":"vendor_limit_reached", "account_id":"a", "resets_at":reset}),
        );
        assert!(waits(&named) == hour);
        // No time, or one that has passed: the long pause.
        let unknown = Some(ReleaseRetry::UntilRoom(None));
        assert!(waits(&plan(json!(["no_room"]), Value::Null)) == unknown);
        let past = json!(crate::supervisor::timestamp(at - 1));
        assert!(waits(&plan(json!(["no_room"]), past)) == unknown);

        // Anything else keeps the road it had.
        assert!(
            waits(&plan(json!(["no_room", "metered"]), json!(reset))) == Some(ReleaseRetry::Brief)
        );
        assert!(
            waits(&plan(json!(["limits_unknown"]), json!(reset)))
                == Some(ReleaseRetry::LimitReading)
        );
        let payer = refusal(
            ErrorCode::Conflict,
            false,
            json!({"reason":"codex_hook_payment_changed", "account_id":"a"}),
        );
        assert!(waits(&payer).is_none());
        let unusable = refusal(
            ErrorCode::NoAccount,
            false,
            json!({"reason":"billing_unverified", "account_id":"a"}),
        );
        assert!(waits(&unusable).is_none());
    }

    /// The core restarts while an order waits for room. Its first look reads the wait from what
    /// the row kept of the refusal: the reason and the time, without the candidates.
    #[test]
    fn a_stored_refusal_for_room_is_a_wait_for_room_after_a_restart() {
        let at = 1_800_000_000_000;
        let reset = crate::supervisor::timestamp(at + 3_600_000);
        let stored = |lasting: bool, details: Value| {
            let mut kept = refusal(ErrorCode::NoAccount, !lasting, details);
            kept.details.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "reason" | "account_id" | "until" | "resets_at" | "retry_at"
                )
            });
            crate::pty::wire_failure(kept)
        };

        let plan = stored(
            false,
            json!({"reason":"no_eligible_option", "retry_at":reset,
                "candidates":[{"account_id":"a", "reasons":["no_room"]}]}),
        );
        assert!(stored_room(&plan));
        assert_eq!(known_time(&plan, at), Some(Duration::from_secs(3_600)));
        // The plan's refusal without a known time waits by the long pause.
        let untimed = stored(false, json!({"reason":"no_eligible_option"}));
        assert!(stored_room(&untimed));
        assert_eq!(known_time(&untimed, at), None);
        for reason in [
            "no_room",
            "project_threshold_reached",
            "vendor_limit_reached",
        ] {
            let named = stored(
                false,
                json!({"reason":reason, "account_id":"a", "resets_at":reset}),
            );
            assert!(stored_room(&named), "{reason}");
            assert_eq!(known_time(&named, at), Some(Duration::from_secs(3_600)));
        }

        // A refusal that asks for a new order is no wait, whatever its reason.
        assert!(!stored_room(&stored(
            true,
            json!({"reason":"no_eligible_option"})
        )));
        // Nor is a wait for something other than room.
        for reason in [
            super::super::super::managed_plan::PAUSED,
            "account_held",
            "sign_in_check",
            "limits_unknown",
            PROOF_UNAVAILABLE,
        ] {
            assert!(
                !stored_room(&stored(false, json!({"reason":reason}))),
                "{reason}"
            );
        }
    }

    /// An account of the plan in whose folder ADE's hooks are not approved is passed over, and
    /// the refusal that says so is no reason of its own to count or to end the order.
    #[test]
    fn an_account_without_approved_hooks_is_passed_over() {
        assert!(passes_over(&passed_over()));
        assert!(!passes_over(&changed()));
        assert!(!passes_over(&proof_unavailable()));
        assert!(!passes_over(&pending(None)));
    }
}
