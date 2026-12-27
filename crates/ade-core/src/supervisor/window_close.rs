//! Persist the deliberate stop before touching a live role.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use serde_json::json;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard};

use crate::{
    accounts::{
        gate::limits_are_unknown,
        moves::{no_answer, no_plan_pays, signed_out},
    },
    events::ConnectionId,
    ipc::{Receipt, error, internal, object},
    pty::window_close::{Known, Payer, Returned, active_limit, capture},
    store::{
        Change, Completion, OperationProgress, Store, StoreError,
        window_close::{RestoreRole, StopState, sort_restored},
    },
    wire::{
        JsonObject,
        agents::{PayerSeen, RelaunchArgs},
        common::{CoreState, Error, ErrorCode, Principal},
        events::SubscriptionData,
        session::{
            CloseBehavior, RestoreEntry, RestoreOutcome, UnavailableReason, WindowCloseFailure,
            WindowCloseResult, WindowCloseRole,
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

/// For how long the row of an agent only says that adehq checks who pays. After that the person is
/// told that the client is silent, and it is asked on.
const SILENT_AFTER_MS: i64 = 120_000;

/// How long a person's press waits in all: for its turn and for the client's word, whoever asks. The
/// question itself can last longer, and then goes on without the press.
const PRESS_WAITS: Duration = Duration::from_secs(30);
const PRESS_LOOK: Duration = Duration::from_millis(50);

/// Nothing has started. The row of the agent says why by now.
fn press_refused(reason: &str, line: &RestoreEntry) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The agent was not started: the person has to know first who pays",
        false,
        json!({"reason": reason, "client": line.client, "account_label": line.account_label}),
    )
}

/// What the core remembers between two looks at the agents that wait for their client's word.
#[derive(Default)]
pub(super) struct Reopened {
    /// When adehq was opened with agents that wait.
    since: Option<i64>,
    /// The one notice of this opening is out.
    noticed: bool,
    /// The accounts whose client has not named a payer yet.
    silent: HashMap<String, Unnamed>,
    /// The tabs of the agents that adehq itself is starting just now, with the generation that waited.
    /// Their next generation is no start by the person.
    returning: HashSet<(String, u64)>,
    /// The agents that a person's press starts just now, or waits to start. adehq leaves them alone.
    pressed: HashSet<(String, u64)>,
    /// The accounts whose client is being asked who pays, by the look or by a press.
    asking: HashSet<String>,
    /// How many of these questions have ended for an account, and what the last one brought.
    heard: HashMap<String, (u64, Heard)>,
    /// A test holds an outcome here before it is stored.
    #[cfg(test)]
    held: Option<std::sync::Arc<HeldOutcome>>,
    /// The same for a person's press that has been admitted.
    #[cfg(test)]
    held_press: Option<std::sync::Arc<HeldOutcome>>,
}

/// A client that said nothing, or that nobody is signed in.
#[derive(Default)]
struct Unnamed {
    tries: usize,
    asked: i64,
    /// When it is asked again. A sign-in to the account comes before that.
    again: i64,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct HeldOutcome {
    pub reached: std::sync::atomic::AtomicBool,
    pub released: std::sync::atomic::AtomicBool,
    /// The store has taken it, or refused it.
    pub settled: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl HeldOutcome {
    /// Until the case lets it go. A case that has fallen holds nothing any more, or its runtime would wait
    /// for this thread for ever.
    fn stand(self: &std::sync::Arc<Self>) {
        use std::sync::{Arc, atomic::Ordering};
        self.reached.store(true, Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(60);
        while !self.released.load(Ordering::SeqCst) && Arc::strong_count(self) > 1 {
            assert!(Instant::now() < until, "the case has let nobody go");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// What a client said when it was asked who pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    /// The plan or a key. `known_payer` tells a key.
    Payer,
    Nothing,
    SignedOut,
    /// It cannot be asked, and the start itself says why.
    NotAsked,
}

impl Heard {
    fn of(told: &Result<()>) -> Self {
        match told {
            Ok(()) => Self::Payer,
            Err(refusal) if no_answer(refusal) => Self::Nothing,
            Err(refusal) if signed_out(refusal) => Self::SignedOut,
            Err(_) => Self::NotAsked,
        }
    }
}

/// A person's press on an agent that waits, for as long as the press lasts.
pub(crate) struct PressedAgent {
    service: std::sync::Arc<Service>,
    own: (String, u64),
    /// `None`: the press takes the agent to another account, client or session.
    read: Option<Read>,
}

/// What the person had read when they pressed.
struct Read {
    opening: String,
    entry: RestoreRole,
    seen: Option<PayerSeen>,
}

impl PressedAgent {
    /// A client can have named a worse payer while the press waited for its turn. This goes by what is
    /// known by now and asks nobody. `account`: the one that the agent is about to start on. Called
    /// with no store lock held.
    pub(crate) fn look_again(
        &self,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        account: Option<&str>,
    ) -> Result<()> {
        let own = |read: &&Read| read.entry.account_id.as_deref() == account;
        let Some(read) = self.read.as_ref().filter(own) else {
            return Ok(());
        };
        (self.service)
            .payer_as_read(store, &read.opening, &read.entry, read.seen)
            .map(drop)
    }
}

impl Drop for PressedAgent {
    fn drop(&mut self) {
        let mut reopened = self.service.reopened.lock().expect("reopened poisoned");
        reopened.pressed.remove(&self.own);
    }
}

/// What became of one agent, with its line.
enum Line {
    Told(RestoreEntry),
    /// It says why the agent stands, and the agent waits on.
    Stands(RestoreEntry),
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

    pub(crate) fn held_agents(&self) -> Option<Vec<RestoreEntry>> {
        let store = self.store_handle()?;
        store.lock().ok()?.held_agents().ok()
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

    /// Brings back what adehq can judge by itself, before Ready. An agent whose client has to say
    /// first who pays stays on the list for `reopened_tick`, and its line says so: a client can take
    /// half a minute, and the window waits for none.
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
                                let line = self.restore_from_close(store, entry, payer)?;
                                if !matches!(line, Line::None) {
                                    restored.push((*place, *entry, line));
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
                    Line::Told(line) | Line::Stands(line) => summary.push((place, line)),
                    Line::Waits => waiting.push((place, entry)),
                    Line::None => {}
                }
            }
        }
        waiting.sort_by_key(|(place, _)| *place);
        for (place, entry) in &waiting {
            let line = self.restore_line(store, entry, RestoreOutcome::CheckingPayer)?;
            summary.push((*place, line));
        }
        summary.sort_by_key(|(place, _)| *place);
        let summary: Vec<_> = summary.into_iter().map(|(_, line)| line).collect();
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
        if settled {
            if !summary.is_empty() {
                let mut summary = summary;
                sort_restored(&mut summary);
                self.notifications.window_restored(self, &summary);
            }
        } else {
            // One notice tells of all of them, once each has its outcome (`notice_reopened`).
            let mut reopened = self.reopened.lock().expect("reopened poisoned");
            reopened.since.get_or_insert_with(now);
        }
        Ok(())
    }

    /// The agents of a reopened window that wait for their client's word. Each account is asked once
    /// for all its agents, beside the others, and again later while its client says nothing.
    pub(super) fn reopened_tick(self: &std::sync::Arc<Self>) {
        let Some(store) = self.store_handle() else {
            return;
        };
        let list = store.lock().expect("store poisoned").restore_list();
        let Ok(Some(list)) = list else {
            return;
        };
        let Some(opening) = list.opening.as_deref().filter(|_| list.committed) else {
            return;
        };
        // A stop of the core ends the look: no account is asked any more.
        if self.window_close_pending() || self.pty.check_stopping().is_err() {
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
            let rows: HashMap<_, _> = {
                let store = store.lock().expect("store poisoned");
                let row = |id: &str| store.account(id).ok().flatten();
                (accounts.iter())
                    .filter_map(|(id, _)| Some((*id, row(id)?)))
                    .collect()
            };
            let reopened = self.reopened.lock().expect("reopened poisoned");
            accounts.retain(|(id, _)| {
                (reopened.silent.get(*id)).is_none_or(|unnamed| {
                    let signed_in = |row| self.accounts.proofs.before_login(row, unnamed.asked);
                    unnamed.again <= now() || rows.get(id).is_some_and(signed_in)
                })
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
                    if self.bring_back(store, opening, account, &roles).is_err() {
                        self.trace("window_close.return_failed");
                    }
                });
            }
        });
    }

    /// Keeps the rows of the agents that wait true: one that the person has started or removed waits no
    /// more, and a client that has said nothing for too long is named. A pass of its own, since the
    /// look that asks the clients can stand at one of them for half a minute.
    pub(super) fn reopened_rows_tick(self: &std::sync::Arc<Self>) {
        let since = self.reopened.lock().expect("reopened poisoned").since;
        let Some((since, store)) = since.zip(self.store_handle()) else {
            return;
        };
        if self.window_close_pending() {
            return;
        }
        if self.follow_reopened(&store, since).is_err() {
            self.trace("window_close.rows_stay");
        }
    }

    fn follow_reopened(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        since: i64,
    ) -> std::result::Result<(), StoreError> {
        let list = store.lock().expect("store poisoned").restore_list()?;
        let opening = list.as_ref().and_then(|list| list.opening.as_deref());
        for entry in list.iter().flat_map(|list| &list.roles) {
            // The list of a close is not this look's.
            let Some(opening) = opening else { break };
            let row = (store.lock().expect("store poisoned")).terminal(&entry.terminal_id)?;
            // In this order: adehq marks its own start before the generation changes, and takes the
            // mark away once the agent is off the list.
            if row.is_none_or(|row| row.generation != entry.generation) && !self.is_returning(entry)
            {
                let line = self.restore_from_close(store, entry, Payer::Unasked)?;
                self.settle_return(store, opening, entry, line)?;
            }
        }
        if now() - since >= SILENT_AFTER_MS
            && store
                .lock()
                .expect("store poisoned")
                .tell_silent_payers(|line| line.outcome == RestoreOutcome::CheckingPayer)?
        {
            self.publish_reopened();
            self.notice_reopened(store);
        }
        if store
            .lock()
            .expect("store poisoned")
            .restore_list()?
            .is_none()
        {
            self.notice_reopened(store);
            self.reopened.lock().expect("reopened poisoned").since = None;
        }
        Ok(())
    }

    /// The one notice of an opening with agents that waited.
    fn notice_reopened(self: &std::sync::Arc<Self>, store: &std::sync::Mutex<Store>) {
        {
            let mut reopened = self.reopened.lock().expect("reopened poisoned");
            if std::mem::replace(&mut reopened.noticed, true) {
                return;
            }
        }
        // A summary that the person has dismissed is known to them.
        let summary = store.lock().expect("store poisoned").restore_summary();
        if let Ok(Some(summary)) = summary {
            self.notifications.window_restored(self, &summary);
        }
    }

    /// An agent has started. The line that says why it stood is over, and an open window hears of it.
    /// Where adehq itself has started it, the line stays until the outcome is stored.
    pub(crate) fn tell_started(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Mutex<Store>,
        terminal: &str,
        generation: u64,
    ) {
        if self.end_line(store, terminal, generation).is_err() {
            self.trace("window_close.rows_stay");
        }
    }

    fn end_line(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Mutex<Store>,
        terminal: &str,
        generation: u64,
    ) -> std::result::Result<(), StoreError> {
        let (list, left_to_the_person) = {
            let store = store.lock().expect("store poisoned");
            (
                store.restore_list()?,
                store.ends_a_line(terminal, generation)?,
            )
        };
        let own = |role: &RestoreRole| {
            role.waits && role.terminal_id == terminal && role.generation + 1 == generation
        };
        let waited = list.filter(|list| list.committed).and_then(|list| {
            let entry = list.roles.into_iter().find(own)?;
            Some((list.opening?, entry))
        });
        match waited {
            Some((_, entry)) if self.is_returning(&entry) => {}
            Some((opening, entry)) => self.settle_return(store, &opening, &entry, Line::None)?,
            None if left_to_the_person => self.publish_reopened(),
            None => {}
        }
        Ok(())
    }

    /// An open window reads the summary again.
    fn publish_reopened(&self) {
        self.hub
            .publish(SubscriptionData::CoreUpdated(self.status_data()), None);
    }

    /// Moves the opening back, as if the agents had waited for so long already.
    #[cfg(test)]
    pub(crate) fn age_reopened(&self, by: i64) {
        let mut reopened = self.reopened.lock().expect("reopened poisoned");
        reopened.since = reopened.since.map(|since| since - by);
        for unnamed in reopened.silent.values_mut() {
            unnamed.again -= by;
        }
    }

    /// The look at the rows comes no more, as if the next one were still ahead.
    #[cfg(test)]
    pub(crate) fn hold_rows(&self) {
        self.reopened.lock().expect("reopened poisoned").since = None;
    }

    /// The next outcome that adehq has for an agent that waited is held before it is stored.
    #[cfg(test)]
    pub(crate) fn hold_outcome(&self) -> std::sync::Arc<HeldOutcome> {
        let held = std::sync::Arc::<HeldOutcome>::default();
        self.reopened.lock().expect("reopened poisoned").held = Some(held.clone());
        held
    }

    #[cfg(test)]
    fn wait_while_held(&self, entry: &RestoreRole) -> Option<std::sync::Arc<HeldOutcome>> {
        if !self.is_returning(entry) {
            return None;
        }
        let held = (self.reopened.lock().expect("reopened poisoned").held).take()?;
        held.stand();
        Some(held)
    }

    /// The next press of a person that is admitted is held before it takes its project's turn.
    #[cfg(test)]
    pub(crate) fn hold_press(&self) -> std::sync::Arc<HeldOutcome> {
        let held = std::sync::Arc::<HeldOutcome>::default();
        (self.reopened.lock().expect("reopened poisoned")).held_press = Some(held.clone());
        held
    }

    #[cfg(test)]
    pub(crate) fn wait_while_press_held(&self) {
        let held = (self.reopened.lock().expect("reopened poisoned").held_press).take();
        if let Some(held) = held {
            held.stand();
        }
    }

    /// How many questions about who pays have ended for this account since the opening.
    #[cfg(test)]
    pub(crate) fn payer_answers(&self, account: &str) -> u64 {
        let reopened = self.reopened.lock().expect("reopened poisoned");
        reopened.heard.get(account).map_or(0, |(ended, _)| *ended)
    }

    /// The agent goes on by this word on who pays, or it stays down. A key that the client has named is
    /// found before the start, as one in the settings is.
    fn judged(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        entry: &RestoreRole,
        told: &Result<()>,
    ) -> std::result::Result<Line, StoreError> {
        if told.is_ok() {
            return self.restore_from_close(store, entry, Payer::Plan);
        }
        // The person can have started the agent while its client was asked.
        let row = (store.lock().expect("store poisoned")).terminal(&entry.terminal_id)?;
        if row.is_none_or(|row| row.generation != entry.generation) {
            return self.restore_from_close(store, entry, Payer::Unasked);
        }
        let signed_out = told.as_ref().is_err_and(signed_out);
        let reason = signed_out.then_some(UnavailableReason::SignedOut);
        let line = self.restore_line(store, entry, RestoreOutcome::Unavailable { reason })?;
        Ok(if signed_out {
            Line::Stands(line)
        } else {
            Line::Told(line)
        })
    }

    fn is_returning(&self, entry: &RestoreRole) -> bool {
        let reopened = self.reopened.lock().expect("reopened poisoned");
        reopened
            .returning
            .contains(&(entry.terminal_id.clone(), entry.generation))
    }

    /// `step` can start the agent. The pass over the rows leaves the agent alone until its outcome is
    /// stored.
    fn returns(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        opening: &str,
        entry: &RestoreRole,
        step: impl FnOnce() -> std::result::Result<Line, StoreError>,
    ) -> std::result::Result<bool, StoreError> {
        let own = (entry.terminal_id.clone(), entry.generation);
        let marks = || self.reopened.lock().expect("reopened poisoned");
        // A handover or a move takes the agent on, and one that fails leaves it to the next look.
        if (store.lock().expect("store poisoned")).is_taken_on(&entry.role_id)? {
            return Ok(false);
        }
        {
            let mut marks = marks();
            if marks.pressed.contains(&own) {
                return Ok(false);
            }
            marks.returning.insert(own.clone());
        }
        let settled = step().and_then(|line| {
            let waits = matches!(line, Line::Waits);
            self.settle_return(store, opening, entry, line)?;
            Ok(waits)
        });
        marks().returning.remove(&own);
        settled
    }

    /// Asks the client of the account who pays, for all its agents that wait. `None`: it is being asked.
    fn ask_once(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        account: &str,
        entry: &RestoreRole,
    ) -> Option<Result<()>> {
        let marks = || self.reopened.lock().expect("reopened poisoned");
        if !marks().asking.insert(account.into()) {
            return None;
        }
        Some(self.ask_in_turn(store, account, entry))
    }

    /// The question itself. The caller has put the account under `asking`.
    fn ask_in_turn(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        account: &str,
        entry: &RestoreRole,
    ) -> Result<()> {
        let marks = || self.reopened.lock().expect("reopened poisoned");
        let asked = now();
        let told = self.pty.ask_who_pays(self, store, entry);
        let heard = Heard::of(&told);
        {
            let mut reopened = marks();
            reopened.asking.remove(account);
            let ended = reopened.heard.get(account).map_or(0, |(ended, _)| *ended);
            reopened.heard.insert(account.into(), (ended + 1, heard));
            if matches!(heard, Heard::Nothing | Heard::SignedOut) {
                let unnamed = reopened.silent.entry(account.into()).or_default();
                let pause = ASK_AGAIN_MS[unnamed.tries.min(ASK_AGAIN_MS.len() - 1)];
                (unnamed.asked, unnamed.again) = (asked, now() + pause);
                unnamed.tries += 1;
            } else {
                reopened.silent.remove(account);
            }
        }
        if heard == Heard::Nothing {
            self.trace("window_close.payer_unanswered");
        }
        told
    }

    /// What the client says until then, by a question that is under way or by one of the press itself.
    fn hear_payer(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        account: &str,
        entry: &RestoreRole,
        until: Instant,
    ) -> Result<Heard> {
        let marks = || self.reopened.lock().expect("reopened poisoned");
        let ended = || marks().heard.get(account).copied();
        let (before, asks) = {
            let mut reopened = marks();
            let before = reopened.heard.get(account).map_or(0, |(ended, _)| *ended);
            (before, reopened.asking.insert(account.into()))
        };
        if asks {
            let (service, store) = (self.clone(), store.clone());
            let (account, entry) = (account.to_owned(), entry.clone());
            tokio::runtime::Handle::current().spawn_blocking(move || {
                let _ = service.ask_in_turn(&store, &account, &entry);
            });
        }
        loop {
            if let Some((_, heard)) = ended().filter(|(ended, _)| *ended > before) {
                return Ok(heard);
            }
            self.pty.check_stopping()?;
            if self.window_close_pending() {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            if Instant::now() >= until {
                return Ok(Heard::Nothing);
            }
            std::thread::sleep(PRESS_LOOK);
        }
    }

    /// A person's press is consent only to the words that stood before it (core-ipc.md 4.10). For an
    /// agent that adehq holds back after an opening this waits for its client, and refuses the press
    /// where the answer is worse than what the person has read, by the order of `PayerSeen`. The agent
    /// is the press's own until the mark is dropped, also where the press takes it to another account,
    /// client or session, whose own words say who pays. The start itself looks once more
    /// (`PressedAgent::look_again`). Called with no lock held.
    pub(crate) fn admit_press(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        args: &RelaunchArgs,
    ) -> Result<Option<PressedAgent>> {
        let until = Instant::now() + PRESS_WAITS;
        let has_read = |due| args.payer_seen >= Some(due);
        let account = (args.account_id.as_deref()).or(args.expect_account_id.as_deref());
        let (mut mark, opening, entry) = loop {
            let held = {
                let store = store.lock().expect("store poisoned");
                let line = store.held_agents().map_err(|_| internal())?;
                let list = store.restore_list().map_err(|_| internal())?;
                let own = |terminal: &str, role: &str, generation| {
                    let row = store.terminal(terminal).ok().flatten();
                    role == args.role_id
                        && generation == args.expect_generation
                        && row.is_some_and(|row| row.generation == generation)
                };
                let line = line
                    .into_iter()
                    .find(|line| own(&line.terminal_id, &line.role_id, line.generation));
                let waits = list.filter(|list| list.committed).and_then(|list| {
                    let mut roles = list.roles.into_iter().filter(|role| role.waits);
                    let entry = roles
                        .find(|role| own(&role.terminal_id, &role.role_id, role.generation))?;
                    Some((list.opening?, entry))
                });
                let label = account.and_then(|id| store.account(id).ok().flatten());
                (line, waits, label.map(|row| row.account.label))
            };
            let (line, waits, label) = held;
            let Some((opening, entry)) = waits else {
                // It waits no more, and who pays can be why.
                let own = line.filter(|line| {
                    (label.is_none() || label == line.account_label)
                        && args.client.is_none_or(|client| client == line.client)
                        && args.handover.is_none()
                });
                let Some(line) = own else {
                    return Ok(None);
                };
                let (due, reason) = match line.outcome {
                    RestoreOutcome::Unavailable {
                        reason: Some(UnavailableReason::Key),
                    } => (PayerSeen::Key, "key_pays"),
                    RestoreOutcome::PayerHidden { .. } => (PayerSeen::Unknown, "payer_unknown"),
                    _ => return Ok(None),
                };
                if has_read(due) {
                    return Ok(None);
                }
                return Err(press_refused(reason, &line));
            };
            let elsewhere = account.is_some_and(|id| entry.account_id.as_deref() != Some(id))
                || args.client.is_some_and(|client| client != entry.client)
                || args.handover.is_some();
            let own = (entry.terminal_id.clone(), entry.generation);
            {
                let mut reopened = self.reopened.lock().expect("reopened poisoned");
                if !reopened.returning.contains(&own) && reopened.pressed.insert(own.clone()) {
                    drop(reopened);
                    let mark = PressedAgent {
                        service: self.clone(),
                        own,
                        read: None,
                    };
                    if elsewhere {
                        return Ok(Some(mark));
                    }
                    let silent = line.is_some_and(|l| l.outcome == RestoreOutcome::PayerSilent);
                    break (mark, opening, (entry, silent));
                }
            }
            // adehq is starting it just now, or another press is.
            self.pty.check_stopping()?;
            if Instant::now() >= until {
                if elsewhere {
                    return Ok(None);
                }
                let line = self.restore_line(store, &entry, RestoreOutcome::CheckingPayer);
                return Err(press_refused(
                    "payer_unanswered",
                    &line.map_err(|_| internal())?,
                ));
            }
            std::thread::sleep(PRESS_LOOK);
        };
        let (entry, silent) = entry;
        mark.read = Some(Read {
            opening: opening.clone(),
            entry: entry.clone(),
            seen: args.payer_seen,
        });
        let account = entry.account_id.as_deref().unwrap_or_default();
        let settle = |line| {
            self.settle_return(store, &opening, &entry, line)
                .map_err(|_| internal())
        };
        let line = |outcome| {
            self.restore_line(store, &entry, outcome)
                .map_err(|_| internal())
        };
        let mut asked = false;
        loop {
            match self.payer_as_read(store, &opening, &entry, args.payer_seen)? {
                Known::Unasked if !asked && !(silent && has_read(PayerSeen::Silent)) => {}
                _ => return Ok(Some(mark)),
            }
            match self.hear_payer(store, account, &entry, until)? {
                Heard::Payer => asked = true,
                Heard::NotAsked => return Ok(Some(mark)),
                Heard::SignedOut => {
                    let reason = Some(UnavailableReason::SignedOut);
                    let line = line(RestoreOutcome::Unavailable { reason })?;
                    let refused = press_refused("signed_out", &line);
                    settle(Line::Stands(line))?;
                    return Err(refused);
                }
                Heard::Nothing if has_read(PayerSeen::Silent) => return Ok(Some(mark)),
                Heard::Nothing => {
                    self.tell_silent_account(store, account, true)
                        .map_err(|_| internal())?;
                    let line = line(RestoreOutcome::PayerSilent)?;
                    return Err(press_refused("payer_unanswered", &line));
                }
            }
        }
    }

    /// What is known of who pays, without a question. Where that is worse than what the person has
    /// read, the row says it by now, and the press is refused.
    fn payer_as_read(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        opening: &str,
        entry: &RestoreRole,
        seen: Option<PayerSeen>,
    ) -> Result<Known> {
        let (reason, outcome) = match self.pty.known_payer(self, store, entry)? {
            Known::Hidden(paid_elsewhere) if seen < Some(PayerSeen::Unknown) => (
                "payer_unknown",
                RestoreOutcome::PayerHidden { paid_elsewhere },
            ),
            Known::Key if seen < Some(PayerSeen::Key) => {
                let reason = Some(UnavailableReason::Key);
                ("key_pays", RestoreOutcome::Unavailable { reason })
            }
            known => return Ok(known),
        };
        let line = (self.restore_line(store, entry, outcome)).map_err(|_| internal())?;
        let refused = press_refused(reason, &line);
        self.settle_return(store, opening, entry, Line::Told(line))
            .map_err(|_| internal())?;
        Err(refused)
    }

    /// The client is silent for all the agents of the account. A row that says that nobody is signed in
    /// is out of date then. `checking`: so is one that says that adehq checks, which has two minutes of
    /// its own where nobody has pressed.
    fn tell_silent_account(
        &self,
        store: &std::sync::Mutex<Store>,
        account: &str,
        checking: bool,
    ) -> std::result::Result<(), StoreError> {
        let told = {
            let store = store.lock().expect("store poisoned");
            let list = store.restore_list()?;
            let of_this = |role: &&RestoreRole| role.account_id.as_deref() == Some(account);
            let tabs: Vec<&str> = (list.iter().flat_map(|list| &list.roles))
                .filter(of_this)
                .map(|role| role.terminal_id.as_str())
                .collect();
            let signed_out = RestoreOutcome::Unavailable {
                reason: Some(UnavailableReason::SignedOut),
            };
            store.tell_silent_payers(|line| {
                tabs.contains(&line.terminal_id.as_str())
                    && (line.outcome == signed_out
                        || checking && line.outcome == RestoreOutcome::CheckingPayer)
            })?
        };
        if told {
            self.publish_reopened();
        }
        Ok(())
    }

    fn bring_back(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Arc<std::sync::Mutex<Store>>,
        opening: &str,
        account: &str,
        roles: &[&RestoreRole],
    ) -> std::result::Result<(), StoreError> {
        // The person can have started, removed or moved some of them, and then nobody is asked.
        let mut waiting = Vec::new();
        for entry in roles {
            let step = || self.restore_from_close(store, entry, Payer::Unasked);
            if self.returns(store, opening, entry, step)? {
                waiting.push(*entry);
            }
        }
        let Some(first) = waiting.first() else {
            return Ok(());
        };
        // A press asks this client already, and the next look goes by what it says.
        let Some(told) = self.ask_once(store, account, first) else {
            return Ok(());
        };
        if Heard::of(&told) == Heard::Nothing {
            return self.tell_silent_account(store, account, false);
        }
        for entry in waiting {
            self.returns(store, opening, entry, || self.judged(store, entry, &told))?;
        }
        Ok(())
    }

    fn settle_return(
        self: &std::sync::Arc<Self>,
        store: &std::sync::Mutex<Store>,
        opening: &str,
        entry: &RestoreRole,
        line: Line,
    ) -> std::result::Result<(), StoreError> {
        // A close that began meanwhile has its own list with this agent on it, and its start was
        // refused for that close alone.
        if self.window_close_pending() {
            return Ok(());
        }
        let (line, stands) = match line {
            Line::Told(line) => (Some(line), false),
            Line::Stands(line) => (Some(line), true),
            Line::None => (None, false),
            Line::Waits => return Ok(()),
        };
        #[cfg(test)]
        let held = self.wait_while_held(entry);
        let settled = {
            let store = store.lock().expect("store poisoned");
            match &line {
                Some(line) if stands => store.tell_waiting(opening, entry, line)?,
                line => store.settle_restore(opening, entry, line.as_ref())?,
            }
        };
        #[cfg(test)]
        if let Some(held) = held {
            (held.settled).store(true, std::sync::atomic::Ordering::SeqCst);
        }
        if settled {
            self.publish_reopened();
        }
        if settled && stands {
            // The person has to sign in, so the notice does not wait for this agent.
            let summary = store.lock().expect("store poisoned").restore_summary()?;
            let checked = |line: &RestoreEntry| line.outcome == RestoreOutcome::CheckingPayer;
            if !summary.iter().flatten().any(checked) {
                self.notice_reopened(store);
            }
        }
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
                // The key became known after the look at this agent.
                Err(refusal) if no_plan_pays(&refusal) => RestoreOutcome::Unavailable {
                    reason: Some(UnavailableReason::Key),
                },
                Err(refusal) => RestoreOutcome::Unavailable {
                    reason: limits_are_unknown(&refusal)
                        .then_some(UnavailableReason::LimitsUnknown),
                },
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
