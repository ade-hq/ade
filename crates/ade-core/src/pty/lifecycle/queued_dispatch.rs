use super::{
    Manager, Result, Service, SharedStore, Store, codex_rights, json, now,
    roles::{
        self, AntigravityPreflight, LaunchOptions, PayerApproval, TaskStart,
        roles_approval::resume_source,
    },
    store_failure,
};
use crate::{
    accounts::gate::{Gates, VENDOR_UNKNOWN, allows_paid_work, asked_refusal, can_ask_limits},
    control::approvals::Request as ApprovalRequest,
    ipc::{Caller, receipts},
    pty::{Session, brought_back::waits_for_a_person},
    store::{
        AccountRecord, Change, GenerationState, TerminalRecord,
        tasks::{NewMail, dispatch_queue::QueuedDispatch},
    },
    strictness,
    tasks::{
        self, chain, dispatch_queue,
        independence::{Authors, Pool},
        record, returns, reviews,
    },
    wire::{
        accounts::MoveOutcome,
        agents::{AdapterRole, AdapterSession},
        common::{ErrorCode, Principal},
        tasks::{
            TaskActor, TaskAssignArgs, TaskDispatchPurpose, TaskDispatchQueueReason,
            TaskDispatchQueueState, TaskMailKind, TaskMailbox, TaskSubject,
        },
        terminals::{State, Survivors},
    },
};
use serde_json::Value;
use std::{
    sync::{Arc, Weak, atomic::Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;

/// How often a queued task is tried while a client has not answered a sign-in or billing
/// check. Then the one who gave the task is told, as after any other refusal.
const ASKED_AT_MOST: u32 = 10;
/// In delays of a failed recovery attempt: a minute between two tries.
const ASK_AGAIN_AFTER: i64 = 6;

/// The same between two tries of a letter that waits for room: one minute, five, then each fifteen.
const ROOM_AGAIN_AFTER: [i64; 3] = [6, 30, 90];

/// A queued task whose client gave no answer, or whose account has no known room.
#[derive(Clone, Copy)]
pub(in crate::pty) struct Unanswered {
    times: u32,
    /// How often in a row the account's limit held it.
    at_limit: usize,
    tried_at: Instant,
    again_at: Instant,
}

enum Follow {
    Same,
    Deferred,
    Rebound,
    Settled,
}

pub(crate) async fn watch(service: Weak<Service>) {
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let Some(service) = service.upgrade() else {
            break;
        };
        if tokio::task::spawn_blocking(move || service.pty.advance_dispatches(&service))
            .await
            .is_err()
        {
            break;
        }
    }
}

impl Manager {
    #[cfg(test)]
    pub(crate) fn park_before_dispatch_pass(
        &self,
        task: &str,
    ) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{task}/dispatch-before"))
    }

    #[cfg(test)]
    pub(crate) fn park_after_dispatch_pass(&self, op: &str) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{op}/dispatch-after"))
    }

    pub(in crate::pty) fn idle_dispatch_account_allowed(
        &self,
        service: &Service,
        store: &Store,
        principal: &Principal,
        (row, role): (&TerminalRecord, &AdapterRole),
        binding: &AdapterSession,
        metered: Option<&str>,
    ) -> Result<bool> {
        // A task that a person gives puts the agent to work, as a message does.
        if !super::managed_plan::is_person(principal)
            && let Some(adapter) = store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?
            && waits_for_a_person(service, store, &row.id, &adapter).is_some()
        {
            return Ok(false);
        }
        let Some(plan) = super::managed_plan::read(store, &role.project_id)? else {
            return Ok(true);
        };
        let project = roles::role_project_record(store, &role.project_id)?;
        if project.origin == crate::wire::projects::ProjectOrigin::Sandbox {
            return Ok(true);
        }
        let Some(account_id) = resume_source(store, row, binding)? else {
            return Ok(true);
        };
        if store
            .role_choice(&role.id)
            .map_err(store_failure)?
            .is_some_and(|(client, account)| client == binding.client && account == account_id)
        {
            return Ok(true);
        }
        let account = store.account(&account_id).map_err(store_failure)?;
        // A bare resume through the plan only keeps an unchosen source when the
        // plan includes it and permits its billing. Dispatch keeps the conversation
        // on its source, so leave the assignment as mail when that source is excluded.
        Ok(
            crate::accounts::gate::managed::entry(&plan.plan, &account_id).is_some()
                && account.is_some_and(|row| {
                    metered == Some(account_id.as_str())
                        || crate::accounts::moves::metered_refusal(&row).is_none()
                }),
        )
    }

    fn advance_dispatches(&self, service: &Arc<Service>) {
        if self.check_stopping().is_err() || service.window_close_pending() {
            return;
        }
        let Some(shared) = service.store_handle() else {
            return;
        };
        let Ok(ids) = shared.lock().expect("store poisoned").queued_dispatch_ids() else {
            return;
        };
        let mut unanswered = self.unanswered.lock().expect("unanswered poisoned");
        unanswered.retain(|id, _| ids.contains(id));
        let mut seen = self.seen_dispatches.lock().expect("dispatches poisoned");
        seen.retain(|id, _| ids.contains(id));
        for id in ids {
            let asked = unanswered.get(&id).copied();
            #[cfg(test)]
            if wake_trace_enabled() {
                eprintln!(
                    "ADE1170 wake queue_visit op={id} at={} counted={}",
                    now(),
                    asked.map_or(0, |asked| asked.times),
                );
            }
            let early = asked.filter(|asked: &Unanswered| Instant::now() < asked.again_at);
            let retry = |times: i64| {
                let pause = service.recovery.retry_ms.saturating_mul(times);
                Duration::from_millis(pause.unsigned_abs())
            };
            let entry = {
                let store = shared.lock().expect("store poisoned");
                let Ok(Some(entry)) = store.queued_dispatch(&id) else {
                    continue;
                };
                match store.running_move(&entry.view.target_role_id) {
                    Ok(None) => entry,
                    _ => {
                        #[cfg(test)]
                        wake_trace(&entry, "visit_skip_move", format_args!(""));
                        continue;
                    }
                }
            };
            let held = entry.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson);
            if !held && early.is_some_and(|asked| asked.at_limit == 0) {
                continue;
            }
            let has_stop = shared
                .lock()
                .expect("store poisoned")
                .person_stop(&entry.view.target_role_id)
                .map_or(true, |stop| stop.is_some());
            if !has_stop && (entry.view.error.is_some() || held) {
                match self.follow(service, &shared, &entry) {
                    Ok(Follow::Same) => {}
                    Ok(Follow::Deferred) => {
                        #[cfg(test)]
                        wake_trace(&entry, "visit_skip_follow", format_args!(""));
                        continue;
                    }
                    Ok(Follow::Rebound) => {
                        #[cfg(test)]
                        wake_trace(&entry, "visit_rebound", format_args!(""));
                        seen.remove(&id);
                        continue;
                    }
                    Ok(Follow::Settled) => {
                        unanswered.remove(&id);
                        seen.remove(&id);
                        continue;
                    }
                    Err(error) => {
                        let mut store = shared.lock().expect("store poisoned");
                        if settle(service, &mut store, &entry, error).is_err() {
                            service.trace("dispatch_queue.settlement_failed");
                        }
                        continue;
                    }
                }
            }
            if !held
                && let Some(asked) = early
                && (asked.tried_at.elapsed() < retry(1)
                    || !limit_has_ended(service, &shared, &entry))
            {
                continue;
            }
            // A stop or a removal since the first pass wins over the next one. Not so while the task
            // waits for the person's approval, which is the later word, or for this agent's own end,
            // which the stop brings: such a pass keeps no first reading.
            let first = seen.entry(id.clone()).or_default();
            if held {
                *first = roles::First::default();
            }
            let limit_retry_due = early.is_none() && asked.is_some_and(|asked| asked.at_limit > 0);
            #[cfg(test)]
            self.pass_gate(&format!("{}/dispatch-before", entry.view.task_id));
            if let Err(error) =
                self.resume_dispatch(service, &shared, &entry, first, limit_retry_due)
            {
                #[cfg(test)]
                wake_trace_fault(&entry, "resume_error", &error);
                if error.code == ErrorCode::ApprovalRequired {
                    // The approval is a later word than a stop until then.
                    *first = roles::First::default();
                }
                if error.code == ErrorCode::Conflict
                    && error.details.get("state").and_then(Value::as_str) == Some("moving")
                {
                    continue;
                }
                if roles::changed_while_asked(&error) {
                    // The next pass takes the agent as it is then.
                    #[cfg(test)]
                    self.pass_choice();
                    continue;
                }
                if held_by_limit(&error) {
                    let at_limit = asked.map_or(1, |asked| asked.at_limit + 1);
                    let step = at_limit.min(ROOM_AGAIN_AFTER.len()) - 1;
                    let tried_at = Instant::now();
                    unanswered.insert(
                        id,
                        Unanswered {
                            times: 0,
                            at_limit,
                            tried_at,
                            again_at: tried_at + retry(ROOM_AGAIN_AFTER[step]),
                        },
                    );
                    let mut store = shared.lock().expect("store poisoned");
                    if wait_for_room(service, &mut store, &entry, error).is_err() {
                        service.trace("dispatch_queue.settlement_failed");
                    }
                    continue;
                }
                let times = asked.map_or(1, |asked| asked.times + 1);
                let silent = codex_rights::unanswered(&error)
                    || super::managed_plan::is_payer_unanswered(&error)
                    || error.details.get("reason").and_then(Value::as_str)
                        == Some(
                            crate::accounts::billing_route::AntigravityRefusal::SubscriptionUnverified
                                .reason(),
                        );
                #[cfg(test)]
                wake_trace(
                    &entry,
                    "retry_decision",
                    format_args!("silent={silent} tried={times} limit={ASKED_AT_MOST}"),
                );
                if silent && times < ASKED_AT_MOST {
                    let tried_at = Instant::now();
                    unanswered.insert(
                        id,
                        Unanswered {
                            times,
                            at_limit: 0,
                            tried_at,
                            again_at: tried_at + retry(ASK_AGAIN_AFTER),
                        },
                    );
                    #[cfg(test)]
                    self.pass_choice();
                    continue;
                }
                let mut store = shared.lock().expect("store poisoned");
                if settle(service, &mut store, &entry, error).is_err() {
                    service.trace("dispatch_queue.settlement_failed");
                }
            }
            #[cfg(test)]
            self.pass_gate(&format!("{}/dispatch-after", entry.view.op_id));
        }
    }

    fn resume_dispatch(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
        first: &mut roles::First,
        limit_retry_due: bool,
    ) -> Result<()> {
        let ended_since = |_| chain::conflict("changed");
        let receipt = receipts::request(
            &entry.principal,
            service.status_data().core.instance_id,
            "task.dispatch",
            &Uuid::now_v7().to_string(),
            &crate::ipc::object(
                json!({"queue": entry.view.op_id, "revision": entry.approval_revision}),
            ),
        )?;
        let approval_request = ApprovalRequest::for_receipt(&receipt.request, None);
        let stop = {
            let store = shared.lock().expect("store poisoned");
            store
                .person_stop(&entry.view.target_role_id)
                .map_err(store_failure)?
                .map(|stop| {
                    roles::live_role(&store, &entry.view.target_role_id).map(|role| (stop, role))
                })
                .transpose()?
        };
        let release = if let Some(((operation, at), role)) = stop
            && let Ok(Some(proof)) = service.approvals.queued_proof(service, &approval_request)
            && service.approvals.approved_for_role_since(
                service,
                &proof,
                &role.project_id,
                &role.key,
                at,
            )? {
            Some((operation, proof))
        } else {
            None
        };
        let source = |store: &Store, metered: Option<&str>, _phase: u8| -> Result<_> {
            #[cfg(test)]
            wake_trace(entry, "source_begin", format_args!("phase={_phase}"));
            let role = roles::live_role(store, &entry.view.target_role_id)?;
            if store
                .running_move(&role.id)
                .map_err(store_failure)?
                .is_some()
            {
                #[cfg(test)]
                wake_trace(entry, "source_move", format_args!("phase={_phase}"));
                return Ok(None);
            }
            let row = roles::role_terminal(store, &role)?;
            if row.generation != entry.target_generation {
                return Err(chain::conflict("changed"));
            }
            let generation = store
                .generation(&row.id, row.generation)
                .map_err(store_failure)?;
            let ended = generation.is_some_and(|generation| {
                generation.state == GenerationState::Ended
                    && generation.survivors == Survivors::None
            });
            let stopping = !ended
                && entry.idle_input.is_some()
                && matches!(row.state, State::Starting | State::Running);
            #[cfg(test)]
            if wake_trace_enabled() {
                use crate::wire::agents::AdapterState;
                let in_turn = store
                    .claude_generation(&row.id, row.generation)
                    .ok()
                    .flatten()
                    .map(|adapter| adapter.binding.state == AdapterState::Running);
                wake_trace(
                    entry,
                    "source_state",
                    format_args!(
                        "phase={_phase} terminal={} generation={} state={:?} in_turn={in_turn:?} \
                         ended={ended} stopping={stopping} meter={}",
                        row.id,
                        row.generation,
                        row.state,
                        metered.is_some(),
                    ),
                );
            }
            if !(ended || stopping) {
                #[cfg(test)]
                wake_trace(entry, "source_not_ready", format_args!("phase={_phase}"));
                return Ok(None);
            }
            let project_id = &role.project_id;
            let caller = dispatch_queue::caller(store, entry, project_id)?;
            let task = chain::find(store, &caller, "task.dispatch", &entry.view.task_id)?;
            record::require_open(&task)?;
            if let Some((operation, _)) = store.person_stop(&role.id).map_err(store_failure)?
                && !release
                    .as_ref()
                    .is_some_and(|(released, _)| *released == operation)
            {
                #[cfg(test)]
                wake_trace(entry, "source_person_stop", format_args!("phase={_phase}"));
                return Ok(None);
            }
            super::managed_plan::check_pause(service, store, &entry.principal, project_id)?;
            super::handovers::refuse(store, &role.id)?;
            let binding = if stopping {
                let session = self
                    .get(&row.id)
                    .ok_or_else(|| chain::conflict("changed"))?;
                // The gate changes its pending flag under the lifecycle lock. The store is
                // already held, so leave a busy lifecycle to the next pass.
                let Ok(_fence) = session.lifecycle.try_lock() else {
                    #[cfg(test)]
                    wake_trace(entry, "source_busy", format_args!("phase={_phase}"));
                    return Ok(None);
                };
                if dispatch_gate_pending(&session, row.generation) {
                    #[cfg(test)]
                    wake_trace(entry, "source_gate_pending", format_args!("phase={_phase}"));
                    return Ok(None);
                }
                self.dispatch_idle_with_refusal(
                    service,
                    store,
                    &entry.principal,
                    (&row, &role),
                    &entry.view.task_id,
                    metered,
                )?
                .idle()
                .filter(|idle| Some(idle.position) == entry.idle_input)
                .ok_or_else(|| chain::conflict("changed"))?
                .binding
            } else {
                roles::verified_binding(&role)?.clone()
            };
            roles::check_lease(store, &role, &row, &binding, stopping)?;
            super::window_close::check_resume_limit(service, store, &row)?;
            if entry.idle_input.is_some()
                && !stopping
                && !self.idle_dispatch_account_allowed(
                    service,
                    store,
                    &entry.principal,
                    (&row, &role),
                    &binding,
                    metered,
                )?
            {
                return Err(chain::conflict("changed"));
            }
            let account = resume_source(store, &row, &binding)?;
            #[cfg(test)]
            wake_trace(
                entry,
                "source_ok",
                format_args!("phase={_phase} account={:?}", account.as_deref()),
            );
            Ok(Some((task, caller, role, row, binding, account, stopping)))
        };
        let (project_id, key, managed, antigravity_account) = {
            let store = shared.lock().expect("store poisoned");
            let checked = source(&store, None, 1);
            #[cfg(test)]
            if let Err(error) = &checked {
                wake_trace_fault(entry, "source_1_error", error);
            }
            let Some((_, _, role, row, binding, account, _)) = checked? else {
                return Ok(());
            };
            first
                .sees(self, &store, &role, Some(&row))
                .map_err(ended_since)?;
            let managed = role.client == crate::wire::agents::AccountClient::ClaudeCode
                && crate::pty::managed::inherited_mode(&store, &row.id, row.generation)?;
            let account = if binding.client == crate::wire::agents::AccountClient::Antigravity {
                account
                    .map(|id| store.account(&id))
                    .transpose()
                    .map_err(store_failure)?
                    .flatten()
            } else {
                None
            };
            (role.project_id, role.key, managed, account)
        };
        if managed {
            crate::claude::managed_package::prepare(service)?;
        }
        #[cfg(test)]
        wake_trace(entry, "approval_check", format_args!(""));
        let proof = match &release {
            Some((_, proof)) => Some(proof.clone()),
            None => service.approvals.queued_proof(service, &approval_request)?,
        };
        #[cfg(test)]
        wake_trace(entry, "approval_clear", format_args!("approval={proof:?}"));
        let own_turn = self.role_turn(&project_id, &key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        #[cfg(test)]
        if let Some(row) = &antigravity_account {
            wake_trace(
                entry,
                "agy_preflight",
                format_args!(
                    "account={} thread={:?}",
                    row.account.id,
                    std::thread::current().id(),
                ),
            );
        }
        let antigravity = AntigravityPreflight::read(service, antigravity_account)?;
        #[cfg(test)]
        if antigravity.is_some() {
            wake_trace(entry, "agy_preflight_returned", format_args!(""));
        }
        let operations = self.project_role_operations(&project_id);
        let order = operations.lock().expect("role operations poisoned");
        let turn = roles::repository_turn(service, shared, &project_id)?;
        let (task, checkout, caller, role, row, binding, location, project, account, stopping) = {
            let store = shared.lock().expect("store poisoned");
            // The read can record that credits are on. Recheck the idle source and the plan
            // before reporting that refusal, even if billing would now keep the dispatch out.
            let metered = antigravity
                .as_ref()
                .and_then(AntigravityPreflight::metered_account);
            let checked = source(&store, metered, 2);
            #[cfg(test)]
            if let Err(error) = &checked {
                wake_trace_fault(entry, "source_2_error", error);
            }
            let Some((task, caller, role, row, binding, account, stopping)) = checked? else {
                return Ok(());
            };
            if role.project_id != project_id {
                return Err(chain::conflict("changed"));
            }
            if let Some(metered) = metered {
                if account.as_deref() != Some(metered) {
                    return Err(chain::conflict("changed"));
                }
                return Err(
                    crate::accounts::billing_route::AntigravityRefusal::ExtraCharges.error(metered),
                );
            }
            let checkout = returns::Checkout::load(&store, &task, None)?;
            let location =
                roles::role_location(service, &store, &project_id, &roles::role_cwd(&row))?;
            let project = roles::role_project_record(&store, &project_id)?;
            (
                task, checkout, caller, role, row, binding, location, project, account, stopping,
            )
        };
        let session = self.session(&row)?;
        super::moves::refuse_moving(&session)?;
        let before = {
            let store = shared.lock().expect("store poisoned");
            roles::Basis::read(self, &store, &role, &row, &location, true)?
        };
        drop(turn);
        drop(order);
        // After the approval's state: a stop does not refuse a task that still waits for it.
        first.holds(&before).map_err(ended_since)?;
        let start = task_start(
            service,
            shared,
            entry,
            (caller, &task),
            checkout,
            (&role, &row),
        )?;
        let brief = if entry.idle_input.is_some() || release.is_some() {
            with_mail(
                &shared.lock().expect("store poisoned"),
                &role.id,
                &start.prompt,
            )?
        } else {
            start.prompt.clone()
        };
        let gates = {
            let store = shared.lock().expect("store poisoned");
            let row = (account.as_deref().map(|id| store.account(id)))
                .transpose()
                .map_err(store_failure)?
                .flatten();
            letter_gates(service, &store, entry, row.as_ref(), &project.id)?
        };
        let mut limit_check = antigravity.as_ref().map(AntigravityPreflight::launch_read);
        if limit_retry_due
            && let Some(id) = entry
                .view
                .error
                .as_ref()
                .and_then(|error| error.details.get("account_id"))
                .and_then(Value::as_str)
        {
            limit_check.get_or_insert_with(Default::default).refresh_for = Some(id);
        }
        let source = row.clone();
        let mut launch = roles::plan_start(
            service,
            role,
            row,
            location,
            &project,
            LaunchOptions {
                managed: None,
                account_id: account.as_deref(),
                registered_role: true,
                prompt: Some(&brief),
                resume: Some(&binding),
                gated: true,
                gates_judged: false,
                limit_check,
                gates,
                codex_rights: None,
            },
            None,
            Some(&start.args),
        )?;
        launch.task_start = Some(start);
        let payer = match antigravity {
            Some(preflight) => preflight.payer(
                service,
                &mut launch,
                if super::managed_plan::route::asked_by_an_agent(&entry.principal) {
                    PayerApproval::SilentDispatch
                } else {
                    PayerApproval::None
                },
            )?,
            None => launch.ask_payer(service, shared, &entry.principal, false)?,
        };
        let proof = proof.as_deref();
        let approval = launch.approval_check(&receipt, proof, account, true, Some(brief), payer);
        launch.approval = Some(approval);
        launch.person_stop_release = release.map(|(operation, _)| operation);
        let _order = operations.lock().expect("role operations poisoned");
        let turn = roles::repository_turn(service, shared, &project_id)?;
        {
            let store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, &entry.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
            let location =
                roles::role_location(service, &store, &project_id, &roles::role_cwd(&row))?;
            let registered = role.removed_at.is_none();
            let now = roles::Basis::read(self, &store, &role, &row, &location, registered)?;
            first.holds(&now).map_err(ended_since)?;
            before.stands(&now)?;
        }
        super::moves::refuse_moving(&session)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        if entry.idle_input.is_some() {
            {
                let store = shared.lock().expect("store poisoned");
                if let Some((operation, _)) =
                    store.person_stop(&launch.role.id).map_err(store_failure)?
                    && launch.person_stop_release.as_ref() != Some(&operation)
                {
                    return Ok(());
                }
                if !store
                    .queued_dispatch(&entry.view.op_id)
                    .map_err(store_failure)?
                    .is_some_and(|current| current.approval_revision == entry.approval_revision)
                {
                    return Ok(());
                }
                super::managed_plan::check_pause(service, &store, &entry.principal, &project_id)?;
                super::handovers::refuse(&store, &launch.role.id)?;
                let current = roles::role_terminal(&store, &launch.role)?;
                if current.generation != source.generation {
                    return Err(chain::conflict("changed"));
                }
                roles::check_lease(&store, &launch.role, &current, &binding, stopping)?;
                super::window_close::check_resume_limit(service, &store, &current)?;
                if stopping && dispatch_gate_pending(&session, current.generation) {
                    #[cfg(test)]
                    wake_trace(
                        entry,
                        "commit_gate_pending",
                        format_args!("terminal={}", source.id),
                    );
                    return Ok(());
                }
                // Check the chosen account and approval while the source can still keep running.
                launch.check_idle_dispatch(service, &store, &entry.principal)?;
                if stopping {
                    roles::check_resume_binding(
                        service,
                        &store,
                        &launch.role,
                        &binding,
                        &launch.plan,
                    )?;
                    self.fence_dispatch_stop(
                        service,
                        &store,
                        entry,
                        &current,
                        &launch.role,
                        &binding,
                    )?;
                }
            }
            if stopping {
                #[cfg(test)]
                wake_trace(
                    entry,
                    "source_stop_begin",
                    format_args!("terminal={}", source.id),
                );
                self.stop_role_process(service, shared, &session, None, None)?;
                let store = shared.lock().expect("store poisoned");
                let gone = store
                    .generation(&source.id, source.generation)
                    .map_err(store_failure)?
                    .is_some_and(|generation| {
                        generation.state == GenerationState::Ended
                            && generation.survivors == Survivors::None
                    });
                #[cfg(test)]
                wake_trace(entry, "source_stop_returned", format_args!("gone={gone}"));
                if !gone {
                    return Ok(());
                }
            }
        }
        #[cfg(test)]
        self.pass_gate(&source.id);
        #[cfg(test)]
        wake_trace(entry, "launch_call", format_args!("terminal={}", source.id));
        self.launch_role(
            service,
            shared,
            Some(&receipt),
            &session,
            (launch, turn),
            false,
        )?;
        #[cfg(test)]
        wake_trace(
            entry,
            "launch_returned",
            format_args!("terminal={}", source.id),
        );
        Ok(())
    }

    /// The letter that waits for room for this agent goes in with a start that somebody has pressed.
    /// A letter that cannot be given any more holds up no press, and the queue settles it.
    pub(super) fn waiting_letter(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        (row, role): (&TerminalRecord, &AdapterRole),
        release_stop: bool,
    ) -> Result<Option<(TaskStart, String)>> {
        let found = {
            let store = shared.lock().expect("store poisoned");
            if store
                .person_stop(&role.id)
                .map_err(store_failure)?
                .is_some()
                != release_stop
            {
                return Ok(None);
            }
            let mut found = None;
            for id in store.queued_dispatch_ids().map_err(store_failure)? {
                let entry = store.queued_dispatch(&id).map_err(store_failure)?;
                found = entry.filter(|entry| {
                    let selected = if release_stop {
                        entry.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson)
                    } else {
                        entry.view.reason != Some(TaskDispatchQueueReason::StoppedByPerson)
                            && entry.view.error.is_some()
                    };
                    selected
                        && entry.view.target_role_id == role.id
                        && entry.target_generation == row.generation
                });
                if found.is_some() {
                    break;
                }
            }
            let Some(entry) = found else { return Ok(None) };
            let Ok((caller, task)) = authority(&store, &entry, &role.project_id) else {
                return Ok(None);
            };
            let checkout = returns::Checkout::load(&store, &task, None)?;
            (entry, caller, task, checkout)
        };
        let (entry, caller, task, checkout) = found;
        let Ok(mut start) = task_start(
            service,
            shared,
            &entry,
            (caller, &task),
            checkout,
            (role, row),
        ) else {
            return Ok(None);
        };
        let store = shared.lock().expect("store poisoned");
        let brief = with_mail(&store, &role.id, &start.prompt)?;
        start.carried = true;
        Ok(Some((start, brief)))
    }

    /// The agent of a letter that waits for room has begun anew without it. The letter goes on to
    /// that generation as a new one would: into its queue where it stands idle, else as mail.
    fn follow(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
    ) -> Result<Follow> {
        let changed = || chain::conflict("changed");
        let (role, row, caller, task, checkout) = {
            let mut store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, &entry.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
            if store
                .person_stop(&role.id)
                .map_err(store_failure)?
                .is_some()
            {
                return Ok(Follow::Deferred);
            }
            if store
                .running_move(&role.id)
                .map_err(store_failure)?
                .is_some()
            {
                return Ok(Follow::Deferred);
            }
            if row.generation == entry.target_generation {
                return Ok(Follow::Same);
            }
            let held_by_person =
                entry.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson);
            let rolled_back = if let Some(held) = entry
                .view
                .error
                .as_ref()
                .filter(|error| !held_by_person && held_by_limit(error))
            {
                store
                    .latest_account_move(&row.id)
                    .map_err(store_failure)?
                    .is_some_and(|moved| {
                        moved.op_id.is_some()
                            && moved.outcome == Some(MoveOutcome::RolledBack)
                            && moved.generation == entry.target_generation
                            && row.generation.saturating_sub(moved.generation) <= 2
                            && held.details.get("account_id").and_then(Value::as_str)
                                == Some(moved.from_account_id.as_str())
                    })
                    && store
                        .claude_account(&row.id, row.generation)
                        .map_err(store_failure)?
                        .is_some_and(|binding| {
                            held.details.get("account_id").and_then(Value::as_str)
                                == Some(binding.account_id.as_str())
                        })
            } else {
                false
            };
            if !rolled_back && !matches!(row.state, State::Starting | State::Running) {
                return Err(changed());
            }
            let (caller, task) = authority(&store, entry, &role.project_id)?;
            // The held role has already started. Deliver to that generation.
            let idle = if held_by_person {
                None
            } else {
                self.dispatch_idle(
                    service,
                    &store,
                    &entry.principal,
                    &row,
                    &role,
                    &entry.view.task_id,
                )?
                .idle()
            };
            let ended = rolled_back
                && store
                    .generation(&row.id, row.generation)
                    .map_err(store_failure)?
                    .is_some_and(|generation| {
                        generation.state == GenerationState::Ended
                            && generation.survivors == Survivors::None
                    });
            if rolled_back && idle.is_none() && !ended {
                return Ok(Follow::Deferred);
            }
            if idle.is_some() || ended {
                let mut current = store
                    .queued_dispatch(&entry.view.op_id)
                    .map_err(store_failure)?
                    .ok_or_else(changed)?;
                current.target_generation = row.generation;
                current.idle_input = idle.map(|idle| idle.position);
                let mutation = crate::store::tasks::TaskMutation {
                    writes: vec![crate::store::tasks::TaskWrite::ReassignDispatch(Box::new(
                        current,
                    ))],
                    ..Default::default()
                };
                store
                    .apply(&[Change::MutateTask(&task, &mutation)])
                    .map_err(store_failure)?;
                return Ok(if rolled_back {
                    Follow::Rebound
                } else {
                    Follow::Settled
                });
            }
            let checkout = returns::Checkout::load(&store, &task, None)?;
            (role, row, caller, task, checkout)
        };
        let start = task_start(
            service,
            shared,
            entry,
            (caller, &task),
            checkout,
            (&role, &row),
        );
        let mut store = shared.lock().expect("store poisoned");
        let role = roles::live_role(&store, &role.id)?;
        let mut current = store
            .queued_dispatch(&entry.view.op_id)
            .map_err(store_failure)?
            .filter(|current| current.approval_revision == entry.approval_revision)
            .ok_or_else(changed)?;
        if store
            .running_move(&role.id)
            .map_err(store_failure)?
            .is_some()
            || roles::role_terminal(&store, &role)?.generation != row.generation
            || store
                .person_stop(&role.id)
                .map_err(store_failure)?
                .is_some()
        {
            return Ok(Follow::Deferred);
        }
        let (caller, mut task) = authority(&store, &current, &role.project_id)?;
        let start = start?;
        returns::check_subject(&task, start.subject.as_ref())?;
        let mut plan = chain::dispatch(
            &store,
            &mut task,
            chain::Dispatch {
                caller: &caller,
                op: "task.dispatch",
                args: &start.args,
                to: current.args.to.clone(),
                role: Some(&role),
                launch: None,
                subject: start.subject,
                review_pool: start.review_pool.as_ref(),
                checks: start.checks,
                at: now(),
            },
        )?;
        current.view.state = TaskDispatchQueueState::Admitted;
        if current.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson) {
            current.view.reason = None;
        }
        current.view.error = None;
        current.view.assignment_id = Some(plan.id.clone());
        dispatch_queue::update(&mut task, &mut plan.mutation, current.view, now());
        let since = store.task_max_event().map_err(store_failure)?;
        store
            .apply(&[Change::MutateTask(&task, &plan.mutation)])
            .map_err(store_failure)?;
        tasks::publish(service, &store, since);
        tasks::mail::flush(service, &store);
        Ok(Follow::Settled)
    }

    /// Run under the lifecycle and store locks, so the queue and its input proof still match.
    fn fence_dispatch_stop(
        &self,
        service: &Service,
        store: &Store,
        entry: &QueuedDispatch,
        row: &TerminalRecord,
        role: &crate::wire::agents::AdapterRole,
        binding: &crate::wire::agents::AdapterSession,
    ) -> Result<()> {
        let changed = || chain::conflict("changed");
        let idle = self
            .dispatch_idle(
                service,
                store,
                &entry.principal,
                row,
                role,
                &entry.view.task_id,
            )?
            .idle()
            .filter(|idle| {
                Some(idle.position) == entry.idle_input
                    && idle.binding.id == binding.id
                    && idle.binding.client == binding.client
            })
            .ok_or_else(changed)?;
        let process = self
            .get(&row.id)
            .and_then(|session| session.running())
            .filter(|process| process.generation == row.generation)
            .ok_or_else(changed)?;
        if !process
            .writer
            .stop_for_dispatch(idle.position, idle.last_write)
        {
            return Err(changed());
        }
        Ok(())
    }
}

