//! Start-up settlement of creations (core IPC 1.7 step 6, 4.6; projects.md 7.2 and 7.4).

use std::sync::Mutex;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::ipc::Receipt;
use crate::store::{Change, Completion, CreationRecord, OperationLookup, OperationRecord, Store};
use crate::supervisor::{Service, check_trees, now, survivor_evidence};
use crate::wire::common::Error;
use crate::wire::projects::{CreationFailure, CreationNext, CreationState};
use crate::wire::terminals::Survivors;

use super::{finish_cancel, publish_operation, publish_updated, step_text};

/// Settle what the core's last stop left of the creations. A running create or choice becomes a
/// failed creation at its recorded step, with Git's survivor flag when its last Git step cannot be
/// proven ended; a running cancel is resumed by `resume_cancels`.
pub(crate) fn settle_at_startup(service: &Service, store: &Mutex<Store>) {
    let Ok(operations) = store
        .lock()
        .map_err(|_| ())
        .and_then(|guard| guard.operations_for_recovery().map_err(|_| ()))
    else {
        return;
    };
    for operation in operations
        .iter()
        .filter(|operation| operation.request.op == "project.create")
    {
        if operation.finished.is_some() {
            // A finished create whose Git step carried survivors: the flag may clear now.
            if operation.progress.survivors == Survivors::Possible
                && let Some(target) = &operation.request.target
            {
                clear_survivors(service, store, &target.id);
            }
        } else {
            interrupt(service, store, operation);
        }
    }
    for operation in operations.iter().filter(|operation| {
        operation.request.op == "project.create_choose_account" && operation.finished.is_none()
    }) {
        interrupt(service, store, operation);
    }
}

/// A cancel the core's stop interrupted goes on from the first undo item not done, once the core
/// serves (core IPC 1.7 step 6; projects.md 7.4). A failure leaves the creation `cancelling`, and
/// a cancel sent again goes on.
pub(crate) fn resume_cancels(service: &Service) {
    let Some(store) = service.store_handle() else {
        return;
    };
    let Ok(operations) = store
        .lock()
        .map_err(|_| ())
        .and_then(|guard| guard.operations_for_recovery().map_err(|_| ()))
    else {
        return;
    };
    for operation in operations.iter().filter(|operation| {
        operation.request.op == "project.create_cancel" && operation.finished.is_none()
    }) {
        let Some(target) = &operation.request.target else {
            continue;
        };
        let receipt = Receipt {
            request: operation.request.clone(),
        };
        let _ = finish_cancel(service, &store, &receipt, &target.id);
    }
}

fn interrupted(phase: &str) -> Error {
    Error {
        code: "interrupted".into(),
        message: "The operation was interrupted by a core restart".into(),
        retryable: true,
        admitted: true,
        details: crate::ipc::object(json!({"phase": phase})),
    }
}

