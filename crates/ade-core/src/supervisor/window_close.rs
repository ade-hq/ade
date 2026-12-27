//! Persist the deliberate stop before touching a live role.

use std::{collections::HashMap, time::Duration};

use serde_json::json;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard};

use crate::{
    accounts::moves::no_answer,
    events::ConnectionId,
    ipc::{Receipt, error, internal, object},
    pty::window_close::{Payer, Returned, active_limit, capture},
    store::{
        Change, Completion, OperationProgress, Store, StoreError,
        window_close::{RestoreRole, StopState},
    },
    wire::{
        JsonObject,
        common::{CoreState, Error, ErrorCode, Principal},
        events::SubscriptionData,
        session::{
            CloseBehavior, RestoreEntry, RestoreOutcome, WindowCloseFailure, WindowCloseResult,
            WindowCloseRole,
        },
    },
};

use super::{Service, now};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

/// How long a window close lets the requests under way end by themselves.
const REQUESTS_END: Duration = Duration::from_secs(2);
const REQUESTS_LOOK: Duration = Duration::from_millis(20);

/// After how long a client that said nothing is asked again who pays: the network comes a few seconds
/// after the computer, or it stays away. The last pause repeats.
const ASK_AGAIN_MS: [i64; 4] = [5_000, 15_000, 60_000, 300_000];

/// How long the opening waits for the first answers. A client that answers has its agents back when
/// the window opens, as if nobody had been asked, and one that is silent holds the window no longer.
const FIRST_ANSWERS: Duration = Duration::from_secs(5);

/// What the core remembers between two looks at the agents that wait for their client's word.
#[derive(Default)]
pub(super) struct Reopened {
    /// The first look is over.
    looked: bool,
    /// Lines of the summary that no notice has told yet.
    untold: Vec<RestoreEntry>,
    /// How often the client of an account has said nothing, and when it is asked again.
    silent: HashMap<String, (usize, i64)>,
}

