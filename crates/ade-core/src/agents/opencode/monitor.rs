//! Reconcile the volatile event feed with the owned server's session history.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::{
    agents::{
        claude::{Generation, UsageRecord},
        turn_end::{Named, TurnOutcome},
    },
    store::{Store, StoreError},
    supervisor::{now, timestamp},
    wire::agents::{AdapterBoundBy, AdapterNote, AdapterState, AdapterTokens, AdapterVerification},
};

use super::{
    choice::Model,
    question::{self, Answered, NotSent, Question, Reply},
    server::{Attached, Endpoint, SHOWN},
    valid_id,
};

const MAX_EVENT_BYTES: usize = 256 * 1024;
const MAX_MESSAGE_PAGES: usize = 40;
const MAX_RECORDS: usize = 2_000;
/// A plugin can name its form itself, and the id of a wait has a bound on the wire.
const MAX_REQUEST_ID: usize = 150;
const RECONCILE_EVERY: Duration = Duration::from_secs(4);
const CONNECT_BOUND: Duration = Duration::from_secs(8);
const DRAIN_BOUND: Duration = Duration::from_secs(3);
/// How long a client with `--auto` may take to answer a request before it counts as left open.
const AUTO_REPLY: Duration = Duration::from_secs(3);
/// A person's server that has taken no connection for this long, in ms, is said to be silent
/// while the client goes on trying; after the second time its agent is stopped (local-role.md 5).
const SAYS_WAITING: i64 = 60_000;
const STOPS_WAITING: i64 = 600_000;
const WAITING: &str = "local_server_retry";
/// The system's codes for a connection that was never made, as the client's error text has them.
const NO_CONNECTION: [&str; 9] = [
    "ECONNREFUSED",
    "ENOTFOUND",
    "EAI_AGAIN",
    "ENETUNREACH",
    "EHOSTUNREACH",
    "ENETDOWN",
    "ETIMEDOUT",
    "ConnectionRefused",
    "FailedToOpenSocket",
];

#[derive(Clone, Copy)]
enum Turn {
    Started,
    Succeeded,
    Failed,
    Interrupted,
    /// Interrupted by the person's "no" to a request of the agent.
    Refused,
}

/// What the client keeps open until the person answers it there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unanswered {
    pub id: Option<String>,
    /// A form, and not a request for permission.
    pub question: bool,
}

impl Unanswered {
    fn read(request: &Value, question: bool) -> Self {
        let id = request["id"].as_str();
        Self {
            id: id
                .filter(|id| id.len() <= MAX_REQUEST_ID)
                .map(str::to_owned),
            question,
        }
    }
}

#[derive(Default)]
struct Snapshot {
    state: Option<AdapterState>,
    /// What the state waits for, as the last look found it.
    unanswered: Option<Unanswered>,
    /// What that asks, for an answer from the page.
    question: Option<Question>,
    /// The question has changed since the tab was last published.
    asks_anew: bool,
    /// Requests with an answer from the page on its way.
    answering: BTreeSet<String>,
    /// Requests that are settled. OpenCode says so before it takes them from its list.
    settled: BTreeSet<String>,
    /// The requests that waited for the person and that no answer has been told of, each with the
    /// time a look first found it gone from the server's lists.
    waiting_for: BTreeMap<String, Option<i64>>,
    /// When the server took the person's last answer to one of them.
    replied: Option<i64>,
    confirmed: bool,
    /// The end of a turn as its event told it, until a look finds nothing left open.
    heard: Option<(Turn, i64)>,
    finished: Option<(Turn, i64)>,
    incomplete: bool,
    records: BTreeMap<String, UsageRecord>,
    steps: BTreeMap<String, AdapterTokens>,
    auto: bool,
    /// Requests an `--auto` client has yet to answer, and when each was first read.
    asked: BTreeMap<String, Instant>,
    /// The session's model as the server last named it.
    model: Option<Model>,
    /// OpenCode did not say that it has the person's first message.
    unsent: bool,
    /// Only a person-run server stands the tab on an inference failure. Keep the first
    /// refusal through the final drain, even if the client retries and reports idle.
    local: bool,
    local_failure: Option<&'static str>,
    partial_reply: bool,
    /// The first failed connect to that server since it last answered, by the event's time.
    unreached: Option<i64>,
    /// When it said that it has it, until the launch has been told.
    taken: Option<i64>,
    /// The session the client shows, once it is not the one of the launch.
    shown: Option<String>,
    /// The sessions in which the person did something, in that order, until a look says what they
    /// are.
    opened: Vec<String>,
    /// Those the tab can follow, and their models. The store says whether they are free.
    found: Vec<(String, Option<Model>)>,
    /// The other sessions of this tab. What runs there goes on.
    left: BTreeMap<String, Left>,
    /// The ends of turns in them.
    ended: Vec<(Turn, i64)>,
    /// The title the client gave the terminal, and whether a look has yet to compare it.
    title: Option<String>,
    retitled: bool,
    /// The last event of any of the tab's sessions, a subagent's included.
    worked: Option<i64>,
    /// The session where the person last said no to a request, until the agent goes on there.
    refused: Option<String>,
    /// When the last turn ended, if such a "no" ended it.
    cut: Option<i64>,
}

/// A session of the tab that its client does not show now.
#[derive(Default)]
struct Left {
    /// The tab has followed it. Until then it is only a session in which something happened.
    followed: bool,
    heard: Option<(Turn, i64)>,
    records: BTreeMap<String, UsageRecord>,
    steps: BTreeMap<String, AdapterTokens>,
    incomplete: bool,
    /// Its answers are to be read again.
    unread: bool,
}

impl Snapshot {
    /// What stays open until the person answers it, a permission request before a form. A form
    /// always does. `--auto` answers a permission request within moments, except one an
    /// organization policy marks.
    fn waits_for_person(
        &mut self,
        permissions: &[Value],
        forms: &[Value],
        at: Instant,
    ) -> Option<Unanswered> {
        let mut waits = None;
        let mut asked = BTreeMap::new();
        for request in permissions {
            let id = request["id"].as_str().unwrap_or_default();
            let since = self.asked.get(id).copied().unwrap_or(at);
            if !self.auto
                || request["metadata"]["required"] == true
                || at.duration_since(since) >= AUTO_REPLY
            {
                waits.get_or_insert_with(|| Unanswered::read(request, false));
                self.waiting_for.entry(id.to_owned()).or_default();
            }
            asked.insert(id.to_owned(), since);
        }
        self.asked = asked;
        for id in forms.iter().filter_map(|form| form["id"].as_str()) {
            self.waiting_for.entry(id.to_owned()).or_default();
        }
        let listed: BTreeSet<_> = permissions
            .iter()
            .chain(forms)
            .map(|request| request["id"].as_str().unwrap_or_default())
            .collect();
        for (id, gone) in &mut self.waiting_for {
            if !listed.contains(id.as_str()) {
                gone.get_or_insert_with(now);
            }
        }
        waits.or_else(|| forms.first().map(|form| Unanswered::read(form, true)))
    }

    /// Leave out what is settled, and remember that only while the list still has it.
    fn without_settled(&mut self, mut open: [Vec<Value>; 2]) -> [Vec<Value>; 2] {
        let settled = std::mem::take(&mut self.settled);
        for list in &mut open {
            list.retain(|request| {
                let id = request["id"].as_str().unwrap_or_default();
                let over = settled.contains(id);
                if over {
                    self.settled.insert(id.to_owned());
                }
                !over
            });
        }
        open
    }

    /// Take in what a look found open, and whether a session of the tab works.
    fn stands(&mut self, waits: Option<Unanswered>, works: bool) {
        self.unanswered = waits;
        self.state = Some(if self.unanswered.is_some() {
            AdapterState::WaitingApproval
        } else if works {
            AdapterState::Running
        } else {
            AdapterState::WaitingInput
        });
    }

    /// Keep what the open request asks. It may have been settled while it was read.
    fn asks(&mut self, question: Option<Question>) {
        let question = question.filter(|question| !self.settled.contains(&question.id));
        self.asks_anew |= self.question != question;
        self.question = question;
    }

    /// This request is over, and its question goes with it, before the next look.
    fn settle(&mut self, id: &str) {
        self.settled.insert(id.to_owned());
        let question = self.question.clone();
        self.asks(question);
    }

    /// The question while the tab waits with it.
    fn open_question(&self) -> Option<&Question> {
        self.question
            .as_ref()
            .filter(|_| self.state == Some(AdapterState::WaitingApproval))
    }

    fn shown<'a>(&'a self, launch: &'a str) -> &'a str {
        self.shown.as_deref().unwrap_or(launch)
    }

    /// Where the tab will be once all that is known of the person is worked through.
    fn going_to<'a>(&'a self, launch: &'a str) -> &'a str {
        let found = self.found.last().map(|(id, _)| id);
        self.opened
            .last()
            .or(found)
            .map_or_else(|| self.shown(launch), String::as_str)
    }

    /// The session is not one the tab can show.
    fn pass_over(&mut self, id: &str) {
        if self.left.get(id).is_some_and(|left| !left.followed) {
            self.left.remove(id);
        }
    }

    fn followed(&self) -> impl Iterator<Item = (&String, &Left)> {
        self.left.iter().filter(|(_, left)| left.followed)
    }

    /// The client shows another session. What was read of the one before stays with that one.
    fn show(&mut self, launch: &str, id: &str, model: Option<Model>) {
        let before = self.shown(launch).to_owned();
        let next = self.left.remove(id).unwrap_or_default();
        let left = Left {
            followed: true,
            heard: std::mem::replace(&mut self.heard, next.heard),
            records: std::mem::replace(&mut self.records, next.records),
            steps: std::mem::replace(&mut self.steps, next.steps),
            incomplete: std::mem::replace(&mut self.incomplete, next.incomplete),
            unread: true,
        };
        self.left.insert(before, left);
        self.shown = Some(id.to_owned());
        self.model = model;
    }

