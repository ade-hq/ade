//! Persist the deliberate stop before touching a live role.

use serde_json::json;

use crate::{
    events::ConnectionId,
    ipc::{Receipt, error, internal, object},
    pty::window_close::{active_limit, capture},
    store::{Change, Completion, OperationProgress, Store, StoreError, window_close::StopState},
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

impl Service {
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
            let list = capture(&db).map_err(|_| internal())?;
            let serialized = serde_json::to_string(&list).map_err(|_| internal())?;
            if let Some(replay) = receipt.admit(
                &mut db,
                &progress,
                &[Change::PutWindowClose { list: &serialized }],
            )? {
                return Ok(replay);
            }
            *pending = Some(connection);
            list
        };
        // The wait applies to the group, irrespective of the number of tabs.
        std::thread::scope(|scope| {
            for entry in &mut list.roles {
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
        .map_err(|_| internal())?;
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
        let turn = self.active_requests.clone().write_owned().await;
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
    pub(super) fn commit_window_close(&self) -> std::result::Result<(), StoreError> {
        if !self.window_close_pending() {
            return Ok(());
        }
        let Some(store) = self.store_handle() else {
            return Ok(());
        };
        let db = store.lock().expect("store poisoned");
        let Some(mut list) = db.restore_list()? else {
            return Ok(());
        };
        for entry in &mut list.roles {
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
        db.save_restore_list(&list)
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
            for entry in &list.roles {
                // The task queue owns the next launch for a returned generation.
                if store
                    .lock()
                    .expect("store poisoned")
                    .return_stop(&entry.terminal_id, entry.generation)?
                    .is_some()
                {
                    continue;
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
                    continue;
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
                    self.pty
                        .restore_role_from_close(self, store, entry)
                        .unwrap_or(RestoreOutcome::Unavailable)
                };
                summary.push(RestoreEntry {
                    role_id: entry.role_id.clone(),
                    project_id: entry.project_id.clone(),
                    terminal_id: entry.terminal_id.clone(),
                    generation: entry.generation,
                    title: entry.title.clone(),
                    client: entry.client,
                    account_label,
                    outcome,
                });
            }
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
}
