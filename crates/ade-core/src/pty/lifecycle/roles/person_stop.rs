use super::{live_role, role_project_record, role_terminal};
use crate::{
    ipc::{
        control::grants,
        object,
        receipts::{self, Receipt},
    },
    pty::lifecycle::{
        Manager, Result, Service, SharedStore, now, progress, publish_receipt, settle,
        store_failure,
    },
    store::{Change, Completion, Millis, Store, person_stop::PersonStop},
    wire::{
        JsonObject,
        agents::{AdapterRole, AdapterSessionMode, RelaunchArgs, StopArgs},
        projects::{AgentFailure, AgentsBatchResult, HeldProject},
    },
};
use std::sync::Arc;
use uuid::Uuid;

pub(super) fn release_for_request(
    service: &Service,
    store: &SharedStore,
    role: &AdapterRole,
    receipt: &Receipt,
    approval_id: Option<&str>,
) -> Result<Option<String>> {
    let stop = store
        .lock()
        .expect("store poisoned")
        .person_stop(&role.id)
        .map_err(store_failure)?;
    release_for_stop(service, role, receipt, approval_id, stop)
}

pub(super) fn release_for_stop(
    service: &Service,
    role: &AdapterRole,
    receipt: &Receipt,
    approval_id: Option<&str>,
    stop: Option<(String, Millis)>,
) -> Result<Option<String>> {
    let Some((operation, at)) = stop else {
        return Ok(None);
    };
    if super::is_person(&receipt.request.principal) {
        return Ok(Some(operation));
    }
    let Some(proof) = approval_id else {
        return Err(super::person_stop_refusal(role));
    };
    let request = crate::control::approvals::Request::for_receipt(&receipt.request, Some(proof));
    service.approvals.validate_token(service, &request)?;
    if !service.approvals.approved_for_role_since(
        service,
        proof,
        &role.project_id,
        &role.key,
        at,
    )? {
        return Err(super::person_stop_refusal(role));
    }
    Ok(Some(operation))
}

pub(in crate::pty::lifecycle) fn check_release(
    store: &Store,
    role: &AdapterRole,
    release: Option<&str>,
) -> Result<Option<String>> {
    let Some((operation, _)) = store
        .person_stop(&role.id)
        .map_err(crate::store::dispatch_journal::at!())?
    else {
        return Ok(None);
    };
    if release != Some(operation.as_str()) {
        return Err(super::person_stop_refusal(role));
    }
    Ok(Some(operation))
}

