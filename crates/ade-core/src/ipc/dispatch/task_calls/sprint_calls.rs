use super::{Caller, Service, Store, internal, object, receipts};
use crate::{
    store::{Change, OperationTarget},
    supervisor::now,
    tasks::{self, TaskFault, sprints},
    wire::{JsonObject, requests::Request, sprints::*},
};

impl Service {
    pub(super) fn dispatch_sprint(
        &self,
        store: &mut Store,
        caller: &Caller,
        op: &str,
        request: &Request,
        receipt: Option<receipts::Receipt>,
    ) -> Result<JsonObject, TaskFault> {
        let at = now();
        let mut moves = Vec::new();
        let check_project = |project: &str| tasks::project(store, caller, op, project);
        let find = |project: &str, id: &str| {
            check_project(project)?;
            sprints::find(store, caller, op, project, id)
        };
        let rollover = |args: &SprintPreviewArgs| {
            check_project(&args.project_id)?;
            sprints::rollover(store, caller, op, args)
        };
        let (sprint, action) = match request {
            Request::SprintList(call) => {
                check_project(&call.args.project_id)?;
                return store
                    .sprint_list(&call.args)
                    .map(object)
                    .map_err(|_| internal());
            }
            Request::SprintGet(call) => {
                let sprint = find(&call.args.project_id, &call.args.sprint_id)?;
                let events = store.sprint_events(&sprint.id).map_err(|_| internal())?;
                return Ok(object(SprintGetResult { sprint, events }));
            }
            Request::SprintPreview(call) => return Ok(object(rollover(&call.args)?.preview)),
            Request::SprintCreate(call) => {
                check_project(&call.args.project_id)?;
                (sprints::create(&call.args)?, SprintAction::Created)
            }
            Request::SprintUpdate(call) => {
                let mut sprint = find(&call.args.project_id, &call.args.sprint_id)?;
                sprints::update(&mut sprint, &call.args.patch)?;
                (sprint, SprintAction::Updated)
            }
            Request::SprintStart(call) => {
                let mut sprint = find(&call.args.project_id, &call.args.sprint_id)?;
                sprints::start(store, &mut sprint)?;
                (sprint, SprintAction::Started)
            }
            Request::SprintComplete(call) => {
                let completed = rollover(&call.args.preview)?.complete(
                    store,
                    caller,
                    &call.args.preview_token,
                    at,
                )?;
                moves = completed.moves;
                (completed.sprint, SprintAction::Completed)
            }
            _ => return Err(tasks::unsupported()),
        };
        let mut receipt = receipt.ok_or_else(internal)?;
        receipt.request.scope.project_id = Some(sprint.project_id.clone());
        receipt.request.target = Some(OperationTarget {
            kind: "sprint".into(),
            id: sprint.id.clone(),
        });
        let event = sprints::event(caller, &sprint, action, at)?;
        let mut changes = Vec::with_capacity(moves.len() + 1);
        changes.push(Change::PutSprint(&sprint, &event));
        changes.extend(
            moves
                .iter()
                .map(|(task, entry)| Change::UpdateTask(task, entry)),
        );
        let response = object(SprintResult {
            sprint: sprint.clone(),
        });
        self.complete_journal(store, receipt, response, &changes)
    }
}
