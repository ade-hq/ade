//! `project.create_cancel` and `project.creation_dismiss` (projects.md 2.4, 2.5 and 7.4).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde_json::json;
use uuid::Uuid;

use crate::git::GitContext;
use crate::ipc::{Receipt, internal as ipc_internal, module_error};
use crate::store::{
    Change, Completion, CreationRecord, OperationLookup, OperationProgress, OperationTarget, Store,
};
use crate::supervisor::{Service, now};
use crate::wire::JsonObject;
use crate::wire::common::{Error, ErrorCode};
use crate::wire::events::SubscriptionData;
use crate::wire::projects::{
    CancelResult, CreationArgs, CreationKind, CreationState, DismissResult, RemoveArgs,
};
use crate::wire::terminals;

use super::super::{error, internal, lock, store_error};
use super::{child_request, fault, plain, publish_operation, publish_updated};

type SharedStore = Arc<Mutex<Store>>;

/// `project.create_cancel`: the first transaction commits `cancelling` and admits the operation;
/// the undo then runs behind the creation lock, so a running create has stopped (projects.md 7.4).
pub(crate) fn begin_cancel(
    service: &Arc<Service>,
    store: &SharedStore,
    receipt: &Receipt,
    args: &CreationArgs,
) -> Result<JsonObject, Error<ErrorCode>> {
    let admitted = {
        let mut guard = store.lock().map_err(|_| ipc_internal())?;
        if let Some(result) = receipt.check(&*guard)? {
            return Ok(result);
        }
        admit(service, &mut guard, receipt, &args.creation_id).map_err(module_error)?
    };
    match admitted {
        Admitted::Settled(result) => Ok(result),
        Admitted::Cancelling(receipt) => finish_cancel(service, store, &receipt, &args.creation_id),
    }
}

enum Admitted {
    /// A creation that was already cancelled: its stored result.
    Settled(JsonObject),
    Cancelling(Box<Receipt>),
}

fn admit(
    service: &Service,
    store: &mut Store,
    receipt: &Receipt,
    creation_id: &str,
) -> Result<Admitted, Error> {
    let record = store
        .creation(creation_id)
        .map_err(store_error)?
        .filter(|record| record.dismissed_at.is_none())
        .ok_or_else(|| {
            error(
                "not_found",
                "Creation not found",
                json!({"kind": "creation", "id": creation_id}),
            )
        })?;
    let mut request = receipt.request.clone();
    request.target = Some(OperationTarget {
        kind: "creation".into(),
        id: record.id.clone(),
    });
    request.scope.project_id = record.project_id.clone();
    let scoped = Receipt { request };
    let progress = progress("cancelling");
    match record.state {
        CreationState::Done => Err(error(
            "creation_finished",
            "The creation is finished",
            json!({"creation_id": creation_id}),
        )),
        CreationState::Cancelled => {
            let result = crate::ipc::object(CancelResult {
                creation: super::creation_view(&record),
            });
            if scoped
                .admit(store, &progress, &[])
                .map_err(plain)?
                .is_none()
            {
                store
                    .update_operation(
                        scoped.request.op_id,
                        &progress,
                        Some(&Completion::Succeeded(result.clone())),
                        now(),
                        &[],
                    )
                    .map_err(store_error)?;
            }
            Ok(Admitted::Settled(result))
        }
        CreationState::Running | CreationState::Cancelling | CreationState::Failed => {
            check_terminals(store, &record)?;
            let mut cancelling = record;
            cancelling.state = CreationState::Cancelling;
            cancelling.failure = None;
            cancelling.updated_at = now();
            if let Some(result) = scoped
                .admit(store, &progress, &[Change::PutCreation(&cancelling)])
                .map_err(plain)?
            {
                return Ok(Admitted::Settled(result));
            }
            publish_updated(service, &cancelling);
            Ok(Admitted::Cancelling(Box::new(scoped)))
        }
    }
}

fn progress(phase: &str) -> OperationProgress {
    OperationProgress {
        phase: Some(phase.to_owned()),
        plan: None,
        trees: Vec::new(),
        unit_kind: None,
        survivors: terminals::Survivors::None,
    }
}

