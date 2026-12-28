//! A handover of a turn cut by Claude's usage limit is provisional until the successor works.
use std::collections::BTreeSet;

use super::{
    handovers::{self, ManagedHandover, ManagedSource},
    roles::{
        LaunchOptions, live_role, plan_role, repository_turn, role_cwd, role_location,
        role_project_record,
    },
    *,
};
use crate::{
    accounts::{billing_route::CodexBilling, gate::Gates, moves::metered_refusal},
    claude::Generation,
    store::{HandoverRecord, MoveLetter},
    supervisor::timestamp,
    wire::{
        accounts::{
            AccountMoveBlocked, AccountMoveEvidence, AccountMoveSkip, MoveSignal, MoveSkipReason,
            parse_limit_timestamp,
        },
        agents::{AccountClient, AdapterHandoverPhase as Phase, AdapterState},
    },
};

pub(super) const MIN_REMAINING_MS: i64 = 30 * 60 * 1_000;
const FIRST_WORK: Duration = if cfg!(test) {
    Duration::from_secs(5)
} else {
    Duration::from_secs(120)
};

pub(super) fn target(client: AccountClient) -> bool {
    matches!(client, AccountClient::Codex | AccountClient::Antigravity)
}

pub(super) fn candidates(
    db: &Store,
    plan: &crate::store::account_plan::EffectiveAccountPlan,
) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let mut other = BTreeSet::new();
    let mut takeover = BTreeSet::new();
    let accounts = db.with_accounts(plan.plan.clone()).map_err(store_failure)?;
    for (id, _) in crate::accounts::gate::managed::entries(&accounts) {
        if let Some(account) = db.account(id).map_err(store_failure)?
            && account.account.client != AccountClient::ClaudeCode
        {
            other.insert(id.to_owned());
            if target(account.account.client) {
                takeover.insert(id.to_owned());
            }
        }
    }
    Ok((other, takeover))
}

pub(super) fn reset(adapter: &Generation) -> Option<i64> {
    parse_limit_timestamp(adapter.binding.limit.as_ref()?.resets_at.as_deref()?)
}

pub(crate) fn pending(row: &HandoverRecord) -> bool {
    row.request.cut_turn()
        && !row.request.cut_rollback_settled
        && !matches!(row.phase, Phase::Done | Phase::Cancelled)
}

