use std::time::{Duration, Instant};

use super::{Caller, ReplyEffects, Service, Store, internal, object, receipts};
use crate::{
    ipc::Fault,
    meter::Meter,
    store::{Change, OperationTarget},
    supervisor::now,
    tasks::{self, TaskFault, chain, merge},
    wire::{JsonObject, common::Principal, requests::Request, tasks::*},
};

enum Mode<'a> {
    Check,
    Approve(&'a MergeApproveArgs),
    Record(&'a MergeRecordArgs),
}

impl Service {
    /// A check and an approval say in the log where the check spent its time (logging.md 3.4),
    /// also when the caller has stopped waiting for the answer.
    pub(super) fn dispatch_merge(
        &self,
        caller: &Caller,
        principal: &Principal,
        request: &Request,
        receipt: Option<receipts::Receipt>,
        effects: &mut ReplyEffects,
    ) -> Result<JsonObject, TaskFault> {
        let (op, members) = match request {
            Request::MergeCheck(call) => ("merge.check", call.args.task_ids.len()),
            Request::MergeApprove(call) => ("merge.approve", call.args.members.len()),
            _ => return self.merge(caller, principal, request, receipt, effects, &mut 0),
        };
        let (meter, began, mut passes) = (Meter::start(), Instant::now(), 0);
        let result = self.merge(caller, principal, request, receipt, effects, &mut passes);
        if passes > 0 {
            let parts = meter.parts();
            let ms = |time: Duration| time.as_millis() as u64;
            let code = result.as_ref().err();
            let code = code.map(|fault| crate::log::wire(&fault.code));
            tracing::info!(
                op = %op,
                members,
                passes,
                ms = ms(began.elapsed()),
                ci_turn_ms = ms(parts.ci_turn),
                github_ms = ms(parts.github),
                github_calls = parts.github_calls,
                git_ms = ms(parts.git),
                git_calls = parts.git_calls,
                code = code.map(tracing::field::display),
                "merge check timed"
            );
        }
        result
    }

    /// `passes` counts how often the check itself ran.
    fn merge(
        &self,
        caller: &Caller,
        principal: &Principal,
        request: &Request,
        receipt: Option<receipts::Receipt>,
        effects: &mut ReplyEffects,
        passes: &mut u32,
    ) -> Result<JsonObject, TaskFault> {
        let (op, project, mode) = match request {
            Request::MergeCheck(call) => ("merge.check", &call.args.project_id, Mode::Check),
            Request::MergeApprove(call) => (
                "merge.approve",
                &call.args.project_id,
                Mode::Approve(&call.args),
            ),
            Request::MergeRecord(call) => (
                "merge.record",
                &call.args.project_id,
                Mode::Record(&call.args),
            ),
            _ => return Err(internal()),
        };
        let shared = self.store_handle().ok_or_else(internal)?;
        for _ in 0..3 {
            let store = shared.lock().expect("store poisoned");
            if let Some(receipt) = &receipt
                && let Some(result) = receipt.check(&*store)?
            {
                effects.closing_ci_read = self.closing_ci_read(request, &result);
                return Ok(result);
            }
            tasks::project(&store, caller, op, project)?;
            let approval = mode.approval(&store, project)?;
            let (ids, heads): (Vec<_>, Option<Vec<_>>) = match (request, &approval) {
                (Request::MergeCheck(call), _) => (call.args.task_ids.clone(), None),
                (Request::MergeApprove(call), _) => {
                    let (ids, heads) = call
                        .args
                        .members
                        .iter()
                        .map(|m| (m.task_id.clone(), m.head.as_str()))
                        .unzip();
                    (ids, Some(heads))
                }
                (_, Some(approval)) => {
                    let (ids, heads) = approval
                        .members
                        .iter()
                        .map(|m| match &m.subject {
                            TaskSubject::Commit { head, .. } => {
                                Ok((m.task_id.clone(), head.as_str()))
                            }
                            TaskSubject::Report { .. } => Err(internal()),
                        })
                        .collect::<Result<Vec<_>, _>>()?
                        .into_iter()
                        .unzip();
                    (ids, Some(heads))
                }
                (Request::MergeRecord(call), None) => {
                    let (ids, heads) = call
                        .args
                        .members
                        .as_ref()
                        .ok_or_else(internal)?
                        .iter()
                        .map(|m| (m.task_id.clone(), m.head.as_str()))
                        .unzip();
                    (ids, Some(heads))
                }
                _ => return Err(internal()),
            };
            let load = |store: &Store| {
                merge::Input::load(store, caller, op, project, &ids, heads.as_deref())
            };
            let input = load(&store)?;
            if let Mode::Approve(args) = mode {
                merge::require_head(&args.integration_head, input.integration_head())?;
            }
            drop(store);
            let observed = match mode {
                Mode::Check | Mode::Approve(_) => {
                    *passes += 1;
                    Observation::Check(input.check(self)?)
                }
                Mode::Record(args) => {
                    Observation::Record(input.proof(self, args, approval.clone())?)
                }
            };
            let mut store = shared.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            if let Some(receipt) = &receipt
                && let Some(result) = receipt.check(&*store)?
            {
                effects.closing_ci_read = self.closing_ci_read(request, &result);
                return Ok(result);
            }
            let fresh = load(&store)?;
            if !input.unchanged(&fresh) || approval != mode.approval(&store, project)? {
                continue;
            }
            let at = now();
            let written = match observed {
                Observation::Check(check) => {
                    let since = store.task_max_event().map_err(|_| internal())?;
                    let changes = check
                        .moved
                        .iter()
                        .map(|(id, tip)| Change::ObserveTaskHead(id, tip, at))
                        .collect::<Vec<_>>();
                    store.apply(&changes).map_err(|_| internal())?;
                    tasks::publish(self, &store, since);
                    if let Mode::Check = mode {
                        return Ok(object(MergeCheckResult { check: check.wire }));
                    }
                    fresh.approve(&store, caller, check, at)?
                }
                Observation::Record(recorded) => fresh.record(&store, caller, recorded, at)?,
            };
            let mut receipt = receipt.ok_or_else(internal)?;
            receipt.request.scope.project_id = Some(project.clone());
            receipt.request.target = Some(OperationTarget {
                kind: "merge".into(),
                id: written.receipt.id.clone(),
            });
            let mut changes = vec![Change::PutTaskMerge(&written.receipt, at)];
            changes.extend(
                written
                    .tasks
                    .iter()
                    .map(|(task, mutation)| Change::MutateTask(task, mutation)),
            );
            let response = object(MergeReceiptResult {
                receipt: written.receipt.clone(),
                tasks: written
                    .tasks
                    .iter()
                    .map(|(task, _)| task.summary.clone())
                    .collect(),
            });
            let response = self.complete_journal(&mut store, receipt, response, &changes)?;
            if matches!(mode, Mode::Record(_)) {
                effects.closing_ci_read = self.closing_ci_read(request, &response);
                effects
                    .closed_tasks
                    .extend(written.tasks.into_iter().map(|(task, _)| task.summary));
            }
            return Ok(response);
        }
        Err(chain::conflict("changed"))
    }
}

enum Observation {
    Check(merge::Check),
    Record(merge::Recorded),
}

impl Mode<'_> {
    fn approval(
        &self,
        store: &Store,
        project: &str,
    ) -> Result<Option<TaskMergeReceipt>, TaskFault> {
        let Self::Record(args) = self else {
            return Ok(None);
        };
        match (&args.receipt_id, &args.members) {
            (Some(id), None) => store
                .task_merge_receipt(project, id)
                .map_err(|_| internal())?
                .filter(|receipt| receipt.state == TaskMergeReceiptState::Approved)
                .map(Some)
                .ok_or_else(|| chain::conflict("changed")),
            (None, Some(_)) => Ok(None),
            _ => Err(tasks::invalid(
                "/args",
                "Provide either the approval or the members",
            )),
        }
    }
}
