use chrono::Utc;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{self, Value, json};

use crate::store::{
    Admission, Change, Completion, OperationLookup, OperationProgress, OperationRecord,
    OperationRequest, OperationTarget, Store,
};
use crate::wire::common::{Error, Operation, OperationOutcome};
use crate::wire::terminals::Survivors;

use super::{error, internal, invalid, store_error, timestamp};

pub(super) fn replay<R: DeserializeOwned>(
    store: &Store,
    request: &OperationRequest,
) -> Result<Option<R>, Error> {
    match store
        .operation(request.op_id, Utc::now().timestamp_millis())
        .map_err(store_error)?
    {
        OperationLookup::Missing => Ok(None),
        OperationLookup::Found(receipt) => replay_receipt(&receipt, request).map(Some),
        OperationLookup::Expired => Err(expired()),
        OperationLookup::Future => Err(invalid("/op_id", "future")),
    }
}

fn replay_receipt<R: DeserializeOwned>(
    receipt: &OperationRecord,
    request: &OperationRequest,
) -> Result<R, Error> {
    if receipt.request.op != request.op || receipt.request.args_hash != request.args_hash {
        return Err(error(
            "op_id_conflict",
            "The operation id belongs to a different request",
            json!({"op": receipt.request.op}),
        ));
    }
    match &receipt.finished {
        Some((_, Completion::Succeeded(result))) => {
            serde_json::from_value(Value::Object(result.clone()))
                .map_err(|_| internal("Invalid stored project result"))
        }
        Some((_, Completion::Failed(error))) => Err(error.clone()),
        None => Err(in_progress()),
    }
}

pub(super) struct Committed<R> {
    pub result: Result<R, Error>,
    pub updated: Option<Operation>,
}

/// Admit after validation, then commit the entity effects and the receipt
/// together. Reconciliation has its own transactions after registration.
pub(super) fn commit<R: Serialize + DeserializeOwned>(
    store: &mut Store,
    request: &OperationRequest,
    project_id: &str,
    result: R,
    changes: &[Change<'_>],
) -> Result<Committed<R>, Error> {
    let now = Utc::now().timestamp_millis();
    let at = timestamp(now)?;
    let mut request = request.clone();
    request.target = Some(OperationTarget {
        kind: "project".to_owned(),
        id: project_id.to_owned(),
    });
    request.scope.project_id = Some(project_id.to_owned());
    let progress = OperationProgress {
        phase: None,
        plan: None,
        trees: Vec::new(),
        unit_kind: None,
        survivors: Survivors::None,
    };
    let Value::Object(stored) = serde_json::to_value(&result)
        .map_err(|_| internal("Could not encode the project result"))?
    else {
        return Err(internal("Project result is not a JSON object"));
    };
    match store
        .admit(&request, &progress, now, &[])
        .map_err(store_error)?
    {
        Admission::Admitted => {}
        Admission::Replay(receipt) => {
            return Ok(Committed {
                result: replay_receipt(&receipt, &request),
                updated: None,
            });
        }
        Admission::Conflict => {
            return Err(error(
                "op_id_conflict",
                "The operation id belongs to a different request",
                json!({"op": request.op}),
            ));
        }
        Admission::Expired => return Err(expired()),
        Admission::Future => return Err(invalid("/op_id", "future")),
        Admission::Revoked => {
            return Err(error(
                "capability_revoked",
                "This device was disconnected",
                json!({}),
            ));
        }
    }
    let completion = Completion::Succeeded(stored.clone());
    let (result, outcome) = if let Err(cause) =
        store.update_operation(request.op_id, &progress, Some(&completion), now, changes)
    {
        let mut error = store_error(cause);
        error.admitted = true;
        let failed = Completion::Failed(error.clone());
        if let Err(cause) =
            store.update_operation(request.op_id, &progress, Some(&failed), now, &[])
        {
            let incident = &error.details["incident"];
            eprintln!(
                "Project operation {incident} could not record failure: {}",
                store_error(cause).message
            );
            return Err(in_progress());
        }
        (Err(error.clone()), OperationOutcome::Failed { error })
    } else {
        (Ok(result), OperationOutcome::Succeeded { result: stored })
    };
    Ok(Committed {
        result,
        updated: Some(Operation {
            op_id: request.op_id.to_string(),
            op: request.op,
            outcome,
            phase: None,
            created_at: at.clone(),
            updated_at: at,
        }),
    })
}

fn expired() -> Error {
    error("op_id_expired", "The operation id expired", json!({}))
}

fn in_progress() -> Error {
    let mut running = error(
        "op_in_progress",
        "The operation is still running",
        json!({}),
    );
    running.retryable = true;
    running.admitted = true;
    running
}