fn interrupt(service: &Service, store: &Mutex<Store>, operation: &OperationRecord) {
    let Ok(mut guard) = store.lock() else {
        return;
    };
    let record = operation
        .request
        .target
        .as_ref()
        .and_then(|target| guard.creation(&target.id).ok().flatten());
    let phase = operation
        .progress
        .phase
        .clone()
        .unwrap_or_else(|| "admitted".into());
    let Some(mut record) = record.filter(|record| record.state == CreationState::Running) else {
        // A creation that is cancelling (or gone) is not failed by this operation's end.
        let outcome = Completion::Failed(interrupted(&phase));
        let _ = guard.update_operation(
            operation.request.op_id,
            &operation.progress,
            Some(&outcome),
            now(),
            &[],
        );
        publish_operation(service, &guard, operation.request.op_id);
        return;
    };
    // The operation's plan names a Git step only while one is in flight; between steps there is
    // no Git process, whatever the generic recovery could not prove for a row with no trees.
    let in_flight = operation
        .progress
        .plan
        .as_ref()
        .is_some_and(|plan| plan.get("launch").is_some());
    let mut progress = operation.progress.clone();
    if !in_flight {
        progress.survivors = Survivors::None;
    }
    let step = super::current_step(&record);
    let mut failure = interrupted(&step_text(step));
    failure
        .details
        .insert("creation_id".into(), json!(record.id));
    failure
        .details
        .insert("step".into(), json!(step_text(step)));
    if progress.survivors == Survivors::Possible {
        failure
            .details
            .insert("survivors".into(), json!("possible"));
    }
    record.state = CreationState::Failed;
    record.updated_at = now();
    record.failure = Some(CreationFailure {
        step,
        error: failure.clone(),
        next: vec![CreationNext::Retry],
    });
    let outcome = Completion::Failed(failure);
    if guard
        .update_operation(
            operation.request.op_id,
            &progress,
            Some(&outcome),
            now(),
            &[Change::PutCreation(&record)],
        )
        .is_ok()
    {
        publish_operation(service, &guard, operation.request.op_id);
        drop(guard);
        publish_updated(service, &record);
        // Nothing of the Git step outlives a core that stopped: the flag clears now when the
        // recorded processes are proven ended, so the owner's continue is not held for a restart.
        if progress.survivors == Survivors::Possible {
            clear_survivors(service, store, &record.id);
        }
    }
}

/// Clear the survivor flag of a failed creation once its Git step's processes are proven ended:
/// the operation's flag and the creation's failure change in one transaction, so the next
/// preview proceeds (projects.md 7.2, core IPC 4.5.10).
pub(crate) fn clear_survivors(service: &Service, store: &Mutex<Store>, creation_id: &str) {
    let Ok(guard) = store.lock() else {
        return;
    };
    let Some(record) = guard.creation(creation_id).ok().flatten() else {
        return;
    };
    drop(guard);
    if !flagged(&record) {
        return;
    }
    let Ok(op_id) = Uuid::parse_str(&record.op_id) else {
        return;
    };
    let operation = store
        .lock()
        .ok()
        .and_then(|guard| guard.operation(op_id, now()).ok());
    let Some(OperationLookup::Found(operation)) = operation else {
        return;
    };
    if operation.progress.survivors == Survivors::Possible && !ended(service, store, &operation) {
        return;
    }
    let mut cleared = record;
    if let Some(failure) = &mut cleared.failure {
        failure.error.details.remove("survivors");
    }
    cleared.updated_at = now();
    let Ok(mut guard) = store.lock() else {
        return;
    };
    let _ = guard.clear_operation_survivors(op_id, &[Change::PutCreation(&cleared)]);
    drop(guard);
    publish_updated(service, &cleared);
}

fn flagged(record: &CreationRecord) -> bool {
    record
        .failure
        .as_ref()
        .and_then(|failure| failure.error.details.get("survivors"))
        .and_then(Value::as_str)
        == Some("possible")
}

/// Whether the operation's Git processes are proven ended, by the live tree of this core or by the
/// recorded ones (core IPC 4.4.8 rule 1).
fn ended(service: &Service, store: &Mutex<Store>, operation: &OperationRecord) -> bool {
    let tag = operation
        .progress
        .plan
        .as_ref()
        .and_then(|plan| plan.get("launch"))
        .and_then(|launch| launch.get("tag"))
        .and_then(Value::as_str);
    if let Some(tag) = tag
        && let Some(ended) = service
            .with_git_context(store, |context| context.runner.live_tree_ended(tag))
            .ok()
            .flatten()
    {
        return ended;
    }
    let processes = service.platform.processes.as_ref();
    let boot = processes.boot_id();
    let trees: Vec<_> = operation
        .progress
        .trees
        .iter()
        .filter(|tree| !boot.proves_reboot_since(&ade_platform::BootId::parse(&tree.root.boot)))
        .cloned()
        .collect();
    if trees.is_empty() && !operation.progress.trees.is_empty() {
        return true;
    }
    let evidence = check_trees(processes, &trees);
    survivor_evidence(&evidence, &trees, operation.progress.unit_kind) == Survivors::None
}