/// The registered project's live terminals other than the role tabs this creation started: the
/// owner closes them first (projects.md 2.4).
fn check_terminals(store: &Store, record: &CreationRecord) -> Result<(), Error> {
    let Some(project) = &record.project_id else {
        return Ok(());
    };
    let own: BTreeSet<&String> = record.steps.roles.values().collect();
    let mut foreign = Vec::new();
    for row in store.terminals(Some(project), false).map_err(store_error)? {
        if !matches!(
            row.state,
            terminals::State::Starting | terminals::State::Running
        ) {
            continue;
        }
        let role = store.role_id(&row.id).map_err(store_error)?;
        if role.as_ref().is_none_or(|role| !own.contains(role)) {
            foreign.push(row.id);
        }
    }
    if foreign.is_empty() {
        Ok(())
    } else {
        Err(error(
            "project_has_live_terminals",
            "Close the project's live terminals before cancelling",
            json!({"terminal_ids": foreign}),
        ))
    }
}

/// The undo of a cancelling creation, from the first item its journal does not mark done
/// (projects.md 7.4). Also the restart of a cancel the core's stop interrupted.
pub(crate) fn finish_cancel(
    service: &Service,
    store: &SharedStore,
    receipt: &Receipt,
    creation_id: &str,
) -> Result<JsonObject, Error<ErrorCode>> {
    let _undoing = service.creation_lock.lock().map_err(|_| ipc_internal())?;
    service
        .with_git_context(store, |context| {
            let outcome = undo(service, store, context, receipt, creation_id);
            if let Err(failure) = &outcome {
                // The creation stays `cancelling`; a cancel sent again goes on.
                let mut failure = failure.clone();
                failure.admitted = true;
                if let Ok(mut guard) = lock(store) {
                    let _ = guard.update_operation(
                        receipt.request.op_id,
                        &progress("cancelling"),
                        Some(&Completion::Failed(failure)),
                        now(),
                        &[],
                    );
                    publish_operation(service, &guard, receipt.request.op_id);
                }
            }
            outcome
        })
        .map_err(module_error)
}

fn undo(
    service: &Service,
    store: &SharedStore,
    context: &GitContext<'_>,
    receipt: &Receipt,
    creation_id: &str,
) -> Result<JsonObject, Error> {
    let mut record = lock(store)?
        .creation(creation_id)
        .map_err(store_error)?
        .ok_or_else(|| internal("The creation is missing"))?;
    if record.state == CreationState::Cancelled {
        // Another cancel finished it: its stored result.
        let result = crate::ipc::object(CancelResult {
            creation: super::creation_view(&record),
        });
        complete(service, store, receipt, &result, None)?;
        return Ok(result);
    }
    if record.state != CreationState::Cancelling {
        return Err(internal("The creation is not being cancelled"));
    }

    // 1. Each role this creation wrote, last first.
    let keys: Vec<String> = record
        .plan
        .roles
        .iter()
        .rev()
        .map(|role| role.key.clone())
        .collect();
    for key in &keys {
        let Some(role_id) = record.steps.roles.get(key).cloned() else {
            continue;
        };
        let item = format!("role:{key}");
        if record.steps.undone.contains(&item) {
            continue;
        }
        let present = lock(store)?
            .role(&role_id)
            .map_err(store_error)?
            .is_some_and(|role| role.removed_at.is_none());
        if present {
            let child = child_id(&mut record, store, &format!("undo:{item}"))?;
            let args = json!({"role_id": role_id});
            let request = child_request(&receipt.request, "role.remove", child, &args)?;
            service
                .pty
                .remove_role(
                    service,
                    store,
                    &Receipt { request },
                    &crate::ipc::Caller::Owner,
                    &role_id,
                )
                .map_err(plain)?;
            // The removal has committed and the journal has not heard of it.
            fault::point("after_role_remove");
        }
        record.steps.undone.insert(item);
        save(service, store, &mut record)?;
    }

    // 2. The registration this creation made, unless the owner added roles since.
    let mut kept = false;
    if let Some(project_id) = record.project_id.clone() {
        let owned: BTreeSet<String> = record.steps.roles.values().cloned().collect();
        let added = lock(store)?
            .roles(Some(&project_id), false)
            .map_err(store_error)?
            .iter()
            .any(|role| !owned.contains(&role.id));
        let live = lock(store)?
            .project(&project_id)
            .map_err(store_error)?
            .is_some_and(|project| project.removed_at.is_none());
        if added {
            kept = live;
        } else if live && !record.steps.undone.contains("project") {
            let child = child_id(&mut record, store, "undo:project")?;
            let args = RemoveArgs {
                project_id: project_id.clone(),
            };
            let request = child_request(&receipt.request, "project.remove", child, &args)?;
            crate::projects::remove(context, &request, args)?;
        }
        if !kept {
            record.steps.undone.insert("project".into());
            save(service, store, &mut record)?;
        }
    }

    // 3. The disk: nothing is deleted; `left` names what stays.
    let mut left = Vec::new();
    if record.kind != CreationKind::Folder {
        left.push(record.plan.target.display.clone());
        if record.steps.done("root") {
            left.push(record.plan.root.display.clone());
        }
    } else if kept {
        left.push(record.plan.target.display.clone());
    }
    record.state = CreationState::Cancelled;
    record.left_paths = left;
    record.args = None;
    record.failure = None;
    record.updated_at = now();
    let result = crate::ipc::object(CancelResult {
        creation: super::creation_view(&record),
    });
    complete(service, store, receipt, &result, Some(&record))?;
    publish_updated(service, &record);
    Ok(result)
}

