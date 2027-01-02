//! A new local project from the wizard (projects.md, core IPC §15): the planner and the views of
//! a creation, and its steps, recovery and cancel.

mod cancel;
mod clone;
pub(crate) mod fault;
mod memory;
mod plan;
mod run;
mod settle;
mod view;

use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::store::{CreationRecord, OperationRequest, Store, hash_arguments};
use crate::supervisor::Service;
use crate::wire::agents::AdapterAgentMode;
use crate::wire::common::{Error, ErrorCode};
use crate::wire::events::SubscriptionData;
use crate::wire::projects::{CreationState, CreationStepName};

pub(crate) use cancel::{begin_cancel, dismiss, finish_cancel};
pub(crate) use plan::plan;
pub(crate) use run::{choose_account, create};
pub(crate) use settle::{resume_cancels, settle_at_startup};
pub(crate) use view::{creation_view, current_step, mode_and_creation};

/// The first commit's subject and the trailer that marks a repository as this creation's own
/// (projects.md 3 and 7.2).
pub(crate) const INITIAL_COMMIT: &str = "Initial commit";
pub(crate) const TRAILER: &str = "ADE-Create";

/// The author of the first commit when the owner's global Git config has no complete identity: one
/// name and an address under the reserved `.invalid` domain (RFC 2606), projects.md 3.
pub(crate) const FALLBACK_NAME: &str = "ADE";
pub(crate) const FALLBACK_EMAIL: &str = "ade@example.invalid";

/// What the registration step writes besides the project: its mode and the creation's journal
/// (projects.md 5, 7.1).
pub(crate) struct CreationBinding {
    pub creation_id: String,
    pub mode: AdapterAgentMode,
    /// For `folder`: the repository the plan showed, with its branch.
    pub approved: Option<(crate::wire::projects::PlanRepository, Option<String>)>,
}

impl CreationBinding {
    /// Inside the registration's repository turn and before anything is committed: a project that
    /// was registered before is refused, and a `folder` must still be the repository, branch and
    /// HEAD the plan showed (projects.md 7.1).
    pub(in crate::projects) fn verify(
        &self,
        context: &crate::git::GitContext<'_>,
        repository: &super::repository::Repository,
        outcome: super::RegisterOutcome,
        project_id: &str,
    ) -> Result<(), Error> {
        let before = match outcome {
            super::RegisterOutcome::Registered => None,
            super::RegisterOutcome::Restored => Some("restored"),
            super::RegisterOutcome::Relocated => Some("relocated"),
        };
        if let Some(before) = before {
            return Err(super::error(
                "registered_before",
                "This repository was registered before",
                json!({"project_id": project_id, "outcome": before}),
            ));
        }
        // Test build only: HEAD can move while the registration waits in its turn.
        fault::point("register_turn");
        if let Some(approved) = &self.approved
            && plan::observe(context.runner, repository)? != *approved
        {
            return Err(super::error(
                "plan_changed",
                "The repository changed after the approval",
                json!({"state": "repository_moved"}),
            ));
        }
        Ok(())
    }

    /// The creation's row as the registration's transaction leaves it: the project named and the
    /// `register` substep done. A creation that is no longer running (a cancel committed first)
    /// stops the registration with `creation_cancelled` (projects.md 7.4).
    pub(crate) fn registered(
        &self,
        store: &Store,
        project_id: &str,
        at: i64,
    ) -> Result<CreationRecord, Error> {
        let mut record = store
            .creation(&self.creation_id)
            .map_err(super::store_error)?
            .ok_or_else(|| super::internal("The creation is missing"))?;
        if record.state != CreationState::Running {
            return Err(cancelled(&record.id, view::current_step(&record)));
        }
        record.project_id = Some(project_id.to_owned());
        record
            .steps
            .substeps
            .insert("register".into(), crate::store::Substep::Done);
        record.updated_at = at;
        Ok(record)
    }
}

/// `creation_cancelled`: the create or the choice stopped at a cancel (core IPC 15.3).
pub(crate) fn cancelled(creation_id: &str, step: CreationStepName) -> Error {
    let mut failure = super::error(
        "creation_cancelled",
        "The creation was cancelled",
        json!({"creation_id": creation_id, "step": step_text(step)}),
    );
    failure.admitted = true;
    failure
}

pub(crate) fn step_text(step: CreationStepName) -> String {
    serde_json::to_value(step)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// A wire error with a typed code as the module error type with a text code.
pub(crate) fn plain(cause: Error<ErrorCode>) -> Error {
    let code = serde_json::to_value(cause.code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "internal".to_owned());
    Error {
        code,
        message: cause.message,
        retryable: cause.retryable,
        admitted: cause.admitted,
        details: cause.details,
    }
}

/// The request of a child operation (the registration, a start, a role removal): the parent's
/// identity with its own `op_id`, name and argument hash (projects.md 7.1).
pub(crate) fn child_request(
    parent: &OperationRequest,
    op: &str,
    id: Uuid,
    args: &impl Serialize,
) -> Result<OperationRequest, Error> {
    let Value::Object(args) = serde_json::to_value(args)
        .map_err(|_| super::internal("The child arguments could not be encoded"))?
    else {
        return Err(super::internal("The child arguments are not an object"));
    };
    let mut request = parent.clone();
    request.op = op.into();
    request.op_id = id;
    request.args_hash = hash_arguments(&args).map_err(super::store_error)?;
    request.target = None;
    request.scope = Default::default();
    Ok(request)
}

/// `project.creation.*` for a creation row, as the store now holds it.
pub(crate) fn publish_updated(service: &Service, record: &CreationRecord) {
    service.hub.publish(
        SubscriptionData::ProjectCreationUpdated {
            creation: creation_view(record),
        },
        record.project_id.clone(),
    );
}

pub(crate) fn publish_added(service: &Service, record: &CreationRecord) {
    service.hub.publish(
        SubscriptionData::ProjectCreationAdded {
            creation: creation_view(record),
        },
        record.project_id.clone(),
    );
}

/// The operation row's state as `operation.updated` shows it.
pub(crate) fn publish_operation(service: &Service, store: &Store, op_id: Uuid) {
    if let Ok(crate::store::OperationLookup::Found(record)) =
        store.operation(op_id, crate::supervisor::now())
        && let Some(operation) = crate::ipc::operation_view(*record)
    {
        service
            .hub
            .publish(SubscriptionData::OperationUpdated { operation }, None);
    }
}
