use std::sync::Arc;

use super::{Call, Caller, Fault, ReplyEffects, Service, internal, object, receipts};
use crate::{
    control::approvals::{self, Terms},
    events::Written,
    git,
    store::tasks::{TaskMutation, TaskRecord, TaskWrite},
    store::{Change, Completion, OperationProgress, OperationTarget, Store},
    strictness::{self, Proposal},
    supervisor::now,
    tasks::{
        self, TaskFault, board, chain, close,
        independence::{Authors, Pool},
        mail, not_done, policy, record, returns, reviews, target,
    },
    wire::{
        JsonObject,
        agents::AdapterRole,
        common::{ErrorCode, Principal},
        control::{ControlApprovalReason, ControlApprovalSubject},
        events::SubscriptionData,
        requests::Request,
        strictness::{StrictnessSetArgs, StrictnessSetResult},
        tasks::*,
        terminals::Survivors,
    },
};

mod merge_calls;
mod sprint_calls;
mod task_diff;
pub(super) use task_diff::reading_permit;

impl Service {
    #[cfg(test)]
    pub(crate) fn dispatch_task_as(
        self: &Arc<Self>,
        caller: &Caller,
        principal: &Principal,
        message: serde_json::Value,
    ) -> Result<JsonObject, TaskFault> {
        self.dispatch_task_on(caller, principal, message, false)
    }

    /// The same, over a connection that has the feature `not_done` or lacks it.
    #[cfg(test)]
    pub(crate) fn dispatch_task_on(
        self: &Arc<Self>,
        caller: &Caller,
        principal: &Principal,
        message: serde_json::Value,
        not_done: bool,
    ) -> Result<JsonObject, TaskFault> {
        // Only a client that knows approvals sends one back, and approvals come with accounts.
        let approvals = message.get("approval").is_some();
        let features = super::Features {
            agents: true,
            tasks: true,
            not_done,
            strictness: true,
            accounts: approvals,
            control: approvals,
            ..super::Features::default()
        };
        let call = self.decode_call(message, features, false).unwrap();
        let request = call.decoded.as_ref().unwrap();
        self.dispatch_written(caller, principal, &call, request)
    }

    /// The task dispatch of a test without a connection: what the answer
    /// commits is committed as if it had been written.
    #[cfg(test)]
    fn dispatch_written(
        self: &Arc<Self>,
        caller: &Caller,
        principal: &Principal,
        call: &Call,
        request: &Request,
    ) -> Result<JsonObject, TaskFault> {
        let mut effects = ReplyEffects::default();
        let result = self.dispatch_task(caller, principal, call, request, &mut effects)?;
        if let Some(read) = effects.closing_ci_read.take() {
            read.wait();
        }
        if let Some(commit) = effects.written {
            commit();
        }
        if effects.return_stop {
            self.pty.arm_return_stop(self, caller);
        }
        self.spawn_closed_task_reap(caller, effects.closed_tasks);
        Ok(result)
    }

    /// The role grants and the checks of `execute` before the task dispatch.
    #[cfg(test)]
    pub(crate) fn dispatch_granted_as(
        self: &Arc<Self>,
        caller: &Caller,
        principal: &Principal,
        message: serde_json::Value,
    ) -> Result<JsonObject, TaskFault> {
        use crate::ipc::control::grants;
        let features = super::Features {
            agents: true,
            tasks: true,
            ..super::Features::default()
        };
        let call = self.decode_call(message, features, false).unwrap();
        let request = call.decoded.as_ref().unwrap();
        let op = call.trace.op.as_str();
        grants::coarse(caller, principal, op, request, false)?;
        {
            let store = self.store_handle().ok_or_else(internal)?;
            let store = store.lock().expect("store poisoned");
            grants::scope(&store, caller, principal, op, request, &call.args)?;
        }
        crate::tasks::clock_claims::refuse_future(caller, request)?;
        self.dispatch_written(caller, principal, &call, request)
    }

