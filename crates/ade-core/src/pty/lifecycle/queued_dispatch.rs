use super::{
    Manager, Result, Service, SharedStore, Store, codex_rights, json, now,
    roles::{self, LaunchOptions, TaskStart, roles_approval::resume_source},
    store_failure,
};
use crate::{
    control::approvals::Request as ApprovalRequest,
    ipc::{Caller, receipts},
    store::{Change, GenerationState, tasks::dispatch_queue::QueuedDispatch},
    strictness,
    tasks::{
        self, chain, dispatch_queue,
        independence::{Authors, Pool},
        record, returns, reviews,
    },
    wire::{
        common::ErrorCode,
        tasks::{
            TaskAssignArgs, TaskDispatchPurpose, TaskDispatchQueueReason, TaskDispatchQueueState,
            TaskSubject,
        },
        terminals::Survivors,
    },
};
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use uuid::Uuid;

/// How often a task that waits in the queue is tried while Codex, or Claude Code asked who is signed
/// in, does not answer (adapters.md 2.1.2, accounts.md 5.3). Then the one who gave the task is told, as after any other refusal.
const ASKED_AT_MOST: u32 = 10;
/// In delays of a failed recovery attempt: a minute between two tries.
const ASK_AGAIN_AFTER: i64 = 6;

/// Claude Code did not say who is signed in to the account (`Service::ask_before_start`).
fn unverified(error: &super::Failure) -> bool {
    error.retryable
        && (error.details.get("reason")).is_some_and(|reason| reason == "billing_unverified")
        || crate::accounts::moves::word_aged(error)
}

