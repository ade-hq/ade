//! Durable start-up recovery. Module-specific Git and live PTY work stays at
//! the named integration points.

use std::{collections::HashMap, sync::Mutex};

use ade_platform::{BootId, ProcessSupervisor, RecordedTree, can_kill_recovery_survivors};
use serde_json::json;

use super::{Service, now, views};
use crate::{
    ipc::{WORKTREE_MEND_OP, WORKTREE_UNLOCK_OP, operation_view},
    store::{
        AfterExit, Change, Completion, EndReason, GenerationRecord, GenerationState,
        OperationLookup, OperationRecord, Store, StoreError, UnitKind,
    },
    wire::{
        agents::AdapterHandoverPhase as Phase,
        common::Error,
        terminals::{CloseOutcome, CloseResult, State, Survivors},
    },
};

pub(super) fn recover(service: &Service, store: &Mutex<Store>) -> Result<(), StoreError> {
    {
        let mut store = store.lock().expect("store poisoned");
        recover_processes(service, &mut store)?;
        store.recover_task_mail()?;
        store.recover_claude()?;
        recover_handover_files(service, &mut store)?;
        // A move the crash left running is settled before the tabs are
        // looked at again (accounts.md 5.4).
        for moved in store.interrupt_moves(now())? {
            let project = store
                .terminal(&moved.terminal_id)?
                .and_then(|row| row.project_id);
            service.hub.publish(
                crate::wire::events::SubscriptionData::AccountMoveUpdated {
                    r#move: moved.view(),
                },
                project,
            );
        }
        let generations = store.generations(None)?;
        for generation in &generations {
            let state = &service.platform.paths.dirs().state;
            if generation.ended_at.is_some() && store.role_id(&generation.terminal_id)?.is_some() {
                let _ = std::fs::remove_file(
                    state
                        .join("agents")
                        .join(&generation.terminal_id)
                        .join(generation.n.to_string())
                        .join("control"),
                );
                if generation.survivors == Survivors::Possible
                    && let Some(tree) = &generation.tree
                    && let ade_platform::Containment::Cgroup { path } = &tree.containment
                {
                    service
                        .control_roles
                        .recover(&generation.terminal_id, generation.n, path);
                }
            }
            if generation.ended_at.is_some() && generation.survivors == Survivors::None {
                store.clean_claude_directory(
                    &service.platform.paths.dirs().state,
                    &generation.terminal_id,
                    generation.n,
                );
            }
        }
        drop(store);
        service
            .control_roles
            .recover_sandboxes(service, &generations);
    }

    service.trace("projects.reconcile");
    reconcile_projects_and_git(service, store);

    // The Git step of a creation is settled (its trees were read above), then the creation.
    crate::projects::create::settle_at_startup(service, store);

    service.trace("operations.settle");
    let operations = store
        .lock()
        .expect("store poisoned")
        .operations_for_recovery()?;
    for operation in operations {
        if operation.finished.is_none() {
            if service.recover_key_retirement(store, &operation) {
                continue;
            }
            if !service.recover_pending_key(store, &operation)? {
                continue;
            }
            let mut store = store.lock().expect("store poisoned");
            let id = operation.request.op_id;
            if operation.request.op == "pick.policy.replace" {
                crate::ipc::recover_policy(service, &mut store, operation)?;
            } else {
                settle_remaining_operation(&mut store, operation)?;
            }
            if let OperationLookup::Found(record) = store.operation(id, now())?
                && record.finished.is_some()
                && let Some(operation) = operation_view(*record)
            {
                service.hub.publish(
                    crate::wire::events::SubscriptionData::OperationUpdated { operation },
                    None,
                );
            }
        }
    }
    service.clean_account_key_entries(store)?;
    let accounts = store.lock().expect("store poisoned").accounts()?;
    for row in accounts.into_iter().filter(|row| row.account.key.is_some()) {
        service.refresh_account_key(store, &row.account.id)?;
    }
    Ok(())
}