/// The child id the journal holds for an undo item, or a new one recorded first.
fn child_id(record: &mut CreationRecord, store: &SharedStore, item: &str) -> Result<Uuid, Error> {
    if let Some(existing) = record
        .steps
        .children
        .get(item)
        .and_then(|id| Uuid::parse_str(id).ok())
    {
        // A child that failed applied nothing (a core that stopped settles an admitted removal as
        // `interrupted`): the item is still to do, and its next attempt is a new child. A
        // completed item never gets here; it is in `undone`.
        let failed = matches!(
            lock(store)?
                .operation(existing, now())
                .map_err(store_error)?,
            OperationLookup::Found(row) if matches!(row.finished, Some((_, Completion::Failed(_))))
        );
        if !failed {
            return Ok(existing);
        }
    }
    let id = Uuid::now_v7();
    record
        .steps
        .children
        .insert(item.to_owned(), id.to_string());
    lock(store)?
        .apply(&[Change::PutCreation(record)])
        .map_err(store_error)?;
    Ok(id)
}

fn save(service: &Service, store: &SharedStore, record: &mut CreationRecord) -> Result<(), Error> {
    record.updated_at = now();
    lock(store)?
        .apply(&[Change::PutCreation(record)])
        .map_err(store_error)?;
    publish_updated(service, record);
    Ok(())
}

fn complete(
    service: &Service,
    store: &SharedStore,
    receipt: &Receipt,
    result: &JsonObject,
    record: Option<&CreationRecord>,
) -> Result<(), Error> {
    let mut guard = lock(store)?;
    let changes: Vec<Change<'_>> = record.map(Change::PutCreation).into_iter().collect();
    guard
        .update_operation(
            receipt.request.op_id,
            &progress("cancelled"),
            Some(&Completion::Succeeded(result.clone())),
            now(),
            &changes,
        )
        .map_err(store_error)?;
    publish_operation(service, &guard, receipt.request.op_id);
    Ok(())
}

/// `project.creation_dismiss`: hides a failed or cancelled creation and deletes its stored
/// arguments; the disk and any registered project stay (projects.md 2.5).
pub(crate) fn dismiss(
    service: &Service,
    store: &SharedStore,
    args: &CreationArgs,
) -> Result<JsonObject, Error<ErrorCode>> {
    let mut guard = store.lock().map_err(|_| ipc_internal())?;
    let outcome = (|| -> Result<(), Error> {
        let mut record = guard
            .creation(&args.creation_id)
            .map_err(store_error)?
            .ok_or_else(|| {
                error(
                    "not_found",
                    "Creation not found",
                    json!({"kind": "creation", "id": args.creation_id}),
                )
            })?;
        if record.dismissed_at.is_some() {
            return Ok(());
        }
        match record.state {
            CreationState::Done => {
                return Err(error(
                    "creation_finished",
                    "The creation is finished",
                    json!({"creation_id": args.creation_id}),
                ));
            }
            CreationState::Running | CreationState::Cancelling => {
                let mut running = error(
                    "creation_running",
                    "The creation is still running",
                    json!({"creation_id": args.creation_id}),
                );
                running.retryable = true;
                return Err(running);
            }
            CreationState::Failed | CreationState::Cancelled => {}
        }
        record.dismissed_at = Some(now());
        record.args = None;
        record.updated_at = now();
        guard
            .apply(&[Change::PutCreation(&record)])
            .map_err(store_error)?;
        service.hub.publish(
            SubscriptionData::ProjectCreationRemoved {
                creation_id: record.id.clone(),
            },
            record.project_id.clone(),
        );
        Ok(())
    })();
    outcome.map_err(module_error)?;
    Ok(crate::ipc::object(DismissResult {
        creation_id: args.creation_id.clone(),
    }))
}