fn dispatch_gate_pending(session: &Session, generation: u64) -> bool {
    session.running().is_some_and(|process| {
        process.generation == generation && process.gate_pending.load(Ordering::Acquire)
    })
}

/// Who gave the letter and its task, while both still stand.
fn authority(
    store: &Store,
    entry: &QueuedDispatch,
    project: &str,
) -> Result<(Caller, crate::store::tasks::TaskRecord)> {
    let caller = dispatch_queue::caller(store, entry, project)?;
    let task = chain::find(store, &caller, "task.dispatch", &entry.view.task_id)?;
    record::require_open(&task)?;
    Ok((caller, task))
}

/// The task of a queued letter as its agent begins with it.
fn task_start(
    service: &Arc<Service>,
    shared: &SharedStore,
    entry: &QueuedDispatch,
    (caller, task): (Caller, &crate::store::tasks::TaskRecord),
    checkout: Option<returns::Checkout>,
    (role, row): (&AdapterRole, &TerminalRecord),
) -> Result<TaskStart> {
    let args = TaskAssignArgs {
        task_id: entry.args.task_id.clone(),
        purpose: entry.args.purpose,
        note: entry.args.note.clone(),
        continues: entry.args.continues.clone(),
        same_maker: entry.args.same_maker.clone(),
    };
    let (subject, review_pool) = if args.purpose == TaskDispatchPurpose::Review {
        let subject = if let Some(head) = &task.summary.head {
            let checkout = checkout.as_ref().ok_or_else(returns::git_unavailable)?;
            returns::check_tip(head, &checkout.tip(service)?)?;
            Some(TaskSubject::Commit {
                base: checkout.base(service, head)?,
                head: head.to_owned(),
            })
        } else {
            returns::report_subject(&shared.lock().expect("store poisoned"), task)?
        };
        let authors = {
            let store = shared.lock().expect("store poisoned");
            let list = chain::assignments(&store, task)?;
            let policy = reviews::policy(&store, task)?;
            (reviews::ReviewDispatch {
                to: &entry.args.to,
                role: Some(role),
                same_maker: args.same_maker.as_ref(),
                pool: None,
            })
            .needs_pool(&policy, &list)
            .then(|| Authors::new(&list).vendors)
        };
        let pool = authors
            .map(|authors| Pool::read(service, &entry.principal, task, &authors))
            .transpose()?;
        (subject, pool)
    } else {
        (None, None)
    };
    let checks = strictness::checks_of_task(service, shared, &args.task_id);
    let prompt = {
        let store = shared.lock().expect("store poisoned");
        roles::task_dispatch_for_start(
            &store,
            &caller,
            &args,
            &mut task.clone(),
            role,
            row,
            subject.clone(),
            review_pool.as_ref(),
            checks,
        )?
        .prompt
    };
    Ok(TaskStart {
        caller,
        args,
        subject,
        prompt,
        review_pool,
        checks,
        queued: Some((entry.view.op_id.clone(), entry.approval_revision.clone())),
        carried: false,
    })
}