    pub(super) fn dispatch_task(
        self: &Arc<Self>,
        caller: &Caller,
        principal: &Principal,
        call: &Call,
        request: &Request,
        effects: &mut ReplyEffects,
    ) -> Result<JsonObject, TaskFault> {
        let op = call.trace.op.as_str();
        let store = self.store_handle().ok_or_else(internal)?;
        if matches!(caller, Caller::Cli { session: None, .. })
            && !matches!(
                request,
                Request::TaskList(_)
                    | Request::TaskGet(_)
                    | Request::TaskDiff(_)
                    | Request::SprintList(_)
                    | Request::SprintGet(_)
                    | Request::TaskEvents(_)
                    | Request::TaskReport(_)
                    | Request::TaskPolicyGet(_)
                    | Request::StrictnessGet(_)
                    | Request::MailList(_)
                    | Request::MergeCheck(_)
            )
        {
            return Err(tasks::denied(caller, op, "owner_only"));
        }
        if let Some(rows) = self.dispatch_rows(caller, op, request, effects) {
            return rows;
        }
        if let Request::TaskDiff(call) = request {
            return task_diff::read(self, &store, caller, &call.args).map(object);
        }
        if matches!(
            request,
            Request::MergeCheck(_) | Request::MergeApprove(_) | Request::MergeRecord(_)
        ) {
            let receipt = call
                .trace
                .op_id
                .as_deref()
                .map(|id| {
                    receipts::request(
                        principal,
                        self.status_data().core.instance_id,
                        op,
                        id,
                        &call.args,
                    )
                })
                .transpose()?;
            return self.dispatch_merge(caller, principal, request, receipt, effects);
        }
        if let Request::ReviewResolve(call) = request {
            return self.dispatch_review_resolve(&store, caller, principal, op, &call.args);
        }
        if matches!(
            request,
            Request::ReviewSubmit(_)
                | Request::ReviewVerifyFix(_)
                | Request::ReviewAllowSameMaker(_)
        ) {
            let receipt = receipts::request(
                principal,
                self.status_data().core.instance_id,
                op,
                call.trace.op_id.as_deref().ok_or_else(internal)?,
                &call.args,
            )?;
            return self.dispatch_review(
                &store,
                caller,
                op,
                request,
                receipt,
                &mut effects.return_stop,
            );
        }
        if matches!(
            request,
            Request::MailSend(_) | Request::MailInbox(_) | Request::MailAck(_)
        ) {
            return self.dispatch_mail(caller, principal, call, request, &mut effects.written);
        }
        if matches!(request, Request::TaskUpdate(request)
            if request.args.head.is_some() && request.args.board_before_id.is_some())
        {
            return Err(tasks::invalid(
                "/args/board_before_id",
                "Move the task separately from updating its commit",
            ));
        }
        if matches!(request, Request::TaskUpdate(request)
            if request.args.head.is_some() && request.args.target.is_some())
        {
            return Err(tasks::invalid(
                "/args/target",
                "Change the target separately from the commit",
            ));
        }
        if let Request::TaskReturn(request) = request
            && call.features.not_done
        {
            not_done::require(&request.args)?;
        }
        if matches!(
            request,
            Request::TaskDispatch(_)
                | Request::TaskReturn(_)
                | Request::TaskRecall(_)
                | Request::TaskReassign(_)
                | Request::TaskClose(_)
                | Request::TaskReopen(_)
        ) || matches!(request, Request::TaskUpdate(request) if request.args.head.is_some())
        {
            let receipt = receipts::request(
                principal,
                self.status_data().core.instance_id,
                op,
                call.trace.op_id.as_deref().ok_or_else(internal)?,
                &call.args,
            )?;
            return self.dispatch_journal(&store, caller, op, request, receipt, effects);
        }
        let mut checks = true;
        let policy_project = match request {
            Request::TaskCreate(request) => {
                tasks::require_planner(caller, op)?;
                Some(request.args.project_id.as_str())
            }
            Request::TaskPolicyGet(request) => {
                let id = request.args.project_id.as_str();
                // While Git does not answer, the step is shown as it asks.
                checks = policy::checks_of_step(self, &store, caller, op, id).unwrap_or(true);
                Some(id)
            }
            Request::TaskUpdate(request) if request.args.head.is_none() => {
                tasks::require_planner(caller, op)?;
                None
            }
            Request::TaskComment(_)
            | Request::TaskArchive(_)
            | Request::SprintCreate(_)
            | Request::SprintUpdate(_)
            | Request::SprintStart(_)
            | Request::SprintPreview(_)
            | Request::SprintComplete(_) => {
                tasks::require_planner(caller, op)?;
                None
            }
            Request::TaskPolicySet(request) => {
                policy::validate_ci_origin(self, &store, caller, &request.args)?;
                let id = &request.args.project_id;
                checks = policy::checks_of_step(self, &store, caller, op, id)?;
                None
            }
            Request::StrictnessGet(request) => {
                let id = &request.args.project_id;
                let project =
                    tasks::project(&store.lock().expect("store poisoned"), caller, op, id)?;
                // Without an answer from Git each branch keeps its step.
                let _ =
                    self.with_git_context(&store, |context| git::forget_gone(context, &project));
                None
            }
            Request::TaskList(_)
            | Request::TaskGet(_)
            | Request::TaskNotDoneSeen(_)
            | Request::StrictnessSet(_)
            | Request::TaskReport(_) => None,
            _ => return Err(tasks::unsupported()),
        };
        let receipt = call
            .trace
            .op_id
            .as_deref()
            .map(|id| {
                receipts::request(
                    principal,
                    self.status_data().core.instance_id,
                    op,
                    id,
                    &call.args,
                )
            })
            .transpose()?;
        if let Some(receipt) = &receipt
            && let Some(result) = receipt.check(&*store.lock().expect("store poisoned"))?
        {
            return Ok(result);
        }
        let source = policy_project
            .map(|project| policy::source(self, &store, caller, op, project))
            .transpose()?
            .flatten();
        let target = target::named(self, &store, caller, op, request)?;
        if let Request::StrictnessSet(call) = request {
            let project = &call.args.project_id;
            // The lines for the roles at work go by the policy too (strictness.md 5).
            let _ = policy::keep(self, &store, caller, op, project);
            if let Some(branch) = &call.args.branch
                && call.args.step.is_some()
            {
                target::known(self, &store, caller, op, project, branch)?;
            }
        }
        let mut store = store.lock().expect("store poisoned");
        if let Some(receipt) = &receipt
            && let Some(result) = receipt.check(&*store)?
        {
            return Ok(result);
        }
        match request {
            Request::SprintCreate(_)
            | Request::SprintUpdate(_)
            | Request::SprintStart(_)
            | Request::SprintPreview(_)
            | Request::SprintComplete(_) => {
                self.dispatch_sprint(&mut store, caller, op, request, receipt)
            }
            Request::TaskList(request) => {
                tasks::project(&store, caller, op, &request.args.project_id)?;
                let mut result = store.task_list(&request.args).map_err(|_| internal())?;
                let mut observations = Vec::new();
                for summary in &mut result.tasks {
                    self.ci_receipts
                        .task_state(&store, summary)
                        .map_err(|_| internal())?;
                    if store
                        .task_has_reviews(&summary.id)
                        .map_err(|_| internal())?
                    {
                        let mut task = store
                            .task(&TaskRef::Id {
                                task_id: summary.id.clone(),
                            })
                            .map_err(|_| internal())?
                            .ok_or_else(internal)?;
                        summary.step = task.summary.step;
                        task.summary = summary.clone();
                        if task.summary.state == TaskState::Closed {
                            let policy = reviews::policy(&store, &task)?;
                            reviews::summarize_closed(&mut task, &policy);
                            *summary = task.summary;
                            continue;
                        }
                        let journal = store.task_reviews(&summary.id).map_err(|_| internal())?;
                        if let Some(inputs) = review_inputs(&store, &task, &journal)? {
                            observations.push((summary, task, journal, inputs));
                        }
                    }
                }
                drop(store);
                for (summary, mut task, journal, inputs) in observations {
                    inputs.summarize(self, &mut task, &journal);
                    *summary = task.summary;
                }
                Ok(object(result))
            }
            Request::TaskGet(request) => {
                let mut task = record::find(&store, caller, op, &request.args.task)?;
                self.ci_receipts
                    .task_state(&store, &mut task.summary)
                    .map_err(|_| internal())?;
                let journal = store
                    .task_reviews(&task.summary.id)
                    .map_err(|_| internal())?;
                let inputs = if task.summary.state == TaskState::Closed {
                    let policy = reviews::policy(&store, &task)?;
                    reviews::summarize_closed(&mut task, &policy);
                    None
                } else {
                    review_inputs(&store, &task, &journal)?
                };
                let mut detail = record::detail(&store, task.clone())?;
                drop(store);
                for assignment in &mut detail.assignments {
                    if assignment.state == TaskAssignmentState::Open {
                        assignment.worker_warning = self.warnings.standing(&assignment.id);
                    }
                }
                if let Some(inputs) = inputs {
                    inputs.summarize(self, &mut task, &journal);
                    detail.summary = task.summary;
                }
                detail.reviews = journal.receipts;
                detail.findings = journal.findings;
                detail.verifications = journal.verifications;
                detail.same_maker = journal.same_maker;
                Ok(object(TaskGetResult { task: detail }))
            }
            Request::TaskReport(request) => {
                let id = &request.args.report_id;
                let (project_id, report) = store
                    .task_report(id)
                    .map_err(|_| internal())?
                    .ok_or_else(|| tasks::missing(caller, op, "report", id))?;
                tasks::project(&store, caller, op, &project_id)?;
                Ok(object(report))
            }
            Request::TaskPolicyGet(request) => {
                let id = &request.args.project_id;
                let project = tasks::project(&store, caller, op, id)?;
                let (policy, initialize) = policy::load(&store, &project, source.as_ref())?;
                if initialize {
                    let _pass = self
                        .lan
                        .fence
                        .pass(principal)
                        .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                    store.put_task_policy(id, &policy).map_err(|_| internal())?;
                }
                let policy =
                    strictness::shown(&store, id, &policy, checks).map_err(|_| internal())?;
                Ok(object(TaskPolicyResult { policy }))
            }
            Request::TaskPolicySet(request) => {
                let _pass = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                let args = &request.args;
                let Some(saved) = strictness::save(&store, caller, args, checks, now())? else {
                    return policy::set(&mut store, caller, args).map(object);
                };
                let mut changes = vec![Change::PutTaskPolicy(&args.project_id, &saved.policy)];
                changes.extend(saved.step.as_ref().map(|step| Change::SetStrictness {
                    project: &args.project_id,
                    branch: None,
                    strictness: Some(step),
                }));
                store.apply(&changes).map_err(|_| internal())?;
                self.publish_steps(&changes);
                Ok(object(TaskPolicyResult {
                    policy: saved.shown,
                }))
            }
            Request::StrictnessGet(request) => {
                let project = tasks::project(&store, caller, op, &request.args.project_id)?;
                strictness::get(&store, &project.id)
                    .map(object)
                    .map_err(|_| internal())
            }
            Request::StrictnessSet(request) if request.args.task_id.is_some() => {
                let receipt = receipt.ok_or_else(internal)?;
                self.set_task_step(&mut store, caller, &request.args, receipt)
            }
            Request::StrictnessSet(request) => {
                let mut receipt = receipt.ok_or_else(internal)?;
                let args = &request.args;
                let mut unchanged = false;
                let strictness = if matches!(caller, Caller::Owner) {
                    strictness::set(&store, caller, args, now())?
                } else {
                    match strictness::propose(&store, caller, args, now())? {
                        Proposal::Held(held) => {
                            unchanged = true;
                            held
                        }
                        Proposal::Ask(subject) => {
                            let terms = Terms {
                                project: args.project_id.clone(),
                                subject: *subject,
                                reasons: vec![ControlApprovalReason::Strictness],
                            };
                            let asked = approvals::Request::for_receipt(&receipt.request, None);
                            return Err(self.approvals.propose(self, &store, &asked, terms));
                        }
                    }
                };
                receipt.request.scope.project_id = Some(args.project_id.clone());
                receipt.request.target = Some(OperationTarget {
                    kind: "project".into(),
                    id: args.project_id.clone(),
                });
                let change = Change::SetStrictness {
                    project: &args.project_id,
                    branch: args.branch.as_deref(),
                    strictness: strictness.as_ref(),
                };
                let result = object(StrictnessSetResult {
                    strictness: strictness.clone(),
                });
                let changes = if unchanged { vec![] } else { vec![change] };
                let result = self.complete_journal(&mut store, receipt, result, &changes)?;
                if unchanged && let Some(branch) = &args.branch {
                    let place = approvals::Place::Branch(branch);
                    self.approvals.proposal_held(self, &args.project_id, place);
                }
                Ok(result)
            }
            Request::TaskCreate(request) => {
                let receipt = receipt.ok_or_else(internal)?;
                let project = tasks::project(&store, caller, op, &request.args.project_id)?;
                let (policy, initialize) = policy::load(&store, &project, source.as_ref())?;
                let created = record::create_for(
                    &store,
                    caller,
                    &policy,
                    &request.args,
                    target.flatten(),
                    now(),
                )?;
                let result =
                    record::result(&created.record, created.journal.data.assignment_id.clone());
                let mut changes = Vec::with_capacity(2);
                if initialize {
                    changes.push(Change::PutTaskPolicy(&project.id, &policy));
                }
                changes.push(Change::InsertTask(
                    &created.record,
                    created.next,
                    &created.journal,
                ));
                self.complete_task(&mut store, receipt, &result, &changes)
            }
            Request::TaskUpdate(request) => {
                let receipt = receipt.ok_or_else(internal)?;
                let mut task = record::find(
                    &store,
                    caller,
                    op,
                    &TaskRef::Id {
                        task_id: request.args.task_id.clone(),
                    },
                )?;
                let at = now();
                let mut args = request.args.clone();
                let neighbors = board::place(&store, caller, &task, &mut args, at)?;
                let journal = record::update_for(&store, caller, &mut task, &args, target, at)?;
                let result = record::result(&task, None);
                let changes: Vec<_> = neighbors
                    .iter()
                    .map(|(task, entry)| Change::UpdateTask(task, entry))
                    .chain(
                        journal
                            .as_ref()
                            .map(|entry| Change::UpdateTask(&task, entry)),
                    )
                    .collect();
                self.complete_task(&mut store, receipt, &result, &changes)
            }
            Request::TaskComment(_) | Request::TaskArchive(_) => {
                let receipt = receipt.ok_or_else(internal)?;
                let (task_id, comment) = match request {
                    Request::TaskComment(request) => {
                        (&request.args.task_id, Some(&request.args.body))
                    }
                    Request::TaskArchive(request) => (&request.args.task_id, None),
                    _ => unreachable!(),
                };
                let mut task = record::find(
                    &store,
                    caller,
                    op,
                    &TaskRef::Id {
                        task_id: task_id.clone(),
                    },
                )?;
                let at = now();
                let entry = match comment {
                    Some(body) => board::comment(caller, &mut task, body, at)?,
                    None => board::archive(caller, &mut task, at)?,
                };
                let result = record::result(&task, None);
                self.complete_task(
                    &mut store,
                    receipt,
                    &result,
                    &[Change::UpdateTask(&task, &entry)],
                )
            }
            Request::TaskNotDoneSeen(request) => {
                let receipt = receipt.ok_or_else(internal)?;
                let id = request.args.task_id.clone();
                let mut task = record::find(&store, caller, op, &TaskRef::Id { task_id: id })?;
                let entry = not_done::seen(caller, &mut task, &request.args.at, now())?;
                let result = record::result(&task, None);
                let change = entry.as_ref().map(|entry| Change::UpdateTask(&task, entry));
                self.complete_task(&mut store, receipt, &result, change.as_slice())
            }
            _ => Err(tasks::unsupported()),
        }
    }

