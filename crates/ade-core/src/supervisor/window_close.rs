//! Persist the deliberate stop before touching a live role.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use serde_json::json;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard};

use crate::{
    events::ConnectionId,
    ipc::{Receipt, error, internal, object},
    pty::window_close::{active_limit, capture},
    store::{
        Change, Completion, OperationProgress, Store, StoreError,
        window_close::{RestoreRole, StopState},
    },
    wire::{
        JsonObject,
        common::{CoreState, Error, ErrorCode, Principal},
        session::{
            CloseBehavior, RestoreEntry, RestoreOutcome, WindowCloseFailure, WindowCloseResult,
            WindowCloseRole,
        },
    },
};

use super::{Service, now};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

/// The accounts that one restore has asked about their limits, or is asking.
type AskedAccounts = Mutex<HashMap<String, Arc<OnceLock<()>>>>;

/// How long a window close lets the requests under way end by themselves.
const REQUESTS_END: Duration = Duration::from_secs(2);
const REQUESTS_LOOK: Duration = Duration::from_millis(20);

/// The turn of one step of a window close: no other step runs beside it, and no request either
/// when the ones under way ended in time.
pub(crate) struct CloseTurn {
    _step: OwnedMutexGuard<()>,
    _alone: Option<OwnedRwLockWriteGuard<()>>,
}

impl CloseTurn {
    /// Ends the turn of a request whose work is done. What is left is its answer, and until that is
    /// queued it holds the ordered stop off as any request does, and nothing else.
    pub(crate) fn done(self) -> Option<OwnedRwLockReadGuard<()>> {
        self._alone.map(OwnedRwLockWriteGuard::downgrade)
    }
}

impl Service {
    /// Never refuses. A request can wait a minute for a client or for another agent, and the
    /// person's word to stop does not wait for that: a start reads `window_close_pending` before
    /// it commits. The look takes no place in the lock's queue, where it would keep every new
    /// request out.
    pub(crate) async fn window_close_turn(&self) -> CloseTurn {
        let step = self.window_close_step.clone().lock_owned().await;
        let until = tokio::time::Instant::now() + REQUESTS_END;
        let alone = loop {
            if let Ok(alone) = self.active_requests.clone().try_write_owned() {
                break Some(alone);
            }
            if tokio::time::Instant::now() >= until {
                self.trace("window_close.requests_go_on");
                break None;
            }
            tokio::time::sleep(REQUESTS_LOOK).await;
        };
        CloseTurn {
            _step: step,
            _alone: alone,
        }
    }

    pub(crate) fn close_behavior(&self) -> Option<CloseBehavior> {
        let store = self.store_handle()?;
        store.lock().ok()?.close_behavior().ok()
    }

    pub(crate) fn set_close_behavior(
        &self,
        principal: &Principal,
        behavior: CloseBehavior,
    ) -> Result<()> {
        let store = self.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        store.set_close_behavior(behavior).map_err(|_| internal())
    }

    pub(crate) fn restore_summary(&self) -> Option<Vec<RestoreEntry>> {
        let store = self.store_handle()?;
        store.lock().ok()?.restore_summary().ok().flatten()
    }

    pub(crate) fn dismiss_restore_summary(&self, principal: &Principal) -> Result<()> {
        let store = self.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        store.dismiss_restore_summary().map_err(|_| internal())
    }

    pub(crate) fn window_close_pending(&self) -> bool {
        self.window_close_pending
            .lock()
            .expect("window close state poisoned")
            .is_some()
    }