/// The task, and that other letters wait beside it.
fn with_mail(store: &Store, role: &str, prompt: &str) -> Result<String> {
    let count = store.role_queued_mail(role).map_err(store_failure)?.len() as u64;
    Ok(if count == 0 {
        prompt.to_owned()
    } else {
        format!("{prompt}\n\n{}", crate::agents::open_wait::read_mail(count))
    })
}

/// The vendor's limit refused it, and neither a gate of the person nor a payer.
pub(super) fn held_by_limit(error: &tasks::TaskFault) -> bool {
    error.code == ErrorCode::AccountUnusable
        && error
            .details
            .get("reason")
            .and_then(Value::as_str)
            .is_some_and(|reason| reason == VENDOR_UNKNOWN || reason == "vendor_limit_reached")
}

/// A letter for an idle agent passes as a start by whoever gave it. One for an agent that has
/// stopped after its hand-in keeps the strict gates, and a stop at the limit holds it as well,
/// unless an agent gave it where the person has allowed paid work after the limit.
fn letter_gates(
    service: &Service,
    store: &Store,
    entry: &QueuedDispatch,
    account: Option<&AccountRecord>,
    project: &str,
) -> Result<Gates> {
    let asked = Gates::of(&entry.principal).without_full_confirmation();
    if entry.idle_input.is_some() {
        return Ok(asked);
    }
    let allowed = account
        .map(|row| allows_paid_work(service, store, row, Some(project), asked))
        .transpose()
        .map_err(store_failure)?
        .unwrap_or(false);
    Ok(if allowed {
        Gates::Strict
    } else {
        Gates::StrictHandover
    })
}

