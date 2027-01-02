//! Admission and replay use the same durable receipt for every operation family.

use serde_json::json;
use uuid::Uuid;

use super::{error, internal};
use crate::{
    store::{
        self, Admission, Change, Completion, OperationLookup, OperationProgress, OperationRecord,
        OperationRequest, Store, StoreError,
    },
    supervisor::{now, timestamp},
    wire::{
        JsonObject, account_keys,
        common::{Error, ErrorCode, Operation, OperationOutcome, Principal, PrincipalKind},
        control::ControlReceiptRequester as Requester,
    },
};

pub(crate) const WORKTREE_UNLOCK_OP: &str = "worktree.unlock";
pub(crate) const WORKTREE_MEND_OP: &str = "worktree.mend";

/// Git steps that the core starts on its own account. No client sees their receipts.
pub(crate) fn is_internal(op: &str) -> bool {
    matches!(op, WORKTREE_UNLOCK_OP | WORKTREE_MEND_OP)
}

/// The validated request identity. Modules resolve the target, attach its
/// scope and run their precondition checks before calling `admit`.
pub struct Receipt {
    pub request: OperationRequest,
}

pub(crate) trait ReceiptStore {
    fn lookup(&self, id: Uuid) -> Result<OperationLookup, StoreError>;

    fn admit(
        &mut self,
        request: &OperationRequest,
        progress: &OperationProgress,
        changes: &[Change<'_>],
    ) -> Result<Admission, StoreError>;
}

impl ReceiptStore for Store {
    fn lookup(&self, id: Uuid) -> Result<OperationLookup, StoreError> {
        self.operation(id, now())
    }