/// Persist the obligation to restore before the existing handover stops the source.
pub(super) fn record_cut(
    service: &Service,
    db: &Store,
    args: &ManagedHandover<'_>,
    source: &Generation,
    process: Option<&Running>,
    mut row: HandoverRecord,
) -> Result<HandoverRecord> {
    if (matches!(args.source, ManagedSource::Prompt(key) if key.may_wait)
        || matches!(args.source, ManagedSource::Undated(_)))
        && row.request.from.client != row.request.to.client
    {
        let checked = (|| {
            service.pty.check_stopping()?;
            if service.window_close_pending() {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            let account = &args.pick.selected.account_id;
            if let ManagedSource::Undated(expected) = args.source {
                row.request.undated_cut = Some(expected.stop);
                row.request.undated_cut_from_ended = !expected.running;
            } else {
                row.request.cut_limit = Some(
                    reset(source)
                        .filter(|reset| reset.saturating_sub(now()) >= MIN_REMAINING_MS)
                        .ok_or_else(|| {
                            crate::accounts::moves::skipped(account, MoveSkipReason::ResetSoon)
                        })?,
                );
            }
            if !target(row.request.to.client) {
                return Err(super::managed_plan::billing_unverified(account));
            }
            let account = db
                .account(account)
                .map_err(store_failure)?
                .ok_or_else(internal)?;
            check_charges(service, &account)?;
            Ok(())
        })();
        if let Err(cause) = checked {
            if let Some(process) = process {
                process.writer.release_handover_hold();
            }
            return Err(cause);
        }
    }
    Ok(row)
}

pub(super) fn check_charges(
    service: &Service,
    account: &crate::store::AccountRecord,
) -> Result<()> {
    if let Some(refusal) = metered_refusal(account) {
        return Err(refusal);
    }
    if matches!(
        account.account.client,
        AccountClient::ClaudeCode | AccountClient::Codex
    ) && (service.extra_charges_need_reading(account)
        || account
            .account
            .extra_charges
            .as_ref()
            .and_then(|answer| answer.checked_at.as_ref())
            .is_none())
    {
        return Err(crate::accounts::moves::skipped(
            &account.account.id,
            MoveSkipReason::Metered,
        ));
    }
    Ok(())
}

pub(super) fn check_successor_account(
    service: &Service,
    store: &SharedStore,
    pick: &super::managed_plan::Pick,
    cwd: &std::path::Path,
) -> Result<()> {
    let account = || pick.recheck(service, &store.lock().expect("store poisoned"), None);
    let row = account()?;
    if service.extra_charges_need_reading(&row) {
        let _ = service.read_limits_for_start(&row.account.id);
    }
    let env = super::moves::billing_environment(service, row.account.client)?;
    let billing = crate::accounts::moves::BillingCheck {
        env: &env,
        codex_openai_thread: false,
    };
    service.check_new_session(&account()?, cwd, billing)?;
    // A new sign-in can invalidate the charge answer on which we chose the account.
    check_charges(service, &account()?)
}

/// Recheck the return under the lifecycle fence after preflight, just before stopping the spare.
pub(super) fn take_return(
    service: &Service,
    db: &Store,
    project: &str,
    row: &HandoverRecord,
    pick: &super::managed_plan::Pick,
    check: &super::gates::Failback,
) -> Result<()> {
    service.pty.check_stopping()?;
    let terminal = &row.terminal_id;
    let generation = row.from_generation;
    if service.window_close_pending()
        || pick.selected.account_id != check.account
        || db
            .return_stop(terminal, generation)
            .map_err(store_failure)?
            .is_some()
        || db
            .recovery_mark(terminal, generation)
            .map_err(store_failure)?
            .stop
            .is_some()
        || db.task_in_hand(&row.role_id).map_err(store_failure)?
        || !super::managed_plan::read(db, project)?
            .is_some_and(|plan| plan.plan.auto_move && plan.revision() == check.revision)
        || !check.pending(db, terminal)?
    {
        return Err(super::managed_plan::changed());
    }
    let account = pick.recheck_admitted(service, db, None)?;
    check_charges(service, &account)?;
    if !db
        .consume_failback(terminal, check.left)
        .map_err(store_failure)?
    {
        return Err(super::managed_plan::changed());
    }
    Ok(())
}

/// The two admitted adapters report work separately from a successful native spawn.
pub(crate) fn worked(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    adapter: &Generation,
) -> std::result::Result<bool, crate::store::StoreError> {
    let Some(mut row) = store.unfinished_handover(&adapter.binding.role_id)? else {
        return Ok(false);
    };
    if !pending(&row)
        || row.phase != Phase::Starting
        || row.terminal_id != terminal
        || row.to_generation != Some(adapter.generation)
        || row.request.to.client != adapter.binding.client
        || adapter.binding.session.verification != AdapterVerification::Verified
    {
        return Ok(false);
    }
    if store
        .generation(terminal, adapter.generation)?
        .is_none_or(|generation| {
            generation.state != GenerationState::Running || generation.ended_at.is_some()
        })
    {
        return Ok(false);
    }
    handovers::end(&mut row, Phase::Done);
    store.apply(&[Change::PutHandover(&row)])?;
    if row.request.undated_cut.is_some()
        && let Some(account) = row.request.from.account_id.as_deref()
    {
        super::undated_move::clear_refusal(store, terminal, account)?;
    }
    handovers::cleanup(service, &row);
    Ok(true)
}

pub(super) fn run(
    service: &Arc<Service>,
    store: &SharedStore,
    args: ManagedHandover<'_>,
) -> Result<JsonObject> {
    let role = args.role_id;
    let from = args.generation;
    let target = args.pick.selected.account_id.clone();
    let prior = {
        let db = store.lock().expect("store poisoned");
        let prior = db.latest_handover(role).map_err(store_failure)?;
        if let Some(row) = prior.as_ref().filter(|row| {
            row.request.cut_rollback_settled
                && row.phase == Phase::Failed
                && row.request.cut_limit.is_some_and(|reset| reset > now())
        }) && let Some(source) = db
            .claude_generation(&row.terminal_id, from)
            .map_err(store_failure)?
            && source.binding.session.id == row.request.from.session_id
            && reset(&source) == row.request.cut_limit
        {
            return Err(crate::accounts::moves::skipped(
                &target,
                MoveSkipReason::SuccessorDidNotStart,
            ));
        }
        prior.map(|row| row.id)
    };
    let result = service.pty.managed_handover(service, store, args);
    let Some(mut row) = store
        .lock()
        .expect("store poisoned")
        .latest_handover(role)
        .map_err(store_failure)?
        .filter(|row| {
            row.from_generation == from
                && pending(row)
                && row.request.to.account_id.as_deref() == Some(target.as_str())
                && Some(&row.id) != prior.as_ref()
        })
    else {
        return result;
    };
    let failure = match result {
        Ok(result) => match wait_for_work(service, store, &row)? {
            Some(failure) => failure,
            None => return Ok(result),
        },
        Err(failure) => failure,
    };
    if service.pty.check_stopping().is_err() {
        return Err(failure);
    }
    if !outgoing_stopped(store, &row)? {
        settle_rollback(service, store, &mut row, &failure, None)?;
        return Err(failure);
    }
    rollback(service, store, &mut row, &failure)?;
    // The cut turn has been handled even if the source could not be restored. The caller must
    // never fall into the ordinary gate path and try another successor after this stop.
    Ok(JsonObject::new())
}

fn wait_for_work(
    service: &Service,
    store: &SharedStore,
    row: &HandoverRecord,
) -> Result<Option<Failure>> {
    let until = Instant::now() + FIRST_WORK;
    loop {
        service.pty.check_stopping()?;
        if service.window_close_pending() {
            return Err(crate::ipc::Fault::ShuttingDown.into_error());
        }
        {
            let db = store.lock().expect("store poisoned");
            let Some(handover) = db.handover(&row.id).map_err(store_failure)?.filter(pending)
            else {
                return Ok(None);
            };
            let terminal = terminal(&db, &row.terminal_id)?;
            if handover.to_generation != Some(terminal.generation)
                || terminal.state != State::Running
            {
                return Ok(Some(failure(
                    ErrorCode::SpawnFailed,
                    "The new program ended before it began work",
                )));
            }
            if db
                .claude_generation(&terminal.id, terminal.generation)
                .map_err(store_failure)?
                .is_some_and(|adapter| {
                    matches!(adapter.binding.state, AdapterState::AtLimit)
                        || adapter.binding.last_error.is_some()
                })
            {
                return Ok(Some(failure(
                    ErrorCode::SpawnFailed,
                    "The new program refused its first turn",
                )));
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Some(failure(
                ErrorCode::Timeout,
                "The new program did not report that it began work",
            )));
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

fn failure(code: ErrorCode, message: &str) -> Failure {
    error(code, message, false, json!({}))
}

fn outgoing_stopped(store: &SharedStore, row: &HandoverRecord) -> Result<bool> {
    let db = store.lock().expect("store poisoned");
    let left = db
        .claude_generation(&row.terminal_id, row.from_generation)
        .map_err(store_failure)?;
    let ended = db
        .generation(&row.terminal_id, row.from_generation)
        .map_err(store_failure)?;
    Ok(left.is_some_and(|left| left.stopped_by_plan())
        && ended.is_some_and(|ended| ended.ended_at.is_some()))
}

fn rollback(
    service: &Arc<Service>,
    store: &SharedStore,
    record: &mut HandoverRecord,
    cause: &Failure,
) -> Result<()> {
    let restored = resume_source(service, store, record, cause);
    if service.pty.check_stopping().is_err() || service.window_close_pending() {
        return Ok(());
    }
    match restored {
        Ok(Some(terminal)) => {
            settle_rollback(service, store, record, cause, Some(terminal.generation))?;
            let db = store.lock().expect("store poisoned");
            service.pty.publish_updated(service, &db, terminal)?;
        }
        Ok(None) => {
            settle_rollback(service, store, record, cause, None)?;
        }
        Err(error) => {
            if settle_rollback(service, store, record, &error, None)? {
                notify_stopped(service, store, record)?;
            }
        }
    }
    Ok(())
}

fn resume_source(
    service: &Arc<Service>,
    store: &SharedStore,
    record: &HandoverRecord,
    cause: &Failure,
) -> Result<Option<TerminalRecord>> {
    let project_id = {
        let db = store.lock().expect("store poisoned");
        let tab = terminal(&db, &record.terminal_id)?;
        if tab.closed_at.is_some()
            || db
                .recovery_mark(&tab.id, tab.generation)
                .map_err(store_failure)?
                .stop
                .is_some()
        {
            return Ok(None);
        }
        live_role(&db, &record.role_id)?.project_id
    };
    crate::pty::managed::prepare_inherited(
        service,
        store,
        &record.terminal_id,
        record.from_generation,
    )?;
    let operations = service.pty.project_role_operations(&project_id);
    let _order = operations.lock().expect("role operations poisoned");
    let turn = repository_turn(service, store, &project_id)?;
    let row = terminal(&store.lock().expect("store poisoned"), &record.terminal_id)?;
    let session = service.pty.session(&row)?;
    let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
    let (current, mut handover) = {
        let mut db = store.lock().expect("store poisoned");
        service.pty.check_stopping()?;
        if service.window_close_pending() {
            return Err(crate::ipc::Fault::ShuttingDown.into_error());
        }
        let row = terminal(&db, &record.terminal_id)?;
        let Some(mut handover) = db.handover(&record.id).map_err(store_failure)? else {
            return Ok(None);
        };
        let expected = if pending(&handover) {
            row.generation == record.from_generation
                || Some(row.generation) == record.to_generation
                || Some(row.generation) == handover.request.cut_restored_generation
        } else {
            Some(row.generation) == handover.request.cut_restored_generation
                && reset_enabled(&db, &handover, row.generation).map_err(store_failure)?
        };
        if !expected
            || row.closed_at.is_some()
            || db
                .recovery_mark(&row.id, row.generation)
                .map_err(store_failure)?
                .stop
                .is_some()
        {
            return Ok(None);
        }
        // Keep the rollback obligation but close admission for late work reports.
        handovers::fail(&mut handover, cause);
        db.apply(&[Change::PutHandover(&handover)])
            .map_err(store_failure)?;
        (row.generation, handover)
    };
    let _replacing = session.replace_running(store);
    service
        .pty
        .stop_role_generation(service, store, &session, current, None)?;
    let (mut role, row, location, project, source, account, sandbox) = {
        let db = store.lock().expect("store poisoned");
        let row = terminal(&db, &record.terminal_id)?;
        let ended = db
            .generation(&row.id, current)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        if ended.ended_at.is_none() || ended.survivors != Survivors::None {
            return Err(failure(
                ErrorCode::Conflict,
                "The new program may still be running",
            ));
        }
        // The project order lock keeps this setting fixed through the rollback launch.
        if handover.request.undated_cut_from_ended
            && !db
                .limit_reset_recovery_on(&handover.role_id)
                .map_err(store_failure)?
        {
            return Ok(None);
        }
        let role = live_role(&db, &record.role_id)?;
        let project = role_project_record(&db, &project_id)?;
        let location = role_location(service, &db, &project_id, &role_cwd(&row))?;
        let source = db
            .claude_generation(&row.id, record.from_generation)
            .map_err(store_failure)?
            .filter(|source| {
                source.binding.session.id == record.request.from.session_id
                    && source.binding.session.verification == AdapterVerification::Verified
                    && source.binding.client == AccountClient::ClaudeCode
            })
            .ok_or_else(|| {
                failure(
                    ErrorCode::NotResumable,
                    "The original Claude session is unavailable",
                )
            })?;
        let account_id = record
            .request
            .from
            .account_id
            .as_deref()
            .ok_or_else(internal)?;
        let account = db
            .account(account_id)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        if let Some(refusal) = metered_refusal(&account) {
            return Err(refusal);
        }
        let sandbox = db
            .generation_sandbox(&row.id, record.from_generation)
            .map_err(store_failure)?;
        (role, row, location, project, source, account, sandbox)
    };
    role.client = AccountClient::ClaudeCode;
    role.model.clone_from(&record.request.from.model);
    role.effort.clone_from(&record.request.from.effort);
    let mut launch = plan_role(
        service,
        role,
        row,
        location,
        &project,
        LaunchOptions {
            managed: Some(crate::pty::managed::writes_in_dialogue(&source)),
            account_id: Some(&account.account.id),
            registered_role: false,
            prompt: None,
            resume: Some(&source.binding.session),
            gated: false,
            gates_judged: false,
            limit_check: None,
            gates: Gates::Strict,
            codex_rights: None,
        },
    )?;
    pin_claude(service, &account, &mut launch)?;
    handover.request.cut_restored_generation = Some(current.saturating_add(1));
    launch.cut_restore = Some(handover);
    launch.rollback = true;
    launch.saves_account = false;
    launch.sandbox = sandbox;
    launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
    service
        .pty
        .launch_role(service, store, None, &session, (launch, turn), true)?;
    terminal(&store.lock().expect("store poisoned"), &record.terminal_id).map(Some)
}

fn pin_claude(
    service: &Service,
    account: &crate::store::AccountRecord,
    launch: &mut super::roles::RoleLaunch,
) -> Result<()> {
    if !super::moves::pin_plan_billing_route(
        service,
        account,
        &mut launch.plan,
        CodexBilling::New,
        false,
    ) {
        return Err(super::managed_plan::billing_unverified(&account.account.id));
    }
    launch.non_metered = true;
    Ok(())
}

pub(super) fn pin_reset(
    service: &Service,
    store: &SharedStore,
    launch: &mut super::roles::RoleLaunch,
    generation: u64,
) -> Result<()> {
    let db = store.lock().expect("store poisoned");
    let Some(cut) =
        waiting_cut(&db, &launch.role.id, &launch.row.id, generation).map_err(store_failure)?
    else {
        return Ok(());
    };
    let id = cut
        .request
        .from
        .account_id
        .as_deref()
        .ok_or_else(internal)?;
    if launch
        .account
        .as_ref()
        .map(|binding| binding.account_id.as_str())
        != Some(id)
    {
        return Err(super::roles::not_resumable("account_mismatch"));
    }
    let account = db
        .account(id)
        .map_err(store_failure)?
        .ok_or_else(|| not_found("account", id))?;
    check_charges(service, &account)?;
    drop(db);
    pin_claude(service, &account, launch)
}

pub(super) fn check_reset_spawn(
    service: &Service,
    db: &Store,
    role: &str,
    terminal: &str,
    sent: Option<&crate::store::HistoryRow>,
) -> Result<()> {
    if let Some(from) = sent
        .filter(|sent| sent.source == crate::wire::agents::RecoverySource::Core)
        .and_then(|sent| sent.from_generation)
        && let Some(cut) = waiting_cut(db, role, terminal, from).map_err(store_failure)?
    {
        if !reset_consent(db, &cut, from).map_err(store_failure)? {
            return Err(error(
                ErrorCode::Conflict,
                "The plan no longer allows continuation after the reset",
                false,
                json!({"reason": "cut_turn_reset_cancelled"}),
            ));
        }
        let id = cut
            .request
            .from
            .account_id
            .as_deref()
            .ok_or_else(internal)?;
        let account = db
            .account(id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", id))?;
        check_charges(service, &account)?;
    }
    Ok(())
}

fn settle_rollback(
    service: &Service,
    store: &SharedStore,
    row: &mut HandoverRecord,
    cause: &Failure,
    restored: Option<u64>,
) -> Result<bool> {
    let mut db = store.lock().expect("store poisoned");
    *row = db
        .handover(&row.id)
        .map_err(store_failure)?
        .ok_or_else(internal)?;
    if !pending(row) {
        return Ok(false);
    }
    row.request.cut_rollback_settled = true;
    row.request.cut_restored_generation = restored;
    handovers::fail(row, cause);
    db.apply(&[Change::PutHandover(row)])
        .map_err(store_failure)?;
    handovers::cleanup(service, row);
    if restored.is_some() {
        let account = row.request.from.account_id.clone().ok_or_else(internal)?;
        let target = row.request.to.account_id.clone().ok_or_else(internal)?;
        let at = now();
        let block = AccountMoveBlocked {
            block_id: Uuid::now_v7().to_string(),
            terminal_id: row.terminal_id.clone(),
            role_id: Some(row.role_id.clone()),
            client: AccountClient::ClaudeCode,
            from_account_id: account,
            evidence: AccountMoveEvidence {
                signal: if row.request.to.client == AccountClient::Antigravity {
                    MoveSignal::ClaudeCutTurnAntigravityFailed
                } else {
                    MoveSignal::ClaudeCutTurnCodexFailed
                },
                detail: "The successor stopped before it began work".into(),
                reading: None,
            },
            skipped: vec![AccountMoveSkip {
                account_id: target,
                reason: MoveSkipReason::SuccessorDidNotStart,
                explanation: None,
                until: None,
                unanswered: None,
                asked: None,
                client_version: None,
                unread_since: None,
            }],
            created_at: timestamp(at),
        };
        record_block(&db, &block, at)?;
        service.hub.publish(
            SubscriptionData::AccountMoveBlocked {
                block: block.clone(),
            },
            db.terminal(&row.terminal_id)
                .map_err(store_failure)?
                .and_then(|terminal| terminal.project_id),
        );
    }
    Ok(true)
}

fn notify_stopped(
    service: &Arc<Service>,
    store: &SharedStore,
    handover: &HandoverRecord,
) -> Result<()> {
    let (role, project) = {
        let db = store.lock().expect("store poisoned");
        let terminal = terminal(&db, &handover.terminal_id)?;
        db.mark_stop(
            &terminal.id,
            terminal.generation,
            "cut_turn_restore_failed",
            now(),
        )
        .map_err(store_failure)?;
        let role = live_role(&db, &handover.role_id)?;
        let project = role_project_record(&db, &role.project_id)?;
        (role, project)
    };
    service
        .pty
        .stays_down(service, store, &handover.terminal_id);
    service.notifications.cut_turn_stopped(
        service,
        (&project.name, role.shown_title()),
        (&handover.terminal_id, &project.id),
        handover.request.to.client,
    );
    Ok(())
}

fn record_block(db: &Store, block: &AccountMoveBlocked, at: i64) -> Result<()> {
    if let Some(prior) = db
        .active_move_block(&block.terminal_id)
        .map_err(store_failure)?
    {
        db.clear_move_block(&prior.terminal_id, at)
            .map_err(store_failure)?;
    }
    db.record_move_block_with_letter(
        block,
        block.role_id.as_deref().ok_or_else(internal)?,
        at,
        &MoveLetter::default(),
    )
    .map_err(store_failure)
}

pub(crate) fn restored_cut(
    db: &Store,
    role: &str,
    terminal: &str,
    generation: u64,
) -> std::result::Result<Option<HandoverRecord>, crate::store::StoreError> {
    Ok(db.latest_handover(role)?.filter(|row| {
        row.terminal_id == terminal && row.request.cut_restored_generation == Some(generation)
    }))
}

/// A generation that began another turn belongs to the role's ordinary recovery policy.
pub(crate) fn waiting_cut(
    db: &Store,
    role: &str,
    terminal: &str,
    generation: u64,
) -> std::result::Result<Option<HandoverRecord>, crate::store::StoreError> {
    let Some(cut) = restored_cut(db, role, terminal, generation)? else {
        return Ok(None);
    };
    let waiting = db
        .claude_generation(terminal, generation)?
        .is_some_and(|past| {
            !past.began_turn()
                && past.carried_limit.as_ref().is_some_and(|limit| {
                    limit.generation == cut.request.cut_generation(cut.from_generation)
                        && !limit.by_person
                })
        });
    Ok(waiting.then_some(cut))
}

pub(crate) fn reset_enabled(
    db: &Store,
    row: &HandoverRecord,
    generation: u64,
) -> std::result::Result<bool, crate::store::StoreError> {
    Ok(!row.request.cut_reset_attempted
        && waiting_cut(db, &row.role_id, &row.terminal_id, generation)?.is_some()
        && reset_consent(db, row, generation)?)
}

fn reset_consent(
    db: &Store,
    row: &HandoverRecord,
    generation: u64,
) -> std::result::Result<bool, crate::store::StoreError> {
    let Some(tab) = db.terminal(&row.terminal_id)? else {
        return Ok(false);
    };
    let Some(project) = tab.project_id.as_deref() else {
        return Ok(false);
    };
    let plan = db.project_account_plan(project)?;
    Ok(tab.generation == generation
        && tab.closed_at.is_none()
        && plan.mode == crate::store::account_plan::AccountPlanMode::Managed
        && plan.plan.auto_move
        && db.recovery_mark(&tab.id, generation)?.stop.is_none())
}

pub(crate) fn planned_reset(
    db: &Store,
    role: &str,
    tab: &str,
    generation: u64,
    adapter: &Generation,
) -> std::result::Result<Option<i64>, crate::store::StoreError> {
    if adapter.binding.state != AdapterState::AtLimit {
        return Ok(None);
    }
    let Some(carried) = adapter.carried().filter(|carried| !carried.by_person) else {
        return Ok(None);
    };
    let Some(row) = restored_cut(db, role, tab, generation)? else {
        return Ok(None);
    };
    let policy = db.recovery_policy(role)?;
    let own_authority = !policy.is_some_and(|policy| {
        matches!(
            policy.authority,
            crate::wire::agents::RecoveryAuthority::Duty
                | crate::wire::agents::RecoveryAuthority::Outside
        )
    });
    if own_authority && reset_enabled(db, &row, generation)? {
        Ok(carried.resets_at)
    } else {
        Ok(None)
    }
}

pub(crate) fn reset_failed(
    service: &Arc<Service>,
    store: &SharedStore,
    role: &str,
    terminal_id: &str,
    generation: u64,
) -> Result<()> {
    if service.pty.check_stopping().is_err() || service.window_close_pending() {
        return Ok(());
    }
    let (role, project, down) = {
        let mut db = store.lock().expect("store poisoned");
        let Some(mut row) = restored_cut(&db, role, terminal_id, generation)
            .map_err(store_failure)?
            .filter(|row| row.request.cut_reset_attempted && !row.request.cut_reset_notified)
        else {
            return Ok(());
        };
        let terminal = terminal(&db, terminal_id)?;
        if db
            .recovery_mark(terminal_id, generation)
            .map_err(store_failure)?
            .stop
            .is_some()
            || terminal.closed_at.is_some()
        {
            return Ok(());
        }
        let role = live_role(&db, role)?;
        let project = role_project_record(&db, &role.project_id)?;
        row.request.cut_reset_notified = true;
        db.apply(&[Change::PutHandover(&row)])
            .map_err(store_failure)?;
        let down = !matches!(terminal.state, State::Running | State::Starting);
        if down {
            db.mark_stop(
                terminal_id,
                terminal.generation,
                "cut_turn_reset_failed",
                now(),
            )
            .map_err(store_failure)?;
        }
        (role, project, down)
    };
    if down {
        service.pty.stays_down(service, store, terminal_id);
    }
    service.notifications.cut_turn_reset_failed(
        service,
        (&project.name, role.shown_title()),
        (terminal_id, &project.id),
    );
    Ok(())
}

fn recover_reset(
    service: &Arc<Service>,
    store: &SharedStore,
    row: &mut HandoverRecord,
) -> Result<()> {
    let Some(generation) = row.request.cut_restored_generation else {
        return Ok(());
    };
    let eligible = {
        let db = store.lock().expect("store poisoned");
        let tab = terminal(&db, &row.terminal_id)?;
        tab.generation == generation
            && tab.closed_at.is_none()
            && waiting_cut(&db, &row.role_id, &row.terminal_id, generation)
                .map_err(store_failure)?
                .is_some()
            && db
                .recovery_mark(&tab.id, generation)
                .map_err(store_failure)?
                .stop
                .is_none()
            && db
                .generation(&tab.id, generation)
                .map_err(store_failure)?
                .is_some_and(|ended| {
                    matches!(
                        ended.end_reason,
                        Some(EndReason::CoreCrash | EndReason::Reboot | EndReason::CoreStop)
                    )
                })
    };
    if !eligible {
        return Ok(());
    }
    if row.request.cut_reset_attempted {
        return reset_failed(service, store, &row.role_id, &row.terminal_id, generation);
    }
    let interrupted = failure(
        ErrorCode::SpawnFailed,
        "The core stopped while Claude Code waited for its limit",
    );
    match resume_source(service, store, row, &interrupted) {
        Ok(Some(tab)) => {
            let db = store.lock().expect("store poisoned");
            service.pty.publish_updated(service, &db, tab)?;
        }
        Ok(None) => {}
        Err(_) if service.pty.check_stopping().is_err() || service.window_close_pending() => {}
        Err(_) => {
            row.request.cut_reset_attempted = true;
            store
                .lock()
                .expect("store poisoned")
                .apply(&[Change::PutHandover(row)])
                .map_err(store_failure)?;
            reset_failed(service, store, &row.role_id, &row.terminal_id, generation)?;
        }
    }
    Ok(())
}

/// An explicit application stop owns the affected generations, including the gap with no PTY.
pub(crate) fn mark_close(db: &Store) -> std::result::Result<(), crate::store::StoreError> {
    for row in db.all_handovers()? {
        let at = now();
        if pending(&row) {
            db.mark_stop(&row.terminal_id, row.from_generation, "window_close", at)?;
            if let Some(to) = row.to_generation {
                db.mark_stop(&row.terminal_id, to, "window_close", at)?;
            }
        }
        if let Some(generation) = row.request.cut_restored_generation
            && db
                .terminal(&row.terminal_id)?
                .is_some_and(|tab| tab.generation == generation)
            && db
                .recovery_mark(&row.terminal_id, generation)?
                .stop
                .is_none()
        {
            db.mark_stop(&row.terminal_id, generation, "window_close", at)?;
        }
    }
    Ok(())
}

/// Startup has already stopped or accounted for every surviving process and reconciles this cut
/// before the general recovery writer can choose what to do with the tab.
pub(crate) fn recover(service: &Arc<Service>, store: &SharedStore) -> Result<()> {
    let rows = store
        .lock()
        .expect("store poisoned")
        .all_handovers()
        .map_err(store_failure)?;
    for mut row in rows {
        if !pending(&row) {
            recover_reset(service, store, &mut row)?;
            continue;
        }
        let interrupted = failure(
            ErrorCode::SpawnFailed,
            "The core stopped before the new program began work",
        );
        if outgoing_stopped(store, &row)? {
            rollback(service, store, &mut row, &interrupted)?;
        } else {
            settle_rollback(service, store, &mut row, &interrupted, None)?;
        }
    }
    Ok(())
}
