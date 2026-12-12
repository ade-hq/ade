//! The deliberate desktop stop and the next start share the role lifecycle.

use crate::{
    store::{
        StoreError,
        window_close::{RestoreList, RestoreRole, StopState},
    },
    wire::{
        accounts::{LimitVerdict, parse_limit_timestamp},
        agents::{AdapterLimit, AdapterState},
        session::RestoreOutcome,
    },
};

use super::*;

const REST_WAIT_MS: u32 = 5_000;
const INTERRUPT_WAIT_MS: u32 = 8_000;

pub(crate) fn capture(store: &Store) -> std::result::Result<RestoreList, StoreError> {
    let roles = store
        .roles(None, false)?
        .into_iter()
        .filter_map(|role| Some((role.terminal_id.clone()?, role)))
        .collect::<std::collections::HashMap<_, _>>();
    let mut list = RestoreList {
        tabs: Vec::new(),
        roles: Vec::new(),
        committed: false,
    };
    for row in store.terminals(None, false)? {
        list.tabs.push(row.id.clone());
        let Some(role) = roles.get(&row.id) else {
            continue;
        };
        if !matches!(row.state, State::Running | State::Starting) {
            continue;
        }
        let adapter =
            store
                .claude_generation(&row.id, row.generation)?
                .ok_or(StoreError::InvalidData(
                    "live role tab has no adapter generation",
                ))?;
        let account_id = store
            .claude_account(&row.id, row.generation)?
            .map(|binding| binding.account_id);
        let binding = adapter.binding;
        list.roles.push(RestoreRole {
            role_id: role.id.clone(),
            project_id: role.project_id.clone(),
            title: role.title.clone(),
            terminal_id: row.id,
            generation: row.generation,
            client: binding.client,
            session: binding.session,
            can_resume: !binding.notes.contains(&AdapterNote::UnsupportedVersion),
            model: binding.model,
            effort: binding.effort,
            account_id,
            worktree_id: row.worktree_id,
            cwd: row.cwd,
            limit: binding.limit,
            stopped: None,
            problem: None,
        });
    }
    Ok(list)
}

