use super::super::Failure;
use super::{
    Manager, Result, Service, SharedStore, Store, codex_rights, json, now,
    roles::{self, LaunchOptions, TaskStart, roles_approval::resume_source},
    store_failure,
};
use crate::{
    accounts::gate::Gates,
    control::approvals::Request as ApprovalRequest,
    ipc::{Caller, receipts},
    pty::brought_back::waits_for_a_person,
    store::{Change, GenerationState, TerminalRecord, tasks::dispatch_queue::QueuedDispatch},
    strictness,
    tasks::{
        self, chain, dispatch_queue,
        independence::{Authors, Pool},
        record, returns, reviews,
    },
    wire::{
        accounts::parse_limit_timestamp,
        agents::{AdapterRole, AdapterSession},
        common::{ErrorCode, Principal},
        tasks::{
            TaskAssignArgs, TaskDispatchPurpose, TaskDispatchQueueReason, TaskDispatchQueueState,
            TaskSubject,
        },
        terminals::{State, Survivors},
    },
};
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use uuid::Uuid;

/// How often a task that waits in the queue is tried while Codex does not answer (adapters.md
/// 2.1.2), or the client does not say who is signed in (accounts.md 4.4). Then the one who gave the
/// task is told, as after any other refusal.
const ASKED_AT_MOST: u32 = 10;
/// In delays of a failed recovery attempt: a minute between two tries.
const ASK_AGAIN_AFTER: i64 = 6;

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
    pub(in crate::pty) fn dispatch_key_refusal(
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
        binding: &AdapterSession,
    ) -> Result<Option<Failure>> {
        let Some(id) = resume_source(store, row, binding)? else {
            return Ok(None);
        };
        let account = store.account(&id).map_err(store_failure)?;
        Ok(account.and_then(|account| service.require_start_key(&account).err()))
    }

    pub(in crate::pty) fn idle_dispatch_account_allowed(
        &self,
        service: &Service,
        store: &Store,
        principal: &Principal,
        (row, role): (&TerminalRecord, &AdapterRole),
        binding: &AdapterSession,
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
                && account
                    .is_some_and(|row| crate::accounts::moves::metered_refusal(&row).is_none()),
        )
    }

    fn dispatch_waits_for_key(&self, store: &Store, row: &TerminalRecord) -> Result<bool> {
        if row.state == State::Running {
            return Ok(self.linked_key_holds(store, (&row.id, row.generation)));
        }
        let Some(binding) = store
            .claude_account(&row.id, row.generation)
            .map_err(store_failure)?
        else {
            return Ok(false);
        };
        if crate::pty::key_balance::unattended_refused(
            store,
            &row.id,
            row.generation,
            &binding.account_id,
        )
        .map_err(store_failure)?
        {
            return Ok(true);
        }
        crate::pty::key_sign_in::unattended_refused(
            store,
            &row.id,
            row.generation,
            &binding.account_id,
        )
        .map_err(store_failure)
    }

    /// A dispatch queued to resume an idle agent before the balance refusal can only
    /// reach that same process as mail. A person's Continue does not admit a launch.
    fn balance_dispatch(
        store: &Store,
        row: &TerminalRecord,
        entry: &QueuedDispatch,
    ) -> Result<bool> {
        let Some(queued_at) =
            parse_limit_timestamp(&entry.view.created_at).filter(|_| entry.idle_input.is_some())
        else {
            return Ok(false);
        };
        let Some(adapter) = store
            .claude_generation(&row.id, row.generation)
            .map_err(store_failure)?
        else {
            return Ok(false);
        };
        if adapter
            .key_balance_refusal
            .as_ref()
            .is_none_or(|refusal| refusal.at < queued_at)
        {
            return Ok(false);
        }
        if adapter.stopped_by_person {
            return Err(chain::conflict("stopped_by_person"));
        }
        if row.state != State::Running {
            return Err(chain::conflict("changed"));
        }
        Ok(true)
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
        for id in ids {
            let asked = unanswered.get(&id).copied();
            if asked.is_some_and(|asked: Unanswered| Instant::now() < asked.again_at) {
                continue;
            }
            let entry = shared.lock().expect("store poisoned").queued_dispatch(&id);
            let Ok(Some(entry)) = entry else { continue };
            if let Err(error) = self.resume_dispatch(service, &shared, &entry) {
                let times = asked.map_or(1, |asked| asked.times + 1);
                let silent = codex_rights::unanswered(&error)
                    || super::managed_plan::is_payer_unanswered(&error);
                if silent && times < ASKED_AT_MOST {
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
            let ended = generation.is_some_and(|generation| {
                generation.state == GenerationState::Ended
                    && generation.survivors == Survivors::None
            });
            let can_stop =
                entry.idle_input.is_some() && matches!(row.state, State::Starting | State::Running);
            if !(ended || can_stop) {
                return Ok(());
            }
            let mail = Self::balance_dispatch(&store, &row, entry)?;
            if self.dispatch_waits_for_key(&store, &row)? {
                return Ok(());
            }
            let managed = !mail
                && role.client == crate::wire::agents::AccountClient::ClaudeCode
                && crate::pty::managed::inherited_mode(&store, &row.id, row.generation)?;
            (role.project_id, managed)
        };
        if managed {
            crate::claude::managed_package::prepare(service)?;
        }
        let operations = self.project_role_operations(&project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let turn = roles::repository_turn(service, shared, &project_id)?;
        let (task, checkout, caller, role, row, resume, stopping) = {
            let store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, &entry.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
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
            if !(ended || stopping) {
                return Ok(());
            }
            let mail = Self::balance_dispatch(&store, &row, entry)?;
            if self.dispatch_waits_for_key(&store, &row)? {
                return Ok(());
            }
            let caller = dispatch_queue::caller(&store, entry, &project_id)?;
            let task = chain::find(&store, &caller, "task.dispatch", &entry.view.task_id)?;
            record::require_open(&task)?;
            super::managed_plan::check_pause(service, &store, &entry.principal, &project_id)?;
            super::handovers::refuse(&store, &role.id)?;
            let resume = if mail {
                None
            } else {
                let binding = if stopping {
                    self.dispatch_idle(
                        service,
                        &store,
                        &entry.principal,
                        &row,
                        &role,
                        &entry.view.task_id,
                    )?
                    .idle()?
                    .filter(|idle| Some(idle.position) == entry.idle_input)
                    .ok_or_else(|| chain::conflict("changed"))?
                    .binding
                } else {
                    let binding = roles::verified_binding(&role)?;
                    if let Some(refusal) =
                        Self::dispatch_key_refusal(service, &store, &row, binding)?
                    {
                        return Err(refusal);
                    }
                    binding.clone()
                };
                roles::check_lease(&store, &role, &row, &binding, stopping)?;
                super::window_close::check_resume_limit(service, &store, &row)?;
                if entry.idle_input.is_some()
                    && !stopping
                    && !self.idle_dispatch_account_allowed(
                        service,
                        &store,
                        &entry.principal,
                        (&row, &role),
                        &binding,
                    )?
                {
                    return Err(chain::conflict("changed"));
                }
                let account = resume_source(&store, &row, &binding)?;
                let location =
                    roles::role_location(service, &store, &project_id, &roles::role_cwd(&row))?;
                let project = roles::role_project_record(&store, &project_id)?;
                Some((binding, location, project, account))
            };
            let checkout = returns::Checkout::load(&store, &task, None)?;
            (task, checkout, caller, role, row, resume, stopping)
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
        let Some((binding, location, project, account)) = resume else {
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            let mut store = shared.lock().expect("store poisoned");
            let Some(current) = store
                .queued_dispatch(&entry.view.op_id)
                .map_err(store_failure)?
                .filter(|current| current.approval_revision == entry.approval_revision)
            else {
                return Ok(());
            };
            let role = roles::live_role(&store, &current.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
            if row.generation != current.target_generation
                || !Self::balance_dispatch(&store, &row, &current)?
                || session
                    .running()
                    .is_none_or(|process| process.generation != row.generation)
            {
                return Err(chain::conflict("changed"));
            }
            if self.dispatch_waits_for_key(&store, &row)? {
                return Ok(());
            }
            super::managed_plan::check_pause(service, &store, &current.principal, &project_id)?;
            super::handovers::refuse(&store, &role.id)?;
            let caller = dispatch_queue::caller(&store, &current, &project_id)?;
            let mut task = chain::find(&store, &caller, "task.dispatch", &args.task_id)?;
            returns::check_subject(&task, subject.as_ref())?;
            let at = now();
            let mut plan = chain::dispatch(
                &store,
                &mut task,
                chain::Dispatch {
                    caller: &caller,
                    op: "task.dispatch",
                    args: &args,
                    to: current.args.to.clone(),
                    role: Some(&role),
                    launch: None,
                    subject,
                    review_pool: review_pool.as_ref(),
                    checks,
                    at,
                },
            )?;
            if current.view.attempt != plan.attempt {
                return Err(chain::conflict("changed"));
            }
            let approval = Service::same_maker_terms(&store, &task, Some(&role), &plan.mutation)?
                .map(|terms| {
                    let proof = service.approvals.queued_proof(
                        service,
                        &ApprovalRequest::for_receipt(&receipt.request, None),
                        Some(&terms),
                    )?;
                    let request = ApprovalRequest::for_receipt(&receipt.request, proof.as_deref());
                    service.approvals.check(service, &store, &request, terms)
                })
                .transpose()?;
            let mut admitted = current.view;
            admitted.state = TaskDispatchQueueState::Admitted;
            admitted.reason = None;
            admitted.assignment_id = Some(plan.id.clone());
            dispatch_queue::update(&mut task, &mut plan.mutation, admitted, at);
            let result = record::result(&task, Some(plan.id));
            let request = ApprovalRequest::for_receipt(&receipt.request, None);
            service.complete_task(
                &mut store,
                receipt,
                &result,
                &[Change::MutateTask(&task, &plan.mutation)],
            )?;
            if let Some(approval) = &approval {
                service.approvals.consume(service, approval);
            } else {
                service.approvals.retire_pending_launch(service, &request);
            }
            return Ok(());
        };
        let proof = service.approvals.queued_proof(
            service,
            &ApprovalRequest::for_receipt(&receipt.request, None),
            None,
        )?;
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
        let mut brief = prompt.clone();
        if entry.idle_input.is_some() {
            let store = shared.lock().expect("store poisoned");
            let count = store
                .role_queued_mail(&role.id)
                .map_err(store_failure)?
                .len() as u64;
            if count != 0 {
                brief.push_str("\n\n");
                brief.push_str(&crate::agents::open_wait::read_mail(count));
            }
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
                asked_account: None,
                gates: if entry.idle_input.is_some() {
                    Gates::of(&entry.principal)
                } else {
                    Gates::Strict
                },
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
        let payer = launch.ask_payer(service, shared, &entry.principal, false)?;
        let proof = proof.as_deref();
        let approval = launch.approval_check(&receipt, proof, account, true, Some(brief), payer);
        launch.approval = Some(approval);
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        if entry.idle_input.is_some() {
            {
                let store = shared.lock().expect("store poisoned");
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
                if Self::balance_dispatch(&store, &current, entry)?
                    || self.dispatch_waits_for_key(&store, &current)?
                {
                    return Ok(());
                }
                roles::check_lease(&store, &launch.role, &current, &binding, stopping)?;
                super::window_close::check_resume_limit(service, &store, &current)?;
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
                self.stop_role_process(service, shared, &session, None, None)?;
                let store = shared.lock().expect("store poisoned");
                let gone = store
                    .generation(&source.id, source.generation)
                    .map_err(store_failure)?
                    .is_some_and(|generation| {
                        generation.state == GenerationState::Ended
                            && generation.survivors == Survivors::None
                    });
                if !gone {
                    return Ok(());
                }
            }
        }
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
            .idle()?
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
