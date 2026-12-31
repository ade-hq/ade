//! Persist the deliberate stop before touching a live role.

pub(super) mod retry;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock, atomic::Ordering},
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
        window_close::{RestoreList, RestoreRole, SavedRestore, StopState},
    },
    wire::{
        JsonObject,
        common::{CoreState, Error, ErrorCode, Principal},
        events::SubscriptionData,
        session::{
            CloseBehavior, RestoreEntry, RestoreOutcome, RestoreSummaryEntry, WindowCloseFailure,
            WindowCloseResult, WindowCloseRole,
        },
    },
};

use super::{Service, duty, now};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

/// The questions that a restore puts to accounts about their limits, by account: the stop after
/// which each is asked, and whether it has been.
type Questions = HashMap<String, (i64, OnceLock<()>)>;

type Shared = Arc<Mutex<Store>>;

/// An agent of the list, with its place there.
type Listed<'a> = (usize, &'a RestoreRole);

/// What became of an agent of the list.
struct Restored {
    place: usize,
    line: RestoreEntry,
    /// It waits for a reset that another agent's stop has named.
    by_another: bool,
    retry: Option<RestoreRole>,
}

/// The agents of a window whose accounts have to be asked first. The core is ready without them.
pub(super) struct AskedRestore {
    /// No other window close begins before these agents are settled.
    _step: OwnedMutexGuard<()>,
    list: RestoreList,
    /// The places in the list of the agents that are still to come back.
    left: Vec<usize>,
    restored: Vec<Restored>,
    questions: Questions,
}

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

    pub(crate) fn restore_summary(&self) -> Option<Vec<RestoreSummaryEntry>> {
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
        restore: bool,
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
                    let mut list = list;
                    let mark = (!restore)
                        .then(|| {
                            crate::store::person_stop::PersonStop::new(
                                &receipt.request.principal,
                                receipt.request.op_id.to_string(),
                                now(),
                            )
                        })
                        .flatten();
                    list.person_stop_operation =
                        mark.as_ref().map(|mark| mark.operation_id.clone());
                    let serialized = serde_json::to_string(&list).map_err(|_| internal())?;
                    let mut changes = vec![Change::PutWindowClose { list: &serialized }];
                    let roles = if mark.is_some() {
                        db.roles(None, false).map_err(|_| internal())?
                    } else {
                        Vec::new()
                    };
                    if let Some(mark) = &mark {
                        for role in &roles {
                            if role.terminal_id.is_some()
                                && db.person_stop(&role.id).map_err(|_| internal())?.is_none()
                            {
                                changes.push(Change::SetPersonStop(&role.id, mark));
                            }
                        }
                    }
                    let cancelled = retry::end_for_close(&db).map_err(|_| internal())?;
                    for (episode, history) in &cancelled {
                        changes.push(Change::PutRecovery(crate::store::RecoveryWrite {
                            policy: None,
                            episode: Some(episode),
                            history: std::slice::from_ref(history),
                            mail: None,
                        }));
                    }
                    let since = db.task_max_event().map_err(|_| internal())?;
                    let replay = receipt.admit(&mut db, &progress, &changes)?;
                    if !restore && replay.is_none() {
                        crate::tasks::publish(self, &db, since);
                    }
                    Ok((replay, list, cancelled))
                });
            let (list, cancelled) = match admitted {
                Ok((None, list, cancelled)) => (list, cancelled),
                Ok((Some(replay), _, _)) => return Ok(replay),
                Err(mut refusal) => {
                    // Nothing has been stopped, and the window says so before it closes.
                    if refusal.code == ErrorCode::Internal && self.pty.agents_run(&db) {
                        refusal.details.insert("agents_running".into(), json!(true));
                    }
                    return Err(refusal);
                }
            };
            *pending = Some(connection);
            drop(pending);
            // The stop that this close records changes what a stopped tab's hand-in says.
            if !restore && let Ok(roles) = db.roles(None, false) {
                for role in roles {
                    self.pty.publish_stopped_hand_in(self, &db, &role.id);
                }
            }
            for (episode, _) in &cancelled {
                self.publish_window_retry(&db, &episode.terminal_id);
            }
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
        list.committed = restore;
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
        let pending = {
            let mut db = store.lock().expect("store poisoned");
            let mut pending = self
                .window_close_pending
                .lock()
                .expect("window close state poisoned");
            if pending.is_some()
                && let Some(list) = db.restore_list().map_err(|_| internal())?
                && let Some(operation) = &list.person_stop_operation
            {
                let released =
                    cancel_without_restore(&mut db, &list, operation).map_err(|_| internal())?;
                *pending = None;
                drop(pending);
                for (_, role) in &released {
                    self.pty.publish_stopped_hand_in(self, &db, role);
                }
                drop(db);
                duty::publish_roles(self, &store, released);
                return Ok(());
            }
            pending.take()
        };
        if pending.is_some() && self.restore_cancelled_close(&store).is_err() {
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
        let mut db = store.lock().expect("store poisoned");
        if !self.window_close_pending() {
            return Ok(true);
        }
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
        if let Some(operation) = list.person_stop_operation.take() {
            if !stopped {
                return Ok(false);
            }
            list.roles.clear();
            duty::commit_quit(self, &mut db, &operation, &serde_json::to_string(&list)?)?;
        } else {
            db.save_restore_list(&list)?;
        }
        Ok(stopped)
    }

    /// The person keeps the window open after all.
    fn restore_cancelled_close(
        self: &Arc<Self>,
        store: &Shared,
    ) -> std::result::Result<(), StoreError> {
        let Some(list) = store.lock().expect("store poisoned").restore_list()? else {
            return Ok(());
        };
        let (questions, asked, at_once) = self.questions_of(store, &list, true)?;
        let mut restored = self
            .restore_agents(store, &at_once, true, &Questions::new())?
            .0;
        let back = self.restore_agents(store, &asked, true, &questions);
        self.drop_words_on_charges();
        restored.extend(back?.0);
        let lines = self.settle_restored(store, restored, true)?;
        self.tell_restored(&lines);
        Ok(())
    }

    /// Brings the agents of a closed window back. Those whose account has to be asked first are left
    /// for `restore_asked`, so that neither the window nor another agent waits for the answers. The
    /// lines are those of a list that is done: the caller tells the person (`window_restored`).
    pub(super) fn restore_window_close(
        self: &Arc<Self>,
        store: &Shared,
    ) -> std::result::Result<(Option<AskedRestore>, Vec<RestoreEntry>), StoreError> {
        let Some(list) = store.lock().expect("store poisoned").restore_list()? else {
            return Ok((None, Vec::new()));
        };
        if !list.committed || list.person_stop_operation.is_some() {
            return Ok((None, self.settle_restored(store, Vec::new(), false)?));
        }
        let step = self.window_close_step.clone().blocking_lock_owned();
        let (questions, asked, at_once) = self.questions_of(store, &list, false)?;
        let restored = self
            .restore_agents(store, &at_once, false, &Questions::new())?
            .0;
        if asked.is_empty() {
            return Ok((None, self.settle_restored(store, restored, false)?));
        }
        let left: Vec<_> = asked.iter().map(|(place, _)| *place).collect();
        save_restored(self, store, &restored, Some((&list, &left)))?;
        let asked = AskedRestore {
            _step: step,
            list,
            left,
            restored,
            questions,
        };
        Ok((Some(asked), Vec::new()))
    }

    /// Whether the summary still lacks agents whose accounts are being asked.
    pub(crate) fn restore_pending(&self) -> bool {
        self.restore_pending.load(Ordering::Acquire)
    }

    pub(super) fn restore_asked(
        self: &Arc<Self>,
        asked: AskedRestore,
    ) -> std::result::Result<(), StoreError> {
        let settled = self.bring_asked_back(asked);
        if !matches!(settled, Ok(false)) {
            // First the summary, then this, then the event: a page that sees none of them is done.
            self.restore_pending.store(false, Ordering::Release);
            self.hub
                .publish(SubscriptionData::CoreUpdated(self.status_data()), None);
        }
        settled.map(|_| ())
    }

    /// The accounts are asked beside one another, each once, and an agent comes back as soon as its
    /// own account has answered. `false`: the core stops, and the next start goes on with the rest.
    fn bring_asked_back(
        self: &Arc<Self>,
        asked: AskedRestore,
    ) -> std::result::Result<bool, StoreError> {
        let AskedRestore {
            _step,
            list,
            left,
            mut restored,
            questions,
        } = asked;
        let Some(store) = self.store_handle() else {
            return Ok(false);
        };
        let agents: Vec<_> = left
            .iter()
            .map(|place| (*place, &list.roles[*place]))
            .collect();
        let back = self.restore_agents(&store, &agents, false, &questions);
        self.drop_words_on_charges();
        let (back, left) = back?;
        restored.extend(back);
        if !left.is_empty() {
            save_restored(self, &store, &restored, Some((&list, &left)))?;
            return Ok(false);
        }
        let lines = self.settle_restored(&store, restored, true)?;
        self.tell_restored(&lines);
        Ok(true)
    }

    /// The questions to put before these agents come back, the agents that wait for one, and those
    /// that do not.
    #[allow(clippy::type_complexity)]
    fn questions_of<'a>(
        &self,
        store: &Shared,
        list: &'a RestoreList,
        cancel: bool,
    ) -> std::result::Result<(Questions, Vec<Listed<'a>>, Vec<Listed<'a>>), StoreError> {
        let store = store.lock().expect("store poisoned");
        let mut questions = Questions::new();
        let mut free = HashSet::new();
        let (mut asked, mut at_once) = (Vec::new(), Vec::new());
        for listed in list.roles.iter().enumerate() {
            let entry = listed.1;
            let Some(id) = entry.account_id.as_ref().filter(|id| !free.contains(*id)) else {
                at_once.push(listed);
                continue;
            };
            // The task queue brings a returned agent back, and one that still runs needs no start.
            if store
                .return_stop(&entry.terminal_id, entry.generation)?
                .is_some()
                || left_running(&store, entry, cancel)?
            {
                at_once.push(listed);
                continue;
            }
            if !questions.contains_key(id) {
                match self.question_before_restore(&store, id) {
                    Ok(Some(since)) => {
                        questions.insert(id.clone(), (since, OnceLock::new()));
                    }
                    answer => {
                        if answer.is_err() {
                            self.trace("window_close.limit_question_failed");
                        }
                        free.insert(id.clone());
                        at_once.push(listed);
                        continue;
                    }
                }
            }
            asked.push(listed);
        }
        Ok((questions, asked, at_once))
    }

    /// Brings these agents back, and names the places of those it left because the core stops. A
    /// request that still waits for a client can hold its project's agents, and an account can take
    /// its time to answer. The agents of other projects and other accounts wait for neither.
    fn restore_agents(
        self: &Arc<Self>,
        store: &Shared,
        agents: &[Listed<'_>],
        cancel: bool,
        questions: &Questions,
    ) -> std::result::Result<(Vec<Restored>, Vec<usize>), StoreError> {
        let mut groups: Vec<Vec<Listed<'_>>> = Vec::new();
        for agent in agents {
            let together = |other: &RestoreRole| {
                other.project_id == agent.1.project_id
                    && (questions.is_empty() || other.account_id == agent.1.account_id)
            };
            match groups.iter_mut().find(|group| together(group[0].1)) {
                Some(group) => group.push(*agent),
                None => groups.push(vec![*agent]),
            }
        }
        let runtime = &tokio::runtime::Handle::current();
        std::thread::scope(|scope| {
            let groups: Vec<_> = groups
                .iter()
                .map(|group| {
                    scope.spawn(move || {
                        let _entered = runtime.enter();
                        let (mut restored, mut left) = (Vec::new(), Vec::new());
                        for (place, entry) in group {
                            let question = (entry.account_id.as_ref())
                                .and_then(|id| Some((id, questions.get(id)?)));
                            if let Some((id, (since, once))) = question {
                                once.get_or_init(|| self.ask_before_restore(id, *since));
                                if self.pty.check_stopping().is_err() {
                                    left.push(*place);
                                    continue;
                                }
                            }
                            if let Some((line, by_another)) =
                                self.restore_from_close(store, entry, cancel)?
                            {
                                // The stop has cut this start off, which says nothing of the agent.
                                if question.is_some()
                                    && line.outcome == RestoreOutcome::Unavailable
                                    && self.pty.check_stopping().is_err()
                                {
                                    left.push(*place);
                                    continue;
                                }
                                let retry = (!cancel
                                    && matches!(
                                        line.outcome,
                                        RestoreOutcome::WaitingLimit { .. }
                                            | RestoreOutcome::LimitUnknown
                                    ))
                                .then(|| (**entry).clone());
                                restored.push(Restored {
                                    place: *place,
                                    line,
                                    by_another,
                                    retry,
                                });
                            }
                        }
                        Ok::<_, StoreError>((restored, left))
                    })
                })
                .collect();
            let (mut restored, mut left) = (Vec::new(), Vec::new());
            for group in groups {
                let (back, stays) = group.join().expect("window restore panicked")?;
                restored.extend(back);
                left.extend(stays);
            }
            Ok((restored, left))
        })
    }

    /// Tells the person what became of the agents of a list that is done.
    pub(super) fn tell_restored(self: &Arc<Self>, lines: &[RestoreEntry]) {
        if !lines.is_empty() {
            self.notifications.window_restored(self, lines);
        }
    }

    /// The list is done: keep the summary, and give its lines for the notice. `shown`: a page may
    /// be open, which has the tabs as they were.
    fn settle_restored(
        self: &Arc<Self>,
        store: &Shared,
        mut restored: Vec<Restored>,
        shown: bool,
    ) -> std::result::Result<Vec<RestoreEntry>, StoreError> {
        restored.sort_by_key(|agent| agent.place);
        save_restored(self, store, &restored, None)?;
        if shown {
            let store = store.lock().expect("store poisoned");
            for Restored { line, retry, .. } in &restored {
                if (retry.is_some() || matches!(line.outcome, RestoreOutcome::WaitingLimit { .. }))
                    && let Some(row) = store.terminal(&line.terminal_id)?
                    && self.pty.publish_updated(self, &store, row).is_err()
                {
                    self.trace("window_close.limit_update_failed");
                }
            }
        }
        Ok(restored.into_iter().map(|agent| agent.line).collect())
    }

    /// The agent's line in the summary, or `None` when the close has changed nothing for it.
    fn restore_from_close(
        self: &Arc<Self>,
        store: &Shared,
        entry: &RestoreRole,
        cancel: bool,
    ) -> std::result::Result<Option<(RestoreEntry, bool)>, StoreError> {
        let (left_running, account_label) = {
            let store = store.lock().expect("store poisoned");
            // The task queue owns the next launch for a returned generation.
            if store
                .return_stop(&entry.terminal_id, entry.generation)?
                .is_some()
            {
                return Ok(None);
            }
            let left_running = left_running(&store, entry, cancel)?;
            if left_running && !entry.escape_sent {
                return Ok(None);
            }
            let account = match &entry.account_id {
                Some(id) => store.account(id)?,
                None => None,
            };
            (left_running, account.map(|row| row.account.label))
        };
        let (outcome, by_another) = if left_running {
            (RestoreOutcome::Interrupted, false)
        } else {
            match self.pty.restore_role_from_close(self, store, entry) {
                Ok(Some(restored)) => restored,
                Ok(None) => return Ok(None),
                Err(_) => (RestoreOutcome::Unavailable, false),
            }
        };
        let line = RestoreEntry {
            role_id: entry.role_id.clone(),
            project_id: entry.project_id.clone(),
            terminal_id: entry.terminal_id.clone(),
            generation: entry.generation,
            title: entry.title.clone(),
            client: entry.client,
            account_label,
            outcome,
        };
        Ok(Some((line, by_another)))
    }
}