    /// What only shows stored rows, read beside the store's lock (core-ipc.md 7.2). `None`: another
    /// operation.
    fn dispatch_rows(
        &self,
        caller: &Caller,
        op: &str,
        request: &Request,
        effects: &mut ReplyEffects,
    ) -> Option<Result<JsonObject, TaskFault>> {
        let at = &mut effects.read_at;
        Some(match request {
            Request::SprintList(call) => self.read_rows(at, |store| {
                sprint_calls::list(store, caller, op, &call.args)
            }),
            Request::SprintGet(call) => {
                self.read_rows(at, |store| sprint_calls::get(store, caller, op, &call.args))
            }
            Request::TaskEvents(call) => self.read_rows(at, |store| {
                let task_id = call.args.task_id.clone();
                record::find(store, caller, op, &TaskRef::Id { task_id })?;
                store
                    .task_events(&call.args)
                    .map(object)
                    .map_err(|_| internal())
            }),
            Request::MailList(call) => self.read_rows(at, |store| {
                mail::list(self, store, caller, &call.args).map(object)
            }),
            _ => return None,
        })
    }

    fn dispatch_mail(
        self: &Arc<Self>,
        caller: &Caller,
        principal: &Principal,
        call: &Call,
        request: &Request,
        written: &mut Option<Written>,
    ) -> Result<JsonObject, TaskFault> {
        let shared = self.store_handle().ok_or_else(internal)?;
        let mut store = shared.lock().expect("store poisoned");
        let pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        match request {
            Request::MailInbox(request) => {
                let (result, delivery) = mail::inbox(self, &store, caller, &request.args)?;
                *written = Some(delivery.after_write(self));
                Ok(object(result))
            }
            Request::MailAck(request) => {
                mail::ack(self, &mut store, caller, &request.args).map(object)
            }
            Request::MailSend(send) => {
                let receipt = receipts::request(
                    principal,
                    self.status_data().core.instance_id,
                    call.trace.op.as_str(),
                    call.trace.op_id.as_deref().ok_or_else(internal)?,
                    &call.args,
                )?;
                if let Some(result) = receipt.check(&*store)? {
                    return Ok(result);
                }
                let check_scope = |store: &Store| {
                    super::grants::scope(
                        store,
                        caller,
                        principal,
                        &call.trace.op,
                        request,
                        &call.args,
                    )
                };
                // Keep a reply's resolved sender check under the same store lock as admission.
                if send.args.expected_task.is_some() || mail::is_direct_reply(caller, &send.args) {
                    check_scope(&store)?;
                }
                let outgoing = mail::prepare_send(self, &store, caller, principal, &send.args)?;
                if let Some(assignment) = &outgoing.comparison_assignment {
                    let expected = send.args.expected_task.as_ref().ok_or_else(internal)?;
                    let task_id = outgoing.mail.task_id.as_deref().ok_or_else(internal)?;
                    let args = TaskDiffArgs {
                        task_id: task_id.into(),
                        project_id: outgoing.mail.project_id.clone(),
                        base: expected.base.clone(),
                        head: expected.head.clone(),
                    };
                    let input = task_diff::Input::load(&store, caller, &args)?;
                    drop(pass);
                    drop(store);

                    // Keep the repository turn through admission. Both the
                    // queue wait and Git run outside the store and LAN pass.
                    let reservation = input.reserve(self);
                    {
                        let store = shared.lock().expect("store poisoned");
                        let _pass = self
                            .lan
                            .fence
                            .pass(principal)
                            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                        if let Some(result) = receipt.check(&*store)? {
                            return Ok(result);
                        }
                    }
                    let observation = reservation
                        .as_ref()
                        .map_err(Clone::clone)
                        .and_then(|_| input.verify(self, &args.base));

                    let mut store = shared.lock().expect("store poisoned");
                    let pass = self
                        .lan
                        .fence
                        .pass(principal)
                        .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                    if let Some(result) = receipt.check(&*store)? {
                        return Ok(result);
                    }
                    check_scope(&store)?;
                    let fresh = mail::prepare_send(self, &store, caller, principal, &send.args)?;
                    if fresh.mail.to != outgoing.mail.to
                        || fresh.comparison_assignment.as_ref() != Some(assignment)
                        || task_diff::Input::load(&store, caller, &args)? != input
                    {
                        return Err(chain::conflict("changed"));
                    }
                    observation?;
                    drop(pass);
                    return self.complete_mail(&mut store, receipt, fresh);
                }
                drop(pass);
                self.complete_mail(&mut store, receipt, outgoing)
            }
            _ => Err(tasks::unsupported()),
        }
    }