    fn write_left(
        &mut self,
        mut write: impl FnMut(&str, &[UsageRecord]) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        for (id, left) in &mut self.left {
            if left.followed {
                write_records(&mut left.records, |records| write(id, records))?;
            }
        }
        Ok(())
    }
}

/// Records that could not be written stay for the next time.
fn write_records(
    records: &mut BTreeMap<String, UsageRecord>,
    write: impl FnOnce(&[UsageRecord]) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    if records.is_empty() {
        return Ok(());
    }
    let batch: Vec<_> = std::mem::take(records).into_values().collect();
    write(&batch).inspect_err(|_| {
        records.extend(batch.into_iter().map(|record| (record.id.clone(), record)));
    })
}

pub(crate) struct Monitor {
    pub session: String,
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    drain: tokio::sync::mpsc::UnboundedSender<mpsc::SyncSender<()>>,
    first: tokio::sync::mpsc::UnboundedSender<String>,
    answers: tokio::sync::mpsc::UnboundedSender<Answer>,
    pub endpoint: Endpoint,
}

/// The person's answer from the page, and who hears what came of it.
type Answer = (Reply, tokio::sync::oneshot::Sender<Answered>);

/// A look that the end of a generation still waits for.
pub(crate) struct LastLook {
    drain: tokio::sync::mpsc::UnboundedSender<mpsc::SyncSender<()>>,
    snapshot: Arc<Mutex<Snapshot>>,
}

impl LastLook {
    pub(crate) fn wait(self) {
        let (result, receive) = mpsc::sync_channel(1);
        if self.drain.send(result).is_err() || receive.recv_timeout(DRAIN_BOUND).is_err() {
            self.snapshot
                .lock()
                .expect("OpenCode reports poisoned")
                .incomplete = true;
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Monitor {
    pub(crate) fn start(attached: Attached) -> io::Result<Self> {
        let Attached {
            endpoint,
            session,
            model,
            auto,
        } = attached;
        let snapshot = Arc::new(Mutex::new(Snapshot {
            auto,
            model: Some(model),
            ..Snapshot::default()
        }));
        let (ready, startup) = mpsc::sync_channel(1);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (drain, drainage) = tokio::sync::mpsc::unbounded_channel();
        let (first, message) = tokio::sync::mpsc::unbounded_channel();
        let (answers, given) = tokio::sync::mpsc::unbounded_channel();
        let looks = drain.clone();
        let endpoint_task = endpoint.clone();
        let session_task = session.clone();
        let snapshot_task = Arc::clone(&snapshot);
        let started_at = now();
        let monitor = Self {
            session,
            snapshot,
            stop: Some(stop),
            drain,
            first,
            answers,
            endpoint,
        };
        std::thread::Builder::new()
            .name("opencode-server-events".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    let sending =
                        send_first(&endpoint_task, &session_task, &snapshot_task, message);
                    let answering = send_answers(&endpoint_task, &snapshot_task, given, looks);
                    let following = follow(
                        endpoint_task.clone(),
                        session_task.clone(),
                        Arc::clone(&snapshot_task),
                        started_at,
                        ready,
                        drainage,
                    );
                    tokio::select! {
                        _ = stopped => {}
                        _ = async { tokio::join!(sending, answering, following) } => {}
                    }
                });
            })?;
        startup
            .recv_timeout(CONNECT_BOUND)
            .map_err(|_| io::Error::other("OpenCode 2 event subscription was not ready"))?;
        Ok(monitor)
    }

    pub(crate) fn watch_local(&self) {
        self.snapshot
            .lock()
            .expect("OpenCode reports poisoned")
            .local = true;
    }

    pub(crate) fn failed_locally(&self) -> bool {
        self.snapshot
            .lock()
            .expect("OpenCode reports poisoned")
            .local_failure
            .is_some()
    }

    /// Send the person's first message, once the client runs that answers for it and shows it.
    pub(crate) fn send_first(&self, message: String) {
        let _ = self.first.send(message);
    }

    /// Keep the first answer available if the store refuses the settlement.
    pub(crate) fn took_first(&self) -> Option<i64> {
        self.snapshot
            .lock()
            .expect("OpenCode reports poisoned")
            .taken
    }

    /// The last look at the session once its tab has ended, for the caller to wait for without the
    /// monitor: a server that says nothing takes `DRAIN_BOUND`, and whoever holds the store can
    /// come here meanwhile. They find what was read last. An answer of the person that comes from
    /// now on is not sent, as after the end.
    pub(crate) fn reconcile_at_exit(&mut self) -> Option<LastLook> {
        self.stop.as_ref()?;
        self.answers = tokio::sync::mpsc::unbounded_channel().0;
        Some(LastLook {
            drain: self.drain.clone(),
            snapshot: Arc::clone(&self.snapshot),
        })
    }

    /// Stop reading before the server is told to end: what its end does to the stream says nothing
    /// about the session. What was read so far stays to be applied.
    pub(crate) fn detach(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            let mut read =
                std::mem::take(&mut *self.snapshot.lock().expect("OpenCode reports poisoned"));
            // A stop during the wait leaves the sentence of a server that did not answer.
            if read
                .unreached
                .take()
                .is_some_and(|since| now() - since >= SAYS_WAITING)
            {
                read.local_failure.get_or_insert("local_server");
            }
            self.snapshot = Arc::new(Mutex::new(read));
        }
    }

    /// Bring the generation up to what was read, under the session the client shows. The client
    /// also lists the sessions of other roles in the folder: one that another role has stays its
    /// own, since two agents never go on with one conversation.
    pub(crate) fn record(
        &self,
        store: &mut Store,
        terminal: &str,
        number: u64,
        generation: &mut Generation,
    ) -> Result<(), StoreError> {
        let mut snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        for (id, model) in std::mem::take(&mut snapshot.found) {
            if id == snapshot.shown(&self.session) {
                continue;
            }
            let binding = &generation.binding;
            let holder = store.claude_lease(&id, &binding.role_id, binding.client)?;
            if holder.is_none_or(|holder| holder.terminal == terminal) {
                snapshot.show(&self.session, &id, model);
                self.look();
            } else {
                snapshot.pass_over(&id);
            }
        }
        snapshot.write_left(|session, records| {
            store.write_opencode_usage(terminal, number, session, records)
        })?;
        let shown = snapshot.shown(&self.session).to_owned();
        snapshot.apply(&self.session, generation, |records| {
            store.write_opencode_usage(terminal, number, &shown, records)
        })
    }

    /// When the server last told of work in this tab.
    pub(crate) fn worked(&self) -> Option<i64> {
        let snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.worked
    }

    /// When the server took the person's last answer to a request that waited for them, wherever
    /// they gave it.
    pub(crate) fn replied(&self) -> Option<i64> {
        let snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.replied
    }

    /// When a look last found that a request had gone and no answer to it had been heard, as when
    /// the event stream misses it.
    pub(crate) fn lost_answer(&self) -> Option<i64> {
        let snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.waiting_for.values().copied().flatten().max()
    }

    /// When the person's "no" to a request ended the last turn. `None`: it ended otherwise.
    pub(crate) fn cut_by_a_refusal(&self) -> Option<i64> {
        let snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.cut
    }

    /// What the person has to answer in the client, while the state waits for that.
    pub(crate) fn unanswered(&self) -> Option<Unanswered> {
        let snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.unanswered.clone()
    }

    /// The question that the tab's wait stands for.
    pub(crate) fn question(&self) -> Option<Question> {
        let snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.open_question().cloned()
    }

    /// Whether the question has changed since this was last asked.
    pub(crate) fn asks_anew(&self) -> bool {
        let mut snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        std::mem::take(&mut snapshot.asks_anew)
    }

    /// Send the person's answer to the request `id`, if that is the open question and nobody has
    /// answered it. The sender outlives a page that goes away meanwhile.
    pub(crate) fn answer(
        &self,
        id: &str,
        choice: &str,
    ) -> Result<tokio::sync::oneshot::Receiver<Answered>, NotSent> {
        let mut snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        let reply = snapshot
            .open_question()
            .filter(|question| question.id == id && !snapshot.answering.contains(id))
            .ok_or(NotSent::Gone)?
            .reply(choice)
            .ok_or(NotSent::NoSuchChoice)?;
        let (done, answered) = tokio::sync::oneshot::channel();
        // Without a reader the generation has ended, and `done` is dropped with the answer.
        if self.answers.send((reply, done)).is_ok() {
            snapshot.answering.insert(id.to_owned());
        }
        Ok(answered)
    }

    /// A monitor with no server, for a running tab of another client.
    #[cfg(test)]
    pub(crate) fn alone() -> Self {
        Self {
            session: "ses_fixture".into(),
            snapshot: Arc::default(),
            stop: None,
            drain: tokio::sync::mpsc::unbounded_channel().0,
            first: tokio::sync::mpsc::unbounded_channel().0,
            answers: tokio::sync::mpsc::unbounded_channel().0,
            endpoint: Endpoint::fixture("http://127.0.0.1:9", std::path::PathBuf::new()),
        }
    }

    /// The monitor of a launch on a stand-in for its private server.
    #[cfg(test)]
    pub(crate) fn of_standin(url: &str, cwd: std::path::PathBuf) -> Self {
        let model = Model::picked(Some("standin/chosen"), None);
        Self::start(Attached {
            endpoint: Endpoint::fixture(url, cwd),
            session: "ses_fixture".into(),
            model: model.unwrap().unwrap(),
            auto: false,
        })
        .unwrap()
    }

    #[cfg(test)]
    pub(crate) fn finds(&self, permissions: &[Value], forms: &[Value]) {
        let mut snapshot = self.snapshot.lock().expect("OpenCode reports poisoned");
        let waits = snapshot.waits_for_person(permissions, forms, Instant::now());
        snapshot.stands(waits, true);
    }

    /// Ask for a look without waiting for it.
    fn look(&self) {
        let (done, _) = mpsc::sync_channel(1);
        let _ = self.drain.send(done);
    }

    #[cfg(test)]
    fn apply(
        &self,
        generation: &mut Generation,
        write: impl FnMut(&[UsageRecord]) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.snapshot
            .lock()
            .expect("OpenCode reports poisoned")
            .apply(&self.session, generation, write)
    }
}