    pub(crate) fn prepare_window_close(
        &self,
        connection: ConnectionId,
        receipt: &Receipt,
    ) -> Result<JsonObject> {
        let store = self.store_handle().ok_or_else(internal)?;
        let progress = OperationProgress {
            phase: Some("stopping_agents".into()),
            plan: None,
            trees: Vec::new(),
            unit_kind: None,
            survivors: crate::wire::terminals::Survivors::None,
        };
        let mut list = {
            let mut db = store.lock().expect("store poisoned");
            if let Some(replay) = receipt.check(&*db)? {
                return Ok(replay);
            }
            let mut pending = self
                .window_close_pending
                .lock()
                .expect("window close state poisoned");
            if pending.is_some() {
                return Err(error(
                    ErrorCode::Conflict,
                    "A window close is already prepared",
                    false,
                    json!({}),
                ));
            }
            // The carrier checks the same state after detaching. A disconnect
            // here either prevents admission or cancels the admitted close.
            if !self.hub.is_open(connection) {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            let admitted = capture(&self.pty, &db)
                .map_err(|_| internal())
                .and_then(|list| {
                    let serialized = serde_json::to_string(&list).map_err(|_| internal())?;
                    let changes = [Change::PutWindowClose { list: &serialized }];
                    Ok((receipt.admit(&mut db, &progress, &changes)?, list))
                });
            let list = match admitted {
                Ok((None, list)) => list,
                Ok((Some(replay), _)) => return Ok(replay),
                Err(mut refusal) => {
                    // Nothing has been stopped, and the window says so before it closes.
                    if refusal.code == ErrorCode::Internal && self.pty.agents_run(&db) {
                        refusal.details.insert("agents_running".into(), json!(true));
                    }
                    return Err(refusal);
                }
            };
            *pending = Some(connection);
            list
        };
        // The wait applies to the group, irrespective of the number of tabs.
        std::thread::scope(|scope| {
            for entry in list
                .roles
                .iter_mut()
                .filter(|entry| entry.stopped.is_none())
            {
                let store = &store;
                scope.spawn(move || self.pty.stop_for_window_close(self, store, entry));
            }
        });
        let mut result = WindowCloseResult {
            stopped: Vec::new(),
            failures: Vec::new(),
        };
        for entry in &list.roles {
            if matches!(
                entry.stopped,
                Some(StopState::AtRest | StopState::Interrupted)
            ) {
                result.stopped.push(WindowCloseRole {
                    role_id: entry.role_id.clone(),
                    project_id: entry.project_id.clone(),
                    title: entry.title.clone(),
                    interrupted: entry.stopped == Some(StopState::Interrupted),
                });
            } else {
                result.failures.push(WindowCloseFailure {
                    role_id: entry.role_id.clone(),
                    project_id: entry.project_id.clone(),
                    title: entry.title.clone(),
                    interrupted: entry.escape_sent,
                    reason: entry
                        .problem
                        .clone()
                        .unwrap_or_else(|| "stop_failed".into()),
                });
            }
        }
        let result = object(result);
        // A forced platform stop can prevent the ordered shutdown from updating
        // the list. Preparation still records the owner's explicit stop request.
        list.committed = true;
        let serialized = serde_json::to_string(&list).map_err(|_| internal())?;
        let mut db = store.lock().expect("store poisoned");
        // Updating the list and completing the receipt share one commit. The
        // initial write already cleared the previous summary.
        db.update_operation(
            receipt.request.op_id,
            &progress,
            Some(&Completion::Succeeded(result.clone())),
            now(),
            &[Change::PutWindowClose { list: &serialized }],
        )
        .map_err(|_| Error {
            admitted: true,
            ..internal()
        })?;
        Ok(result)
    }

    pub(crate) fn cancel_window_close(self: &std::sync::Arc<Self>) -> Result<()> {
        let store = self.store_handle().ok_or_else(internal)?;
        let pending = self
            .window_close_pending
            .lock()
            .expect("window close state poisoned")
            .take();
        if pending.is_some() && self.restore_window_close(&store, true).is_err() {
            *self
                .window_close_pending
                .lock()
                .expect("window close state poisoned") = pending;
            return Err(internal());
        }
        Ok(())
    }

    pub(crate) async fn window_close_disconnected(
        self: &std::sync::Arc<Self>,
        connection: ConnectionId,
    ) {
        let owns_close = || {
            *self
                .window_close_pending
                .lock()
                .expect("window close state poisoned")
                == Some(connection)
        };
        if !owns_close() {
            return;
        }
        // Prepare owns this turn until its asynchronous stops have settled.
        // Recheck after the turn, since an explicit cancel or core stop can win.
        let turn = self.window_close_turn().await;
        if owns_close() && self.status_data().core.state == CoreState::Ready {
            let service = self.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _turn = turn;
                if service.cancel_window_close().is_err() {
                    service.trace("window_close.cancel_failed");
                }
            })
            .await;
        }
    }

    /// The existing platform stop owns the last processes. Its normal ordered
    /// stop persists their end before we commit the one-shot restore list.
    pub(super) fn commit_window_close(&self) -> std::result::Result<bool, StoreError> {
        if !self.window_close_pending() {
            return Ok(true);
        }
        let Some(store) = self.store_handle() else {
            return Ok(false);
        };
        let db = store.lock().expect("store poisoned");
        let Some(mut list) = db.restore_list()? else {
            return Ok(false);
        };
        let mut stopped = true;
        for entry in &mut list.roles {
            stopped &= db
                .generation(&entry.terminal_id, entry.generation)?
                .is_some_and(|generation| {
                    generation.ended_at.is_some()
                        && generation.survivors == crate::wire::terminals::Survivors::None
                });
            if !matches!(
                entry.stopped,
                Some(StopState::AtRest | StopState::Interrupted)
            ) {
                entry.stopped = Some(StopState::Interrupted);
                if let Some(adapter) = db.claude_generation(&entry.terminal_id, entry.generation)? {
                    entry.limit = active_limit(&adapter.binding).or(entry.limit.take());
                    entry.session = adapter.binding.session;
                }
            }
        }
        list.committed = true;
        db.save_restore_list(&list)?;
        Ok(stopped)
    }

    pub(super) fn restore_window_close(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        cancel: bool,
    ) -> std::result::Result<(), StoreError> {
        let Some(list) = store.lock().expect("store poisoned").restore_list()? else {
            return Ok(());
        };
        let mut summary = Vec::new();
        if cancel || list.committed {
            let mut projects: Vec<Vec<(usize, &RestoreRole)>> = Vec::new();
            for role in list.roles.iter().enumerate() {
                match projects
                    .iter_mut()
                    .find(|roles| roles[0].1.project_id == role.1.project_id)
                {
                    Some(roles) => roles.push(role),
                    None => projects.push(vec![role]),
                }
            }
            // A request that still waits for a client can hold its project's agents. The agents of
            // the other projects do not wait for it.
            let runtime = &tokio::runtime::Handle::current();
            // Each account is asked once, however many agents it had.
            let asked = &AskedAccounts::default();
            let mut restored = std::thread::scope(|scope| {
                let projects: Vec<_> = projects
                    .iter()
                    .map(|roles| {
                        scope.spawn(move || {
                            let _entered = runtime.enter();
                            let mut restored = Vec::new();
                            for (place, entry) in roles {
                                if let Some(line) =
                                    self.restore_from_close(store, entry, cancel, asked)?
                                {
                                    restored.push((*place, line));
                                }
                            }
                            Ok::<_, StoreError>(restored)
                        })
                    })
                    .collect();
                let mut restored = Vec::new();
                for project in projects {
                    restored.extend(project.join().expect("window restore panicked")?);
                }
                Ok::<_, StoreError>(restored)
            })?;
            restored.sort_by_key(|(place, _)| *place);
            summary.extend(restored.into_iter().map(|(_, line)| line));
        }
        {
            let store = store.lock().expect("store poisoned");
            store.finish_restore(&summary)?;
            if cancel {
                for entry in &summary {
                    if matches!(entry.outcome, RestoreOutcome::WaitingLimit { .. })
                        && let Some(row) = store.terminal(&entry.terminal_id)?
                        && self.pty.publish_updated(self, &store, row).is_err()
                    {
                        self.trace("window_close.limit_update_failed");
                    }
                }
            }
        }
        if !summary.is_empty() {
            self.notifications.window_restored(self, &summary);
        }
        Ok(())
    }

    /// The agent's line in the summary, or `None` when the close has changed nothing for it.
    fn restore_from_close(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        entry: &RestoreRole,
        cancel: bool,
        asked: &AskedAccounts,
    ) -> std::result::Result<Option<RestoreEntry>, StoreError> {
        // The task queue owns the next launch for a returned generation.
        if store
            .lock()
            .expect("store poisoned")
            .return_stop(&entry.terminal_id, entry.generation)?
            .is_some()
        {
            return Ok(None);
        }
        let left_running = cancel
            && !matches!(
                entry.stopped,
                Some(StopState::AtRest | StopState::Interrupted)
            )
            && !store
                .lock()
                .expect("store poisoned")
                .generation(&entry.terminal_id, entry.generation)?
                .is_some_and(|generation| {
                    generation.ended_at.is_some()
                        && generation.survivors == crate::wire::terminals::Survivors::None
                });
        if left_running && !entry.escape_sent {
            return Ok(None);
        }
        let account_label = if let Some(id) = &entry.account_id {
            store
                .lock()
                .expect("store poisoned")
                .account(id)?
                .map(|row| row.account.label)
        } else {
            None
        };
        let outcome = if left_running {
            RestoreOutcome::Interrupted
        } else {
            if let Some(id) = &entry.account_id {
                let once = asked
                    .lock()
                    .expect("asked accounts poisoned")
                    .entry(id.clone())
                    .or_default()
                    .clone();
                once.get_or_init(|| {
                    if self.ask_before_restore(id).is_err() {
                        self.trace("window_close.limit_question_failed");
                    }
                });
            }
            match self.pty.restore_role_from_close(self, store, entry) {
                Ok(Some(outcome)) => outcome,
                Ok(None) => return Ok(None),
                Err(_) => RestoreOutcome::Unavailable,
            }
        };
        Ok(Some(RestoreEntry {
            role_id: entry.role_id.clone(),
            project_id: entry.project_id.clone(),
            terminal_id: entry.terminal_id.clone(),
            generation: entry.generation,
            title: entry.title.clone(),
            client: entry.client,
            account_label,
            outcome,
        }))
    }
}