/// Retain exact holds for generations this close actually stopped.
fn cancel_without_restore(
    store: &mut Store,
    list: &RestoreList,
    operation: &str,
) -> std::result::Result<Vec<(String, String)>, StoreError> {
    let captured: HashMap<_, _> = list
        .roles
        .iter()
        .map(|entry| (&entry.role_id, entry))
        .collect();
    let mut released = Vec::new();
    for role in store.roles(None, false)? {
        if !store
            .person_stop(&role.id)?
            .is_some_and(|(id, _)| id == operation)
        {
            continue;
        }
        if let Some(entry) = captured.get(&role.id)
            && role.terminal_id.as_ref() == Some(&entry.terminal_id)
            && store
                .terminal(&entry.terminal_id)?
                .is_some_and(|row| row.generation == entry.generation)
            && store
                .generation(&entry.terminal_id, entry.generation)?
                .is_some_and(|generation| {
                    generation.ended_at.is_some()
                        && generation.survivors == crate::wire::terminals::Survivors::None
                })
        {
            continue;
        }
        released.push((role.project_id, role.id));
    }
    let roles: Vec<_> = released.iter().map(|(_, role)| role.clone()).collect();
    store.cancel_close_without_restore(operation, &roles)?;
    Ok(released)
}

/// The agent whose stop did not take effect before the person kept the window open.
fn left_running(
    store: &Store,
    entry: &RestoreRole,
    cancel: bool,
) -> std::result::Result<bool, StoreError> {
    Ok(cancel
        && !matches!(
            entry.stopped,
            Some(StopState::AtRest | StopState::Interrupted)
        )
        && !store
            .generation(&entry.terminal_id, entry.generation)?
            .is_some_and(|generation| {
                generation.ended_at.is_some()
                    && generation.survivors == crate::wire::terminals::Survivors::None
            }))
}

/// `left`: the list and the places in it of the agents that are still to come back.
fn save_restored(
    service: &Service,
    store: &Shared,
    restored: &[Restored],
    left: Option<(&RestoreList, &[usize])>,
) -> std::result::Result<(), StoreError> {
    let mut restored: Vec<_> = restored.iter().collect();
    restored.sort_by_key(|agent| agent.place);
    let summary: Vec<_> = restored
        .iter()
        .map(|agent| SavedRestore {
            entry: agent.line.clone(),
            retry: agent.retry.clone(),
        })
        .collect();
    let by_another: Vec<_> = (restored.iter())
        .filter(|agent| agent.by_another)
        .map(|agent| agent.line.terminal_id.clone())
        .collect();
    let left = left.map(|(list, places)| RestoreList {
        tabs: list.tabs.clone(),
        roles: (places.iter().map(|place| list.roles[*place].clone())).collect(),
        committed: true,
        person_stop_operation: None,
    });
    store.lock().expect("store poisoned").save_restored(
        &summary,
        &by_another,
        left.as_ref(),
        now(),
        service.accounts.limits.min_interval_ms,
    )
}
