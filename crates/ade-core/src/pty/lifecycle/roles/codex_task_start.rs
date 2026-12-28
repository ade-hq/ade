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
    },
    wire::agents::{CodexTaskStartAction, CodexTaskStartActionArgs, CodexTaskStartView},
};

const WAITING: &str = "codex_hooks_pending";
const PROOF_DEADLINE: Duration = Duration::from_secs(5);
const PROOF_RETRY_DEADLINE: Duration = Duration::from_secs(10);
const RETRY_PAUSE: Duration = Duration::from_secs(2);
const PROOF_BACKGROUND_PAUSE: Duration = Duration::from_secs(30);
const PROOF_UNAVAILABLE: &str = "codex_hook_proof_unavailable";
const PROOF_RETRIES: u8 = 2;
const RELEASE_RETRIES: u8 = 30;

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
    release_failures: u8,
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
}

impl Retry {
    pub(super) fn staged(&self) -> bool {
        self.staged_role
    }
}

pub(super) struct HookWait {
    account: Option<String>,
    home: String,
    program: String,
    scoped: bool,
    revision: String,
    state: HeldState,
}

pub(super) fn check(
    service: &Service,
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
    if let Some(retry) = retry {
        if !gated
            || retry.role != launch.role.id
            || retry.account.as_ref() != account
            || Path::new(&retry.home) != home.as_path()
            || retry.cwd != role_cwd(&launch.row)
            || Path::new(&retry.program) != program
            || retry.scoped != scoped
        {
            return Err(changed());
        }
        if retry.without_trust {
            return Ok(None);
        }
    }
    if !gated {
        return Ok(None);
    }

    let revision = proof::revision(&service.platform).ok_or_else(internal)?;
    let state = match service.pty.codex_hook_proof.current(
        &service.platform,
        program,
        home,
        scoped,
        &revision,
        PROOF_DEADLINE,
    ) {
        proof::Proof::Current => return Ok(None),
        proof::Proof::Different if retry.is_some() => return Err(pending(None)),
        proof::Proof::NoAnswer if retry.is_some() => return Err(proof_unavailable()),
        proof::Proof::Different => HeldState::Waiting,
        proof::Proof::NoAnswer => HeldState::Checking,
    };

    Ok(Some(HookWait {
        account: account.cloned(),
        home: home.to_str().ok_or_else(internal)?.into(),
        program: program.to_str().ok_or_else(internal)?.into(),
        scoped,
        revision,
        state,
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
            "Checking saved Codex hook approval",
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

pub(super) fn changed() -> Failure {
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
        "Codex didn't say whether the adehq hooks are trusted. adehq will check again; the start is waiting.",
        true,
        json!({"reason":PROOF_UNAVAILABLE}),
    )
}

fn has_proof_blocker(start: &HeldStart) -> bool {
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
            unknown_limit::terms(service, &row)
                .map(|(terms, _)| terms)
                .ok_or_else(internal)
        })
        .transpose()
}

pub(super) fn check_payment(service: &Service, db: &Store, start: &HeldStart) -> Result<()> {
    if payment_terms(service, db, start.account_id.as_deref())? != start.terms {
        return Err(error(
            ErrorCode::Conflict,
            "The account’s payment terms changed. Order the start again",
            false,
            json!({"reason":"codex_hook_payment_changed","account_id":start.account_id}),
        ));
    }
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

fn passing(cause: &Failure) -> bool {
    let reason = cause.details.get("reason").and_then(Value::as_str);
    if matches!(
        reason,
        Some("codex_hook_payment_changed" | "unknown_limit_offer_changed")
    ) {
        return false;
    }
    cause.retryable
        || matches!(
            reason,
            Some(
                super::super::managed_plan::PAUSED
                    | "account_held"
                    | "vendor_limit_unknown"
                    | "ceiling_unknown"
                    | "share_unknown"
                    | "overflow_maximum_unknown"
            )
        )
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
            terms: payment_terms(service, &db, wait.account.as_deref())?,
            account_id: wait.account,
            home: wait.home,
            cwd: role_cwd(&launch.row),
            program: wait.program,
            scoped: wait.scoped,
            hook_revision: wait.revision,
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
        let op = &start.op_id;
        let runtime = self
            .codex_task_orders
            .lock()
            .expect("Codex starts poisoned");
        if runtime
            .get(op)
            .and_then(|order| order.next_attempt)
            .is_some_and(|at| at > Instant::now())
        {
            return Ok(());
        }
        let mut args = start.args.clone();
        let approval_id = runtime.get(op).and_then(|order| order.approval_id.clone());
        if start.prompt_source == PromptSource::Memory {
            args.prompt = runtime.get(op).and_then(|order| order.prompt.clone());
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
            return self.record_blocker(service, store, &start, error(
                ErrorCode::NotReady,
                "Order this Codex start again. The prompt was held in memory and adehq restarted.",
                false, json!({"reason":"codex_hook_prompt_lost"}),
            ), true);
        }

        let payment = check_payment(service, &store.lock().expect("store poisoned"), &start);
        if let Err(cause) = payment {
            return self.record_blocker(service, store, &start, cause, true);
        }
        let Some(revision) = proof::revision(&service.platform) else {
            return self.codex_proof_silent(service, store, &start);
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
            start.blocker = None;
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
                Path::new(&start.program),
                Path::new(&start.home),
                start.scoped,
                &start.hook_revision,
                PROOF_RETRY_DEADLINE,
            );
            if !matches!(outcome, proof::Proof::NoAnswer)
                && let Some(order) = self
                    .codex_task_orders
                    .lock()
                    .expect("Codex starts poisoned")
                    .get_mut(op)
            {
                order.proof_failures = 0;
            }
            match outcome {
                proof::Proof::Current => {}
                proof::Proof::Different => {
                    if (start.state == HeldState::Checking || has_proof_blocker(&start))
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
                    return self.codex_proof_silent(service, store, &start);
                }
            }
        }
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
            Err(cause) => {
                let lasting = !passing(&cause) || self.delay_codex_start(op, false);
                self.record_blocker(service, store, &start, cause, lasting)
            }
        }
    }

    fn delay_codex_start(&self, op: &str, proof: bool) -> bool {
        let mut runtime = self
            .codex_task_orders
            .lock()
            .expect("Codex starts poisoned");
        let order = runtime.entry(op.into()).or_default();
        let (attempts, limit) = if proof {
            (&mut order.proof_failures, PROOF_RETRIES)
        } else {
            (&mut order.release_failures, RELEASE_RETRIES)
        };
        *attempts = attempts.saturating_add(1);
        let exhausted = *attempts >= limit;
        let pause = if proof && exhausted {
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

    fn codex_proof_silent(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        start: &HeldStart,
    ) -> Result<()> {
        if self.delay_codex_start(&start.op_id, true) {
            self.record_blocker(service, store, start, proof_unavailable(), false)?;
            if !start.notified {
                self.notify_codex_task_start(service, store, start, true)?;
            }
        }
        Ok(())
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
            if !db.mark_codex_task_notice(start).map_err(store_failure)? {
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
        service: &Service,
        store: &SharedStore,
        start: &HeldStart,
        mut cause: Failure,
        lasting: bool,
    ) -> Result<()> {
        let own_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let mut db = store.lock().expect("store poisoned");
        let Some(mut current) = db.codex_task_start(&start.op_id).map_err(store_failure)? else {
            return Ok(());
        };
        if current.state != start.state || current.hook_revision != start.hook_revision {
            return Ok(());
        }
        // Keep the reason and account for the existing page action. Do not persist request
        // details, expiring approval material or the original launch prompt in this table.
        cause
            .details
            .retain(|key, _| matches!(key.as_str(), "reason" | "account_id" | "until"));
        cause.admitted = false;
        cause.retryable = !lasting;
        let blocker = wire_failure(cause);
        if current.blocker.as_ref() == Some(&blocker) && !lasting {
            return Ok(());
        }
        let mail = if lasting {
            current.state = HeldState::Reorder;
            letter(
                &current,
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
            start: &current,
            first_prompt: None,
        }];
        changes.extend(mail.as_ref().map(Change::PutMail));
        db.apply(&changes).map_err(store_failure)?;
        if mail.is_some() {
            crate::tasks::mail::flush(service, &db);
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