    fn complete_mail(
        self: &Arc<Self>,
        store: &mut Store,
        mut receipt: receipts::Receipt,
        outgoing: mail::Outgoing,
    ) -> Result<JsonObject, TaskFault> {
        receipt.request.scope.project_id = Some(outgoing.mail.project_id.clone());
        receipt
            .request
            .scope
            .task
            .clone_from(&outgoing.mail.task_id);
        receipt.request.target = Some(OperationTarget {
            kind: "message".into(),
            id: outgoing.mail.id.clone(),
        });
        let mut changes = vec![Change::PutMail(&outgoing.mail)];
        changes.extend(outgoing.answered.as_ref().map(Change::PutPlainNotice));
        // Admission takes the fence and holds it through the commit.
        let result = self.complete_journal(store, receipt, object(outgoing.result), &changes)?;
        if let (Some(shown), TaskMailbox::Role { role_id }) =
            (outgoing.held_shown, &outgoing.mail.to)
        {
            self.pty
                .answered_at_silence(store, role_id, &outgoing.mail.id, shown);
        }
        mail::sent(self, store, &outgoing.mail);
        Ok(result)
    }

    fn complete_task(
        &self,
        store: &mut Store,
        mut receipt: receipts::Receipt,
        result: &TaskResult,
        changes: &[Change<'_>],
    ) -> Result<JsonObject, TaskFault> {
        let task = &result.task;
        receipt.request.scope.project_id = Some(task.project_id.clone());
        receipt.request.scope.task = Some(task.id.clone());
        receipt.request.target = Some(OperationTarget {
            kind: "task".into(),
            id: task.id.clone(),
        });
        self.complete_journal(store, receipt, object(result), changes)
    }

    /// `strictness.set` for the own step of a task: the person sets it, and a PM asks the person.
    fn set_task_step(
        self: &Arc<Self>,
        store: &mut Store,
        caller: &Caller,
        args: &StrictnessSetArgs,
        mut receipt: receipts::Receipt,
    ) -> Result<JsonObject, TaskFault> {
        let task_id = args.task_id.as_deref().ok_or_else(internal)?;
        let project = &args.project_id;
        let (held, moved) = if matches!(caller, Caller::Owner) {
            let moved = strictness::set_task(store, caller, args, task_id, now())?;
            (moved.task.own_strictness.clone(), Some(moved))
        } else {
            match strictness::propose(store, caller, args, now())? {
                Proposal::Held(held) => (held, None),
                Proposal::Ask(subject) => {
                    let terms = Terms {
                        project: project.clone(),
                        subject: *subject,
                        reasons: vec![ControlApprovalReason::Strictness],
                    };
                    let asked = approvals::Request::for_receipt(&receipt.request, None);
                    return Err(self.approvals.propose(self, store, &asked, terms));
                }
            }
        };
        receipt.request.scope.project_id = Some(project.clone());
        receipt.request.scope.task = Some(task_id.to_owned());
        receipt.request.target = Some(OperationTarget {
            kind: "task".into(),
            id: task_id.to_owned(),
        });
        let result = object(StrictnessSetResult { strictness: held });
        let change = moved.as_ref().and_then(|moved| {
            let entry = moved.entry.as_ref()?;
            Some(Change::UpdateTask(&moved.task, entry))
        });
        let changes: Vec<_> = change.into_iter().collect();
        let result = self.complete_journal(store, receipt, result, &changes)?;
        if moved.is_none() {
            let place = approvals::Place::Task(task_id);
            self.approvals.proposal_held(self, project, place);
        }
        Ok(result)
    }

    fn publish_steps(&self, changes: &[Change<'_>]) {
        for change in changes {
            let project = match change {
                Change::SetStrictness { project, .. } => *project,
                // The tasks below it may inherit another step now.
                Change::UpdateTask(task, entry)
                    if (entry.data.fields.iter().flatten()).any(|field| field == "strictness") =>
                {
                    task.summary.project_id.as_str()
                }
                _ => continue,
            };
            let project_id = project.to_owned();
            let updated = SubscriptionData::StrictnessUpdated { project_id };
            self.hub.publish(updated, None);
        }
    }

    fn complete_journal(
        &self,
        store: &mut Store,
        receipt: receipts::Receipt,
        response: JsonObject,
        changes: &[Change<'_>],
    ) -> Result<JsonObject, TaskFault> {
        let op_id = receipt.request.op_id;
        let since = store.task_max_event().map_err(|_| internal())?;
        if let Some(replayed) = receipt.admit_completed(
            store,
            &OperationProgress {
                phase: None,
                plan: None,
                trees: Vec::new(),
                unit_kind: None,
                survivors: Survivors::None,
            },
            changes,
            &Completion::Succeeded(response.clone()),
        )? {
            return Ok(replayed);
        }
        tasks::publish(self, store, since);
        for change in changes {
            let Change::MutateTask(_, mutation) = change else {
                continue;
            };
            for write in &mutation.writes {
                if let TaskWrite::DocumentLanguageFirstTask(terminal, generation) = write
                    && let Ok(Some(row)) = store.terminal(terminal)
                    && row.generation == *generation
                    && row.closed_at.is_none()
                {
                    let _ = self.pty.publish_updated(self, store, row);
                }
            }
        }
        tasks::sprints::publish_changes(self, changes);
        self.publish_steps(changes);
        crate::projects::create::publish_operation(self, store, op_id);
        Ok(response)
    }
}

impl Service {
    fn dispatch_journal(
        self: &Arc<Self>,
        shared: &std::sync::Mutex<Store>,
        caller: &Caller,
        op: &str,
        request: &Request,
        mut receipt: receipts::Receipt,
        effects: &mut ReplyEffects,
    ) -> Result<JsonObject, TaskFault> {
        if !matches!(request, Request::TaskReturn(_)) {
            tasks::require_planner(caller, op)?;
        }
        let checks = match request {
            Request::TaskDispatch(call) => {
                strictness::checks_of_task(self, shared, &call.args.task_id)
            }
            _ => true,
        };
        for _ in 0..3 {
            let mut store = shared.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                effects.closing_ci_read = self.closing_ci_read(request, &result);
                return Ok(result);
            }
            let (task_id, override_tree) = match request {
                Request::TaskDispatch(call) => (&call.args.task_id, None),
                Request::TaskReturn(call) => (&call.args.task_id, None),
                Request::TaskClose(call) => (&call.args.task_id, None),
                Request::TaskReopen(call) => (&call.args.task_id, None),
                Request::TaskUpdate(call) => (&call.args.task_id, call.args.worktree_id.as_deref()),
                Request::TaskRecall(call) => {
                    if let Some(id) = &call.args.queued_dispatch_id {
                        let entry = store
                            .queued_dispatch(id)
                            .map_err(|_| internal())?
                            .ok_or_else(|| tasks::missing(caller, op, "queued_dispatch", id))?;
                        let mut task = chain::find(&store, caller, op, &entry.view.task_id)?;
                        let (mutation, view) = tasks::dispatch_queue::recall(
                            &store,
                            caller,
                            &mut task,
                            entry.view,
                            &call.args.why,
                        )?;
                        let mut result = record::result(&task, None);
                        result.queued_dispatch = Some(view);
                        return self.complete_task(
                            &mut store,
                            receipt,
                            &result,
                            &[Change::MutateTask(&task, &mutation)],
                        );
                    }
                    let assignment = call.args.assignment_id.as_deref().ok_or_else(internal)?;
                    let id = store
                        .task_for_assignment(assignment)
                        .map_err(|_| internal())?
                        .ok_or_else(|| tasks::missing(caller, op, "assignment", assignment))?;
                    let mut task = chain::find(&store, caller, op, &id)?;
                    let list = chain::assignments(&store, &task)?;
                    let mutation =
                        chain::recall(&mut task, &list, &store, caller, &call.args, now())?;
                    return self.complete_task(
                        &mut store,
                        receipt,
                        &record::result(&task, Some(assignment.to_owned())),
                        &[Change::MutateTask(&task, &mutation)],
                    );
                }
                Request::TaskReassign(call) => {
                    let (mutations, messages) = chain::reassign(&store, caller, &call.args, now())?;
                    let mut changes = vec![Change::ReassignTaskMail(&call.args)];
                    changes.extend(
                        mutations
                            .iter()
                            .map(|(task, mutation)| Change::MutateTask(task, mutation)),
                    );
                    let result = object(TaskReassignResult {
                        tasks: mutations
                            .iter()
                            .map(|(task, _)| task.summary.clone())
                            .collect(),
                        messages,
                    });
                    receipt.request.scope.project_id = Some(call.args.project_id.clone());
                    return self.complete_journal(&mut store, receipt, result, &changes);
                }
                _ => return Err(internal()),
            };
            let mut task = chain::find(&store, caller, op, task_id)?;
            if matches!(request, Request::TaskUpdate(_))
                && tasks::is_solo(&store, &task.summary.project_id)?
            {
                return Err(tasks::team_required());
            }
            let mut ready_checkout = None;
            let mut subject = None;
            let scoped =
                matches!(request, Request::TaskDispatch(call) if call.args.review_part.is_some());
            let mut review_manifest = scoped.then(crate::git::ReviewManifest::new);
            let ready_return = match request {
                Request::TaskReturn(call) => {
                    let assignments = chain::assignments(&store, &task)?;
                    let holder = returns::holder(caller, &task, &assignments)?;
                    (call.args.result == TaskReturnResult::Ready).then_some(holder.purpose)
                }
                _ => None,
            };
            let dispatch = matches!(request, Request::TaskDispatch(_));
            let review = matches!(request, Request::TaskDispatch(call) if call.args.purpose == TaskDispatchPurpose::Review);
            let update = matches!(request, Request::TaskUpdate(_));
            if dispatch || update {
                chain::planner_in_chain(&store, caller, op, &task)?;
                record::require_open(&task)?;
            }
            if ready_return.is_some() || update || dispatch && task.summary.head.is_some() {
                let checkout = returns::Checkout::load(&store, &task, override_tree)?;
                let journal = store
                    .latest_task_event(task_id)
                    .map_err(|_| internal())?
                    .map(|event| event.n);
                drop(store);
                let observation = (|| -> Result<_, TaskFault> {
                    if let Some(checkout) = &checkout {
                        if dispatch {
                            let tip = checkout.tip(self)?;
                            let reviewed = if review {
                                let head = task.summary.head.as_deref().ok_or_else(internal)?;
                                returns::check_tip(head, &tip).and_then(|()| {
                                    checkout.base(self, head).map(|base| TaskSubject::Commit {
                                        base,
                                        head: head.into(),
                                    })
                                })
                            } else {
                                Err(internal())
                            };
                            let manifest = if scoped && review {
                                Some(tasks::review_parts::manifest(
                                    self,
                                    Some(checkout),
                                    Some(reviewed.as_ref().map_err(Clone::clone)?),
                                )?)
                            } else {
                                None
                            };
                            return Ok((None, Some(tip), review.then_some(reviewed), manifest));
                        }
                        let ready = match request {
                            Request::TaskReturn(call) => checkout.ready(
                                self,
                                call.args.head.as_deref(),
                                call.args.report.is_some(),
                                ready_return == Some(TaskPurpose::Work),
                            )?,
                            Request::TaskUpdate(call) => {
                                checkout.ready(self, call.args.head.as_deref(), false, false)?
                            }
                            _ => return Err(internal()),
                        };
                        Ok((Some(ready), None, None, None))
                    } else if matches!(request, Request::TaskReturn(call) if call.args.head.is_some())
                        && task.summary.worktree_id.is_none()
                    {
                        Err(returns::task_worktree_required())
                    } else if update || review || task.summary.worktree_id.is_some() {
                        Err(returns::git_unavailable())
                    } else {
                        Ok((None, None, None, None))
                    }
                })();
                store = shared.lock().expect("store poisoned");
                let _admission_pass = self
                    .lan
                    .fence
                    .pass(&receipt.request.principal)
                    .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                if let Some(result) = receipt.check(&*store)? {
                    return Ok(result);
                }
                let fresh = chain::find(&store, caller, op, task_id)?;
                if fresh.summary != task.summary
                    || store
                        .latest_task_event(task_id)
                        .map_err(|_| internal())?
                        .map(|event| event.n)
                        != journal
                    || returns::Checkout::load(&store, &fresh, override_tree)? != checkout
                {
                    continue;
                }
                let (ready, tip, reviewed, manifest) = observation?;
                if let Some(tip) = tip {
                    let since = store.task_max_event().map_err(|_| internal())?;
                    store
                        .apply(&[Change::ObserveTaskHead(task_id, &tip, now())])
                        .map_err(|_| internal())?;
                    tasks::publish(self, &store, since);
                    task = chain::find(&store, caller, op, task_id)?;
                }
                ready_checkout = ready;
                subject = reviewed.transpose()?;
                if manifest.is_some() {
                    review_manifest = manifest;
                }
            }
            let mut review_pool = None;
            if let Request::TaskDispatch(call) = request
                && review
                && call.args.same_maker.is_some()
            {
                let args = &call.args;
                let role = if let TaskHolder::Role { role_id } = &args.to {
                    Some(chain::role_receiver(
                        &store,
                        caller,
                        op,
                        &task.summary.project_id,
                        role_id,
                    )?)
                } else {
                    None
                };
                let list = chain::assignments(&store, &task)?;
                let policy = reviews::policy(&store, &task)?;
                let admission = reviews::ReviewDispatch {
                    to: &args.to,
                    role: role.as_ref(),
                    same_maker: args.same_maker.as_ref(),
                    pool: None,
                };
                if admission.needs_pool(&policy, &list) {
                    let authors = Authors::new(&list);
                    let event = store.latest_task_event(task_id).map_err(|_| internal())?;
                    drop(store);
                    let pool =
                        Pool::read(self, &receipt.request.principal, &task, &authors.vendors)?;
                    store = shared.lock().expect("store poisoned");
                    if let Some(result) = receipt.check(&*store)? {
                        return Ok(result);
                    }
                    if store.latest_task_event(task_id).map_err(|_| internal())? != event {
                        continue;
                    }
                    task = chain::find(&store, caller, op, task_id)?;
                    returns::check_subject(&task, subject.as_ref())?;
                    review_pool = Some(pool);
                }
            }
            let at = now();
            let mut allowed = None;
            let mut unread_dispatch = None;
            let (mutation, assignment) = match request {
                Request::TaskDispatch(call) => {
                    let args = &call.args;
                    let role = match &args.to {
                        TaskHolder::Role { role_id } => Some(chain::role_receiver(
                            &store,
                            caller,
                            op,
                            &task.summary.project_id,
                            role_id,
                        )?),
                        TaskHolder::Cli { .. } => None,
                    };
                    if review && subject.is_none() {
                        subject = returns::report_subject(&store, &task)?;
                    }
                    let assignment = TaskAssignArgs {
                        task_id: args.task_id.clone(),
                        purpose: args.purpose,
                        note: args.note.clone(),
                        continues: args.continues.clone(),
                        same_maker: args.same_maker.clone(),
                        review_plan: args.review_plan.clone(),
                        review_part: args.review_part.clone(),
                    };
                    let returning =
                        tasks::dispatch_queue::returning(&store, role.as_ref(), args.purpose)?;
                    let mut assigned = task.clone();
                    let mut plan = chain::dispatch(
                        &store,
                        &mut assigned,
                        chain::Dispatch {
                            caller,
                            op,
                            args: &assignment,
                            to: args.to.clone(),
                            role: role.as_ref(),
                            launch: returning.as_ref(),
                            subject,
                            review_pool: review_pool.as_ref(),
                            review_manifest: review_manifest.as_ref(),
                            checks,
                            at,
                        },
                    )
                    .map_err(|mut refusal| {
                        if refusal.code != ErrorCode::RoleBusy {
                            return refusal;
                        }
                        let Some(role) = role
                            .as_ref()
                            .filter(|role| store.has_unread_dispatch(&role.id).unwrap_or(false))
                        else {
                            return refusal;
                        };
                        let verified = role.session.as_ref().is_some_and(|session| {
                            session.client != crate::wire::agents::AccountClient::OpenCode2
                                && session.verification
                                    == crate::wire::agents::AdapterVerification::Verified
                                && session.resumable
                        });
                        let terminal = role
                            .terminal_id
                            .as_deref()
                            .and_then(|id| store.terminal(id).ok().flatten());
                        let can_restart = terminal.is_some_and(|row| match row.state {
                            crate::wire::terminals::State::Starting
                            | crate::wire::terminals::State::Running => {
                                let task = refusal
                                    .details
                                    .get("task_id")
                                    .and_then(serde_json::Value::as_str);
                                task.is_some_and(|task| {
                                    match self.pty.dispatch_idle(
                                        self,
                                        &store,
                                        &receipt.request.principal,
                                        &row,
                                        role,
                                        task,
                                    ) {
                                        Ok(crate::pty::DispatchReadiness::Resume(_)) => true,
                                        Ok(crate::pty::DispatchReadiness::Unread(unread)) => {
                                            unread.resume || unread.resume_by_owner
                                        }
                                        _ => false,
                                    }
                                })
                            }
                            _ => verified,
                        });
                        if can_restart {
                            if crate::ipc::control::grants::check_role_mutation(
                                &store,
                                &receipt.request.principal,
                                "agent.relaunch",
                                &role.id,
                            )
                            .is_ok()
                            {
                                refusal
                                    .details
                                    .insert("resume_role".into(), role.key.clone().into());
                                refusal.details.insert("resume_only".into(), true.into());
                            } else {
                                refusal
                                    .details
                                    .insert("resume_by_owner".into(), true.into());
                                refusal.details.insert("resume_only".into(), true.into());
                            }
                        }
                        refusal
                    })?;
                    let mut idle_input = None;
                    let mut resume = returning;
                    if resume.is_none()
                        && let Some(role) = role.as_ref()
                        && let Some(id) = role.terminal_id.as_deref()
                        && let Some(terminal) = store.terminal(id).map_err(|_| internal())?
                    {
                        match self.pty.dispatch_idle(
                            self,
                            &store,
                            &receipt.request.principal,
                            &terminal,
                            role,
                            task_id,
                        )? {
                            crate::pty::DispatchReadiness::Resume(idle)
                            | crate::pty::DispatchReadiness::Removing(idle) => {
                                if store
                                    .idle_dispatch_queued(&role.id, terminal.generation, task_id)
                                    .map_err(|_| internal())?
                                {
                                    return Err(chain::conflict("changed"));
                                }
                                idle_input = Some(idle.position);
                                resume = Some(terminal);
                            }
                            crate::pty::DispatchReadiness::Unread(unread)
                            | crate::pty::DispatchReadiness::KeyRefused(unread, _) => {
                                unread_dispatch = Some(unread);
                            }
                            crate::pty::DispatchReadiness::Mail => {}
                        }
                    }
                    if let Some(terminal) = resume.as_ref() {
                        let mut mutation = crate::store::tasks::TaskMutation::default();
                        // The dispatcher holds the task while its request waits.
                        chain::succeed(&store, caller, &mut task, at)?;
                        tasks::dispatch_queue::supersede(&store, &mut task, &mut mutation, at)?;
                        let dispatcher = record::actor(caller)?;
                        let mut dispatch = tasks::dispatch_queue::new_dispatch(
                            &store,
                            &receipt,
                            args,
                            terminal,
                            dispatcher,
                            plan.attempt,
                            at,
                        )?;
                        dispatch.idle_input = idle_input;
                        let pending = dispatch.view.clone();
                        tasks::dispatch_queue::added(&mut task, &mut mutation, dispatch, at);
                        let mut result = record::result(&task, None);
                        result.queued_dispatch = Some(pending);
                        return self.complete_task(
                            &mut store,
                            receipt,
                            &result,
                            &[Change::MutateTask(&task, &mutation)],
                        );
                    }
                    task = assigned;
                    tasks::dispatch_queue::supersede(&store, &mut task, &mut plan.mutation, at)?;
                    allowed = self.same_maker_allowed(
                        &store,
                        &receipt,
                        request.approval_id(),
                        &task,
                        role.as_ref(),
                        &plan.mutation,
                    )?;
                    (plan.mutation, Some(plan.id))
                }
                Request::TaskReturn(call) => {
                    let (mut mutation, id) = returns::return_task(
                        &store,
                        caller,
                        &mut task,
                        &call.args,
                        ready_checkout,
                        at,
                    )?;
                    effects.return_stop =
                        self.pty
                            .record_return_stop(&store, caller, &task, &mut mutation)?;
                    (mutation, Some(id))
                }
                Request::TaskUpdate(call) => {
                    let mut mutation = crate::store::tasks::TaskMutation::default();
                    if let Some(mut event) =
                        record::update(&store, caller, &mut task, &call.args, at)?
                    {
                        if let Some(branch) = ready_checkout.map(|ready| ready.branch)
                            && task.summary.branch.as_ref() != Some(&branch)
                        {
                            task.summary.branch = Some(branch);
                            event
                                .data
                                .fields
                                .get_or_insert_with(Vec::new)
                                .push("branch".into());
                        }
                        event.data.head.clone_from(&call.args.head);
                        mutation.events.push(event);
                    }
                    (mutation, None)
                }
                Request::TaskClose(call) => (
                    close::close(&store, caller, &mut task, &call.args, None, at)?,
                    None,
                ),
                Request::TaskReopen(call) => (
                    close::reopen(&store, caller, &mut task, &call.args, at)?,
                    None,
                ),
                _ => return Err(internal()),
            };
            let change = Change::MutateTask(&task, &mutation);
            let changes = if mutation.events.is_empty() {
                &[][..]
            } else {
                std::slice::from_ref(&change)
            };
            let mut result = record::result(&task, assignment);
            result.unread_dispatch = unread_dispatch;
            let result = self.complete_task(&mut store, receipt, &result, changes)?;
            effects.closing_ci_read = self.closing_ci_read(request, &result);
            if let Some(allowed) = &allowed {
                self.approvals.consume(self, allowed);
            }
            if matches!(request, Request::TaskClose(_)) && !changes.is_empty() {
                effects.closed_tasks.push(task.summary);
            }
            return Ok(result);
        }
        Err(chain::conflict("changed"))
    }

    pub(super) fn closing_ci_read(
        &self,
        request: &Request,
        result: &JsonObject,
    ) -> Option<tasks::ci_receipts::ClosingRead> {
        match request {
            Request::TaskClose(_) => self
                .ci_receipts
                .closing_read(result.get("task").into_iter()),
            Request::MergeRecord(_) => self
                .ci_receipts
                .closing_read(result.get("tasks")?.as_array()?.iter()),
            _ => None,
        }
    }

    pub(super) fn spawn_closed_task_reap(
        self: &Arc<Self>,
        caller: &Caller,
        tasks: Vec<TaskSummary>,
    ) {
        if tasks.is_empty() {
            return;
        }
        let Some(runtime) = self.runtime_handle.get() else {
            return;
        };
        let service = self.clone();
        let caller = caller.clone();
        runtime.spawn_blocking(move || {
            let Some(store) = service.store_handle() else {
                return;
            };
            for task in &tasks {
                if service.pty.check_stopping().is_err() {
                    return;
                }
                service
                    .pty
                    .reap_after_close(&service, &store, &caller, task);
                service.record_close(&store, task);
            }
            service.ask_cleanup(&tasks);
        });
    }
}

struct ReviewSummaryInputs {
    round_granted: bool,
    policy: TaskPolicy,
    checkout: Option<returns::Checkout>,
    report: Option<TaskSubject>,
    assignments: Vec<TaskAssignment>,
}

impl ReviewSummaryInputs {
    fn summarize(
        self,
        service: &Service,
        task: &mut crate::store::tasks::TaskRecord,
        journal: &crate::store::tasks::Reviews,
    ) {
        reviews::summarize(
            service,
            task,
            journal,
            self.checkout.as_ref(),
            self.report,
            &self.policy,
            &self.assignments,
        );
        if let Some(review) = &mut task.summary.review {
            review.opening = Some(crate::supervisor::timestamp(task.opened_at));
            review.round_granted = self.round_granted;
        }
    }
}

fn review_inputs(
    store: &Store,
    task: &crate::store::tasks::TaskRecord,
    journal: &crate::store::tasks::Reviews,
) -> Result<Option<ReviewSummaryInputs>, TaskFault> {
    if journal.latest(task).is_none()
        && journal.latest_plan(task).is_none()
        && journal.review_hold(task).is_none()
    {
        return Ok(None);
    }
    let report = if task.summary.report_id.is_some() {
        returns::report_subject(store, task)?
    } else {
        None
    };
    let policy = reviews::policy(store, task)?;
    let max = task.max_review_rounds.unwrap_or(policy.max_review_rounds);
    let round_granted = store
        .task_review_grant(task, journal.rounds_used, max)
        .map_err(|_| internal())?
        .is_some();
    Ok(Some(ReviewSummaryInputs {
        round_granted,
        policy,
        checkout: returns::Checkout::load(store, task, None)?,
        report,
        assignments: if journal.latest_plan(task).is_some_and(|plan| plan.split())
            || journal
                .latest_slot(task)
                .is_some_and(|slot| slot.called_off)
        {
            chain::assignments(store, task)?
        } else {
            Vec::new()
        },
    }))
}

enum ReviewObservation {
    Submission(Option<TaskReviewReceiptFiles>, bool, Option<TaskSubject>),
    Verification(Box<(TaskRecord, TaskMutation, TaskResult)>),
    SameMaker(Pool),
}

impl Service {
    fn dispatch_review_resolve(
        &self,
        shared: &std::sync::Mutex<Store>,
        caller: &Caller,
        principal: &Principal,
        op: &str,
        args: &ReviewResolveArgs,
    ) -> Result<JsonObject, TaskFault> {
        let id = &args.task_id;
        for _ in 0..3 {
            let store = shared.lock().expect("store poisoned");
            let task = chain::find(&store, caller, op, id)?;
            reviews::planning_holder(&store, caller, op, &task)?;
            let checkout = returns::Checkout::load(&store, &task, None)?;
            let event = store.latest_task_event(id).map_err(|_| internal())?;
            let mut updated = task.clone();
            let mutation = reviews::resolve(&store, caller, &mut updated, args, now())?;
            drop(store);
            let observed = reviews::check_resolution(self, &task, args, checkout.as_ref());

            let mut store = shared.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            let fresh = chain::find(&store, caller, op, id)?;
            if fresh.summary != task.summary
                || store.latest_task_event(id).map_err(|_| internal())? != event
                || returns::Checkout::load(&store, &fresh, None)? != checkout
            {
                continue;
            }
            reviews::planning_holder(&store, caller, op, &fresh)?;
            observed?;
            if !mutation.events.is_empty() {
                let since = store.task_max_event().map_err(|_| internal())?;
                store
                    .apply(&[Change::MutateTask(&updated, &mutation)])
                    .map_err(|_| internal())?;
                tasks::publish(self, &store, since);
            }
            return Ok(object(record::result(&updated, None)));
        }
        Err(chain::conflict("changed"))
    }

    fn dispatch_review(
        self: &Arc<Self>,
        shared: &std::sync::Mutex<Store>,
        caller: &Caller,
        op: &str,
        request: &Request,
        receipt: receipts::Receipt,
        return_stop: &mut bool,
    ) -> Result<JsonObject, TaskFault> {
        let id = match request {
            Request::ReviewSubmit(call) => &call.args.task_id,
            Request::ReviewVerifyFix(call) => &call.args.task_id,
            Request::ReviewAllowSameMaker(call) => &call.args.task_id,
            _ => return Err(internal()),
        };
        for _ in 0..3 {
            let mut store = shared.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let mut task = chain::find(&store, caller, op, id)?;
            if !matches!(request, Request::ReviewSubmit(_)) {
                reviews::planning_holder(&store, caller, op, &task)?;
            }
            let list = chain::assignments(&store, &task)?;
            let checkout = returns::Checkout::load(&store, &task, None)?;
            let event = store.latest_task_event(id).map_err(|_| internal())?;
            let mut verification_evidence = None;
            let planned = match request {
                Request::ReviewSubmit(call) => {
                    let (assignment, subject) =
                        reviews::submitting(caller, &task, &list, &call.args.of)?;
                    let slot = if assignment.part.is_some() {
                        store
                            .task_review_slots(id, Some(task.opened_at), true)
                            .map_err(|_| internal())?
                            .into_iter()
                            .find(|(id, _)| id == &assignment.id)
                            .map(|(_, slot)| slot)
                    } else {
                        None
                    };
                    let report = task
                        .summary
                        .report_id
                        .as_ref()
                        .map(|_| returns::report_subject(&store, &task))
                        .transpose()?
                        .flatten();
                    drop(store);
                    let files = reviews::files(
                        self,
                        checkout.as_ref(),
                        subject,
                        &call.args.report,
                        slot.as_ref(),
                    );
                    let current = reviews::offered(
                        self,
                        checkout.as_ref(),
                        report,
                        task.summary.head.as_deref(),
                    )
                    .ok();
                    let repo = checkout
                        .as_ref()
                        .and_then(|checkout| checkout.path(self).ok())
                        .map(|path| (&self.git, path));
                    let covers = current.as_ref().is_some_and(|current| {
                        if let Some(slot) = &slot {
                            return slot.subject == *current
                                || tasks::review_parts::manifest(
                                    self,
                                    checkout.as_ref(),
                                    Some(current),
                                )
                                .is_ok_and(|manifest| {
                                    matches!(current, TaskSubject::Commit { .. })
                                        && slot.covers(&manifest, &[])
                                });
                        }
                        tasks::coverage::coverage(repo, subject, current)
                            .is_ok_and(|evidence| evidence != tasks::coverage::Coverage::Stale)
                    });
                    store = shared.lock().expect("store poisoned");
                    files.map(|files| ReviewObservation::Submission(files, covers, current))
                }
                Request::ReviewVerifyFix(call) => {
                    let evidence = reviews::verify_evidence(&store, &task, &call.args)?;
                    let mut updated = task.clone();
                    chain::succeed(&store, caller, &mut updated, now())?;
                    drop(store);
                    let observed = reviews::verify(
                        self,
                        caller,
                        &mut updated,
                        &call.args,
                        checkout.as_ref(),
                        &evidence,
                        now(),
                    );
                    store = shared.lock().expect("store poisoned");
                    verification_evidence = Some(evidence);
                    observed.map(|(mutation, result)| {
                        ReviewObservation::Verification(Box::new((updated, mutation, result)))
                    })
                }
                Request::ReviewAllowSameMaker(call) => {
                    let journal = store.task_reviews(id).map_err(|_| internal())?;
                    let policy = reviews::policy(&store, &task)?;
                    let authors = Authors::new(&list);
                    reviews::exception_review(&task, &journal, &authors, &policy, &call.args)?;
                    drop(store);
                    let pool =
                        Pool::read(self, &receipt.request.principal, &task, &authors.vendors);
                    store = shared.lock().expect("store poisoned");
                    pool.map(ReviewObservation::SameMaker)
                }
                _ => return Err(internal()),
            };
            let _pass = self
                .lan
                .fence
                .pass(&receipt.request.principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let fresh = chain::find(&store, caller, op, id)?;
            if fresh.summary != task.summary
                || store.latest_task_event(id).map_err(|_| internal())? != event
                || returns::Checkout::load(&store, &fresh, None)? != checkout
            {
                continue;
            }
            task = fresh;
            if !matches!(request, Request::ReviewSubmit(_)) {
                reviews::planning_holder(&store, caller, op, &task)?;
            }
            if let Request::ReviewVerifyFix(call) = request
                && !reviews::verify_evidence(&store, &task, &call.args)
                    .is_ok_and(|fresh| verification_evidence == Some(fresh))
            {
                continue;
            }
            let mut allowed = None;
            let (mutation, result) = match (request, planned?) {
                (
                    Request::ReviewSubmit(call),
                    ReviewObservation::Submission(files, covers, current),
                ) => {
                    let list = chain::assignments(&store, &task)?;
                    let (mut mutation, result) = reviews::submit(
                        &store,
                        caller,
                        &mut task,
                        &call.args,
                        &list,
                        (files, covers, current.as_ref()),
                        now(),
                    )?;
                    *return_stop =
                        self.pty
                            .record_return_stop(&store, caller, &task, &mut mutation)?;
                    (mutation, result)
                }
                (_, ReviewObservation::Verification(verification)) => {
                    let (updated, mutation, result) = *verification;
                    task = updated;
                    (mutation, result)
                }
                (Request::ReviewAllowSameMaker(call), ReviewObservation::SameMaker(pool)) => {
                    let list = chain::assignments(&store, &task)?;
                    let (mutation, result) = reviews::allow_same_maker(
                        &store,
                        caller,
                        &mut task,
                        &call.args,
                        &list,
                        &pool,
                        now(),
                    )?;
                    allowed = self.same_maker_allowed(
                        &store,
                        &receipt,
                        request.approval_id(),
                        &task,
                        None,
                        &mutation,
                    )?;
                    (mutation, result)
                }
                _ => return Err(internal()),
            };
            let result = self.complete_task(
                &mut store,
                receipt,
                &result,
                &[Change::MutateTask(&task, &mutation)],
            )?;
            if let Some(allowed) = &allowed {
                self.approvals.consume(self, allowed);
            }
            return Ok(result);
        }
        Err(chain::conflict("changed"))
    }

    /// The person's yes to an exception that a role asks for. None: the step asks nobody, or the
    /// change makes no exception.
    fn same_maker_allowed(
        self: &Arc<Self>,
        store: &Store,
        receipt: &receipts::Receipt,
        approval: Option<&str>,
        task: &TaskRecord,
        reviewer: Option<&AdapterRole>,
        mutation: &TaskMutation,
    ) -> Result<Option<approvals::Checked>, TaskFault> {
        let exception = mutation.writes.iter().find_map(|write| match write {
            TaskWrite::SameMaker(exception, _) => Some(exception),
            _ => None,
        });
        let Some(exception) = exception else {
            return Ok(None);
        };
        let vendors = &exception.reviewer_vendors;
        let Some(asked) = strictness::same_maker(store, task, vendors, &exception.why)? else {
            return Ok(None);
        };
        let terms = Terms {
            project: task.summary.project_id.clone(),
            subject: ControlApprovalSubject {
                role_key: reviewer.map(|role| role.key.clone()),
                role_title: reviewer.map(|role| role.shown_title().into()),
                same_maker: Some(asked),
                ..ControlApprovalSubject::default()
            },
            reasons: vec![ControlApprovalReason::Strictness],
        };
        let request = approvals::Request::for_receipt(&receipt.request, approval);
        self.approvals.check(self, store, &request, terms).map(Some)
    }
}