impl Manager {
    pub(crate) fn stop_for_window_close(
        &self,
        service: &Service,
        store: &SharedStore,
        entry: &mut RestoreRole,
    ) {
        match self.stop_for_window_close_inner(service, store, entry) {
            Ok(outcome) => entry.stopped = Some(outcome),
            Err(failure) => {
                entry.stopped = Some(StopState::Failed);
                entry.problem = Some(
                    serde_json::to_value(failure.code)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "stop_failed".into()),
                );
            }
        }
    }

    fn stop_for_window_close_inner(
        &self,
        service: &Service,
        store: &SharedStore,
        entry: &mut RestoreRole,
    ) -> Result<StopState> {
        let row = {
            let store = store.lock().expect("store poisoned");
            let row = terminal(&store, &entry.terminal_id)?;
            expect_generation(row.generation, Some(entry.generation))?;
            row
        };
        let session = self.session(&row)?;
        session.refuse_moving()?;
        let (fence, outcome) =
            if let Some(fence) = self.window_stop_fence(store, &session, REST_WAIT_MS, None)? {
                (fence, StopState::AtRest)
            } else {
                let interrupted_at = now();
                if let Some(process) = session.running() {
                    // Escape lets the agent interrupt its own turn and retain its session.
                    process.writer.priority(vec![0x1b])?;
                }
                let fence = self
                    .window_stop_fence(store, &session, INTERRUPT_WAIT_MS, Some(interrupted_at))?
                    .ok_or_else(|| {
                        error(
                            ErrorCode::NotIdle,
                            "The agent did not stop its turn",
                            true,
                            json!({}),
                        )
                    })?;
                (fence, StopState::Interrupted)
            };
        self.stop_role_process(service, store, &session, None, None)?;
        drop(fence);

        let store = store.lock().expect("store poisoned");
        let ended = store
            .generation(&entry.terminal_id, entry.generation)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        if ended.ended_at.is_none() || ended.survivors != Survivors::None {
            return Ok(StopState::Failed);
        }
        // The client can bind or transition its session while finishing the turn.
        if let Some(adapter) = store
            .claude_generation(&entry.terminal_id, entry.generation)
            .map_err(store_failure)?
        {
            entry.session = adapter.binding.session;
            entry.limit = adapter.binding.limit.or(entry.limit.take());
        }
        Ok(outcome)
    }

    fn window_stop_fence<'a>(
        &self,
        store: &SharedStore,
        session: &'a Session,
        wait_ms: u32,
        interrupted_at: Option<i64>,
    ) -> Result<Option<MutexGuard<'a, ()>>> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms.into());
        loop {
            self.check_stopping()?;
            if let Ok(fence) = session.lifecycle.try_lock() {
                let Some(process) = session.running() else {
                    return Ok(Some(fence));
                };
                let adapter = store
                    .lock()
                    .expect("store poisoned")
                    .claude_generation(&session.id, process.generation)
                    .map_err(store_failure)?;
                if let Some(adapter) = adapter {
                    let last_write = process.writer.last_write();
                    let waiting = adapter.binding.state == AdapterState::WaitingInput;
                    let settled_after_interrupt = interrupted_at.is_some_and(|interrupt| {
                        waiting
                            && last_write.is_some_and(|write| write >= interrupt)
                            && parse_limit_timestamp(&adapter.binding.state_since)
                                .is_some_and(|since| since >= last_write.unwrap_or(interrupt))
                    });
                    let idle = adapter.confirmed_idle(last_write)
                        || process.turn_ended(last_write)
                        || adapter.quiet_since_limit(last_write)
                        || waiting && last_write.is_none()
                        || settled_after_interrupt;
                    if idle && process.writer.stop_if_unchanged(last_write) {
                        return Ok(Some(fence));
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(remaining.min(MONITOR_INTERVAL));
        }
    }

    pub(crate) fn restore_role_from_close(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        entry: &RestoreRole,
    ) -> Result<RestoreOutcome> {
        let operations = self.project_role_operations(&entry.project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let (mut role, row, location, project, resume) = {
            let store = store.lock().expect("store poisoned");
            let Some(mut role) = store
                .role(&entry.role_id)
                .map_err(store_failure)?
                .filter(|role| role.removed_at.is_none())
            else {
                return Ok(RestoreOutcome::Removed);
            };
            let Some(project) = store
                .project(&entry.project_id)
                .map_err(store_failure)?
                .filter(|project| project.removed_at.is_none())
            else {
                return Ok(RestoreOutcome::Removed);
            };
            let row = role_terminal(&store, &role)?;
            if row.id != entry.terminal_id
                || row.generation != entry.generation
                || row.cwd != entry.cwd
                || row.worktree_id != entry.worktree_id
            {
                return Ok(RestoreOutcome::Unavailable);
            }
            let location = role_location(service, &store, &project.id, &role_cwd(&row))?;
            if location.cwd != row.cwd_canonical {
                return Ok(RestoreOutcome::Unavailable);
            }
            if let Some(reset) = waiting_limit(service, &store, entry)? {
                return Ok(RestoreOutcome::WaitingLimit { resets_at: reset });
            }
            let resume = if entry.can_resume {
                let binding = verified_binding(&role)?;
                if binding.client != entry.session.client || binding.id != entry.session.id {
                    return Ok(RestoreOutcome::Unavailable);
                }
                check_lease(&store, &role, &row, binding, false)?;
                Some(binding.clone())
            } else {
                None
            };
            select_client(
                &mut role,
                entry.client,
                entry.model.clone(),
                entry.effort.clone(),
            );
            (role, row, location, project, resume)
        };
        // An unset recorded selection is meaningful too.
        role.model.clone_from(&entry.model);
        role.effort.clone_from(&entry.effort);
        let turn = repository_turn(service, store, &entry.project_id)?;
        let session = self.session(&row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let mut launch = plan_role(
            service,
            role,
            row,
            location,
            &project,
            LaunchOptions {
                account_id: entry.account_id.as_deref(),
                registered_role: true,
                prompt: None,
                resume: resume.as_ref(),
                gated: true,
            },
        )?;
        // Reusing the actual account need not change the role's saved preference.
        launch.saves_account = false;
        self.launch_role(service, store, None, &session, (launch, turn), false)?;
        Ok(if resume.is_none() {
            RestoreOutcome::StartedNew
        } else if entry.stopped == Some(StopState::AtRest) {
            RestoreOutcome::Continued
        } else {
            RestoreOutcome::Interrupted
        })
    }
}

pub(super) fn check_resume_limit(store: &Store, row: &TerminalRecord) -> Result<()> {
    let Some(reset) = store
        .restore_limit(&row.id, row.generation)
        .map_err(store_failure)?
    else {
        return Ok(());
    };
    if reset
        .as_deref()
        .and_then(parse_limit_timestamp)
        .is_some_and(|reset| reset <= now())
    {
        return Ok(());
    }
    Err(error(
        ErrorCode::AccountUnusable,
        "The restored role is waiting for its account limit to reset",
        false,
        json!({"reason": "restore_limit", "resets_at": reset}),
    ))
}

fn waiting_limit(
    service: &Service,
    store: &Store,
    entry: &RestoreRole,
) -> Result<Option<Option<String>>> {
    let fresh = |reset: Option<&str>| {
        reset
            .and_then(parse_limit_timestamp)
            .is_none_or(|reset| reset > now())
    };
    if let Some(account_id) = &entry.account_id
        && let Some(account) = store.account(account_id).map_err(store_failure)?
    {
        match service.target_verdict(&account) {
            LimitVerdict::Room if account.account.limits.is_some() => return Ok(None),
            LimitVerdict::Full => {
                let reset = account.account.limits.and_then(|reading| {
                    reading
                        .windows
                        .into_iter()
                        .filter(|window| window.reached && fresh(window.resets_at.as_deref()))
                        .filter_map(|window| window.resets_at)
                        .max()
                });
                return Ok(Some(reset));
            }
            _ => {}
        }
    }
    Ok(entry
        .limit
        .as_ref()
        .filter(|limit: &&AdapterLimit| fresh(limit.resets_at.as_deref()))
        .map(|limit| limit.resets_at.clone()))
}