fn recover_processes(service: &Service, store: &mut Store) -> Result<(), StoreError> {
    service.trace("processes.recover");
    let processes = service.platform.processes.as_ref();
    let boot = processes.boot_id();
    let generations: Vec<_> = store
        .generations(None)?
        .into_iter()
        .filter(|generation| {
            generation.ended_at.is_none() || generation.survivors == Survivors::Possible
        })
        .collect();
    let operations = store.operations_for_recovery()?;
    let trees: Vec<_> = generations
        .iter()
        .filter(|generation| !boot.proves_reboot_since(&generation.boot))
        .filter_map(|generation| generation.tree.as_ref())
        .chain(
            operations
                .iter()
                .filter(|operation| is_git(operation))
                .flat_map(|operation| &operation.progress.trees)
                .filter(|tree| !boot.proves_reboot_since(&BootId::parse(&tree.root.boot))),
        )
        .cloned()
        .collect();
    let evidence = check_trees(processes, &trees);
    recover_generations(service, &evidence, &boot, store, generations)?;
    recover_operation_trees(&evidence, &boot, store, &operations)
}

fn recover_generations(
    service: &Service,
    evidence: &HashMap<String, bool>,
    boot: &BootId,
    store: &mut Store,
    generations: Vec<GenerationRecord>,
) -> Result<(), StoreError> {
    let handovers = store.unfinished_handovers()?;
    let drains = store.drains()?;
    let mut reserved = HashMap::new();
    for row in &handovers {
        let generation = match row.phase {
            Phase::WaitingIdle | Phase::RequestingNote | Phase::Stopping => {
                Some(row.from_generation)
            }
            Phase::Starting => row.to_generation,
            _ => None,
        };
        if let Some(n) = generation {
            reserved.insert(
                (row.terminal_id.clone(), n),
                (row.id.clone(), row.phase == Phase::Starting),
            );
        }
    }
    let mut handover_ends = HashMap::new();
    for mut generation in generations {
        let active = generation.ended_at.is_none();
        let handover = reserved.get(&(generation.terminal_id.clone(), generation.n));
        let rebooted = boot.proves_reboot_since(&generation.boot);
        generation.survivors = if rebooted {
            Survivors::None
        } else {
            survivor_evidence(
                evidence,
                generation.tree.as_slice(),
                Some(generation.unit_kind),
            )
        };
        let mut terminal = None;
        if active {
            let ended_at = now();
            generation.state = GenerationState::Ended;
            generation.ended_at = Some(ended_at);
            generation.end_reason = Some(
                if rebooted && !handover.is_some_and(|(_, spawning)| *spawning) {
                    EndReason::Reboot
                } else {
                    EndReason::CoreCrash
                },
            );
            terminal = store.terminal(&generation.terminal_id)?.filter(|terminal| {
                terminal.generation == generation.n && terminal.state != State::Closed
            });
            if let Some(terminal) = &mut terminal {
                terminal.state = State::Lost;
                terminal.updated_at = ended_at;
            }
        }
        if active && let Some((id, _)) = handover {
            handover_ends.insert(id.clone(), (generation, terminal));
            continue;
        }
        let after = if active {
            super::duty::after_exit(store, &generation, &drains, false)?
        } else {
            AfterExit::Stays
        };
        let mut changes = vec![Change::EndGeneration(&generation, after)];
        if let Some(terminal) = &terminal {
            changes.push(Change::PutTerminal(terminal));
        }
        store.apply(&changes)?;
    }
    for row in handovers
        .into_iter()
        .filter(|row| row.phase != Phase::Confirming)
    {
        let op = row.confirm_op_id.as_ref().unwrap_or(&row.op_id);
        let op_id = uuid::Uuid::parse_str(op)
            .map_err(|_| StoreError::InvalidData("invalid handover receipt id"))?;
        let name = match row.phase {
            Phase::WaitingIdle => "waiting_idle",
            Phase::RequestingNote => "requesting_note",
            Phase::Stopping => "stopping",
            Phase::Building => "building",
            Phase::Starting if row.to_generation.is_some() => "spawning",
            Phase::Starting => "starting",
            _ => return Err(StoreError::InvalidData("unexpected handover phase")),
        };
        let (failed, completion) = crate::pty::recovered_handover_failure(&row, name);
        let ended = handover_ends.remove(&row.id);
        let mut changes = vec![Change::PutHandover(&failed)];
        if let Some((generation, terminal)) = &ended {
            let after = super::duty::after_exit(store, generation, &drains, false)?;
            changes.push(Change::EndGeneration(generation, after));
            if let Some(terminal) = terminal {
                changes.push(Change::PutTerminal(terminal));
            }
        }
        if let Some(operation) = store
            .operation_row(op_id)?
            .filter(|operation| operation.finished.is_none())
        {
            let mut progress = operation.progress;
            progress.phase = Some(name.into());
            store.update_operation(op_id, &progress, Some(&completion), now(), &changes)?;
        } else {
            store.apply(&changes)?;
        }
        crate::pty::cleanup_handover(service, &failed);
    }
    Ok(())
}