/// What became of one agent, with its line.
enum Line {
    Told(RestoreEntry),
    None,
    Waits,
}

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
        for entry in list.roles.iter().filter(|entry| !entry.waits) {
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

    /// Brings back what adehq can judge by itself, before Ready. An agent whose client has to say
    /// first who pays stays on the list for `reopened_tick`.
    pub(super) fn restore_window_close(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        cancel: bool,
    ) -> std::result::Result<(), StoreError> {
        let Some(list) = store.lock().expect("store poisoned").restore_list()? else {
            return Ok(());
        };
        let mut summary = Vec::new();
        let mut waiting = Vec::new();
        let goes_on = cancel || list.committed;
        if goes_on || list.roles.iter().any(|entry| entry.waits) {
            let mut projects: Vec<Vec<(usize, &RestoreRole)>> = Vec::new();
            for role in list.roles.iter().enumerate() {
                // A close that was cancelled, or that a crash cut off, found it waiting, and it goes
                // on waiting.
                if role.1.waits && (cancel || !list.committed) {
                    waiting.push(role);
                    continue;
                }
                if !goes_on {
                    continue;
                }
                match projects
                    .iter_mut()
                    .find(|roles| roles[0].1.project_id == role.1.project_id)
                {
                    Some(roles) => roles.push(role),
                    None => projects.push(vec![role]),
                }
            }
            let payer = if cancel { Payer::Same } else { Payer::Unasked };
            // A request that still waits for a client can hold its project's agents. The agents of
            // the other projects do not wait for it.
            let runtime = &tokio::runtime::Handle::current();
            let mut restored = std::thread::scope(|scope| {
                let projects: Vec<_> = projects
                    .iter()
                    .map(|roles| {
                        scope.spawn(move || {
                            let _entered = runtime.enter();
                            let mut restored = Vec::new();
                            for (place, entry) in roles {
                                match self.restore_from_close(store, entry, payer)? {
                                    Line::None => {}
                                    line => restored.push((*place, *entry, line)),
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
            restored.sort_by_key(|(place, ..)| *place);
            for (place, entry, line) in restored {
                match line {
                    Line::Told(line) => summary.push(line),
                    Line::Waits => waiting.push((place, entry)),
                    Line::None => {}
                }
            }
        }
        waiting.sort_by_key(|(place, _)| *place);
        let waiting: Vec<_> = waiting
            .into_iter()
            .map(|(_, entry)| RestoreRole {
                waits: true,
                ..entry.clone()
            })
            .collect();
        let settled = waiting.is_empty();
        {
            let store = store.lock().expect("store poisoned");
            store.finish_restore(&summary, waiting)?;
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
        if cancel || settled {
            if !summary.is_empty() {
                self.notifications.window_restored(self, &summary);
            }
        } else {
            // One notice tells of these and of what the first answers bring.
            self.reopened.lock().expect("reopened poisoned").untold = summary;
        }
        Ok(())
    }

    /// Has the first look at the agents that wait run beside the opening, and waits for its end or
    /// for `FIRST_ANSWERS`. The core's loop owns that look, so a stop waits for it as for any other.
    pub(super) fn first_answers(&self, store: &std::sync::Mutex<Store>) {
        let list = store.lock().expect("store poisoned").restore_list();
        if !list.is_ok_and(|list| list.is_some_and(|list| list.committed)) {
            return;
        }
        self.reopening.notify_one();
        let reopened = self.reopened.lock().expect("reopened poisoned");
        let (_reopened, waited) = self
            .reopened_looked
            .wait_timeout_while(reopened, FIRST_ANSWERS, |reopened| !reopened.looked)
            .expect("reopened poisoned");
        if waited.timed_out() {
            self.trace("window_close.opens_without_answers");
        }
    }

    pub(super) fn reopened_tick(self: &std::sync::Arc<Self>) {
        self.look_at_reopened();
        self.reopened.lock().expect("reopened poisoned").looked = true;
        self.reopened_looked.notify_all();
    }

    /// The agents of a reopened window that wait for their client's word. Each account is asked once
    /// for all its agents, beside the others, and again later while its client says nothing.
    fn look_at_reopened(self: &std::sync::Arc<Self>) {
        let Some(store) = self.store_handle() else {
            return;
        };
        let list = store.lock().expect("store poisoned").restore_list();
        let Ok(Some(list)) = list else {
            return;
        };
        if !list.committed || self.window_close_pending() {
            return;
        }
        let mut accounts: Vec<(&str, Vec<&RestoreRole>)> = Vec::new();
        for entry in list.roles.iter().filter(|entry| entry.waits) {
            let account = entry.account_id.as_deref().unwrap_or_default();
            match accounts.iter_mut().find(|(id, _)| *id == account) {
                Some((_, roles)) => roles.push(entry),
                None => accounts.push((account, vec![entry])),
            }
        }
        {
            let reopened = self.reopened.lock().expect("reopened poisoned");
            accounts.retain(|(id, _)| {
                (reopened.silent.get(*id)).is_none_or(|(_, again)| *again <= now())
            });
        }
        if accounts.is_empty() {
            return;
        }
        let runtime = &tokio::runtime::Handle::current();
        let store = &store;
        std::thread::scope(|scope| {
            for (account, roles) in accounts {
                scope.spawn(move || {
                    let _entered = runtime.enter();
                    if self.bring_back(store, account, &roles).is_err() {
                        self.trace("window_close.return_failed");
                    }
                });
            }
        });
        let untold = std::mem::take(&mut self.reopened.lock().expect("reopened poisoned").untold);
        if !untold.is_empty() {
            self.notifications.window_restored(self, &untold);
        }
    }

    fn bring_back(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        account: &str,
        roles: &[&RestoreRole],
    ) -> std::result::Result<(), StoreError> {
        // The person can have started, removed or moved some of them, and then nobody is asked.
        let mut waiting = Vec::new();
        for entry in roles {
            match self.restore_from_close(store, entry, Payer::Unasked)? {
                Line::Waits => waiting.push(*entry),
                line => self.settle_return(store, entry, line)?,
            }
        }
        let Some(first) = waiting.first() else {
            return Ok(());
        };
        let told = self.pty.ask_who_pays(self, store, first);
        {
            let mut reopened = self.reopened.lock().expect("reopened poisoned");
            if told.as_ref().is_err_and(no_answer) {
                let (tries, again) = reopened.silent.entry(account.into()).or_default();
                *again = now() + ASK_AGAIN_MS[(*tries).min(ASK_AGAIN_MS.len() - 1)];
                *tries += 1;
                self.trace("window_close.payer_unanswered");
                return Ok(());
            }
            reopened.silent.remove(account);
        }
        for entry in waiting {
            let line = match &told {
                Ok(()) => self.restore_from_close(store, entry, Payer::Plan)?,
                Err(_) => {
                    Line::Told(self.restore_line(store, entry, RestoreOutcome::Unavailable)?)
                }
            };
            self.settle_return(store, entry, line)?;
        }
        Ok(())
    }

    fn settle_return(
        &self,
        store: &std::sync::Mutex<Store>,
        entry: &RestoreRole,
        line: Line,
    ) -> std::result::Result<(), StoreError> {
        // A close that began meanwhile has its own list with this agent on it, and its start was
        // refused for that close alone.
        if self.window_close_pending() {
            return Ok(());
        }
        let line = match line {
            Line::Told(line) => Some(line),
            Line::None => None,
            Line::Waits => return Ok(()),
        };
        store
            .lock()
            .expect("store poisoned")
            .settle_restore(entry, line.as_ref())?;
        if let Some(line) = line {
            let mut reopened = self.reopened.lock().expect("reopened poisoned");
            reopened.untold.push(line);
        }
        // An open window reads the summary again.
        self.hub
            .publish(SubscriptionData::CoreUpdated(self.status_data()), None);
        Ok(())
    }

    /// The agent's line in the summary, if the close has changed anything for it.
    fn restore_from_close(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        entry: &RestoreRole,
        payer: Payer,
    ) -> std::result::Result<Line, StoreError> {
        let cancel = payer == Payer::Same;
        // The task queue owns the next launch for a returned generation.
        if store
            .lock()
            .expect("store poisoned")
            .return_stop(&entry.terminal_id, entry.generation)?
            .is_some()
        {
            return Ok(Line::None);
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
            return Ok(Line::None);
        }
        let outcome = if left_running {
            RestoreOutcome::Interrupted
        } else {
            match self.pty.restore_role_from_close(self, store, entry, payer) {
                Ok(Returned::Told(outcome)) => outcome,
                Ok(Returned::Untouched) => return Ok(Line::None),
                Ok(Returned::Waits) => return Ok(Line::Waits),
                Err(_) => RestoreOutcome::Unavailable,
            }
        };
        self.restore_line(store, entry, outcome).map(Line::Told)
    }

    fn restore_line(
        &self,
        store: &std::sync::Mutex<Store>,
        entry: &RestoreRole,
        outcome: RestoreOutcome,
    ) -> std::result::Result<RestoreEntry, StoreError> {
        let account_label = if let Some(id) = &entry.account_id {
            store
                .lock()
                .expect("store poisoned")
                .account(id)?
                .map(|row| row.account.label)
        } else {
            None
        };
        Ok(RestoreEntry {
            role_id: entry.role_id.clone(),
            project_id: entry.project_id.clone(),
            terminal_id: entry.terminal_id.clone(),
            generation: entry.generation,
            title: entry.title.clone(),
            client: entry.client,
            account_label,
            outcome,
        })
    }
}
