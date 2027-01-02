//! Initial subscription snapshots from the same store used for dispatch.

use crate::{
    ipc,
    store::{
        EndReason, GenerationRecord, ProjectRecord, Store, StoreError, TerminalRecord,
        WorktreeRecord,
    },
    supervisor::{Service, basename, timestamp},
    wire::{
        common::{self, Topic},
        projects::{Project, ProjectSummary, TerminalCounts, WorktreeCounts},
        session::{SubscribeArgs, SubscriptionSnapshot},
        terminals::{LateWaits, State, Survivors, Terminal},
        worktrees::{self, Holder, HolderState, Worktree},
    },
};

pub(crate) fn snapshot(
    service: &Service,
    args: &SubscribeArgs,
    store: Option<&Store>,
    (
        agents,
        accounts,
        create_project,
        window_close,
        restore_next_check,
        profile_recovery,
        late_waits,
    ): (bool, bool, bool, bool, bool, bool, LateWaits),
) -> Result<SubscriptionSnapshot, StoreError> {
    let includes = |topic| args.topics.contains(&topic);
    let mut result = SubscriptionSnapshot {
        core: None,
        machine_load: None,
        projects: None,
        worktrees: None,
        terminals: None,
        operations: None,
        accounts: None,
    };
    let Some(store) = store else {
        return Ok(result);
    };
    if includes(Topic::Projects) {
        result.projects = Some(
            store
                .projects(false)?
                .into_iter()
                .map(|row| {
                    let mut project = project(service, store, row)?;
                    if !create_project {
                        project.creation = None;
                    }
                    Ok::<_, StoreError>(project)
                })
                .collect::<Result<_, _>>()?,
        );
    }
    if includes(Topic::Worktrees) {
        let projects = match &args.project_id {
            Some(id) => vec![id.clone()],
            None => store
                .projects(false)?
                .into_iter()
                .map(|row| row.id)
                .collect(),
        };
        let mut worktrees = Vec::new();
        for project in projects {
            for row in store.worktrees(&project)? {
                worktrees.push(worktree(service, store, row)?);
            }
        }
        result.worktrees = Some(worktrees);
    }
    if includes(Topic::Terminals) {
        let rows = store.terminals(args.project_id.as_deref(), false)?;
        let generations = store.generations(None)?;
        result.terminals = Some(
            rows.into_iter()
                .map(|row| {
                    let mut terminal = service.pty.view(service, store, row, &generations)?;
                    terminal.filter_features((
                        agents,
                        accounts,
                        window_close,
                        restore_next_check,
                        late_waits,
                    ));
                    Ok::<_, StoreError>(terminal)
                })
                .collect::<Result<_, _>>()?,
        );
    }
    if includes(Topic::Accounts) {
        result.accounts = Some(service.list_accounts(store, None)?.accounts);
    }
    if includes(Topic::Operations) {
        result.operations = Some(
            store
                .operations_for_recovery()?
                .into_iter()
                .filter(|row| {
                    row.finished.is_none()
                        && (accounts
                            || !crate::wire::accounts::OPS.contains(&row.request.op.as_str()))
                        && (profile_recovery
                            || !crate::wire::accounts::PROFILE_RECOVERY_OPS
                                .contains(&row.request.op.as_str()))
                        && (agents || !crate::wire::agents::OPS.contains(&row.request.op.as_str()))
                })
                .filter_map(ipc::operation_view)
                .collect(),
        );
    }
    Ok(result)
}

pub(crate) fn project(
    service: &Service,
    store: &Store,
    row: ProjectRecord,
) -> Result<Project, StoreError> {
    let mut counts = WorktreeCounts {
        total: 0,
        sibling: 0,
        external: 0,
        missing: 0,
        possible_survivors: 0,
    };
    for item in store.worktrees(&row.id)? {
        let tree = worktree(service, store, item)?;
        counts.total += 1;
        counts.sibling += u64::from(tree.location == worktrees::Location::Sibling);
        counts.external += u64::from(tree.location == worktrees::Location::External);
        counts.missing += u64::from(tree.state == worktrees::State::Missing);
        counts.possible_survivors += u64::from(tree.holders.iter().any(|holder| {
            matches!(
                holder,
                Holder::PossibleSurvivors { .. } | Holder::PossibleGitSurvivors { .. }
            )
        }));
    }
    let running = store
        .terminals(Some(&row.id), false)?
        .iter()
        .filter(|terminal| terminal.state == State::Running)
        .count() as u64;
    let (agent_mode, creation) = crate::projects::mode_and_creation(store, &row.id)?;
    let terminal_history_lines = store.terminal_history(&row.id)?;
    let paused = service.paused_projects().contains(&row.id);
    Ok(Project {
        id: row.id,
        key: row.key,
        name: row.name,
        path: row.path,
        canonical_path: row.canonical_path.as_str().into(),
        common_dir: row.common_dir.as_str().into(),
        default_branch: row.default_branch,
        state: row.state,
        agent_mode,
        creation,
        terminal_history_lines,
        paused: paused.then_some(true),
        sandbox: row.origin.sandbox(),
        origin: Some(row.origin.public()),
        summary: ProjectSummary {
            worktrees: counts,
            terminals: TerminalCounts { running },
        },
        added_at: timestamp(row.added_at),
    })
}