fn recover_handover_files(service: &Service, store: &mut Store) -> Result<(), StoreError> {
    for (role, rows) in store.all_handovers()?.into_iter().fold(
        std::collections::BTreeMap::<String, Vec<_>>::new(),
        |mut roles, row| {
            roles.entry(row.role_id.clone()).or_default().push(row);
            roles
        },
    ) {
        for row in rows.iter().filter(|row| !row.unfinished()) {
            crate::pty::cleanup_handover(service, row);
        }
        if store.role(&role)?.is_some() {
            if let Ok(pruned) = crate::handover::prune_packs(&rows) {
                for row in pruned {
                    let mut row = row.clone();
                    row.pack_kept = false;
                    store.apply(&[Change::PutHandover(&row)])?;
                }
            }
        } else {
            crate::handover::remove_role_packs(store, &role);
        }
    }
    Ok(())
}

fn recover_operation_trees(
    evidence: &HashMap<String, bool>,
    boot: &BootId,
    store: &mut Store,
    operations: &[OperationRecord],
) -> Result<(), StoreError> {
    for operation in operations.iter().filter(|operation| is_git(operation)) {
        let mut progress = operation.progress.clone();
        let outstanding: Vec<_> = progress
            .trees
            .iter()
            .filter(|tree| !boot.proves_reboot_since(&BootId::parse(&tree.root.boot)))
            .cloned()
            .collect();
        progress.survivors = if outstanding.is_empty() && !progress.trees.is_empty() {
            Survivors::None
        } else {
            survivor_evidence(evidence, &outstanding, progress.unit_kind)
        };
        if operation.finished.is_none() {
            store.update_operation(operation.request.op_id, &progress, None, now(), &[])?;
        }
        // Finished Git receipts keep their evidence until the Git card can
        // reconcile the checkout and clear the flag in one transaction.
    }
    Ok(())
}

fn is_git(operation: &OperationRecord) -> bool {
    matches!(
        operation.request.op.as_str(),
        "worktree.create"
            | "worktree.remove"
            | WORKTREE_UNLOCK_OP
            | WORKTREE_MEND_OP
            | crate::git::CREATE_PROJECT_OPERATION
    )
}

pub(crate) fn check_trees(
    processes: &dyn ProcessSupervisor,
    trees: &[RecordedTree],
) -> HashMap<String, bool> {
    if trees.is_empty() {
        return HashMap::new();
    }
    let Ok(mut found) = processes.find_survivors(trees) else {
        return HashMap::new();
    };
    if can_kill_recovery_survivors() && found.iter().any(|answer| !answer.exact.is_empty()) {
        for survivor in found.iter().flat_map(|answer| &answer.exact) {
            let _ = processes.kill_survivor(survivor);
        }
        let Ok(rechecked) = processes.find_survivors(trees) else {
            return HashMap::new();
        };
        found = rechecked;
    }

    let mut evidence = HashMap::new();
    for answer in found {
        let ended = answer.complete && answer.exact.is_empty() && answer.related.is_empty();
        // More than one answer with a tag is ambiguous.
        evidence
            .entry(answer.tag)
            .and_modify(|known| *known = false)
            .or_insert(ended);
    }
    evidence
}