/// Whether what is stored of the account lets the letter go now. Nobody is asked.
fn limit_has_ended(service: &Service, shared: &SharedStore, entry: &QueuedDispatch) -> bool {
    let store = shared.lock().expect("store poisoned");
    let account = (entry.view.error.as_ref())
        .and_then(|error| error.details.get("account_id"))
        .and_then(Value::as_str)
        .and_then(|id| store.account(id).ok().flatten());
    let role = store.role(&entry.view.target_role_id).ok().flatten();
    let Some((account, role)) = account.zip(role) else {
        return false;
    };
    let Ok(gates) = letter_gates(service, &store, entry, Some(&account), &role.project_id) else {
        return false;
    };
    let project = Some(role.project_id.as_str());
    matches!(
        asked_refusal(service, &store, &account, project, now(), gates),
        Ok(None)
    )
}

/// The letter stays in the queue, which says for what: the refusal of the start, with the account
/// and the reset where one is known.
fn wait_for_room(
    service: &Service,
    store: &mut Store,
    entry: &QueuedDispatch,
    mut error: tasks::TaskFault,
) -> Result<()> {
    let Some(mut current) = store
        .queued_dispatch(&entry.view.op_id)
        .map_err(store_failure)?
        .filter(|current| {
            current.approval_revision == entry.approval_revision
                && (current.view.reason != Some(TaskDispatchQueueReason::StoppedByPerson)
                    || entry.view.reason == current.view.reason)
        })
    else {
        return Ok(());
    };
    if store
        .person_stop(&current.view.target_role_id)
        .map_err(store_failure)?
        .is_some()
    {
        return Ok(());
    }
    let account = (error.details.get("account_id").and_then(Value::as_str))
        .map(|id| store.account(id))
        .transpose()
        .map_err(store_failure)?
        .flatten();
    if account.is_some_and(|row| !can_ask_limits(&row)) {
        error.details.insert("unaskable".into(), json!(true));
    }
    let same = |old: &tasks::TaskFault| {
        ["reason", "account_id", "resets_at", "unaskable"]
            .iter()
            .all(|key| old.details.get(*key) == error.details.get(*key))
    };
    if current.view.error.as_ref().is_some_and(same) {
        return Ok(());
    }
    current.view.reason = None;
    current.view.error = Some(error);
    let mut task = chain::find(
        store,
        &Caller::Owner,
        "task.dispatch",
        &current.view.task_id,
    )?;
    let mut mutation = crate::store::tasks::TaskMutation::default();
    dispatch_queue::update(&mut task, &mut mutation, current.view, now());
    let since = store.task_max_event().map_err(store_failure)?;
    store
        .apply(&[Change::MutateTask(&task, &mutation)])
        .map_err(store_failure)?;
    tasks::publish(service, store, since);
    Ok(())
}