/// The terminal's title. The client names the session it shows there, also when the person goes
/// back to an old one and no event tells.
pub(crate) fn titled(monitor: &Mutex<Option<Monitor>>, title: Option<&str>) {
    let monitor = monitor.lock().expect("OpenCode monitor poisoned");
    let Some(monitor) = monitor.as_ref() else {
        return;
    };
    let mut snapshot = monitor.snapshot.lock().expect("OpenCode reports poisoned");
    if snapshot.title.as_deref() != title {
        snapshot.title = title.map(str::to_owned);
        snapshot.retitled = true;
        monitor.look();
    }
}

/// What the monitor records of a new launch once the server showed its session.
#[cfg(test)]
pub(crate) fn confirm(session: &str, generation: &mut Generation) {
    let mut snapshot = Snapshot {
        confirmed: true,
        ..Snapshot::default()
    };
    snapshot.apply(session, generation, |_| Ok(())).unwrap();
}

impl Snapshot {
    fn apply(
        &mut self,
        session: &str,
        generation: &mut Generation,
        write: impl FnMut(&[UsageRecord]) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let snapshot = self;
        write_records(&mut snapshot.records, write)?;
        if let Some(shown) = &snapshot.shown {
            if generation.binding.session.id.as_ref() != Some(shown) {
                // The next launch goes on here.
                generation.bind(shown, AdapterBoundBy::Transition, now());
                generation.binding.session.resumable = true;
                generation.binding.last_error = None;
                generation.session_model = None;
                generation.model_before = None;
            }
        } else if snapshot.confirmed
            && generation.binding.session.verification == AdapterVerification::Pending
        {
            // The generation holds the session from here until its end is proved.
            generation.bind(session, AdapterBoundBy::Launch, now());
            generation.binding.session.resumable = true;
        }
        if let Some(state) = snapshot
            .state
            .filter(|state| *state != generation.binding.state)
        {
            generation.leaves_limit();
            generation.binding.state = state;
            generation.binding.state_since = timestamp(now());
            if matches!(state, AdapterState::Running | AdapterState::WaitingApproval) {
                generation.turn.began();
            }
            if state != AdapterState::WaitingInput {
                generation.binding.idle_confirmed_at = None;
            }
        }
        let busy = snapshot.followed().next().is_some()
            && matches!(
                generation.binding.state,
                AdapterState::Running | AdapterState::WaitingApproval
            );
        for (turn, at) in std::mem::take(&mut snapshot.ended)
            .into_iter()
            .chain(snapshot.finished.take())
        {
            generation.last_stop = generation.last_stop.max(Some(at));
            if busy {
                // Another session of the tab still works or waits for the person.
                continue;
            }
            generation.binding.idle_confirmed_at = Some(timestamp(at));
            snapshot.cut = matches!(turn, Turn::Refused).then_some(at);
            let outcome = match turn {
                Turn::Failed => TurnOutcome::Failed,
                Turn::Interrupted | Turn::Refused => TurnOutcome::Interrupted,
                _ => TurnOutcome::Done,
            };
            // The monitor reports the outcome of each completed request, including several
            // requests read in one look. None of them replaces another request's outcome.
            if outcome == TurnOutcome::Done
                && generation.binding.state != AdapterState::AtLimit
                && generation.binding.limit.is_none()
            {
                generation.turn.remember_done(at);
            }
            generation.turn.ended(at, outcome, None, Named::default());
            generation.binding.last_error = match turn {
                Turn::Failed => Some("OpenCode execution failed".into()),
                Turn::Interrupted | Turn::Refused => Some("OpenCode execution interrupted".into()),
                _ => None,
            };
        }
        if std::mem::take(&mut snapshot.unsent) {
            generation.binding.last_error =
                Some("OpenCode did not confirm the first message".into());
        }
        // By the clock alone: the client can hold its next try for a long while.
        let waited = snapshot.unreached.map(|since| now() - since);
        if waited.is_some_and(|waited| waited >= STOPS_WAITING) {
            snapshot.local_failure.get_or_insert("local_server");
        }
        if waited.is_some_and(|waited| waited >= SAYS_WAITING) {
            generation.binding.last_error = Some(WAITING.into());
        } else if generation.binding.last_error.as_deref() == Some(WAITING) {
            generation.binding.last_error = None;
        }
        if let Some(reason) = snapshot.local_failure {
            generation.binding.last_error = Some(reason.into());
        }
        if let Some(model) = &snapshot.model {
            if generation
                .session_model
                .as_ref()
                .is_some_and(|had| had.name != model.name)
            {
                generation.model_before = None;
            }
            generation.session_model = Some(model.clone());
        }
        generation.usage_incomplete = snapshot.incomplete
            || !snapshot.steps.is_empty()
            || snapshot
                .followed()
                .any(|(_, left)| left.incomplete || !left.steps.is_empty());
        let notes = &mut generation.binding.notes;
        if generation.usage_incomplete {
            if !notes.contains(&AdapterNote::UsageUnreadable) {
                notes.push(AdapterNote::UsageUnreadable);
            }
        } else {
            notes.retain(|note| *note != AdapterNote::UsageUnreadable);
        }
        Ok(())
    }
}

async fn send_first(
    endpoint: &Endpoint,
    id: &str,
    snapshot: &Mutex<Snapshot>,
    mut message: tokio::sync::mpsc::UnboundedReceiver<String>,
) {
    if let Some(message) = message.recv().await {
        let sent = endpoint.prompt(id, &message).await;
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        match sent {
            Ok(()) => snapshot.taken = Some(now()),
            Err(_) => {
                snapshot.unsent = true;
                if snapshot.local {
                    snapshot.local_failure = Some("local_server");
                }
            }
        }
    }
}

/// Give OpenCode the person's answers. The first to a request closes it, whoever gave it.
async fn send_answers(
    endpoint: &Endpoint,
    snapshot: &Mutex<Snapshot>,
    mut given: tokio::sync::mpsc::UnboundedReceiver<Answer>,
    looks: tokio::sync::mpsc::UnboundedSender<mpsc::SyncSender<()>>,
) {
    while let Some((reply, done)) = given.recv().await {
        let answered = endpoint.reply(&reply.route, &reply.body).await;
        let settled = matches!(answered, Answered::Taken | Answered::Gone);
        {
            let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
            snapshot.answering.remove(&reply.id);
            if settled {
                snapshot.settle(&reply.id);
            }
        }
        if settled {
            let _ = looks.send(mpsc::sync_channel(1).0);
        }
        let _ = done.send(answered);
    }
}

