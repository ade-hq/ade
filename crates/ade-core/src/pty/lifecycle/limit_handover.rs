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
    store::HandoverRecord,
    wire::{
        accounts::{
            AccountMoveBlocked, AccountMoveEvidence, MoveSignal, MoveSkipReason,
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
    row.request.cut_limit.is_some()
        && !row.request.cut_rollback_settled
        && !matches!(row.phase, Phase::Done | Phase::Cancelled)
}

/// Persist the obligation to restore before the existing handover stops the source.
pub(super) fn record_cut(
    db: &Store,
    args: &ManagedHandover<'_>,
    source: &Generation,
    process: Option<&Running>,
    mut row: HandoverRecord,
) -> Result<HandoverRecord> {
    if matches!(args.source, ManagedSource::Prompt(key) if key.may_wait)
        && row.request.from.client != row.request.to.client
    {
        let checked = (|| {
            let account = &args.pick.selected.account_id;
            let reset = reset(source)
                .filter(|reset| reset.saturating_sub(now()) >= MIN_REMAINING_MS)
                .ok_or_else(|| {
                    crate::accounts::moves::skipped(account, MoveSkipReason::ResetSoon)
                })?;
            if !target(row.request.to.client) {
                return Err(super::managed_plan::billing_unverified(account));
            }
            let account = db
                .account(account)
                .map_err(store_failure)?
                .ok_or_else(internal)?;
            if let Some(refusal) = metered_refusal(&account) {
                return Err(refusal);
            }
            Ok(reset)
        })();
        match checked {
            Ok(reset) => row.request.cut_limit = Some(reset),
            Err(cause) => {
                if let Some(process) = process {
                    process.writer.release_handover_hold();
                }
                return Err(cause);
            }
        }
    }
    Ok(row)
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
                && row.request.to.account_id.as_deref() == Some(target.as_str())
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
        settle_rollback(service, store, &mut row, &failure, false)?;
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
    if service.pty.check_stopping().is_err() {
        return Ok(());
    }
    match restored {
        Ok(Some(terminal)) => {
            settle_rollback(service, store, record, cause, true)?;
            let db = store.lock().expect("store poisoned");
            service.pty.publish_updated(service, &db, terminal)?;
        }
        Ok(None) => settle_rollback(service, store, record, cause, false)?,
        Err(error) => {
            settle_rollback(service, store, record, &error, false)?;
            notify_stopped(service, store, record)?;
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
        live_role(&db, &record.role_id)?.project_id
    };
    let operations = service.pty.project_role_operations(&project_id);
    let _order = operations.lock().expect("role operations poisoned");
    let turn = repository_turn(service, store, &project_id)?;
    let row = terminal(&store.lock().expect("store poisoned"), &record.terminal_id)?;
    let session = service.pty.session(&row)?;
    let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
    let current = {
        let mut db = store.lock().expect("store poisoned");
        let row = terminal(&db, &record.terminal_id)?;
        let Some(mut handover) = db
            .handover(&record.id)
            .map_err(store_failure)?
            .filter(pending)
        else {
            return Ok(None);
        };
        if (row.generation != record.from_generation
            && Some(row.generation) != record.to_generation)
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
        row.generation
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
            managed: None,
            account_id: Some(&account.account.id),
            registered_role: false,
            prompt: None,
            resume: Some(&source.binding.session),
            gated: false,
            gates_judged: false,
            gates: Gates::Strict,
            codex_rights: None,
        },
    )?;
    if !super::moves::pin_plan_billing_route(
        service,
        &account,
        &mut launch.plan,
        CodexBilling::New,
        false,
    ) {
        return Err(super::managed_plan::billing_unverified(&account.account.id));
    }
    launch.rollback = true;
    launch.non_metered = true;
    launch.saves_account = false;
    launch.sandbox = sandbox;
    launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
    service
        .pty
        .launch_role(service, store, None, &session, (launch, turn), true)?;
    terminal(&store.lock().expect("store poisoned"), &record.terminal_id).map(Some)
}

fn settle_rollback(
    service: &Service,
    store: &SharedStore,
    row: &mut HandoverRecord,
    cause: &Failure,
    restored: bool,
) -> Result<()> {
    let mut db = store.lock().expect("store poisoned");
    *row = db
        .handover(&row.id)
        .map_err(store_failure)?
        .ok_or_else(internal)?;
    if !pending(row) {
        return Ok(());
    }
    row.request.cut_rollback_settled = true;
    handovers::fail(row, cause);
    db.apply(&[Change::PutHandover(row)])
        .map_err(store_failure)?;
    handovers::cleanup(service, row);
    if restored {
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
                signal: MoveSignal::ClaudeCutTurnHandover,
                detail: "The successor stopped before it began work".into(),
                reading: None,
            },
            skipped: vec![super::moves::skip_for(
                target.clone(),
                &crate::accounts::moves::skipped(&target, MoveSkipReason::SuccessorDidNotStart),
            )],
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
    Ok(())
}

fn notify_stopped(
    service: &Arc<Service>,
    store: &SharedStore,
    handover: &HandoverRecord,
) -> Result<()> {
    let (role, project) = {
        let db = store.lock().expect("store poisoned");
        let role = live_role(&db, &handover.role_id)?;
        let project = role_project_record(&db, &role.project_id)?;
        (role, project)
    };
    let after = service
        .pty
        .told_down(service, store, &handover.terminal_id, false);
    service.notifications.agent_stopped(
        service,
        (&project.name, role.shown_title()),
        (&handover.terminal_id, &project.id),
        &crate::notifications::Stopped::CutTurnHandover,
        &after,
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
    db.record_move_block(block, block.role_id.as_deref().ok_or_else(internal)?, at)
        .map_err(store_failure)
}

/// Startup has already stopped or accounted for every surviving process and reconciles this cut
/// before the general recovery writer can choose what to do with the tab.
pub(crate) fn recover(service: &Arc<Service>, store: &SharedStore) -> Result<()> {
    let rows = store
        .lock()
        .expect("store poisoned")
        .all_handovers()
        .map_err(store_failure)?;
    for mut row in rows.into_iter().filter(pending) {
        let interrupted = failure(
            ErrorCode::SpawnFailed,
            "The core stopped before the new program began work",
        );
        if outgoing_stopped(store, &row)? {
            rollback(service, store, &mut row, &interrupted)?;
        } else {
            settle_rollback(service, store, &mut row, &interrupted, false)?;
        }
    }
    Ok(())
}
