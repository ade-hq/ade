//! The plan's checked handover of the original turn when its limit has no date.

use std::collections::BTreeSet;

use super::{
    handovers::{ManagedHandover, ManagedSource},
    managed_plan::{self, MoveBilling},
    roles::live_role,
    *,
};
use crate::{
    accounts::{
        billing_route::{self, AntigravityRefusal},
        extra_usage::{UndatedBilling, UndatedMove, UndatedStop},
    },
    claude::Generation,
    store::{
        AccountRecord, HandoverRecord, MoveLetter, StoreError, UNDATED_LIMIT_HANDOFF_MS,
        UndatedLimitWait,
    },
    supervisor::timestamp,
    wire::accounts::{
        AccountMoveBlocked, AccountMoveEvidence, AccountMoveSkip, MoveSignal, MoveSkipExplanation,
        MoveSkipReason,
    },
};

const UNDATED_REFUSAL: &str = "Claude Code stopped at a usage limit without a reset date";

pub(in crate::pty) fn clear_refusal(
    db: &Store,
    terminal: &str,
    account: &str,
) -> std::result::Result<(), StoreError> {
    if db.active_move_block(terminal)?.is_some_and(|block| {
        block.from_account_id == account
            && block.evidence.signal == MoveSignal::ClaudeCutTurnHandover
            && block.evidence.detail == UNDATED_REFUSAL
    }) {
        db.clear_move_block(terminal, now())?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Source {
    pub(super) stop: UndatedStop,
    pub(super) input: Option<i64>,
    pub(super) running: bool,
}

pub(in crate::pty) fn waits_with_reset_off(
    db: &Store,
    tab: &TerminalRecord,
    wait: &UndatedLimitWait,
) -> std::result::Result<bool, StoreError> {
    Ok(matches!(tab.state, State::Exited | State::Lost)
        && tab.generation == wait.generation
        && db.ended_undated_cut_with_recovery_off(
            &tab.id,
            tab.generation,
            wait.since,
            &wait.role,
        )?
        && db.recovery_mark(&tab.id, tab.generation)?.stop.is_none())
}

pub(in crate::pty) fn may_check(
    db: &Store,
    wait: &UndatedLimitWait,
) -> std::result::Result<bool, StoreError> {
    let Some(tab) = db.terminal(&wait.terminal)? else {
        return Ok(false);
    };
    #[cfg(test)]
    if std::env::var_os("ADE_1061_TRACE").is_some() {
        eprintln!(
            "undated eligibility generation={} since={} state={:?} closed={} plan={:?} person_stop={:?} return_stop={:?} reset_off={:?}",
            tab.generation,
            wait.since,
            tab.state,
            tab.closed_at.is_some(),
            db.moves_by_itself(&wait.project),
            db.recovery_mark(&tab.id, tab.generation)
                .map(|mark| mark.stop.is_some()),
            db.return_stop(&tab.id, tab.generation)
                .map(|stop| stop.is_some()),
            waits_with_reset_off(db, &tab, wait)
        );
    }
    if tab.closed_at.is_some()
        || !db.moves_by_itself(&wait.project)?
        || db.recovery_mark(&tab.id, tab.generation)?.stop.is_some()
        || db.return_stop(&tab.id, tab.generation)?.is_some()
        || waits_with_reset_off(db, &tab, wait)?
    {
        return Ok(false);
    }
    let Some(row) = db
        .latest_handover(&wait.role)?
        .filter(|row| row.terminal_id == tab.id && row.request.undated_cut == Some(wait.stop()))
    else {
        return Ok(true);
    };
    // An already-ended source stays eligible if the failed move started neither program.
    Ok(row.request.cut_rollback_settled
        && row.to_generation.is_none()
        && row.request.cut_restored_generation.is_none()
        && tab.generation == row.from_generation
        && (row.request.undated_cut_from_ended
            || db
                .claude_generation(&tab.id, tab.generation)?
                .is_some_and(|source| !source.stopped_by_plan())))
}

/// Keep the exact stop, account and generation through selection, the preflight and the stop.
pub(super) fn stands(
    db: &Store,
    tab: &TerminalRecord,
    adapter: &Generation,
    process: Option<&Running>,
    expected: Source,
) -> Result<bool> {
    if adapter.binding.client != crate::wire::accounts::AccountClient::ClaudeCode
        || adapter.binding.session.verification != AdapterVerification::Verified
        || adapter.binding.session.id.is_none()
        || adapter.generation != tab.generation
        || tab.closed_at.is_some()
        || tab.project_id.is_none()
    {
        return Ok(false);
    }
    let Some((_, limit)) = db
        .undated_limit(&tab.id, tab.generation)
        .map_err(store_failure)?
    else {
        return Ok(false);
    };
    if limit.by_person
        || limit.generation != expected.stop.generation
        || limit.since != expected.stop.since
        || db
            .recovery_mark(&tab.id, tab.generation)
            .map_err(store_failure)?
            .stop
            .is_some()
        || db
            .return_stop(&tab.id, tab.generation)
            .map_err(store_failure)?
            .is_some()
    {
        return Ok(false);
    }
    let Some(original) = db
        .claude_generation(&tab.id, limit.generation)
        .map_err(store_failure)?
    else {
        return Ok(false);
    };
    // An undated idle reading or model-list refusal is not an interrupted Claude turn.
    Ok(match process {
        Some(process) if expected.running && process.generation == tab.generation => {
            let writer = &process.writer;
            original.limit_stop.is_some()
                && writer.last_write() == expected.input
                && expected
                    .input
                    .is_none_or(|input| input <= expected.stop.since)
                && !writer.line_stands()
                && !writer.message_queued()
                && !original.person_chose_at_limit(writer.typed())
        }
        None if !expected.running && matches!(tab.state, State::Exited | State::Lost) => {
            original.ended_at_undated_cut == Some(limit.since)
                && db
                    .limit_reset_recovery_on(&original.binding.role_id)
                    .map_err(store_failure)?
                && db
                    .generation(&tab.id, tab.generation)
                    .map_err(store_failure)?
                    .is_some_and(|row| row.ended_at.is_some() && row.survivors == Survivors::None)
        }
        _ => false,
    })
}

pub(super) fn before_stop(
    service: &Service,
    db: &Store,
    row: &HandoverRecord,
    pick: &managed_plan::Pick,
) -> Result<()> {
    service.pty.check_stopping()?;
    let Some(stop) = row.request.undated_cut else {
        return Err(internal());
    };
    let tab = terminal(db, &row.terminal_id)?;
    if service.window_close_pending()
        || tab.generation != row.from_generation
        || tab.closed_at.is_some()
        || !db
            .moves_by_itself(tab.project_id.as_deref().ok_or_else(internal)?)
            .map_err(store_failure)?
        || (row.request.undated_cut_from_ended
            && !db
                .limit_reset_recovery_on(&row.role_id)
                .map_err(store_failure)?)
        || db
            .recovery_mark(&tab.id, tab.generation)
            .map_err(store_failure)?
            .stop
            .is_some()
        || db
            .return_stop(&tab.id, tab.generation)
            .map_err(store_failure)?
            .is_some()
        || db
            .undated_limit(&tab.id, tab.generation)
            .map_err(store_failure)?
            .is_none_or(|(account, limit)| {
                Some(&account) != row.request.from.account_id.as_ref()
                    || limit.by_person
                    || limit.generation != stop.generation
                    || limit.since != stop.since
            })
    {
        return Err(super::handovers::stale());
    }
    let account = pick.recheck_admitted(service, db, None)?;
    limit_handover::check_charges(service, &account)
}

pub(in crate::pty) fn attempt(
    service: &Arc<Service>,
    store: &SharedStore,
    wait: &UndatedLimitWait,
    claim: UndatedMove,
    at: i64,
) -> Result<()> {
    #[cfg(test)]
    let trace = std::env::var_os("ADE_1061_TRACE").is_some();
    service.pty.check_stopping()?;
    if service.window_close_pending() {
        return Ok(());
    }
    let (row, role, source, plan, mut excluded, allowed, unchanged) = {
        let db = store.lock().expect("store poisoned");
        let Some(tab) = db.terminal(&wait.terminal).map_err(store_failure)? else {
            return Ok(());
        };
        let Some(plan) = managed_plan::read(&db, &wait.project)?.filter(|plan| plan.plan.auto_move)
        else {
            return Ok(());
        };
        let Some(adapter) = db
            .claude_generation(&tab.id, tab.generation)
            .map_err(store_failure)?
        else {
            return Ok(());
        };
        let session = service.pty.session(&tab)?;
        let process = session.running();
        let source = Source {
            stop: wait.stop(),
            input: process
                .as_ref()
                .and_then(|process| process.writer.last_write()),
            running: process.is_some(),
        };
        // The account's just-completed quota question can have released this stop.
        if !stands(&db, &tab, &adapter, process.as_deref(), source)? {
            #[cfg(test)]
            if trace {
                eprintln!(
                    "undated source no longer stands generation={} since={} state={:?} binding={:?} original_limit_stop={} input={:?} undated={:?}",
                    tab.generation,
                    wait.since,
                    tab.state,
                    adapter.binding.state,
                    adapter.limit_stop.is_some(),
                    source.input,
                    db.undated_limit(&tab.id, tab.generation)
                        .map(|stop| stop.is_some())
                );
            }
            return Ok(());
        }
        let role = live_role(&db, &wait.role)?;
        let (_, allowed) = limit_handover::candidates(&db, &plan)?;
        let accounts = db.with_accounts(plan.plan.clone()).map_err(store_failure)?;
        let mut excluded: BTreeSet<_> = crate::accounts::gate::managed::entries(&accounts)
            .filter(|(id, _)| !allowed.contains(*id))
            .map(|(id, _)| id.to_owned())
            .collect();
        let mut unchanged = BTreeSet::new();
        for (id, refusal) in &claim.billing {
            if db
                .account(id)
                .map_err(store_failure)?
                .as_ref()
                .is_some_and(|row| {
                    billing_evidence(service, row, tab.cwd_canonical.as_path(), refusal.payer)
                        == refusal.evidence
                })
            {
                unchanged.insert(id.clone());
            }
        }
        excluded.extend(unchanged.iter().cloned());
        (tab, role, source, plan, excluded, allowed, unchanged)
    };

    #[cfg(test)]
    if trace {
        eprintln!(
            "undated look source={} at={at} allowed={allowed:?} excluded={excluded:?} unchanged={unchanged:?}",
            wait.account
        );
        trace_target_charges(
            service,
            store,
            &allowed,
            row.cwd_canonical.as_path(),
            "before pick",
        );
    }
    if allowed.is_subset(&excluded) {
        return Ok(());
    }
    let (kind, review) = managed_plan::active_route(store, &role)?;
    let (asked, mut request) = {
        let db = store.lock().expect("store poisoned");
        (
            managed_plan::history::Asked::core(&db, &role)?,
            managed_plan::successor(&db, &role, kind, &wait.account)?,
        )
    };
    let mut billing = MoveBilling::new();
    let mut skipped = Vec::new();
    let mut target_wait = None;
    while allowed.iter().any(|id| !excluded.contains(id)) {
        let mut limit_wait = None;
        let picked = managed_plan::choose_after_reset(
            service,
            store,
            plan.clone(),
            request.clone(),
            review.clone(),
            row.cwd_canonical.as_path(),
            (
                excluded.clone(),
                Some(asked.clone()),
                None,
                &mut billing,
                Some(&mut limit_wait),
            ),
        );
        #[cfg(test)]
        if trace {
            trace_target_charges(
                service,
                store,
                &allowed,
                row.cwd_canonical.as_path(),
                "after pick",
            );
        }
        let pick = match picked {
            Ok(pick) => pick,
            Err(error) if error.code == ErrorCode::NoAccount => {
                #[cfg(test)]
                if trace {
                    eprintln!(
                        "undated selection refused code={:?} reason={} excluded={excluded:?}",
                        error.code, error.details["reason"]
                    );
                    if let Some(items) = error.details["candidates"].as_array() {
                        for item in items {
                            eprintln!(
                                "undated candidate account={} reasons={}",
                                item["account_id"], item["reasons"]
                            );
                        }
                    }
                    if let Some(window) = &limit_wait {
                        eprintln!(
                            "undated reset account={} until={:?} dated={:?}",
                            window.account, window.until, window.dated_accounts
                        );
                    }
                }
                managed_plan::move_skips(
                    &error,
                    &excluded,
                    &BTreeSet::new(),
                    &billing,
                    &mut skipped,
                );
                target_wait = limit_wait;
                break;
            }
            Err(error) => return Err(error),
        };
        if managed_plan::start_fresh_on(&mut request, &pick) {
            continue;
        }
        let id = pick.selected.account_id.clone();
        let result = limit_handover::run(
            service,
            store,
            ManagedHandover {
                role_id: &role.id,
                generation: row.generation,
                source: ManagedSource::Undated(source),
                pick: Arc::new(pick),
                recovery: None,
                recovery_receipt: None,
                recovery_op_id: None,
            },
        );
        match result {
            Ok(_) => return Ok(()),
            Err(error) => {
                #[cfg(test)]
                if trace {
                    eprintln!(
                        "undated handover account={id} code={:?} reason={} skip_reason={} explanation={} account_detail={}",
                        error.code,
                        error.details["reason"],
                        error.details["skipped"]["reason"],
                        error.details["skipped"]["explanation"],
                        error.details["account_id"]
                    );
                }
                let db = store.lock().expect("store poisoned");
                let Some(tab) = db.terminal(&row.id).map_err(store_failure)? else {
                    return Ok(());
                };
                let session = service.pty.session(&tab)?;
                let Some(adapter) = db
                    .claude_generation(&tab.id, tab.generation)
                    .map_err(store_failure)?
                else {
                    return Ok(());
                };
                if !may_check(&db, wait).map_err(store_failure)?
                    || tab.generation != row.generation
                    || !stands(&db, &tab, &adapter, session.running().as_deref(), source)?
                {
                    return Ok(());
                }
                skipped.push(super::moves::skip_for(
                    &db,
                    id.clone(),
                    &error,
                    &mut billing,
                ));
                excluded.insert(id);
            }
        }
    }
    let db = store.lock().expect("store poisoned");
    let Some(tab) = db.terminal(&row.id).map_err(store_failure)? else {
        return Ok(());
    };
    let Some(adapter) = db
        .claude_generation(&tab.id, tab.generation)
        .map_err(store_failure)?
    else {
        return Ok(());
    };
    let session = service.pty.session(&tab)?;
    if service.window_close_pending()
        || tab.generation != row.generation
        || !may_check(&db, wait).map_err(store_failure)?
        || !stands(&db, &tab, &adapter, session.running().as_deref(), source)?
    {
        return Ok(());
    }
    let mut next = claim.clone();
    next.billing
        .retain(|id, _| unchanged.contains(id) && allowed.contains(id));
    // Skips continue to name a previously billed account while that same proof still stands.
    let prior = db
        .active_move_block(&row.id)
        .map_err(store_failure)?
        .filter(|block| {
            block.from_account_id == wait.account
                && block.evidence.signal == MoveSignal::ClaudeCutTurnHandover
                && block.evidence.detail == UNDATED_REFUSAL
        });
    if let Some(prior) = &prior {
        skipped.extend(
            prior
                .skipped
                .iter()
                .filter(|skip| next.billing.contains_key(&skip.account_id))
                .cloned(),
        );
    }
    managed_plan::name_causes(&db, &mut skipped)?;
    for skip in &skipped {
        let cwd = row.cwd_canonical.as_path();
        if !next.billing.contains_key(&skip.account_id)
            && let Some(account) = db.account(&skip.account_id).map_err(store_failure)?
            && let Some(payer) = billing_refusal(service, &account, cwd, skip)
        {
            next.billing.insert(
                skip.account_id.clone(),
                UndatedBilling {
                    payer,
                    evidence: billing_evidence(service, &account, cwd, payer),
                },
            );
        }
    }
    let reset = target_wait
        .and_then(|wait| {
            wait.until.filter(|_| {
                skipped.iter().all(|skip| {
                    next.billing.contains_key(&skip.account_id)
                        || !might_pass(skip)
                        || wait.dated_accounts.contains(&skip.account_id)
                })
            })
        })
        .filter(|reset| *reset > at);
    next.by_target_reset = reset.is_some();
    next.next_at = reset.unwrap_or(at.saturating_add(UNDATED_LIMIT_HANDOFF_MS));
    #[cfg(test)]
    if trace {
        eprintln!(
            "undated chosen slot={} target_reset={} skipped={skipped:?}",
            next.next_at, next.by_target_reset
        );
    }
    db.settle_undated_move(wait, &claim, next)
        .map_err(store_failure)?;
    if skipped.is_empty() {
        return Ok(());
    }
    let evidence = AccountMoveEvidence {
        signal: MoveSignal::ClaudeCutTurnHandover,
        detail: UNDATED_REFUSAL.into(),
        reading: db
            .account(&wait.account)
            .map_err(store_failure)?
            .and_then(|row| row.account.limits),
    };
    let block = AccountMoveBlocked {
        block_id: prior.as_ref().map_or_else(
            || Uuid::now_v7().to_string(),
            |block| block.block_id.clone(),
        ),
        terminal_id: row.id.clone(),
        role_id: Some(role.id.clone()),
        client: role.client,
        from_account_id: wait.account.clone(),
        evidence,
        skipped,
        created_at: prior
            .as_ref()
            .map_or_else(|| timestamp(at), |block| block.created_at.clone()),
    };
    let letter = MoveLetter {
        coverage: None,
        billing,
    };
    if prior.is_some() {
        db.update_move_block_with_letter(&block, &letter)
            .map_err(store_failure)?;
    } else {
        db.record_move_block_with_letter(&block, &role.id, at, &letter)
            .map_err(store_failure)?;
    }
    #[cfg(test)]
    if trace && let Ok(Some(saved)) = db.active_move_block(&row.id) {
        eprintln!("undated stored skips={:?}", saved.skipped);
    }
    service.hub.publish(
        SubscriptionData::AccountMoveBlocked { block },
        tab.project_id.clone(),
    );
    service.pty.publish_updated(service, &db, tab)
}

#[cfg(test)]
fn trace_target_charges(
    service: &Service,
    store: &SharedStore,
    allowed: &BTreeSet<String>,
    cwd: &Path,
    stage: &str,
) {
    let db = store.lock().expect("store poisoned");
    for id in allowed {
        if let Ok(Some(row)) = db.account(id) {
            eprintln!(
                "undated charges {stage} account={id} overage={:?} saved={:?} needs_read={} local_key={} asked={:?}",
                row.account.overage,
                row.charges.evidence.program,
                service.extra_charges_need_reading(&row),
                local_payer(service, &row, cwd).is_some(),
                db.limits_asked_at(id)
            );
        }
    }
}

/// A refused program can be asked at a later look. A locally blocked billing route can
/// be checked again without starting the program.
fn billing_refusal(
    service: &Service,
    row: &AccountRecord,
    cwd: &Path,
    skip: &AccountMoveSkip,
) -> Option<bool> {
    if matches!(
        skip.explanation,
        Some(MoveSkipExplanation::PaidKey { .. } | MoveSkipExplanation::AntigravityAdc)
    ) || local_payer(service, row, cwd).is_some()
    {
        Some(true)
    } else if skip.explanation == Some(MoveSkipExplanation::PossibleOverage)
        || (skip.reason == MoveSkipReason::Metered
            && row.account.overage == crate::wire::accounts::AccountOverage::Possible)
    {
        Some(false)
    } else {
        None
    }
}

fn local_payer(service: &Service, row: &AccountRecord, cwd: &Path) -> Option<serde_json::Value> {
    if row.account.client == crate::wire::accounts::AccountClient::Antigravity
        && billing_route::antigravity_settings(service, row) == Err(AntigravityRefusal::GoogleCloud)
    {
        return Some(json!("google_cloud"));
    }
    super::moves::paid_elsewhere(service, row, None, cwd)
        .filter(crate::wire::accounts::PaidElsewhere::is_key)
        .map(|payer| json!(payer))
}

fn might_pass(skip: &AccountMoveSkip) -> bool {
    !matches!(
        skip.explanation,
        Some(MoveSkipExplanation::ModelUnavailable | MoveSkipExplanation::AntigravityVersion)
    )
}

fn billing_evidence(
    service: &Service,
    row: &AccountRecord,
    cwd: &Path,
    payer: bool,
) -> serde_json::Value {
    let account = &row.account;
    let charges = (!payer).then(|| {
        json!([
            account.overage,
            row.charges
                .evidence
                .program
                .map(|answer| (answer.source, answer.answer)),
            row.charges.contradicted,
            account
                .extra_charges
                .as_ref()
                .and_then(|answer| answer.codex_top_up),
            account.overage == crate::wire::accounts::AccountOverage::None
                && !service.extra_charges_need_reading(row),
        ])
    });
    json!([
        account.kind,
        account.sign_in.state,
        account.sign_in.method,
        account.sign_in.identity,
        account.sign_in.plan,
        account.antigravity_google_cloud,
        payer.then(|| local_payer(service, row, cwd)),
        (!payer && row.account.client == crate::wire::accounts::AccountClient::Antigravity)
            .then(|| billing_route::antigravity_settings(service, row)
                == Err(AntigravityRefusal::ExtraCharges)),
        charges,
    ])
}