#[cfg(test)]
fn wake_trace_enabled() -> bool {
    std::env::var_os("ADE_TEST_TRACE_WAKE_1170").is_some()
}

#[cfg(test)]
fn wake_trace(entry: &QueuedDispatch, stage: &str, data: std::fmt::Arguments<'_>) {
    if wake_trace_enabled() {
        eprintln!(
            "ADE1170 wake queue op={} task={} role={} generation={} at={} stage={stage} {data}",
            entry.view.op_id,
            entry.view.task_id,
            entry.view.target_role_id,
            entry.target_generation,
            now(),
        );
    }
}

#[cfg(test)]
fn wake_trace_fault(entry: &QueuedDispatch, stage: &str, error: &tasks::TaskFault) {
    let reason = match error.details.get("reason").and_then(Value::as_str) {
        Some("denied") => "denied",
        Some("antigravity_subscription_unverified") => "antigravity_subscription_unverified",
        Some("antigravity_version") => "antigravity_version",
        Some("metered") => "metered",
        Some("vendor_limit_unknown") => "vendor_limit_unknown",
        Some("vendor_limit_reached") => "vendor_limit_reached",
        Some("project_threshold") => "project_threshold",
        Some("changed") => "changed",
        Some("terms_changed") => "terms_changed",
        Some(_) => "other",
        None => "none",
    };
    let approval = error.details.get("approval_id").and_then(Value::as_str);
    wake_trace(
        entry,
        stage,
        format_args!(
            "code={:?} reason={reason} approval={approval:?}",
            error.code
        ),
    );
}