async fn follow(
    endpoint: Endpoint,
    id: String,
    snapshot: Arc<Mutex<Snapshot>>,
    boundary: i64,
    ready: mpsc::SyncSender<()>,
    mut drain: tokio::sync::mpsc::UnboundedReceiver<mpsc::SyncSender<()>>,
) {
    let mut ready = Some(ready);
    loop {
        if let Ok((mut stream, mut pending)) =
            tokio::time::timeout(CONNECT_BOUND, connect(&endpoint))
                .await
                .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
        {
            if let Some(ready) = ready.take() {
                let _ = ready.send(());
            }
            for_each_event(&mut pending, |event| {
                receive_event(&endpoint, &id, &snapshot, boundary, &event);
            });
            reconcile(&endpoint, &id, &snapshot, boundary).await;
            let mut reconcile_at = tokio::time::Instant::now() + RECONCILE_EVERY;
            loop {
                tokio::select! {
                    chunk = stream.chunk() => {
                        let Ok(Some(chunk)) = chunk else { break };
                        if pending.len().saturating_add(chunk.len()) > MAX_EVENT_BYTES {
                            break;
                        }
                        pending.extend_from_slice(&chunk);
                        for_each_event(&mut pending, |event| {
                            if receive_event(&endpoint, &id, &snapshot, boundary, &event) {
                                reconcile_at = tokio::time::Instant::now();
                            }
                        });
                    }
                    () = tokio::time::sleep_until(reconcile_at) => {
                        reconcile(&endpoint, &id, &snapshot, boundary).await;
                        reconcile_at = tokio::time::Instant::now() + RECONCILE_EVERY;
                    }
                    Some(done) = drain.recv() => {
                        reconcile(&endpoint, &id, &snapshot, boundary).await;
                        let _ = done.send(());
                        reconcile_at = tokio::time::Instant::now() + RECONCILE_EVERY;
                    }
                }
            }
        }
        {
            let mut state = snapshot.lock().expect("OpenCode reports poisoned");
            state.state = Some(AdapterState::Unknown);
            state.incomplete = true;
            for left in state.left.values_mut() {
                left.unread = true;
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

async fn connect(endpoint: &Endpoint) -> io::Result<(reqwest::Response, Vec<u8>)> {
    let mut stream = endpoint.events().await?;
    let mut buffer = Vec::new();
    loop {
        let chunk = stream
            .chunk()
            .await
            .map_err(io::Error::other)?
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        if buffer.len().saturating_add(chunk.len()) > MAX_EVENT_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        buffer.extend_from_slice(&chunk);
        while let Some(newline) = buffer.iter().position(|byte| *byte == b'\n') {
            let line = &buffer[..newline];
            let Some(data) = line.strip_prefix(b"data:") else {
                buffer.drain(..=newline);
                continue;
            };
            let event: Value = serde_json::from_slice(data).map_err(io::Error::other)?;
            if event["type"] != "server.connected" {
                return Err(io::ErrorKind::InvalidData.into());
            }
            buffer.drain(..=newline);
            return Ok((stream, buffer));
        }
    }
}

fn for_each_event(buffer: &mut Vec<u8>, mut consume: impl FnMut(Value)) {
    let mut offset = 0;
    while let Some(newline) = buffer[offset..].iter().position(|byte| *byte == b'\n') {
        let line = &buffer[offset..offset + newline];
        if let Some(data) = line.strip_prefix(b"data:")
            && let Ok(event) = serde_json::from_slice(data)
        {
            consume(event);
        }
        offset += newline + 1;
    }
    buffer.drain(..offset);
}

/// Whether the client could not connect at all: refused, no route, no such name, no answer to
/// the connection. A server that answered carries a status, also with 429 or 503.
fn failed_connect(error: &Value) -> bool {
    let message = error["message"].as_str().unwrap_or_default();
    error["type"] == "provider.transport"
        && error["status"].is_null()
        && !message.starts_with("Connection lost")
        && message
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|word| NO_CONNECTION.contains(&word))
}

/// Whether the event says that the person refused a request or dismissed a question. That ends the
/// turn, and its step fails. With a reason beside it the agent goes on, and the step ends well.
fn refuses(event: &Value) -> bool {
    match event["type"].as_str() {
        Some("permission.replied") => event["data"]["reply"] == "reject",
        Some("form.cancelled") => true,
        _ => false,
    }
}

/// Whether the person did this in the client: began a session, wrote in one, or saw its answer.
/// Going back to an old session to read it leaves no event; the terminal's title tells that.
fn by_the_person(event: &Value) -> bool {
    let data = &event["data"];
    match event["type"].as_str() {
        Some("session.created") => data["parentID"].is_null(),
        Some("session.forked" | "session.viewed") => true,
        Some("session.inbox.enqueued") => data["item"]["type"] == "user",
        _ => false,
    }
}

/// Whether the event says that the agent asks: for a permission, or with a form.
fn agent_asks(event: &Value) -> bool {
    matches!(
        event["type"].as_str(),
        Some("permission.asked" | "form.created")
    )
}

/// The request that the event says is settled, wherever its answer came from.
fn settles(event: &Value) -> Option<&str> {
    let data = &event["data"];
    match event["type"].as_str()? {
        "permission.replied" => data["requestID"].as_str(),
        "form.replied" | "form.cancelled" => data["id"].as_str(),
        _ => None,
    }
}

/// Whether the event asks for a look at once: it ends a turn, and only the look says whether it
/// left something open, or it can mean that the client shows another session, or the agent asks
/// something or has its answer, in a subagent's session too. The server lists a request before it
/// tells of it.
fn receive_event(
    endpoint: &Endpoint,
    launch: &str,
    snapshot: &Mutex<Snapshot>,
    boundary: i64,
    event: &Value,
) -> bool {
    let data = &event["data"];
    // OpenCode names no location where a turn starts or ends, only the session.
    let elsewhere = event.get("location").is_some_and(|location| {
        !location["directory"]
            .as_str()
            .is_some_and(|path| endpoint.matches_location(Path::new(path)))
    });
    if elsewhere {
        return false;
    }
    let mut look = agent_asks(event);
    if let Some(id) = settles(event) {
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.settle(id);
        // An answer without a time says nothing of when it was given, and stays missed.
        if let Some(at) = event["created"].as_i64()
            && snapshot.waiting_for.remove(id).is_some()
        {
            snapshot.replied = snapshot.replied.max(Some(at));
        }
        look = true;
    }
    // A form names its session inside.
    let Some(id) = data["sessionID"].as_str() else {
        return look;
    };
    let Some(at) = event["created"].as_i64().filter(|at| *at >= boundary) else {
        return false;
    };
    let mut state = snapshot.lock().expect("OpenCode reports poisoned");
    let state = &mut *state;
    state.worked = state.worked.max(Some(at));
    let refused_here = state.refused.as_deref() == Some(id);
    if refuses(event) {
        state.refused = Some(id.to_owned());
    } else if refused_here
        && matches!(
            event["type"].as_str(),
            Some("session.execution.started" | "session.step.ended")
        )
    {
        state.refused = None;
    }
    let shown = state.shown(launch) == id;
    if state.local && shown && !refused_here && state.local_failure.is_none() {
        match event["type"].as_str() {
            Some("session.execution.started") => {
                state.partial_reply = false;
                state.unreached = None;
            }
            Some("session.text.delta" | "session.text.ended") => {
                state.partial_reply = true;
                state.unreached = None;
            }
            Some("session.retry.scheduled") => {
                state.unreached =
                    failed_connect(&data["error"]).then(|| state.unreached.unwrap_or(at));
            }
            // The server answered without words, or the turn is over.
            Some(
                "session.step.streamed"
                | "session.reasoning.delta"
                | "session.tool.input.started"
                | "session.step.ended"
                | "session.execution.succeeded"
                | "session.execution.interrupted",
            ) => state.unreached = None,
            // A step that a stop or the person cut off says nothing of the server. After a stop
            // the next server closes it once the session is resumed.
            Some("session.execution.failed" | "session.step.failed" | "session.error")
                if data["error"]["type"] != "aborted" =>
            {
                let error = &data["error"];
                let code = error["code"]
                    .as_str()
                    .or_else(|| error["data"]["code"].as_str());
                state.local_failure = Some(match code {
                    Some("model_not_found" | "model_load_failed" | "model_not_loaded") => {
                        "local_load"
                    }
                    Some("invalid_api_key" | "authentication_error") => "local_key",
                    _ if state.partial_reply => "local_turn",
                    _ => "local_server",
                });
            }
            _ => {}
        }
    }
    if by_the_person(event) && state.going_to(launch) != id && valid_id(id) {
        state.opened.push(id.to_owned());
        if !shown {
            state.left.entry(id.to_owned()).or_default();
        }
        look = true;
    }
    let (followed, heard, steps, incomplete) = if shown {
        (
            true,
            &mut state.heard,
            &mut state.steps,
            &mut state.incomplete,
        )
    } else if let Some(left) = state.left.get_mut(id) {
        left.unread = true;
        (
            left.followed,
            &mut left.heard,
            &mut left.steps,
            &mut left.incomplete,
        )
    } else {
        return look;
    };
    let turn = match event["type"].as_str() {
        Some("session.execution.started") => Turn::Started,
        Some("session.execution.succeeded") => Turn::Succeeded,
        Some("session.execution.failed") => Turn::Failed,
        Some("session.execution.interrupted") if refused_here => Turn::Refused,
        Some("session.execution.interrupted") => Turn::Interrupted,
        Some("session.step.ended" | "session.step.failed") => {
            if let (Some(id), Some(usage)) = (
                message_id(&data["assistantMessageID"]),
                tokens(&data["tokens"]),
            ) && steps.len() < MAX_RECORDS
            {
                steps.insert(id.to_owned(), usage);
            } else {
                *incomplete = true;
            }
            return look;
        }
        Some("session.model.selected") => {
            if shown && let Some(model) = Model::read(&data["model"]) {
                state.model = Some(model);
            }
            return look;
        }
        _ => return look,
    };
    if shown {
        state.confirmed = true;
        state.finished = None;
    }
    if matches!(turn, Turn::Started) {
        *heard = None;
        if followed {
            state.state = Some(AdapterState::Running);
        }
        return look;
    }
    *heard = Some((turn, at));
    true
}

/// Which sessions the client showed since the last look, when something said that it can be
/// another one than before. A subagent's session is none of them.
async fn find_shown(endpoint: &Endpoint, launch: &str, snapshot: &Mutex<Snapshot>) {
    let title = {
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        let retitled = std::mem::take(&mut snapshot.retitled);
        snapshot
            .title
            .clone()
            .filter(|title| retitled && title.starts_with(SHOWN))
    };
    if let Some(title) = title {
        let named = endpoint.titled(&title).await;
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        // The person can have gone on since, and what they did there is known already.
        let stands = snapshot.title.as_ref() == Some(&title);
        match named.as_deref() {
            // Two sessions with one name say nothing.
            Ok([only]) if stands && only != snapshot.going_to(launch) => {
                snapshot.opened.push(only.clone());
            }
            Ok(_) => {}
            Err(_) => snapshot.retitled = true,
        }
    }
    let opened = std::mem::take(&mut snapshot.lock().expect("OpenCode reports poisoned").opened);
    let mut unread: Vec<String> = Vec::new();
    for id in opened {
        let session = endpoint.session(&id).await;
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        match session {
            Ok(Some(session)) => {
                // The person has gone on from what could not be read.
                for before in unread.drain(..).filter(|before| *before != id) {
                    snapshot.pass_over(&before);
                }
                snapshot.found.push((id, session.model));
            }
            Ok(None) => snapshot.pass_over(&id),
            Err(_) => unread.push(id),
        }
    }
    // No event tells of these again, so the next look asks for them.
    let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
    unread.append(&mut snapshot.opened);
    snapshot.opened = unread;
}

/// The sessions whose work each open request holds up. An MCP server's form names none. An error:
/// one of them could not be read.
async fn askers(endpoint: &Endpoint, requests: &[&Value]) -> io::Result<Vec<Option<String>>> {
    let mut askers = Vec::new();
    for request in requests {
        askers.push(match request["sessionID"].as_str() {
            Some(id) => endpoint.root(id).await?,
            None => None,
        });
    }
    Ok(askers)
}

/// The requests of one of the server's lists. `None`: it could not be read.
fn listed(read: io::Result<Value>) -> Option<Vec<Value>> {
    match read.ok()?.get_mut("data")?.take() {
        Value::Array(requests) => Some(requests),
        _ => None,
    }
}

/// What the person has to answer now, and what it asks.
async fn what_is_asked(
    endpoint: &Endpoint,
    snapshot: &Mutex<Snapshot>,
    permissions: &[Value],
    forms: &[Value],
) -> (Option<Unanswered>, Option<Question>) {
    let (waits, had) = {
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        let waits = snapshot.waits_for_person(permissions, forms, Instant::now());
        (waits, snapshot.question.clone())
    };
    let Some(Unanswered {
        id: Some(id),
        question: form,
    }) = &waits
    else {
        return (waits, None);
    };
    let requests = if *form { forms } else { permissions };
    let question = match requests.iter().find(|request| request["id"] == *id) {
        Some(request) => question::read(endpoint, request, *form, permissions, had).await,
        None => None,
    };
    (waits, question)
}

async fn reconcile(endpoint: &Endpoint, launch: &str, snapshot: &Mutex<Snapshot>, boundary: i64) {
    find_shown(endpoint, launch, snapshot).await;
    let shown = snapshot
        .lock()
        .expect("OpenCode reports poisoned")
        .shown(launch)
        .to_owned();
    let id = shown.as_str();
    let Ok(Some(session)) = endpoint.session(id).await else {
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.state = Some(AdapterState::Unknown);
        snapshot.incomplete = true;
        return;
    };
    let steps = snapshot
        .lock()
        .expect("OpenCode reports poisoned")
        .steps
        .clone();
    let (result, active, permissions, forms) = tokio::join!(
        messages(endpoint, id, boundary, &steps),
        endpoint.active(),
        endpoint.permissions(),
        endpoint.forms(),
    );
    let (others, unread) = {
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        let others = !snapshot.left.is_empty();
        let unread: Vec<_> = snapshot
            .left
            .iter_mut()
            .filter_map(|(id, left)| {
                (left.followed && std::mem::take(&mut left.unread))
                    .then(|| (id.clone(), left.steps.clone()))
            })
            .collect();
        (others, unread)
    };
    let mut answers = Vec::new();
    for (id, steps) in unread {
        let read = messages(endpoint, &id, boundary, &steps).await;
        answers.push((id, read));
    }
    let open = match (listed(permissions), listed(forms)) {
        (Some(permissions), Some(forms)) => {
            let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
            Some(snapshot.without_settled([permissions, forms]))
        }
        _ => None,
    };
    // With one session every open request is its own.
    let mut asked_by = Ok(Vec::new());
    if others && let Some(open) = &open {
        let requests: Vec<_> = open.iter().flatten().collect();
        asked_by = askers(endpoint, &requests).await;
    }
    let (waits, question) = match &open {
        Some([permissions, forms]) => what_is_asked(endpoint, snapshot, permissions, forms).await,
        None => (None, None),
    };
    let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
    let snapshot = &mut *snapshot;
    for (id, read) in answers {
        if let Some(left) = snapshot.left.get_mut(&id) {
            take_in(
                read,
                &mut left.records,
                &mut left.steps,
                &mut left.incomplete,
            );
            left.unread |= left.incomplete;
        }
    }
    if snapshot.shown(launch) != id {
        // The tab went to another session during this look, and the next look is asked for.
        return;
    }
    if session.model.is_some() {
        snapshot.model = session.model;
    }
    if let (Ok(active), Some(requests)) = (active, open)
        && let Some(active) = active["data"].as_object()
    {
        let runs = active.contains_key(id);
        let mut open = requests.iter().any(|list| !list.is_empty());
        let mut goes_on = false;
        if others {
            // While the session of one request could not be read, no turn ends.
            let asked_by = asked_by.as_deref().ok();
            let asks = |id: &str| {
                asked_by.is_none_or(|asked| asked.iter().any(|by| by.as_deref() == Some(id)))
            };
            // What names no session holds up the one the person sees.
            open = asked_by.is_none_or(|asked| {
                asked.iter().any(|by| {
                    by.as_ref()
                        .is_none_or(|by| snapshot.left.get(by).is_none_or(|left| !left.followed))
                })
            });
            for (id, left) in &mut snapshot.left {
                let works = active.contains_key(id);
                goes_on |= works;
                left.unread |= works;
                if left.followed && !works && !asks(id) {
                    snapshot.ended.extend(left.heard.take());
                }
            }
        }
        snapshot.stands(waits, runs || goes_on);
        snapshot.asks(question);
        // A subagent or an MCP server can still ask after the session's own turn has ended.
        if !runs && !open && snapshot.heard.is_some() {
            snapshot.finished = snapshot.heard.take();
        }
    } else {
        snapshot.state = Some(AdapterState::Unknown);
    }
    snapshot.confirmed |= result.as_ref().is_ok_and(|(read, _)| !read.is_empty());
    take_in(
        result,
        &mut snapshot.records,
        &mut snapshot.steps,
        &mut snapshot.incomplete,
    );
}

/// What a look read of one session's answers.
fn take_in(
    read: io::Result<(Vec<UsageRecord>, bool)>,
    records: &mut BTreeMap<String, UsageRecord>,
    steps: &mut BTreeMap<String, AdapterTokens>,
    incomplete: &mut bool,
) {
    let Ok((read, mut complete)) = read else {
        *incomplete = true;
        return;
    };
    for record in read {
        if records.len() >= MAX_RECORDS && !records.contains_key(&record.id) {
            complete = false;
            break;
        }
        steps.remove(&record.id);
        records.insert(record.id.clone(), record);
    }
    *incomplete = !complete || !steps.is_empty();
}

async fn messages(
    endpoint: &Endpoint,
    id: &str,
    boundary: i64,
    steps: &BTreeMap<String, AdapterTokens>,
) -> io::Result<(Vec<UsageRecord>, bool)> {
    let mut records = Vec::new();
    let mut cursor = None;
    let mut complete = true;
    for _ in 0..MAX_MESSAGE_PAGES {
        let result = endpoint.messages(id, cursor.as_deref()).await?;
        let entries = result["data"]
            .as_array()
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut past_boundary = false;
        for message in entries {
            let Some(created) = message["time"]["created"].as_i64() else {
                complete = false;
                continue;
            };
            if created < boundary {
                past_boundary = true;
                continue;
            }
            if let Some(record) = response_record(message, steps) {
                records.push(record);
            } else if message.get("finish").is_some() || message.get("error").is_some() {
                complete = false;
            }
        }
        let next = result["cursor"]["next"].as_str().map(str::to_owned);
        if past_boundary || next.is_none() {
            return Ok((records, complete));
        }
        if cursor == next {
            break;
        }
        cursor = next;
    }
    Ok((records, false))
}

fn tokens(value: &Value) -> Option<AdapterTokens> {
    let reasoning = value["reasoning"].as_u64()?;
    Some(AdapterTokens {
        input_tokens: value["input"].as_u64()?,
        cache_read_tokens: value["cache"]["read"].as_u64()?,
        cache_write_tokens: value["cache"]["write"].as_u64()?,
        output_tokens: value["output"].as_u64()?.checked_add(reasoning)?,
        reasoning_tokens: Some(reasoning),
    })
}

fn message_id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|id| id.starts_with("msg_") && id.len() <= 200)
}

fn response_record(
    message: &Value,
    steps: &BTreeMap<String, AdapterTokens>,
) -> Option<UsageRecord> {
    if message["type"].as_str()? != "assistant" {
        return None;
    }
    let id = message_id(&message["id"])?;
    let at = message["time"]["completed"]
        .as_i64()
        .or_else(|| message["time"]["created"].as_i64())?;
    let provider = message["model"]["providerID"].as_str()?;
    let model = message["model"]["id"].as_str()?;
    let model = format!("{provider}/{model}");
    if model.len() > 200 || model.chars().any(char::is_control) {
        return None;
    }
    Some(UsageRecord {
        id: id.into(),
        model,
        hour: at.div_euclid(3_600_000) * 3_600_000,
        at,
        tokens: tokens(&message["tokens"]).or_else(|| steps.get(id).cloned())?,
    })
}

#[cfg(test)]
mod shown_tests;

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    use super::*;
    use crate::{
        agents::claude::LaunchedGeneration,
        wire::agents::{AccountClient, AdapterBinding, AdapterSession, AdapterSessionMode},
    };

    #[tokio::test]
    async fn event_connection_requires_the_pinned_ready_frame_and_bounds_pending_bytes() {
        let root = tempfile::tempdir().unwrap();
        let working_dir = root.path().canonicalize().unwrap();
        let ready = b": opening stream\nevent: server.connected\ndata: {\"type\":\"server.connected\",\"data\":{}}\n\n"
            .to_vec();
        for (body, accepted) in [
            (ready, true),
            (b"data: {\"type\":\"unrelated\"}\n\n".to_vec(), false),
            (vec![b'x'; MAX_EVENT_BYTES + 1], false),
        ] {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let endpoint = Endpoint::fixture(
                &format!("http://{}", listener.local_addr().unwrap()),
                working_dir.clone(),
            );
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut request = BufReader::new(stream);
                let mut line = String::new();
                assert!(request.read_line(&mut line).await.unwrap() > 0);
                assert_eq!(line.trim_end(), "GET /api/event HTTP/1.1");
                while line != "\r\n" {
                    line.clear();
                    assert!(request.read_line(&mut line).await.unwrap() > 0);
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let stream = request.get_mut();
                stream.write_all(response.as_bytes()).await.unwrap();
                let _ = stream.write_all(&body).await;
            });
            let result = tokio::time::timeout(CONNECT_BOUND, connect(&endpoint))
                .await
                .unwrap();
            assert_eq!(result.is_ok(), accepted);
            drop(result);
            tokio::time::timeout(CONNECT_BOUND, server)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn reconnect_recovers_current_usage_and_permission_state_from_the_owned_server() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let endpoint = Endpoint::fixture(
            &format!("http://{}", listener.local_addr().unwrap()),
            cwd.clone(),
        );
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/usage.json"
        ))
        .unwrap();
        let mut old = fixture["messages"][0].clone();
        old["id"] = json!("msg_previous_generation");
        old["time"]["created"] = json!(999);
        let server = tokio::spawn(async move {
            let mut connections = 0;
            let mut event_stream = None;
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                let request = line.split_ascii_whitespace().nth(1).unwrap().to_owned();
                while line != "\r\n" {
                    line.clear();
                    assert!(stream.read_line(&mut line).await.unwrap() > 0);
                }
                let mut stream = stream.into_inner();
                if request == "/api/event" {
                    connections += 1;
                    let handshake = "data: {\"type\":\"server.connected\",\"data\":{}}\n\n";
                    if connections == 1 {
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{handshake}",
                            handshake.len()
                        );
                        stream.write_all(response.as_bytes()).await.unwrap();
                    } else {
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{handshake}\r\n",
                            handshake.len()
                        );
                        stream.write_all(response.as_bytes()).await.unwrap();
                        event_stream = Some(stream);
                    }
                    continue;
                }
                let body = match request.split("?location").next().unwrap() {
                    "/api/session/ses_fixture" => {
                        json!({"data":{"id":"ses_fixture","location":{"directory":cwd},"time":{}}})
                    }
                    "/api/session/active" => json!({"data":{}}),
                    "/api/permission/request" if event_stream.is_some() => {
                        json!({"data":[{"id":"permission_fixture"}]})
                    }
                    "/api/permission/request" | "/api/form" => json!({"data":[]}),
                    "/api/session/ses_fixture/message?limit=50&type=assistant&order=desc"
                        if event_stream.is_some() =>
                    {
                        json!({"data":[fixture["messages"][0], old]})
                    }
                    "/api/session/ses_fixture/message?limit=50&type=assistant&order=desc" => {
                        json!({"data":[]})
                    }
                    _ => panic!("unexpected OpenCode request: {request}"),
                }
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let (ready, _startup) = mpsc::sync_channel(1);
        let (_drain, drainage) = tokio::sync::mpsc::unbounded_channel();
        let client = tokio::spawn(follow(
            endpoint,
            "ses_fixture".into(),
            Arc::clone(&snapshot),
            1000,
            ready,
            drainage,
        ));
        tokio::time::timeout(CONNECT_BOUND, async {
            loop {
                {
                    let state = snapshot.lock().unwrap();
                    if state.state == Some(AdapterState::WaitingApproval) {
                        assert!(state.confirmed);
                        assert!(!state.incomplete);
                        assert_eq!(state.records.len(), 1);
                        assert_eq!(state.records["msg_complete"].tokens.output_tokens, 19);
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        client.abort();
        server.abort();
    }

    /// Event: the agent asks right after a look, and its person hears of it seconds later. A
    /// subagent asks in a session of its own.
    #[tokio::test]
    async fn a_new_request_or_question_is_seen_before_the_next_scheduled_look() {
        let mut helpers = pending()["read"].clone();
        helpers["sessionID"] = json!("ses_helper");
        for (kind, asked) in [
            ("permission.asked", pending()["read"].clone()),
            ("permission.asked", helpers),
            ("form.created", pending()["question"].clone()),
        ] {
            let form = kind == "form.created";
            let root = tempfile::tempdir().unwrap();
            let cwd = root.path().canonicalize().unwrap();
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let endpoint = Endpoint::fixture(
                &format!("http://{}", listener.local_addr().unwrap()),
                cwd.clone(),
            );
            let id = asked["id"].as_str().unwrap().to_owned();
            let (told, tells) = tokio::sync::oneshot::channel();
            let server = tokio::spawn(async move {
                let frame = |event: Value| {
                    let line = format!("data: {event}\n\n");
                    format!("{:x}\r\n{line}\r\n", line.len())
                };
                let mut told = Some(told);
                let mut events = None;
                let mut answered = 0;
                loop {
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut stream = BufReader::new(stream);
                    let mut line = String::new();
                    assert!(stream.read_line(&mut line).await.unwrap() > 0);
                    let route = line.split_ascii_whitespace().nth(1).unwrap();
                    let route = route.split('?').next().unwrap().to_owned();
                    while line != "\r\n" {
                        line.clear();
                        assert!(stream.read_line(&mut line).await.unwrap() > 0);
                    }
                    let mut stream = stream.into_inner();
                    if route == "/api/event" {
                        let ready = frame(json!({"type": "server.connected", "data": {}}));
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{ready}"
                        );
                        stream.write_all(response.as_bytes()).await.unwrap();
                        events = Some(stream);
                        continue;
                    }
                    let data = match route.as_str() {
                        "/api/session/ses_fixture" => {
                            json!({"id": "ses_fixture", "location": {"directory": cwd}, "time": {}})
                        }
                        "/api/session/active" => json!({"ses_fixture": {}}),
                        "/api/session/ses_fixture/message" => json!([]),
                        "/api/permission/request" if told.is_none() && !form => json!([asked]),
                        "/api/form" if told.is_none() && form => json!([asked]),
                        "/api/permission/request" | "/api/form" => json!([]),
                        // The call that asks. Its input is not told yet.
                        _ if route.ends_with("/message/msg_complete") => json!({"content": []}),
                        _ => panic!("unexpected OpenCode request: {route}"),
                    };
                    let body = json!({"data": data}).to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                    answered += 1;
                    // The first look has read everything and found nothing open.
                    if answered == 5 {
                        let event = json!({
                            "id": "evt_asked",
                            "created": 2000,
                            "type": kind,
                            "location": {"directory": cwd},
                            "data": if form { json!({"form": asked}) } else { asked.clone() },
                        });
                        let events: &mut tokio::net::TcpStream = events.as_mut().unwrap();
                        events.write_all(frame(event).as_bytes()).await.unwrap();
                        told.take().unwrap().send(()).unwrap();
                    }
                }
            });
            let snapshot = Arc::new(Mutex::new(Snapshot::default()));
            let (ready, _startup) = mpsc::sync_channel(1);
            let (_drain, drainage) = tokio::sync::mpsc::unbounded_channel();
            let client = tokio::spawn(follow(
                endpoint,
                "ses_fixture".into(),
                Arc::clone(&snapshot),
                1000,
                ready,
                drainage,
            ));
            tokio::time::timeout(CONNECT_BOUND, tells)
                .await
                .unwrap()
                .unwrap();
            let seen = tokio::time::timeout(RECONCILE_EVERY / 2, async {
                loop {
                    if let Some(open) = snapshot.lock().unwrap().unanswered.clone() {
                        break open.id;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
            client.abort();
            server.abort();
            assert_eq!(seen.as_ref().ok(), Some(&Some(id)), "{kind}");
        }
    }

    fn pending() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/pending.json"
        ))
        .unwrap()
    }

    fn generation(home: &Path) -> Generation {
        Generation::launched(LaunchedGeneration {
            binding: AdapterBinding {
                role_id: "role".into(),
                client: AccountClient::OpenCode2,
                session_mode: AdapterSessionMode::New,
                model: None,
                effort: None,
                session: AdapterSession {
                    client: AccountClient::OpenCode2,
                    id: None,
                    bound_by: None,
                    verification: AdapterVerification::Pending,
                    resumable: false,
                    bound_at: None,
                },
                state: AdapterState::Starting,
                state_since: timestamp(1000),
                idle_confirmed_at: None,
                limit: None,
                last_error: None,
                usage: None,
                notes: Vec::new(),
                gate_stop: None,
                profile: None,
            },
            generation: 1,
            home: home.to_owned(),
            previous: None,
            prompt_passed: false,
            reports_enabled: true,
        })
    }

    /// The routes one look reads, with the same answers every time.
    async fn serve(
        listener: TcpListener,
        cwd: std::path::PathBuf,
        active: Value,
        permissions: Value,
        forms: Value,
    ) {
        let session = json!({
            "id": "ses_fixture", "location": {"directory": cwd}, "time": {},
            "model": {"providerID": "standin", "id": "chosen", "variant": "deep"},
        });
        let messages = json!([]);
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            assert!(stream.read_line(&mut line).await.unwrap() > 0);
            let request = line.split_ascii_whitespace().nth(1).unwrap().to_owned();
            while line != "\r\n" {
                line.clear();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
            }
            let (route, query) = request.split_once('?').unwrap_or((&request, ""));
            let data = match route {
                "/api/session/ses_fixture" => &session,
                "/api/session/active" => &active,
                // The list, and the call that asks: its input is not told yet.
                "/api/session/ses_fixture/message"
                | "/api/session/ses_fixture/message/msg_complete" => &messages,
                "/api/permission/request" | "/api/form" => {
                    assert!(query.starts_with("location%5Bdirectory%5D="), "{query}");
                    if route == "/api/form" {
                        &forms
                    } else {
                        &permissions
                    }
                }
                _ => panic!("unexpected OpenCode request: {request}"),
            };
            let body = json!({"data": data}).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_turn_that_ends_with_something_open_is_finished_only_after_the_answer() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let records = pending();
        let none = json!([]);
        let form = json!([records["question"]]);
        let read = json!([records["read"]]);
        for (auto, permissions, forms, expected) in [
            (false, &none, &form, AdapterState::WaitingApproval),
            (false, &read, &none, AdapterState::WaitingApproval),
            // `--auto` has not answered yet.
            (true, &read, &none, AdapterState::WaitingInput),
        ] {
            let snapshot = Mutex::new(Snapshot {
                auto,
                ..Snapshot::default()
            });
            let mut role = generation(&cwd);
            for (permissions, forms, state, finished) in [
                (permissions, forms, expected, false),
                (&none, &none, AdapterState::WaitingInput, true),
            ] {
                let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                    .await
                    .unwrap();
                let endpoint = Endpoint::fixture(
                    &format!("http://{}", listener.local_addr().unwrap()),
                    cwd.clone(),
                );
                let server = tokio::spawn(serve(
                    listener,
                    cwd.clone(),
                    json!({}),
                    permissions.clone(),
                    forms.clone(),
                ));
                if !finished {
                    let event = json!({
                        "type": "session.execution.succeeded",
                        "created": 2000,
                        "data": {"sessionID": "ses_fixture"},
                    });
                    assert!(receive_event(
                        &endpoint,
                        "ses_fixture",
                        &snapshot,
                        1000,
                        &event
                    ));
                    assert!(snapshot.lock().unwrap().finished.is_none());
                }
                tokio::time::timeout(
                    CONNECT_BOUND,
                    reconcile(&endpoint, "ses_fixture", &snapshot, 1000),
                )
                .await
                .unwrap();
                server.abort();
                snapshot
                    .lock()
                    .unwrap()
                    .apply("ses_fixture", &mut role, |_| Ok(()))
                    .unwrap();
                assert_eq!(role.binding.state, state);
                // The end keeps its own time, not that of the answer.
                assert_eq!(
                    role.turn.end.as_ref().map(|end| (end.at, end.outcome)),
                    finished.then_some((2000, TurnOutcome::Done))
                );
                assert_eq!(
                    role.binding.idle_confirmed_at,
                    finished.then(|| timestamp(2000))
                );
            }
        }
    }

    /// Event: the person answers at the computer, and the phone goes on showing the question until
    /// the next look. OpenCode tells of the answer before it takes the request from its list.
    #[tokio::test]
    async fn an_answer_at_the_computer_ends_the_wait_while_the_list_still_has_the_request() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let records = pending();
        let [read, form] = ["read", "question"].map(|name| records[name].clone());
        let reply = json!({"sessionID": "ses_fixture", "requestID": read["id"], "reply": "reject"});
        let closed = json!({"sessionID": "ses_fixture", "id": form["id"]});
        for (kind, data, asked) in [
            ("permission.replied", &reply, &read),
            ("form.replied", &closed, &form),
            ("form.cancelled", &closed, &form),
        ] {
            let (permissions, forms) = if kind == "permission.replied" {
                (json!([asked]), json!([]))
            } else {
                (json!([]), json!([asked]))
            };
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let endpoint = Endpoint::fixture(
                &format!("http://{}", listener.local_addr().unwrap()),
                cwd.clone(),
            );
            let active = json!({"ses_fixture": {}});
            let server = tokio::spawn(serve(listener, cwd.clone(), active, permissions, forms));
            let monitor = Monitor::alone();
            let snapshot = &monitor.snapshot;
            reconcile(&endpoint, "ses_fixture", snapshot, 1000).await;
            {
                let snapshot = snapshot.lock().unwrap();
                assert_eq!(
                    snapshot.state,
                    Some(AdapterState::WaitingApproval),
                    "{kind}"
                );
            }
            let id = asked["id"].as_str().unwrap();
            assert_eq!(monitor.question().unwrap().id, id, "{kind}");
            assert!(monitor.asks_anew(), "{kind}");
            let event = json!({"type": kind, "created": 2000, "data": data});
            let looks = receive_event(&endpoint, "ses_fixture", snapshot, 1000, &event);
            assert!(looks, "{kind}");
            // A press before that look finds nothing to answer.
            assert!(monitor.question().is_none(), "{kind}");
            assert!(monitor.asks_anew(), "{kind}");
            let press = monitor.answer(id, "once").err();
            assert_eq!(press, Some(NotSent::Gone), "{kind}");
            // The list has it for more than one look.
            for _ in 0..2 {
                reconcile(&endpoint, "ses_fixture", snapshot, 1000).await;
                let snapshot = snapshot.lock().unwrap();
                assert_eq!(snapshot.state, Some(AdapterState::Running), "{kind}");
                assert!(snapshot.unanswered.is_none(), "{kind}");
                assert!(snapshot.question.is_none(), "{kind}");
            }
            server.abort();
        }
    }

    /// The frames as OpenCode 2.4.1 and 2.5.1 send them, with made-up ids and times.
    #[test]
    fn only_the_shown_local_session_stands_and_keeps_its_first_refusal() {
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let snapshot = Mutex::new(Snapshot {
            local: true,
            ..Snapshot::default()
        });
        let hear = |id: &str, kind: &str, code: &str| {
            receive_event(
                &endpoint,
                "ses_fixture",
                &snapshot,
                1000,
                &json!({
                    "created": 1001, "type": kind,
                    "data": {"sessionID": id, "error": {"code": code}}
                }),
            );
            snapshot.lock().unwrap().local_failure
        };
        assert_eq!(
            hear("ses_neighbor", "session.step.failed", "model_load_failed"),
            None
        );
        assert_eq!(hear("ses_fixture", "session.text.delta", ""), None);
        assert_eq!(
            hear("ses_fixture", "session.step.failed", ""),
            Some("local_turn")
        );
        assert_eq!(
            hear(
                "ses_fixture",
                "session.execution.failed",
                "model_load_failed"
            ),
            Some("local_turn")
        );
    }

    /// What OpenCode 2.5.1 sends once a session is resumed whose step a stop cut off.
    #[test]
    fn a_step_that_was_cut_off_is_no_failure_of_a_local_server() {
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let snapshot = Mutex::new(Snapshot {
            local: true,
            ..Snapshot::default()
        });
        let hear = |error: Value| {
            receive_event(
                &endpoint,
                "ses_fixture",
                &snapshot,
                1000,
                &json!({
                    "created": 1001, "type": "session.step.failed",
                    "data": {"sessionID": "ses_fixture", "error": error}
                }),
            );
            snapshot.lock().unwrap().local_failure
        };
        assert_eq!(
            hear(json!({"type": "aborted", "message": "Step interrupted"})),
            None
        );
        assert_eq!(
            hear(json!({"type": "unknown", "message": "fixture failure"})),
            Some("local_server")
        );
    }

    /// `session.retry.scheduled` as OpenCode 2.4.1 and 2.5.1 send it, with made-up texts. The
    /// ages of the events, in seconds, are the clock.
    #[test]
    fn a_local_server_that_takes_no_connection_is_waited_for_and_then_given_up() {
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let transport = |message: &str| json!({"type": "provider.transport", "message": message});
        let refused = transport("ECONNREFUSED: Unable to connect");
        let unknown =
            transport("Can't reach nas. Check the network connection. (ENOTFOUND: getaddrinfo)");
        let lost = transport("Connection lost while reading the response: ETIMEDOUT");
        let busy = json!({"type": "provider.rate-limit", "message": "busy", "status": 429});
        let loading = json!({"type": "provider.internal", "message": "loading", "status": 503});
        let after = |events: &[(i64, &str, &Value)]| {
            let snapshot = Mutex::new(Snapshot {
                local: true,
                ..Snapshot::default()
            });
            let mut generation = generation(root.path());
            let clock = now();
            for (age, kind, error) in events {
                receive_event(
                    &endpoint,
                    "ses_fixture",
                    &snapshot,
                    0,
                    &json!({
                        "created": clock - age * 1000, "type": kind,
                        "data": {"sessionID": "ses_fixture", "error": error}
                    }),
                );
                snapshot
                    .lock()
                    .unwrap()
                    .apply("ses_fixture", &mut generation, |_| Ok(()))
                    .unwrap();
            }
            let stopped = snapshot.lock().unwrap().local_failure;
            (generation.binding.last_error.clone(), stopped)
        };
        let retry = "session.retry.scheduled";
        let waiting = (Some("local_server_retry".to_owned()), None);
        let silent = (Some("local_server".to_owned()), Some("local_server"));
        let nothing = (None, None);
        assert_eq!(after(&[(30, retry, &refused)]), nothing);
        assert_eq!(after(&[(61, retry, &refused)]), waiting);
        let two_minutes = [(120, retry, &refused), (50, retry, &refused)];
        assert_eq!(after(&two_minutes), waiting);
        let back = [
            two_minutes[0],
            two_minutes[1],
            (0, "session.text.delta", &Value::Null),
        ];
        assert_eq!(after(&back), nothing);
        assert_eq!(
            after(&[(599, retry, &refused), (1, retry, &refused)]),
            waiting
        );
        assert_eq!(
            after(&[(601, retry, &refused), (1, retry, &refused)]),
            silent
        );
        assert_eq!(after(&[(601, retry, &unknown)]), silent);
        assert_eq!(
            after(&[(700, retry, &busy), (650, retry, &loading)]),
            nothing
        );
        assert_eq!(after(&[(700, retry, &lost)]), nothing);
        // A server that answers is there again, whatever it answers.
        assert_eq!(
            after(&[(120, retry, &refused), (60, retry, &busy)]),
            nothing
        );
    }

    #[test]
    fn a_turn_starts_and_ends_by_events_that_name_no_location() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let snapshot = Mutex::new(Snapshot::default());
        let started = json!({
            "id": "evt_started",
            "created": 1000,
            "type": "session.execution.started",
            "data": {"sessionID": "ses_fixture"},
            "durable": {"aggregateID": "ses_fixture", "seq": 2, "version": 1},
        });
        let ended = json!({
            "id": "evt_ended",
            "created": 2000,
            "type": "session.execution.succeeded",
            "data": {"sessionID": "ses_fixture"},
            "durable": {"aggregateID": "ses_fixture", "seq": 23, "version": 1},
        });
        let hears = |id: &str, event: &Value| receive_event(&endpoint, id, &snapshot, 1000, event);

        assert!(!hears("ses_fixture", &started));
        assert_eq!(snapshot.lock().unwrap().state, Some(AdapterState::Running));

        assert!(!hears("ses_neighbor", &ended));
        for location in [json!({"directory": other.path()}), json!({}), Value::Null] {
            let mut event = ended.clone();
            event["location"] = location;
            assert!(!hears("ses_fixture", &event));
        }
        assert!(snapshot.lock().unwrap().heard.is_none());

        assert!(hears("ses_fixture", &ended));
        assert!(matches!(
            snapshot.lock().unwrap().heard,
            Some((Turn::Succeeded, 2000))
        ));
    }

    /// A subagent works in a session of its own while the shown one waits for it.
    #[test]
    fn an_event_of_any_session_of_the_tab_is_a_sign_of_life() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let snapshot = Mutex::new(Snapshot::default());
        let hears = |created: i64, session: &str, location: Option<&Path>| {
            let mut event = json!({
                "type": "session.execution.started",
                "created": created,
                "data": {"sessionID": session},
            });
            if let Some(path) = location {
                event["location"] = json!({"directory": path});
            }
            receive_event(&endpoint, "ses_fixture", &snapshot, 1000, &event);
            snapshot.lock().unwrap().worked
        };
        assert_eq!(hears(999, "ses_fixture", None), None, "from before the tab");
        assert_eq!(hears(1000, "ses_fixture", None), Some(1000));
        assert_eq!(hears(2000, "ses_helper", None), Some(2000));
        assert_eq!(hears(3000, "ses_other", Some(other.path())), Some(2000));
    }

    /// When the chosen model disappears, the client moves the session to another one by itself.
    #[test]
    fn the_tab_shows_the_model_the_session_really_has() {
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let snapshot = Mutex::new(Snapshot::default());
        let mut role = generation(root.path());
        role.binding.model = Some("standin/chosen".into());
        role.binding.effort = Some("deep".into());
        role.session_model = Model::picked(Some("standin/chosen"), Some("deep")).unwrap();
        role.model_before = Model::picked(Some("standin/earlier"), None).unwrap();
        let selected = json!({
            "id": "evt_selected",
            "created": 2000,
            "type": "session.model.selected",
            "data": {
                "sessionID": "ses_fixture",
                "model": {"providerID": "opencode", "id": "made-up-free"},
                "previous": {"providerID": "standin", "id": "chosen", "variant": "deep"},
            },
            "durable": {"aggregateID": "ses_fixture", "seq": 24, "version": 1},
        });
        for (session, model, effort) in [
            ("ses_neighbor", "standin/chosen", Some("deep")),
            ("ses_fixture", "opencode/made-up-free", None),
        ] {
            assert!(!receive_event(
                &endpoint, session, &snapshot, 1000, &selected
            ));
            snapshot
                .lock()
                .unwrap()
                .apply("ses_fixture", &mut role, |_| Ok(()))
                .unwrap();
            let mut shown = role.binding.clone();
            role.session_model.as_ref().unwrap().show(&mut shown);
            assert_eq!(shown.model.as_deref(), Some(model));
            assert_eq!(shown.effort.as_deref(), effort);
            // What the launch changed is said until the client changes the model again.
            assert_eq!(role.model_before.is_some(), session == "ses_neighbor");
        }
        // The next launch still names what the person chose.
        assert_eq!(role.binding.model.as_deref(), Some("standin/chosen"));
        assert_eq!(role.binding.effort.as_deref(), Some("deep"));
    }

    #[tokio::test]
    async fn a_form_or_a_request_left_open_makes_the_role_wait_for_the_person() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let records = pending();
        let [question, search, elicitation, read, required] =
            ["question", "search", "elicitation", "read", "required"]
                .map(|name| json!([records[name]]));
        let none = json!([]);
        let waits = AdapterState::WaitingApproval;
        // The last column is what the person has to answer, and whether it is a question.
        for (auto, permissions, forms, expected, open) in [
            (false, &none, &none, AdapterState::Running, None),
            (false, &none, &question, waits, Some((&question, true))),
            (true, &none, &question, waits, Some((&question, true))),
            (false, &none, &search, waits, Some((&search, true))),
            // Full access does not answer it.
            (true, &none, &search, waits, Some((&search, true))),
            (true, &none, &elicitation, waits, Some((&elicitation, true))),
            (false, &read, &none, waits, Some((&read, false))),
            (true, &read, &none, AdapterState::Running, None),
            (true, &required, &none, waits, Some((&required, false))),
            // Permission comes before a question, unless full access is about to give it.
            (false, &read, &search, waits, Some((&read, false))),
            (true, &required, &search, waits, Some((&required, false))),
            (true, &read, &search, waits, Some((&search, true))),
            (false, &none, &Value::Null, AdapterState::Unknown, None),
        ] {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let endpoint = Endpoint::fixture(
                &format!("http://{}", listener.local_addr().unwrap()),
                cwd.clone(),
            );
            let server = tokio::spawn(serve(
                listener,
                cwd.clone(),
                json!({"ses_fixture":{"type":"running"}}),
                permissions.clone(),
                forms.clone(),
            ));
            let snapshot = Mutex::new(Snapshot {
                auto,
                ..Snapshot::default()
            });
            tokio::time::timeout(
                CONNECT_BOUND,
                reconcile(&endpoint, "ses_fixture", &snapshot, 1000),
            )
            .await
            .unwrap();
            assert_eq!(snapshot.lock().unwrap().state, Some(expected), "{auto}");
            assert_eq!(
                snapshot.lock().unwrap().unanswered,
                open.map(|(request, question)| Unanswered::read(&request[0], question))
            );
            assert_eq!(
                snapshot.lock().unwrap().model,
                Model::picked(Some("standin/chosen"), Some("deep")).unwrap()
            );
            server.abort();
        }
    }

    /// The stream breaks off when the generation ends its server, and the reader takes that for an
    /// unknown state and usage it could not read.
    #[test]
    fn the_end_of_the_server_does_not_change_what_was_read_before_it() {
        let root = tempfile::tempdir().unwrap();
        let read = Arc::new(Mutex::new(Snapshot {
            state: Some(AdapterState::WaitingInput),
            confirmed: true,
            ..Snapshot::default()
        }));
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let (drain, _) = tokio::sync::mpsc::unbounded_channel();
        let (first, _) = tokio::sync::mpsc::unbounded_channel();
        let mut monitor = Monitor {
            session: "ses_fixture".into(),
            snapshot: read.clone(),
            stop: Some(stop),
            drain,
            first,
            answers: tokio::sync::mpsc::unbounded_channel().0,
            endpoint: Endpoint::fixture("http://127.0.0.1:9", root.path().to_owned()),
        };
        monitor.detach();
        assert!(stopped.try_recv().is_ok());
        {
            let mut late = read.lock().unwrap();
            late.state = Some(AdapterState::Unknown);
            late.incomplete = true;
        }
        // An end that is tried again finds no server to ask.
        monitor.reconcile_at_exit();
        let mut role = generation(root.path());
        monitor.apply(&mut role, |_| Ok(())).unwrap();
        assert_eq!(role.binding.session.id.as_deref(), Some("ses_fixture"));
        assert_eq!(role.binding.state, AdapterState::WaitingInput);
        assert!(!role.usage_incomplete);
    }

    #[test]
    fn opencode_that_goes_on_from_its_limit_keeps_the_stop() {
        let root = tempfile::tempdir().unwrap();
        let mut agent = generation(root.path());
        agent.binding.state = AdapterState::AtLimit;
        let mut snapshot = Snapshot {
            state: Some(AdapterState::Running),
            ..Snapshot::default()
        };
        snapshot
            .apply("ses_fixture", &mut agent, |_| Ok(()))
            .unwrap();
        assert_eq!(agent.binding.state, AdapterState::Running);
        let since = agent.left_limit().map(|left| left.since);
        assert_eq!(since, Some(1000), "OpenCode lost the stop");
    }

    #[test]
    fn a_request_auto_never_answers_counts_after_the_grace() {
        let records = pending();
        let read = [records["read"].clone()];
        let mut other = read.clone();
        other[0]["id"] = json!("per_other");
        let mut snapshot = Snapshot {
            auto: true,
            ..Snapshot::default()
        };
        let first = Instant::now();
        assert_eq!(snapshot.waits_for_person(&read, &[], first), None);
        // Another request starts its own time, and an answered one is forgotten.
        assert_eq!(
            snapshot.waits_for_person(&other, &[], first + AUTO_REPLY),
            None
        );
        assert_eq!(
            snapshot.waits_for_person(&read, &[], first + AUTO_REPLY),
            None
        );
        assert_eq!(
            snapshot.waits_for_person(&read, &[], first + AUTO_REPLY * 2),
            Some(Unanswered::read(&read[0], false))
        );
        assert_eq!(
            snapshot.waits_for_person(&[], &[], first + AUTO_REPLY * 3),
            None
        );
    }

    #[test]
    fn ended_and_failed_steps_count_visible_and_reasoning_under_the_same_response_id() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/usage.json"
        ))
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", cwd.clone());
        let snapshot = Mutex::new(Snapshot::default());
        for step in fixture["steps"].as_array().unwrap() {
            let mut event = step.clone();
            event["location"] = json!({"directory": cwd});
            receive_event(&endpoint, "ses_neighbor", &snapshot, 1000, &event);
            receive_event(&endpoint, "ses_fixture", &snapshot, 1008, &event);
        }
        assert!(snapshot.lock().unwrap().steps.is_empty());
        for step in fixture["steps"].as_array().unwrap() {
            let mut event = step.clone();
            event["location"] = json!({"directory": cwd});
            receive_event(&endpoint, "ses_fixture", &snapshot, 1000, &event);
            receive_event(&endpoint, "ses_fixture", &snapshot, 1000, &event);
        }
        let snapshot = snapshot.into_inner().unwrap();
        assert_eq!(snapshot.steps.len(), 2);
        assert!(snapshot.incomplete);
        for message in &fixture["messages"].as_array().unwrap()[..2] {
            let record = response_record(message, &snapshot.steps).unwrap();
            assert_eq!(record.tokens.output_tokens, 19);
            assert_eq!(record.tokens.reasoning_tokens, Some(7));
            let mut replay = message.clone();
            replay["tokens"] = fixture["steps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|step| step["data"]["assistantMessageID"] == message["id"])
                .unwrap()["data"]["tokens"]
                .clone();
            let duplicate = response_record(&replay, &BTreeMap::new()).unwrap();
            assert_eq!(duplicate.id, record.id);
            assert_eq!(duplicate.tokens, record.tokens);
        }
        assert!(response_record(&fixture["messages"][2], &snapshot.steps).is_none());
    }
}