pub(crate) fn survivor_evidence(
    evidence: &HashMap<String, bool>,
    trees: &[RecordedTree],
    kind: Option<UnitKind>,
) -> Survivors {
    let clear = if trees.is_empty() {
        kind == Some(UnitKind::Job)
    } else {
        trees.iter().all(|tree| {
            tree.containment.proves_completeness() && evidence.get(&tree.tag) == Some(&true)
        })
    };
    if clear {
        Survivors::None
    } else {
        Survivors::Possible
    }
}

fn reconcile_projects_and_git(service: &Service, store: &Mutex<Store>) {
    if service
        .with_git_context(store, |context| {
            let _ = crate::projects::list(context, crate::wire::requests::EmptyArgs {});
            crate::git::recover_worktrees_at_startup(context)
        })
        .is_err()
    {
        service.trace("git.recovery_unavailable");
    }
}

fn settle_remaining_operation(
    store: &mut Store,
    operation: OperationRecord,
) -> Result<(), StoreError> {
    let id = operation.request.op_id;
    let mut progress = operation.progress;
    match operation.request.op.as_str() {
        "worktree.create" | "worktree.remove" | WORKTREE_UNLOCK_OP | WORKTREE_MEND_OP => {
            // These receipts need the Git list and its settlement table.
            Ok(())
        }
        // A creation's operations are settled together with their creation, below.
        "project.create" | "project.create_choose_account" | "project.create_cancel" => Ok(()),
        "terminal.close" => settle_terminal_close(store, id, &operation.request.scope, &progress),
        "terminal.create" | "terminal.respawn" | "project.run.start" => {
            progress.phase = Some("spawning".into());
            let outcome = interrupted("spawning");
            store.update_operation(id, &progress, Some(&outcome), now(), &[])
        }
        _ => {
            let outcome = interrupted(progress.phase.as_deref().unwrap_or("admitted"));
            store.update_operation(id, &progress, Some(&outcome), now(), &[])
        }
    }
}

fn settle_terminal_close(
    store: &mut Store,
    id: uuid::Uuid,
    scope: &crate::store::OperationScope,
    progress: &crate::store::OperationProgress,
) -> Result<(), StoreError> {
    let when = now();
    let terminal = scope
        .terminal_id
        .as_deref()
        .map(|id| store.terminal(id))
        .transpose()?
        .flatten();
    let mut terminal = terminal.filter(|terminal| Some(terminal.generation) == scope.generation);
    let Some(terminal) = terminal.as_mut() else {
        let outcome = interrupted(progress.phase.as_deref().unwrap_or("closing"));
        return store.update_operation(id, progress, Some(&outcome), when, &[]);
    };
    terminal.state = State::Closed;
    terminal.updated_at = when;
    terminal.closed_at = Some(when);
    let view = views::terminal(terminal.clone(), &store.generations(Some(&terminal.id))?)?;
    let outcome = Completion::Succeeded(crate::ipc::object(CloseResult {
        terminal: view,
        outcome: CloseOutcome::EndedByRestart,
    }));
    store.update_operation(
        id,
        progress,
        Some(&outcome),
        when,
        &[Change::PutTerminal(terminal)],
    )
}

fn interrupted(phase: &str) -> Completion {
    Completion::Failed(Error {
        code: "interrupted".into(),
        message: "The operation was interrupted by a core restart".into(),
        retryable: true,
        admitted: true,
        details: crate::ipc::object(json!({"phase": phase})),
    })
}