fn settle(
    service: &Service,
    store: &mut Store,
    entry: &QueuedDispatch,
    error: tasks::TaskFault,
) -> Result<()> {
    #[cfg(test)]
    wake_trace_fault(entry, "settle_begin", &error);
    let reason = error.details.get("reason").and_then(Value::as_str);
    if matches!(
        error.code,
        ErrorCode::ShuttingDown | ErrorCode::StoreUnavailable | ErrorCode::NotReady
    ) || (error.code == ErrorCode::NotResumable && reason == Some("lease_held"))
    {
        return Ok(());
    }
    let Some(mut current) = store
        .queued_dispatch(&entry.view.op_id)
        .map_err(store_failure)?
        .filter(|current| {
            current.approval_revision == entry.approval_revision
                && (current.view.reason != Some(TaskDispatchQueueReason::StoppedByPerson)
                    || entry.view.reason == current.view.reason)
        })
    else {
        return Ok(());
    };
    if store
        .person_stop(&current.view.target_role_id)
        .map_err(store_failure)?
        .is_some()
    {
        return Ok(());
    }
    let mut task = chain::find(
        store,
        &Caller::Owner,
        "task.dispatch",
        &current.view.task_id,
    )?;
    let mut letter = None;
    if error.code == ErrorCode::ApprovalRequired {
        letter = payer_letter(store, &current, &task, &error)?;
        if current.view.reason == Some(TaskDispatchQueueReason::ApprovalPending) {
            if let Some(letter) = letter {
                store.put_mail(&letter).map_err(store_failure)?;
                tasks::mail::flush(service, store);
            }
            return Ok(());
        }
        current.view.reason = Some(TaskDispatchQueueReason::ApprovalPending);
        current.view.error = None;
    } else if error.code == ErrorCode::ApprovalInvalid && reason == Some("terms_changed") {
        // New terms require a fresh approval identity.
        current.approval_revision = Uuid::now_v7().to_string();
        let mutation = crate::store::tasks::TaskMutation {
            writes: vec![crate::store::tasks::TaskWrite::ReassignDispatch(Box::new(
                current,
            ))],
            ..Default::default()
        };
        return store
            .apply(&[Change::MutateTask(&task, &mutation)])
            .map_err(store_failure);
    } else {
        current.view.reason = None;
        if task.summary.state == crate::wire::tasks::TaskState::Closed
            || !store
                .role(&entry.view.target_role_id)
                .map_err(store_failure)?
                .is_some_and(|role| role.removed_at.is_none())
        {
            current.view.state = TaskDispatchQueueState::Withdrawn;
        } else {
            current.view.state = TaskDispatchQueueState::Refused;
            current.view.error = Some(error);
        }
    }
    let mut mutation = crate::store::tasks::TaskMutation::default();
    let at = now();
    #[cfg(test)]
    let state = wake_trace_enabled().then(|| format!("{:?}", current.view.state));
    dispatch_queue::update(&mut task, &mut mutation, current.view, at);
    let since = store.task_max_event().map_err(store_failure)?;
    let mut changes = vec![Change::MutateTask(&task, &mutation)];
    changes.extend(letter.as_ref().map(Change::PutMail));
    store.apply(&changes).map_err(store_failure)?;
    #[cfg(test)]
    if let Some(state) = state {
        wake_trace(
            entry,
            "settle_stored",
            format_args!("state={state} stored_at={at}"),
        );
    }
    tasks::publish(service, store, since);
    if letter.is_some() {
        tasks::mail::flush(service, store);
    }
    Ok(())
}

