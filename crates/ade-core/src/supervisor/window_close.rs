//! Persist the deliberate stop before touching a live role.

use std::sync::atomic::Ordering;

use serde_json::json;

use crate::{
    ipc::{Receipt, error, internal, object},
    pty::window_close::capture,
    store::{Change, Completion, OperationProgress, Store, StoreError, window_close::StopState},
    wire::{
        JsonObject,
        common::{Error, ErrorCode, Principal},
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
        self.window_close_pending.load(Ordering::Acquire)
    }

    pub(crate) fn prepare_window_close(&self, receipt: &Receipt) -> Result<JsonObject> {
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
            if self.window_close_pending() {
                return Err(error(
                    ErrorCode::Conflict,
                    "A window close is already prepared",
                    false,
                    json!({}),
                ));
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
            self.window_close_pending.store(true, Ordering::Release);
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
        if self.window_close_pending.swap(false, Ordering::AcqRel)
            && self.restore_window_close(&store, true).is_err()
        {
            self.window_close_pending.store(true, Ordering::Release);
            return Err(internal());
        }
        Ok(())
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
                if cancel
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
                        })
                {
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
                let outcome = self
                    .pty
                    .restore_role_from_close(self, store, entry)
                    .unwrap_or(RestoreOutcome::Unavailable);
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
        store
            .lock()
            .expect("store poisoned")
            .finish_restore(&summary)?;
        if !summary.is_empty() {
            self.notifications.window_restored(self, &summary);
        }
        Ok(())
    }
}