    fn admit(
        &mut self,
        request: &OperationRequest,
        progress: &OperationProgress,
        changes: &[Change<'_>],
    ) -> Result<Admission, StoreError> {
        self.admit(request, progress, now(), changes)
    }
}

impl Receipt {
    /// After all preconditions and inside the operation's serialization
    /// boundary, commit the intent and initial entity changes together.
    /// Only `Ok(None)` permits the caller to take a side effect.
    pub fn admit(
        &self,
        store: &mut Store,
        progress: &OperationProgress,
        changes: &[Change<'_>],
    ) -> Result<Option<JsonObject>, Error<ErrorCode>> {
        self.admit_to(store, progress, changes)
    }

    pub(crate) fn admit_completed(
        &self,
        store: &mut Store,
        progress: &OperationProgress,
        changes: &[Change<'_>],
        completion: &Completion,
    ) -> Result<Option<JsonObject>, Error<ErrorCode>> {
        self.admission(store.admit_operation(
            &self.request,
            progress,
            now(),
            changes,
            Some(completion),
        ))
    }

    pub(crate) fn check(
        &self,
        store: &dyn ReceiptStore,
    ) -> Result<Option<JsonObject>, Error<ErrorCode>> {
        match store.lookup(self.request.op_id).map_err(|_| internal())? {
            OperationLookup::Missing => Ok(None),
            OperationLookup::Expired => Err(expired()),
            OperationLookup::Future => Err(future_id()),
            OperationLookup::Found(row) => self.replay(&row).map(Some),
        }
    }

    fn admit_to(
        &self,
        store: &mut dyn ReceiptStore,
        progress: &OperationProgress,
        changes: &[Change<'_>],
    ) -> Result<Option<JsonObject>, Error<ErrorCode>> {
        self.admission(store.admit(&self.request, progress, changes))
    }

    fn admission(
        &self,
        admission: Result<Admission, StoreError>,
    ) -> Result<Option<JsonObject>, Error<ErrorCode>> {
        match admission.map_err(crate::store::dispatch_journal::at!())? {
            Admission::Admitted => Ok(None),
            Admission::Replay(row) => self.replay(&row).map(Some),
            Admission::Conflict => Err(self.conflict()),
            Admission::Expired => Err(expired()),
            Admission::Future => Err(future_id()),
            Admission::Revoked => Err(super::Fault::CapabilityRevoked.into_error()),
        }
    }

    fn conflict(&self) -> Error<ErrorCode> {
        error(
            ErrorCode::OpIdConflict,
            "Operation id was used for another request",
            false,
            json!({"op": self.request.op}),
        )
    }

    fn replay(&self, row: &OperationRecord) -> Result<JsonObject, Error<ErrorCode>> {
        authorize(&self.request.principal, &self.request.op, row)?;
        if self.request.op != row.request.op || self.request.args_hash != row.request.args_hash {
            return Err(self.conflict());
        }
        match &row.finished {
            None => Err(error(
                ErrorCode::OpInProgress,
                "Operation is still running",
                true,
                json!({}),
            )),
            Some((_, Completion::Succeeded(result))) => Ok(result.clone()),
            Some((_, Completion::Failed(stored))) => {
                let failure =
                    serde_json::from_value(serde_json::to_value(stored).map_err(|_| internal())?)
                        .map_err(|_| internal())?;
                Err(failure)
            }
        }
    }
}

pub(crate) fn operation(row: OperationRecord) -> Option<Operation> {
    if is_internal(&row.request.op) {
        return None;
    }
    let outcome = match row.finished {
        None => OperationOutcome::Running,
        Some((_, Completion::Succeeded(result))) => OperationOutcome::Succeeded { result },
        Some((_, Completion::Failed(error))) => OperationOutcome::Failed { error },
    };
    Some(Operation {
        op_id: row.request.op_id.to_string(),
        op: row.request.op,
        outcome,
        phase: row.progress.phase,
        created_at: timestamp(row.created_at),
        updated_at: timestamp(row.updated_at),
    })
}

pub(crate) fn request(
    principal: &crate::wire::common::Principal,
    instance: String,
    op: &str,
    id: &str,
    args: &JsonObject,
) -> Result<Receipt, Error<ErrorCode>> {
    let public;
    let args = if account_keys::accepts_key(op) {
        public = account_keys::public_arguments(op, args);
        &public
    } else {
        args
    };
    Ok(Receipt {
        request: OperationRequest {
            op_id: Uuid::parse_str(id).map_err(|_| internal())?,
            op: op.into(),
            args_hash: store::hash_arguments(args).map_err(|_| internal())?,
            principal: principal.clone(),
            core_instance: instance,
            target: None,
            scope: crate::store::OperationScope {
                requester: requester(principal),
                ..Default::default()
            },
        },
    })
}

pub(super) fn get_visible(
    store: &dyn ReceiptStore,
    principal: &Principal,
    id: Uuid,
    agents: bool,
    accounts: bool,
    create_project: bool,
    profile_recovery: bool,
) -> Result<Operation, Error<ErrorCode>> {
    match store.lookup(id).map_err(|_| internal())? {
        OperationLookup::Missing => Err(super::not_found("operation", id)),
        OperationLookup::Expired | OperationLookup::Future => Err(expired()),
        OperationLookup::Found(row) => {
            authorize(principal, "operation.get", &row)?;
            let op = row.request.op.as_str();
            if (!accounts && crate::wire::accounts::OPS.contains(&op))
                || (!profile_recovery && crate::wire::accounts::PROFILE_RECOVERY_OPS.contains(&op))
                || (!agents && crate::wire::agents::OPS.contains(&op))
                || (!create_project && crate::wire::projects::CREATE_OPS.contains(&op))
            {
                return Err(super::not_found("operation", id));
            }
            let mut operation = operation(*row).ok_or_else(|| super::not_found("operation", id))?;
            if !accounts {
                crate::wire::accounts::strip_receipt_bindings(&mut operation);
            }
            Ok(operation)
        }
    }
}

pub(crate) fn requester(principal: &Principal) -> Option<Requester> {
    match principal.kind {
        PrincipalKind::Role => principal
            .role_id
            .clone()
            .map(|role_id| Requester::Role { role_id }),
        PrincipalKind::Cli => Some(match (&principal.session, &principal.project_id) {
            (Some(name), Some(project_id)) => Requester::Session {
                name: name.clone(),
                project_id: project_id.clone(),
            },
            _ => Requester::Outside,
        }),
        _ => None,
    }
}

pub(crate) fn authorize(
    principal: &Principal,
    op: &str,
    row: &OperationRecord,
) -> Result<(), Error<ErrorCode>> {
    if matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone)
        || requester(principal)
            .is_some_and(|requester| Some(requester) == row.request.scope.requester)
    {
        Ok(())
    } else {
        Err(super::control::grants::denied(
            principal.set,
            op,
            "outside_scope",
        ))
    }
}

fn expired() -> Error<ErrorCode> {
    error(
        ErrorCode::OpIdExpired,
        "Operation id is outside the receipt window",
        false,
        json!({}),
    )
}

fn future_id() -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Operation id is too far in the future",
        false,
        json!({"pointer": "/op_id"}),
    )
}

#[cfg(test)]
mod tests;