/// A queued task whose client gave no answer.
#[derive(Clone, Copy)]
pub(in crate::pty) struct Unanswered {
    times: u32,
    again_at: Instant,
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
        for id in ids {
            let asked = unanswered.get(&id).copied();
            if asked.is_some_and(|asked: Unanswered| Instant::now() < asked.again_at) {
                continue;
            }
            let entry = shared.lock().expect("store poisoned").queued_dispatch(&id);
            let Ok(Some(entry)) = entry else { continue };
            if let Err(error) = self.resume_dispatch(service, &shared, &entry) {
                let times = asked.map_or(1, |asked| asked.times + 1);
                if (codex_rights::unanswered(&error) || unverified(&error)) && times < ASKED_AT_MOST
                {
                    let pause = service.recovery.retry_ms.saturating_mul(ASK_AGAIN_AFTER);
                    let pause = Duration::from_millis(pause.unsigned_abs());
                    let again_at = Instant::now() + pause;
                    unanswered.insert(id, Unanswered { times, again_at });
                    continue;
                }
                let mut store = shared.lock().expect("store poisoned");
                if settle(service, &mut store, &entry, error).is_err() {
                    service.trace("dispatch_queue.settlement_failed");
                }
            }
        }
    }

    fn resume_dispatch(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
    ) -> Result<()> {
        let (project_id, managed) = {
            let store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, &entry.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
            if row.generation != entry.target_generation {
                return Err(chain::conflict("changed"));
            }
            let generation = store
                .generation(&row.id, row.generation)
                .map_err(store_failure)?;
            if !generation.is_some_and(|generation| {
                generation.state == GenerationState::Ended
                    && generation.survivors == Survivors::None
            }) {
                return Ok(());
            }
            let managed = role.client == crate::wire::agents::AccountClient::ClaudeCode
                && crate::pty::managed::inherited_mode(&store, &row.id, row.generation)?;
            (role.project_id, managed)
        };
        if managed {
            crate::claude::managed_package::prepare(service)?;
        }
        let role = &entry.view.target_role_id;
        crate::control::consent::ask_who_pays_for(
            service,
            shared,
            &entry.principal,
            role,
            (None, None),
        )?;
        // Nobody presses now, whoever gave the task.
        let due = now();
        self.ask_for_queued_start(service, shared, role, due)?;
        let operations = self.project_role_operations(&project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let turn = roles::repository_turn(service, shared, &project_id)?;
        let (task, checkout, caller, role, row, binding, location, project, account) = {
            let store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, &entry.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
            if row.generation != entry.target_generation {
                return Err(chain::conflict("changed"));
            }
            let generation = store
                .generation(&row.id, row.generation)
                .map_err(store_failure)?;
            if !generation.is_some_and(|generation| {
                generation.state == GenerationState::Ended
                    && generation.survivors == Survivors::None
            }) {
                return Ok(());
            }
            let caller = dispatch_queue::caller(&store, entry, &project_id)?;
            let task = chain::find(&store, &caller, "task.dispatch", &entry.view.task_id)?;
            record::require_open(&task)?;
            super::managed_plan::check_pause(service, &store, &entry.principal, &project_id)?;
            super::handovers::refuse(&store, &role.id)?;
            let binding = roles::verified_binding(&role)?.clone();
            roles::check_lease(&store, &role, &row, &binding, false)?;
            super::window_close::check_resume_limit(service, &store, &row)?;
            let account = resume_source(&store, &row, &binding)?;
            let checkout = returns::Checkout::load(&store, &task, None)?;
            let location =
                roles::role_location(service, &store, &project_id, &roles::role_cwd(&row))?;
            let project = roles::role_project_record(&store, &project_id)?;
            (
                task, checkout, caller, role, row, binding, location, project, account,
            )
        };
        let session = self.session(&row)?;
        super::moves::refuse_moving(&session)?;
        let args = TaskAssignArgs {
            task_id: entry.args.task_id.clone(),
            purpose: entry.args.purpose,
            note: entry.args.note.clone(),
            continues: entry.args.continues.clone(),
            same_maker: entry.args.same_maker.clone(),
        };
        let receipt = receipts::request(
            &entry.principal,
            service.status_data().core.instance_id,
            "task.dispatch",
            &Uuid::now_v7().to_string(),
            &crate::ipc::object(
                json!({"queue": entry.view.op_id, "revision": entry.approval_revision}),
            ),
        )?;
        let proof = service.approvals.queued_proof(
            service,
            &ApprovalRequest::for_receipt(&receipt.request, None),
        )?;
        let (subject, review_pool) = if args.purpose == TaskDispatchPurpose::Review {
            let subject = if let Some(head) = &task.summary.head {
                let checkout = checkout.as_ref().ok_or_else(returns::git_unavailable)?;
                returns::check_tip(head, &checkout.tip(service)?)?;
                Some(TaskSubject::Commit {
                    base: checkout.base(service, head)?,
                    head: head.to_owned(),
                })
            } else {
                returns::report_subject(&shared.lock().expect("store poisoned"), &task)?
            };
            let authors = {
                let store = shared.lock().expect("store poisoned");
                let list = chain::assignments(&store, &task)?;
                let policy = reviews::policy(&store, &task)?;
                (reviews::ReviewDispatch {
                    to: &entry.args.to,
                    role: Some(&role),
                    same_maker: args.same_maker.as_ref(),
                    pool: None,
                })
                .needs_pool(&policy, &list)
                .then(|| Authors::new(&list).vendors)
            };
            let pool = authors
                .map(|authors| Pool::read(service, &entry.principal, &task, &authors))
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
                &role,
                &row,
                subject.clone(),
                review_pool.as_ref(),
                checks,
            )?
            .prompt
        };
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
                prompt: Some(&prompt),
                resume: Some(&binding),
                gated: true,
                gates_judged: false,
                asked: false,
                codex_rights: None,
            },
            None,
            Some(&args),
        )?;
        launch.task_start = Some(TaskStart {
            caller,
            args,
            subject,
            prompt: prompt.clone(),
            review_pool,
            checks,
            queued: Some((entry.view.op_id.clone(), entry.approval_revision.clone())),
        });
        launch.approval =
            Some(launch.approval_check(&receipt, proof.as_deref(), account, true, Some(prompt)));
        launch.goes_by_word(service, due)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        self.launch_role(
            service,
            shared,
            Some(&receipt),
            &session,
            (launch, turn),
            false,
        )?;
        Ok(())
    }

    /// The word of the client for the start of a queued task, before any lock of the project.
    fn ask_for_queued_start(
        &self,
        service: &Service,
        shared: &SharedStore,
        role: &str,
        due: i64,
    ) -> Result<()> {
        let found = {
            let store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, role)?;
            let row = roles::role_terminal(&store, &role)?;
            let binding = roles::verified_binding(&role)?;
            resume_source(&store, &row, binding)?.map(|account| (account, row.cwd_canonical))
        };
        if let Some((account, cwd)) = found {
            service.word_before_start(&account, cwd.as_path(), due)?;
        }
        Ok(())
    }
}

fn settle(
    service: &Service,
    store: &mut Store,
    entry: &QueuedDispatch,
    error: tasks::TaskFault,
) -> Result<()> {
    if matches!(
        error.code,
        ErrorCode::ShuttingDown | ErrorCode::StoreUnavailable | ErrorCode::NotReady
    ) || (error.code == ErrorCode::NotResumable && error.details["reason"] == "lease_held")
    {
        return Ok(());
    }
    let Some(mut current) = store
        .queued_dispatch(&entry.view.op_id)
        .map_err(store_failure)?
        .filter(|current| current.approval_revision == entry.approval_revision)
    else {
        return Ok(());
    };
    let mut task = chain::find(
        store,
        &Caller::Owner,
        "task.dispatch",
        &current.view.task_id,
    )?;
    if error.code == ErrorCode::ApprovalRequired {
        if current.view.reason == Some(TaskDispatchQueueReason::ApprovalPending) {
            return Ok(());
        }
        current.view.reason = Some(TaskDispatchQueueReason::ApprovalPending);
    } else if error.code == ErrorCode::ApprovalInvalid && error.details["reason"] == "terms_changed"
    {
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
    dispatch_queue::update(&mut task, &mut mutation, current.view, now());
    let since = store.task_max_event().map_err(store_failure)?;
    store
        .apply(&[Change::MutateTask(&task, &mutation)])
        .map_err(store_failure)?;
    tasks::publish(service, store, since);
    Ok(())
}