impl Manager {
    pub(crate) fn project_person_stop(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        receipt: &Receipt,
        project: &str,
        stop: bool,
    ) -> Result<JsonObject> {
        let principal = &receipt.request.principal;
        if !super::is_person(principal) {
            return Err(grants::denied(
                principal.set,
                &receipt.request.op,
                "owner_only",
            ));
        }
        let progress = progress(if stop { "stopping" } else { "spawning" });
        let targets = {
            let mut store = shared.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            role_project_record(&store, project)?;
            let held = store.held_work(Some(project)).map_err(store_failure)?;
            let targets = store
                .roles(Some(project), false)
                .map_err(store_failure)?
                .into_iter()
                .filter(|role| {
                    role.terminal_id.is_some()
                        && (stop || held.iter().any(|entry| entry.role_id == role.id))
                })
                .map(|role| Ok((role_terminal(&store, &role)?, role)))
                .collect::<Result<Vec<_>>>()?;
            let mark = stop
                .then(|| PersonStop::new(principal, receipt.request.op_id.to_string(), now()))
                .flatten();
            let changes = mark.as_ref().map_or_else(Vec::new, |mark| {
                targets
                    .iter()
                    .map(|(_, role)| Change::SetPersonStop(&role.id, mark))
                    .collect()
            });
            let since = store.task_max_event().map_err(store_failure)?;
            if let Some(result) = receipt.admit(&mut store, &progress, &changes)? {
                return Ok(result);
            }
            crate::tasks::publish(service, &store, since);
            if stop {
                for (terminal, role) in &targets {
                    self.publish_stopped_hand_in(service, &store, &role.id);
                    if store.open_episode(&role.id).is_ok_and(|episode| {
                        episode.is_some_and(|episode| episode.is_window_restore())
                    }) {
                        service.publish_window_retry(&store, &terminal.id);
                    }
                }
            }
            publish_receipt(service, &store, receipt)?;
            targets
        };
        let batch = receipt.request.op_id.to_string();
        let mut failures = Vec::new();
        for (row, role) in targets {
            let child_id = Uuid::now_v7().to_string();
            let instance = receipt.request.core_instance.clone();
            let mut result = if stop {
                #[cfg(test)]
                self.pass_gate(&role.id);
                let current = {
                    let store = shared.lock().expect("store poisoned");
                    // A later Start or Stop supersedes this request while another role is stopping.
                    if !store
                        .person_stop(&role.id)
                        .map_err(store_failure)?
                        .is_some_and(|(mark, _)| mark == batch)
                    {
                        continue;
                    }
                    live_role(&store, &role.id).and_then(|live| role_terminal(&store, &live))
                };
                let current = match current {
                    Ok(row) => row,
                    Err(error) => {
                        failures.push(AgentFailure {
                            role_id: role.id,
                            error,
                        });
                        continue;
                    }
                };
                let args = StopArgs {
                    role_id: role.id.clone(),
                    expect_generation: current.generation,
                    stop_now: true,
                    grace_ms: None,
                };
                receipts::request(principal, instance, "agent.stop", &child_id, &object(&args))
                    .and_then(|child| self.stop_role(service, shared, &child, &args, None))
            } else {
                let args = RelaunchArgs {
                    read_mail: None,
                    local: None,
                    sandbox: None,
                    profile: None,
                    managed: None,
                    role_id: role.id.clone(),
                    expect_generation: row.generation,
                    session: AdapterSessionMode::Resume,
                    client: None,
                    account_id: None,
                    by_plan: false,
                    expect_account_id: None,
                    confirm_full_limit: None,
                    confirm_unknown_limit: None,
                    model: None,
                    effort: None,
                    prompt: None,
                    wait_ms: None,
                    grace_ms: None,
                    handover: None,
                    recovery_revision: None,
                    go_on: None,
                };
                receipts::request(
                    principal,
                    instance,
                    "agent.relaunch",
                    &child_id,
                    &object(&args),
                )
                .and_then(|child| self.relaunch_role(service, shared, &child, &args, None))
            };
            if stop {
                let mut store = shared.lock().expect("store poisoned");
                if self
                    .get(&row.id)
                    .and_then(|session| session.running())
                    .is_some()
                    && let Some((operation, _)) =
                        store.person_stop(&role.id).map_err(store_failure)?
                    && (operation == child_id || operation == batch)
                {
                    store
                        .apply(&[Change::ClearPersonStop(&role.id, &operation)])
                        .map_err(store_failure)?;
                    super::super::publish_role(service, &store, Some(project), &role.id);
                    if result.is_ok() {
                        result = Err(crate::tasks::chain::conflict("changed"));
                    }
                }
            }
            if let Err(error) = result {
                failures.push(AgentFailure {
                    role_id: role.id,
                    error,
                });
            }
        }
        let mut store = shared.lock().expect("store poisoned");
        let role_ids: Vec<_> = store
            .held_work(Some(project))
            .map_err(store_failure)?
            .into_iter()
            .map(|entry| entry.role_id)
            .collect();
        let held_projects = if role_ids.is_empty() {
            Vec::new()
        } else {
            vec![HeldProject {
                project_id: project.to_owned(),
                role_ids,
            }]
        };
        let result = object(AgentsBatchResult {
            held_projects,
            failures,
        });
        settle(
            &mut store,
            receipt,
            &progress,
            &Completion::Succeeded(result.clone()),
            &[],
        )?;
        publish_receipt(service, &store, receipt)?;
        Ok(result)
    }
}