fn worktree(service: &Service, store: &Store, row: WorktreeRecord) -> Result<Worktree, StoreError> {
    let pinned_at = store.worktree_pin(&row.id)?.map(timestamp);
    let mut holders = Vec::new();
    if let Some(root) = &row.canonical_path {
        for terminal in store.terminals(Some(&row.project_id), false)? {
            if !service
                .platform
                .paths
                .is_within(root, &terminal.cwd_canonical)
            {
                continue;
            }
            let state = match terminal.state {
                State::Starting => HolderState::Starting,
                State::Running => HolderState::Running,
                _ => continue,
            };
            holders.push(Holder::Terminal {
                terminal_id: terminal.id,
                state,
            });
        }
        for generation in store.generations(None)? {
            if generation.survivors == Survivors::Possible
                && service
                    .platform
                    .paths
                    .is_within(root, &generation.cwd_canonical)
            {
                holders.push(Holder::PossibleSurvivors {
                    terminal_id: generation.terminal_id,
                    generation: generation.n,
                });
            }
        }
        for operation in store.operations_for_recovery()? {
            if operation.progress.survivors == Survivors::Possible
                && operation
                    .request
                    .target
                    .as_ref()
                    .is_some_and(|target| target.kind == "worktree" && target.id == row.id)
            {
                holders.push(Holder::PossibleGitSurvivors {
                    op_id: operation.request.op_id.to_string(),
                });
            }
        }
    }
    Ok(Worktree {
        id: row.id,
        project_id: row.project_id,
        path: row.path,
        canonical_path: row.canonical_path.map(|path| path.as_str().into()),
        location: row.location,
        origin: row.origin,
        task: row.task,
        branch: row.branch,
        head: row.head,
        base_commit: row.base_commit,
        state: row.state,
        locked: row.locked,
        prunable: row.prunable_reason,
        path_issue: row.path_issue,
        failure: row.failure,
        holders,
        status: None,
        pinned_at: Some(pinned_at),
        created_at: timestamp(row.created_at),
        updated_at: timestamp(row.updated_at),
    })
}

pub(crate) fn terminal(
    row: TerminalRecord,
    generations: &[GenerationRecord],
) -> Result<Terminal, StoreError> {
    let generations = || {
        generations
            .iter()
            .filter(|generation| generation.terminal_id == row.id)
    };
    let current = generations().find(|generation| generation.n == row.generation);
    let survivors = if generations().any(|generation| generation.survivors == Survivors::Possible) {
        Survivors::Possible
    } else {
        Survivors::None
    };
    let process = current
        .filter(|generation| generation.ended_at.is_none())
        .and_then(|generation| generation.process.as_ref())
        .map(|process| common::ProcessIdentity {
            pid: process.pid,
            started: process.started.clone(),
            boot: process.boot.clone(),
        });
    let exit = current
        .and_then(|generation| Some((generation, generation.ended_at?, generation.end_reason?)))
        .map(|(generation, at, reason)| {
            let status = generation
                .exit_status
                .as_ref()
                .map(|status| {
                    let value = serde_json::to_value(status).map_err(StoreError::Json)?;
                    serde_json::from_value(value).map_err(StoreError::Json)
                })
                .transpose()?
                .unwrap_or(common::ExitStatus::Unknown);
            let reason = match reason {
                EndReason::Exited => common::EndReason::Exited,
                EndReason::Closed => common::EndReason::Closed,
                EndReason::CoreStop => common::EndReason::CoreStop,
                EndReason::CoreCrash => common::EndReason::CoreCrash,
                EndReason::Reboot => common::EndReason::Reboot,
                EndReason::SpawnFailed => common::EndReason::SpawnFailed,
            };
            Ok::<_, StoreError>(common::Exit {
                status,
                reason,
                forced: generation.forced.unwrap_or(false),
                at: timestamp(at),
            })
        })
        .transpose()?;
    let title = row
        .title_user
        .clone()
        .unwrap_or_else(|| format!("{} {}", basename(&row.shell.program), basename(&row.cwd)));
    Ok(Terminal {
        refused_starts: Vec::new(),
        accounts: None,
        account_move_blocked: None,
        limit_move: None,
        account_return_delay: None,
        waits: None,
        key_route_refusal: None,
        key_sign_in_refusal: None,
        letters_held: None,
        payer_unanswered: None,
        restore_limit: None,
        next_check_at: None,
        return_stop_pending: false,
        handed_in: None,
        dialogue_downloading: false,
        unsent_line: false,
        unread_mail: false,
        unread_mail_count: None,
        unread_mail_from_owner: None,
        read_waiting_mail: false,
        mail_work_after: None,
        mail_resume_refusal: None,
        deaf: false,
        gate_waits_until: None,
        limit_goes_on: None,
        limit_room: false,
        background: None,
        output_epoch: current.map_or_else(
            || row.id.clone(),
            |generation| generation.core_instance.clone(),
        ),
        seq_head: current
            .and_then(|generation| generation.final_seq)
            .unwrap_or(0),
        id: row.id,
        project_id: row.project_id,
        worktree_id: row.worktree_id,
        cwd: row.cwd,
        shell: row.shell,
        title,
        title_user: row.title_user,
        title_program: None,
        size: row.size,
        state: row.state,
        generation: row.generation,
        process,
        exit,
        survivors,
        attached: 0,
        position: row.position,
        created_at: timestamp(row.created_at),
        agent: None,
        hand_session: None,
    })
}