fn payer_letter(
    store: &Store,
    entry: &QueuedDispatch,
    task: &crate::store::tasks::TaskRecord,
    error: &tasks::TaskFault,
) -> Result<Option<NewMail>> {
    let TaskActor::Role { role_id, .. } = &entry.view.dispatcher else {
        return Ok(None);
    };
    if !error
        .details
        .get("reasons")
        .and_then(Value::as_array)
        .is_some_and(|reasons| {
            reasons
                .iter()
                .any(|reason| reason.as_str() == Some("payer_unknown"))
        })
    {
        return Ok(None);
    }
    let Some(id) = error.details.get("approval_id").and_then(Value::as_str) else {
        return Ok(None);
    };
    if !store
        .role(&entry.view.target_role_id)
        .map_err(store_failure)?
        .is_some_and(|role| role.client == crate::wire::agents::AccountClient::Antigravity)
        || store.mail(id).map_err(store_failure)?.is_some()
    {
        return Ok(None);
    }
    // The approval ID also identifies this letter, even when the queue is already marked pending.
    Ok(Some(NewMail {
        id: id.to_owned(),
        project_id: task.summary.project_id.clone(),
        task_id: Some(entry.view.task_id.clone()),
        from: TaskActor::Core,
        owner_source: None,
        to: TaskMailbox::Role {
            role_id: role_id.clone(),
        },
        kind: TaskMailKind::Note,
        text: format!(
            "Dispatch for {} needs a person to approve who pays for Antigravity. \
             adehq will continue the queued dispatch after the answer.",
            task.summary.key
        ),
        reply_to: None,
        sent_at: now(),
    }))
}
