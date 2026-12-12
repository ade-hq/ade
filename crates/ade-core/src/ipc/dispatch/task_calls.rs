use super::{Call, Caller, Fault, Service, internal, object, receipts};
use crate::{
    store::{Change, Completion, OperationProgress, OperationTarget, Store},
    supervisor::now,
    tasks::{self, TaskFault, policy, record},
    wire::{
        JsonObject,
        common::Principal,
        events::SubscriptionData,
        requests::Request,
        tasks::{
            TaskGetResult, TaskMailUpdatedData, TaskPolicyResult, TaskRef, TaskResult,
            TaskUpdatedData,
        },
        terminals::Survivors,
    },
};

impl Service {
    #[cfg(test)]
    pub(crate) fn dispatch_task_as(
        &self,
        caller: &Caller,
        principal: &Principal,
        message: serde_json::Value,
    ) -> Result<JsonObject, TaskFault> {
        let features = super::Features {
            agents: true,
            tasks: true,
            ..super::Features::default()
        };
        let call = self.decode_call(message, features, false).unwrap();
        let request = call.decoded.as_ref().unwrap();
        self.dispatch_task(caller, principal, &call, request)
    }

    pub(super) fn dispatch_task(
        &self,
        caller: &Caller,
        principal: &Principal,
        call: &Call,
        request: &Request,
    ) -> Result<JsonObject, TaskFault> {
        let op = call.trace.op.as_str();
        let store = self.store_handle().ok_or_else(internal)?;
        let policy_project = match request {
            Request::TaskCreate(request) => {
                tasks::require_planner(caller, op)?;
                Some(request.args.project_id.as_str())
            }
            Request::TaskPolicyGet(request) => Some(request.args.project_id.as_str()),
            Request::TaskUpdate(request) if request.args.head.is_none() => {
                tasks::require_planner(caller, op)?;
                None
            }
            Request::TaskPolicySet(request) => {
                policy::validate_ci_origin(self, &store, caller, &request.args)?;
                None
            }
            Request::TaskList(_)
            | Request::TaskGet(_)
            | Request::TaskEvents(_)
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
        let mut store = store.lock().expect("store poisoned");
        if let Some(receipt) = &receipt
            && let Some(result) = receipt.check(&*store)?
        {
            return Ok(result);
        }
        match request {
            Request::TaskList(request) => {
                tasks::project(&store, caller, op, &request.args.project_id)?;
                let mut result = store.task_list(&request.args).map_err(|_| internal())?;
                for task in &mut result.tasks {
                    self.ci_receipts
                        .task_state(&store, task)
                        .map_err(|_| internal())?;
                }
                Ok(object(result))
            }
            Request::TaskGet(request) => {
                let mut task = record::find(&store, caller, op, &request.args.task)?;
                self.ci_receipts
                    .task_state(&store, &mut task.summary)
                    .map_err(|_| internal())?;
                Ok(object(TaskGetResult {
                    task: record::detail(&store, task)?,
                }))
            }
            Request::TaskEvents(request) => {
                record::find(
                    &store,
                    caller,
                    op,
                    &TaskRef::Id {
                        task_id: request.args.task_id.clone(),
                    },
                )?;
                store
                    .task_events(&request.args)
                    .map(object)
                    .map_err(|_| internal())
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
                Ok(object(TaskPolicyResult { policy }))
            }
            Request::TaskPolicySet(request) => {
                let _pass = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                policy::set(&mut store, caller, &request.args).map(object)
            }
            Request::TaskCreate(request) => {
                let receipt = receipt.ok_or_else(internal)?;
                let project = tasks::project(&store, caller, op, &request.args.project_id)?;
                let (policy, initialize) = policy::load(&store, &project, source.as_ref())?;
                let created = record::create(&store, caller, &policy, &request.args, now())?;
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
                let journal = record::update(&store, caller, &mut task, &request.args, now())?;
                let result = record::result(&task, None);
                let change = journal
                    .as_ref()
                    .map(|entry| Change::UpdateTask(&task, entry));
                self.complete_task(&mut store, receipt, &result, change.as_slice())
            }
            _ => Err(tasks::unsupported()),
        }
    }

    fn complete_task(
        &self,
        store: &mut Store,
        mut receipt: receipts::Receipt,
        result: &TaskResult,
        changes: &[Change<'_>],
    ) -> Result<JsonObject, TaskFault> {
        let task = &result.task;
        let op_id = receipt.request.op_id;
        receipt.request.scope.project_id = Some(task.project_id.clone());
        receipt.request.scope.task = Some(task.id.clone());
        receipt.request.target = Some(OperationTarget {
            kind: "task".into(),
            id: task.id.clone(),
        });
        let response = object(result);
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
        if !changes.is_empty()
            && let Ok(Some(event)) = store.latest_task_event(&task.id)
        {
            self.hub.publish(
                SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
                    task: task.clone(),
                    event: Some(event),
                })),
                None,
            );
        }
        if result.assignment_id.is_some()
            && let Ok(Some(message)) = store.task_initial_notice(&task.id)
        {
            self.hub.publish(
                SubscriptionData::MailUpdated(Box::new(TaskMailUpdatedData { message })),
                None,
            );
        }
        crate::projects::create::publish_operation(self, store, op_id);
        Ok(response)
    }
}
