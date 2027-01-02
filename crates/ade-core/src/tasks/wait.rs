//! `event.wait` (tasks.md 4): each condition is a question about stored state,
//! so a fact that is already true answers at once and nothing is lost between
//! two waits or across a restart.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::Notify,
    time::{Instant, sleep_until},
};

use super::{
    TaskFault, ci_receipts, mail,
    mail::{Delivery, Reader},
    record,
};
use crate::{
    agents::open_wait,
    events::ConnectionId,
    ipc::{Caller, Fault, internal},
    pty::WaitSlot,
    store::{Millis, Store, StoreError},
    supervisor::{Service, now, timestamp},
    wire::{agents::AdapterNote, tasks::*},
};

/// Waits that take no mail, open beside the main one.
const SIDE_WAITS: usize = 8;
/// How long a condition may hold before a wait that missed its signal sees it.
const LOOK_AGAIN: Duration = Duration::from_millis(500);
/// Messages one answer carries.
const MESSAGES: u64 = 20;

/// What a finished wait has to say, with what writing it commits.
pub(crate) type Finished = Result<(EventWaitResult, Option<Delivery>), TaskFault>;
/// Sends the answer of one wait.
pub(crate) type Answer = Box<dyn FnOnce(Finished) + Send>;

/// Who waits now.
#[derive(Default)]
pub(crate) struct Registry {
    state: Mutex<State>,
    pub(crate) changed: Notify,
    stopping: AtomicBool,
}

#[derive(Default)]
struct State {
    next: u64,
    /// By mailbox: the one wait that takes mail.
    main: HashMap<String, Main>,
    /// By mailbox: the waits beside it.
    side: HashMap<String, usize>,
    /// By role id: the waits that are work of the agent, including predecessor waits that have yet
    /// to finish.
    open: HashMap<String, usize>,
    /// By role id, with at most one generation's quiet clock per role.
    quiet: HashMap<String, GenerationWaits>,
    /// Waits whose answer was not sent yet, by ticket.
    owed: HashMap<u64, Answer>,
    /// The open `event.wait` calls of the roles' tabs.
    calls: Vec<OpenCall>,
}

struct Main {
    id: u64,
    /// It takes every message, not only the notices of `tasks`.
    mail: bool,
    tasks: Vec<String>,
    /// The role's generation that waits, when it is the live one.
    generation: Option<GenerationKey>,
}

#[derive(Clone, PartialEq, Eq)]
struct GenerationKey {
    terminal: String,
    generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct OpenCall {
    key: GenerationKey,
    connection: ConnectionId,
    listens: bool,
}

struct GenerationWaits {
    key: GenerationKey,
    work: WorkWaits,
    /// The end of the last wait of any kind.
    last_end: Option<Millis>,
}

/// The waits of a generation that are work of the agent: all but the one for its mail that it keeps
/// open.
#[derive(Clone, Copy, Default)]
pub(crate) struct WorkWaits {
    pub(crate) open: usize,
    pub(crate) last_end: Option<Millis>,
}

/// Whether the role keeps a wait for its mail open at all times (tasks.md 3.3). Such a wait says
/// nothing about the agent: neither that it works nor that it lives. An agent that nothing can wake
/// waits in front instead, and that is what it does then.
fn keeps_wait(
    store: &Store,
    role: &str,
    terminal: &str,
    generation: u64,
) -> Result<bool, StoreError> {
    if !store
        .role(role)?
        .is_some_and(|role| open_wait::keeps(&role, false))
    {
        return Ok(false);
    }
    let adapter = store.claude_generation(terminal, generation)?;
    Ok(adapter.is_none_or(|adapter| {
        let notes = &adapter.binding.notes;
        !notes.contains(&AdapterNote::ManagedDialogue)
    }))
}

impl GenerationWaits {
    fn new(key: &GenerationKey) -> Self {
        Self {
            key: key.clone(),
            work: WorkWaits::default(),
            last_end: None,
        }
    }
}

struct TrackedRole {
    id: String,
    generation: Option<GenerationKey>,
    /// This is the wait for its mail that it keeps open.
    listens: bool,
}

impl TrackedRole {
    /// `mail`: the wait is for mail alone.
    fn of(store: &Store, caller: &Caller, mail: bool) -> Result<Option<Self>, TaskFault> {
        let Caller::Role {
            role_id,
            terminal_id,
            generation,
            ..
        } = caller
        else {
            return Ok(None);
        };
        // The authenticated call can reach registration after a relaunch.
        // Only the currently linked generation can replace the quiet entry.
        let current = store
            .live_generation(role_id)
            .map_err(|_| internal())?
            .filter(|(terminal, active)| terminal == terminal_id && active == generation);
        let listens =
            mail && keeps_wait(store, role_id, terminal_id, *generation).map_err(|_| internal())?;
        Ok(Some(Self {
            id: role_id.clone(),
            generation: current.map(|(terminal, generation)| GenerationKey {
                terminal,
                generation,
            }),
            listens,
        }))
    }
}

fn key(project: &str, holder: &TaskHolder) -> String {
    match holder {
        TaskHolder::Role { role_id } => role_id.clone(),
        TaskHolder::Cli { session } => format!("{project}/{session}"),
    }
}

impl Registry {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("mail waits poisoned")
    }

    /// Whether an open wait of this mailbox gets `message` at once.
    pub(crate) fn takes(&self, project: &str, holder: &TaskHolder, message: &TaskMail) -> bool {
        self.state()
            .main
            .get(&key(project, holder))
            .is_some_and(|main| {
                main.mail
                    || message.kind == TaskMailKind::Notice
                        && message
                            .task_id
                            .as_ref()
                            .is_some_and(|task| main.tasks.contains(task))
            })
    }

    /// Whether this generation of a role has a wait open that takes its mail (tasks.md 3.3). A
    /// wait of an ended generation stays here until its slice is over.
    pub(crate) fn takes_mail_now(&self, role: &str, terminal: &str, generation: u64) -> bool {
        self.takes_notice_now(role, terminal, generation, None)
    }

    /// A dispatch is a notice, so a wait for its task can receive it too.
    pub(crate) fn takes_notice_now(
        &self,
        role: &str,
        terminal: &str,
        generation: u64,
        task: Option<&str>,
    ) -> bool {
        self.state().main.get(role).is_some_and(|main| {
            (main.mail || task.is_some_and(|task| main.tasks.iter().any(|id| id == task)))
                && main.generation.as_ref().is_some_and(|waits| {
                    waits.terminal == terminal && waits.generation == generation
                })
        })
    }

    /// Returns once this generation has a wait open that takes its mail, or after `within`.
    pub(crate) async fn opens(&self, terminal: &str, generation: u64, within: Duration) {
        let open = || {
            let state = self.state();
            state.main.values().any(|main| {
                let key = main.generation.as_ref();
                main.mail
                    && key
                        .is_some_and(|key| key.terminal == terminal && key.generation == generation)
            })
        };
        let opened = async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if open() {
                    return;
                }
                changed.await;
            }
        };
        let _ = tokio::time::timeout(within, opened).await;
    }

    /// Reaping protects the whole role while any of its waits is open that is work of the agent.
    pub(crate) fn open_for_role(&self, role: &str) -> bool {
        self.state().open.contains_key(role)
    }

    /// The connections on which this tab has an open `event.wait`.
    pub(crate) fn calls(&self, terminal: &str, generation: u64) -> Vec<ConnectionId> {
        self.calls_of(terminal, generation, |_| true)
    }

    /// Those of them that the role keeps open for its mail.
    pub(crate) fn listening_calls(&self, terminal: &str, generation: u64) -> Vec<ConnectionId> {
        self.calls_of(terminal, generation, |call| call.listens)
    }

    fn calls_of(
        &self,
        terminal: &str,
        generation: u64,
        which: impl Fn(&OpenCall) -> bool,
    ) -> Vec<ConnectionId> {
        let state = self.state();
        let own = |key: &GenerationKey| key.terminal == terminal && key.generation == generation;
        let calls = state.calls.iter();
        calls
            .filter(|call| own(&call.key) && which(call))
            .map(|call| call.connection)
            .collect()
    }

    /// The waits of this generation that are work, and the end of its last wait of any kind.
    pub(crate) fn quiet_activity(
        &self,
        role: &str,
        terminal: &str,
        generation: u64,
    ) -> (WorkWaits, Option<Millis>) {
        self.state()
            .quiet
            .get(role)
            .filter(|waits| waits.key.terminal == terminal && waits.key.generation == generation)
            .map(|waits| (waits.work, waits.last_end))
            .unwrap_or_default()
    }

    /// An ordered stop answers every waiting call at once, from here: it
    /// waits for no waiter, and no waiter holds anything it needs.
    pub(crate) fn stop(&self) {
        let mut state = self.state();
        self.stopping.store(true, Ordering::Release);
        for (_, answer) in state.owed.drain() {
            answer(Err(Fault::ShuttingDown.into_error()));
        }
        drop(state);
        self.changed.notify_waiters();
    }

    /// Note that a wait has to be answered. `None`: the core is stopping and
    /// has answered it here.
    pub(crate) fn owe(&self, answer: Answer) -> Option<u64> {
        let mut state = self.state();
        if self.stopping.load(Ordering::Acquire) {
            answer(Err(Fault::ShuttingDown.into_error()));
            return None;
        }
        state.next += 1;
        let ticket = state.next;
        state.owed.insert(ticket, answer);
        Some(ticket)
    }

    /// Answer a wait that ended, unless an ordered stop did so already. Under
    /// the lock, so the stop cannot pass between the two.
    pub(crate) fn settle(&self, ticket: u64, finished: Finished) {
        let mut state = self.state();
        if let Some(answer) = state.owed.remove(&ticket) {
            answer(finished);
        }
    }

    fn register(
        &self,
        mailbox: Option<String>,
        role: Option<TrackedRole>,
        main: Option<(bool, Vec<String>)>,
    ) -> Result<Place, TaskFault> {
        let mut state = self.state();
        let mut place = Place {
            mailbox,
            role,
            main: None,
        };
        if let Some(mailbox) = &place.mailbox {
            match main {
                Some((mail, tasks)) => {
                    state.next += 1;
                    let id = state.next;
                    // A second main wait ends the first with `replaced`.
                    let generation = place.role.as_ref().and_then(|role| role.generation.clone());
                    state.main.insert(
                        mailbox.clone(),
                        Main {
                            id,
                            mail,
                            tasks,
                            generation,
                        },
                    );
                    place.main = Some(id);
                }
                None => {
                    let side = state.side.entry(mailbox.clone()).or_default();
                    if *side >= SIDE_WAITS {
                        return Err(Fault::TooManyRequests(SIDE_WAITS as u64).into_error());
                    }
                    *side += 1;
                }
            }
        }
        if let Some(role) = &place.role {
            state.start_role_wait(role);
        }
        drop(state);
        self.changed.notify_waiters();
        Ok(place)
    }
}

/// A wait's entry in the registry.
struct Place {
    mailbox: Option<String>,
    role: Option<TrackedRole>,
    main: Option<u64>,
}

impl Registry {
    fn replaced(&self, place: &Place) -> bool {
        match (&place.mailbox, place.main) {
            (Some(mailbox), Some(id)) => self
                .state()
                .main
                .get(mailbox)
                .is_none_or(|main| main.id != id),
            _ => false,
        }
    }

    fn leave(&self, place: &Place, clock: impl FnOnce() -> Millis) {
        let mut state = self.state();
        if let Some(mailbox) = &place.mailbox {
            match place.main {
                Some(id) => {
                    if state.main.get(mailbox).is_some_and(|main| main.id == id) {
                        state.main.remove(mailbox);
                    }
                }
                None => {
                    if let Some(side) = state.side.get_mut(mailbox) {
                        *side -= 1;
                        if *side == 0 {
                            state.side.remove(mailbox);
                        }
                    }
                }
            }
        }
        if let Some(role) = &place.role {
            state.end_role_wait(role, clock);
        }
    }
}

impl State {
    fn start_role_wait(&mut self, role: &TrackedRole) {
        if !role.listens {
            *self.open.entry(role.id.clone()).or_default() += 1;
        }
        if let Some(key) = &role.generation {
            let waits = self
                .quiet
                .entry(role.id.clone())
                .or_insert_with(|| GenerationWaits::new(key));
            if waits.key != *key {
                *waits = GenerationWaits::new(key);
            }
            waits.work.open += usize::from(!role.listens);
        }
    }

    fn end_role_wait(&mut self, role: &TrackedRole, clock: impl FnOnce() -> Millis) {
        if !role.listens
            && let Some(open) = self.open.get_mut(&role.id)
        {
            *open -= 1;
            if *open == 0 {
                self.open.remove(&role.id);
            }
        }
        if let Some(waits) = self.quiet.get_mut(&role.id)
            && role.generation.as_ref() == Some(&waits.key)
        {
            waits.last_end = Some(clock());
            if !role.listens {
                waits.work.open -= 1;
                waits.work.last_end = waits.last_end;
            }
        }
    }
}

/// Terminal and approval waits are work of the agent, and share the role's count with event waits.
pub(crate) struct RoleWait {
    service: Arc<Service>,
    role: TrackedRole,
}

impl RoleWait {
    /// The caller holds the store lock so registration cannot cross a reap's rest fence.
    pub(crate) fn track(
        service: &Arc<Service>,
        store: &Store,
        caller: &Caller,
    ) -> Result<Option<Self>, TaskFault> {
        let Some(role) = TrackedRole::of(store, caller, false)? else {
            return Ok(None);
        };
        service.mail.waits.state().start_role_wait(&role);
        Ok(Some(Self {
            service: service.clone(),
            role,
        }))
    }
}

impl Drop for RoleWait {
    fn drop(&mut self) {
        self.service
            .mail
            .waits
            .state()
            .end_role_wait(&self.role, now);
    }
}

/// An `event.wait` of a role's tab, kept while it is open.
struct Call<'a> {
    waits: &'a Registry,
    call: OpenCall,
}

impl<'a> Call<'a> {
    fn open(waits: &'a Registry, place: Option<&Place>, connection: ConnectionId) -> Option<Self> {
        let role = place?.role.as_ref()?;
        let call = OpenCall {
            key: role.generation.clone()?,
            connection,
            listens: role.listens,
        };
        waits.state().calls.push(call.clone());
        Some(Self { waits, call })
    }
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut state = self.waits.state();
        if let Some(at) = state.calls.iter().position(|call| *call == self.call) {
            state.calls.swap_remove(at);
        }
    }
}

enum Condition {
    Mail,
    Task(String),
    Delivered(String),
}

pub(crate) struct EventWait {
    service: Arc<Service>,
    reader: Option<Reader>,
    conditions: Vec<(u64, Condition)>,
    ci: ci_receipts::CiWait,
    deadline: Instant,
    /// When the caller itself stops waiting, which begins a turn of its agent.
    end: Option<Instant>,
    /// A single look, as with `--timeout 0`. It asks no client.
    looks: bool,
    /// It asks for nothing but the delivery of the agent's own messages.
    confirms: bool,
    place: Option<Place>,
    _slot: WaitSlot,
}

impl Drop for EventWait {
    fn drop(&mut self) {
        self.leave(now);
    }
}

impl EventWait {
    /// Whether this is the wait for its mail that a role keeps open.
    pub(crate) fn listens(&self) -> bool {
        let role = self.place.as_ref().and_then(|place| place.role.as_ref());
        role.is_some_and(|role| role.listens)
    }

    /// The terminal and the generation of the role that waits.
    pub(crate) fn tab(&self) -> Option<(String, u64)> {
        let key = self.place.as_ref()?.role.as_ref()?.generation.as_ref()?;
        Some((key.terminal.clone(), key.generation))
    }

    pub(super) fn leave(&mut self, clock: impl FnOnce() -> Millis) {
        if let Some(place) = self.place.take() {
            self.service.mail.waits.leave(&place, clock);
        }
    }
}

pub(crate) fn prepare(
    service: &Arc<Service>,
    caller: &Caller,
    args: &EventWaitArgs,
) -> Result<EventWait, TaskFault> {
    const OP: &str = "event.wait";
    let begun = Instant::now();
    let deadline = begun + Duration::from_millis(args.wait_ms);
    let end = (args.ends_in_ms).map(|ms| deadline.min(begun + Duration::from_millis(ms)));
    // The request's scope allowed each target already.
    let ci = ci_receipts::prepare_wait(service, &Caller::Owner, args)?;
    let store = service.store_handle().ok_or_else(internal)?;
    let store = store.lock().expect("store poisoned");
    let needs_mailbox = args
        .r#for
        .iter()
        .any(|target| matches!(target, TaskWaitFor::Mail | TaskWaitFor::Task { .. }));
    let reader = match Reader::of(&store, caller, OP) {
        Ok(reader) => Some(reader),
        Err(error) if needs_mailbox => return Err(error),
        Err(_) => None,
    };
    if let Some(reader) = &reader
        && super::is_solo(&store, &reader.project_id)?
        && args
            .r#for
            .iter()
            .any(|target| !matches!(target, TaskWaitFor::Mail))
    {
        return Err(super::team_required());
    }
    let mut conditions = Vec::new();
    let mut mail = false;
    let mut tasks = Vec::new();
    for (index, target) in args.r#for.iter().enumerate() {
        let condition = match target {
            TaskWaitFor::Mail => {
                mail = true;
                Condition::Mail
            }
            TaskWaitFor::Task { task_id } => {
                let task = record::find(
                    &store,
                    caller,
                    OP,
                    &TaskRef::Id {
                        task_id: task_id.clone(),
                    },
                )?;
                if reader
                    .as_ref()
                    .is_none_or(|reader| reader.project_id != task.summary.project_id)
                {
                    return Err(super::denied(caller, OP, "outside_scope"));
                }
                tasks.push(task_id.clone());
                Condition::Task(task_id.clone())
            }
            TaskWaitFor::Delivered { message_id } => {
                let message = store
                    .mail(message_id)
                    .map_err(|_| internal())?
                    .ok_or_else(|| super::missing(caller, OP, "message", message_id))?;
                super::project(&store, caller, OP, &message.project_id)?;
                Condition::Delivered(message_id.clone())
            }
            TaskWaitFor::Ci { .. } => continue,
        };
        conditions.push((index as u64, condition));
    }
    let slot = service.pty.wait_slot()?;
    let mail_alone = (args.r#for.iter()).all(|target| matches!(target, TaskWaitFor::Mail));
    let confirms = (args.r#for.iter()).all(|on| matches!(on, TaskWaitFor::Delivered { .. }));
    let role = TrackedRole::of(&store, caller, mail_alone)?;
    let place = service.mail.waits.register(
        reader
            .as_ref()
            .map(|reader| key(&reader.project_id, &reader.holder)),
        role,
        (mail || !tasks.is_empty()).then_some((mail, tasks)),
    )?;
    Ok(EventWait {
        service: service.clone(),
        reader,
        conditions,
        ci,
        deadline,
        end,
        looks: args.wait_ms == 0 && args.ends_in_ms.is_none(),
        confirms,
        place: Some(place),
        _slot: slot,
    })
}

impl EventWait {
    pub(crate) async fn finish(self, connection: ConnectionId) -> Finished {
        let waits = &self.service.mail.waits;
        let _call = Call::open(waits, self.place.as_ref(), connection);
        loop {
            let changed = waits.changed.notified();
            let read = self.service.ci_receipts.updated().notified();
            tokio::pin!(changed, read);
            changed.as_mut().enable();
            read.as_mut().enable();
            if waits.stopping.load(Ordering::Acquire) || !self.service.hub.is_open(connection) {
                return Err(Fault::ShuttingDown.into_error());
            }
            // Held only for this look: an open wait keeps no store open.
            {
                let store = self.service.store_handle().ok_or_else(internal)?;
                let store = store.lock().expect("store poisoned");
                if let Some(finished) = self.look(&store)? {
                    return Ok(finished);
                }
            }
            let at = Instant::now();
            let next = self.end.filter(|end| at < *end).unwrap_or(self.deadline);
            tokio::select! {
                _ = changed => {}
                _ = read => {}
                _ = sleep_until(next.min(at + LOOK_AGAIN)) => {}
            }
        }
    }

    /// The answers of the person that this wait may bring while the rest waits.
    fn answers(
        &self,
        store: &Store,
        skipped: &[String],
        all_mail: bool,
        tasks: &[&str],
    ) -> Result<Vec<TaskMail>, TaskFault> {
        let Some((terminal, generation)) = self.tab() else {
            return Ok(Vec::new());
        };
        let pty = &self.service.pty;
        let answers = pty.answers_let_through(&self.service, store, (&terminal, generation));
        let mut found = Vec::new();
        for id in answers.iter().filter(|id| !skipped.contains(id)) {
            let answer = store.mail(id).map_err(|_| internal())?;
            found.extend(answer.filter(|answer| {
                all_mail || (answer.task_id.as_deref()).is_some_and(|task| tasks.contains(&task))
            }));
        }
        Ok(found)
    }

    fn look(
        &self,
        store: &Store,
    ) -> Result<Option<(EventWaitResult, Option<Delivery>)>, TaskFault> {
        let answer = |state, met, messages| EventWaitResult {
            state,
            met,
            messages,
            note: None,
            held: None,
            now: timestamp(now()),
        };
        if self
            .place
            .as_ref()
            .is_some_and(|place| self.service.mail.waits.replaced(place))
        {
            let replaced = answer(EventWaitResultState::Replaced, Vec::new(), Vec::new());
            return Ok(Some((replaced, None)));
        }
        let mut met = self.ci.met(store)?;
        // A result this answer carries does not come again as a notice: its
        // notice is left out here and consumed once the answer is written.
        let receipts: Vec<String> = met
            .iter()
            .filter_map(|item| item.ci.as_ref())
            .flat_map(|ci| ci.receipts.iter().map(|receipt| receipt.id.clone()))
            .collect();
        // Nor does what another answer holds.
        let mut skipped = Vec::new();
        if let Some(reader) = &self.reader {
            let inbox = reader.inbox(None);
            skipped = self
                .service
                .mail
                .claims
                .held(store, inbox)
                .map_err(|_| internal())?;
            if !receipts.is_empty() {
                skipped.extend(
                    store
                        .mail_ci_notices(inbox, &receipts)
                        .map_err(|_| internal())?,
                );
            }
        }
        let unread = |task: Option<&str>, limit: u64| -> Result<Vec<TaskMail>, TaskFault> {
            let Some(reader) = &self.reader else {
                return Ok(Vec::new());
            };
            store
                .mail_open(reader.inbox(task), true, limit, &skipped)
                .map_err(|_| internal())
        };
        let mut all_mail = false;
        let mut tasks = Vec::new();
        for (index, condition) in &self.conditions {
            let mut message = None;
            let holds = match condition {
                Condition::Mail => {
                    let holds = !unread(None, 1)?.is_empty();
                    all_mail |= holds;
                    holds
                }
                Condition::Task(task) => {
                    let holds = match &self.reader {
                        Some(reader) => store
                            .mail_has_unread_notice(reader.inbox(Some(task)), &skipped)
                            .map_err(|_| internal())?,
                        None => false,
                    };
                    if holds {
                        tasks.push(task.as_str());
                    }
                    holds
                }
                Condition::Delivered(id) => {
                    message = store
                        .mail(id)
                        .map_err(|_| internal())?
                        .filter(|message| message.delivery.state != TaskMailDeliveryState::Queued);
                    if let Some(message) = &mut message {
                        mail::shows_its_way(&self.service, store, message);
                    }
                    message.is_some()
                }
            };
            if holds {
                met.push(EventWaitResultMetItem {
                    index: *index,
                    ci: None,
                    message,
                });
            }
        }
        let at = Instant::now();
        let over = at >= self.deadline;
        let ends = self.end.is_some_and(|end| at >= end);
        if met.is_empty() && !over && !ends {
            return Ok(None);
        }
        // Its end begins a turn, and once another payer has come the core holds it back until a person
        // lets the agent go on (accounts.md 1.7). Nothing is taken from the mailbox, so all of it comes later.
        let held = self.tab().is_some_and(|(terminal, generation)| {
            let tab = (terminal.as_str(), generation);
            let pty = &self.service.pty;
            if pty.linked_key_holds(store, tab) {
                return true;
            }
            // The word that a message has come belongs to the command that sent it. It begins a turn
            // only where that one is over.
            if self.confirms && pty.turn_runs(store, tab) {
                return false;
            }
            let ends = ends || !met.is_empty() && !self.looks;
            !pty.wait_may_end(&self.service, store, tab, ends)
        });
        // The person's own answer can go where they read what is not known. All else waits.
        let answers = if held {
            self.answers(store, &skipped, all_mail, &tasks)?
        } else {
            Vec::new()
        };
        if held && answers.is_empty() {
            let mut later = answer(EventWaitResultState::Timeout, Vec::new(), Vec::new());
            later.held = Some(true);
            return Ok(over.then_some((later, None)));
        }
        let mut receipts = receipts;
        if held {
            receipts.clear();
            met.retain(|item| {
                let on = self
                    .conditions
                    .iter()
                    .find(|(index, _)| *index == item.index);
                on.is_some_and(|(_, on)| match on {
                    Condition::Mail => true,
                    Condition::Task(task) => {
                        (answers.iter()).any(|answer| answer.task_id.as_ref() == Some(task))
                    }
                    Condition::Delivered(_) => false,
                })
            });
        }
        met.sort_by_key(|item| item.index);
        let mut messages = Vec::new();
        let mut delivery = None;
        if let Some(reader) = &self.reader {
            let found = if held {
                answers
            } else if all_mail {
                unread(None, MESSAGES)?
            } else {
                let mut found = Vec::new();
                for task in tasks {
                    found.extend(unread(Some(task), MESSAGES)?);
                }
                // A task named twice carries its messages once, oldest first.
                found.sort_by(|a, b| a.id.cmp(&b.id));
                found.dedup_by(|a, b| a.id == b.id);
                found.truncate(MESSAGES as usize);
                found
            };
            if !found.is_empty() || !receipts.is_empty() {
                let (found, record) = reader.answer(&self.service, store, found, receipts)?;
                messages = found;
                delivery = Some(record);
            }
        }
        let state = if met.is_empty() {
            EventWaitResultState::Timeout
        } else {
            EventWaitResultState::Met
        };
        Ok(Some((answer(state, met, messages), delivery)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::wire::common::ErrorCode;

    /// No waiter runs here, so only `stop` can have sent the answer.
    #[test]
    fn the_ordered_stop_sends_the_answers_itself() {
        let waits = Registry::default();
        let (send, sent) = mpsc::channel();
        let answer = || -> Answer {
            let send = send.clone();
            Box::new(move |finished| {
                send.send(finished.err().map(|fault| fault.code)).unwrap();
            })
        };
        let ticket = waits.owe(answer()).expect("the core is running");
        waits.stop();
        assert_eq!(sent.try_recv(), Ok(Some(ErrorCode::ShuttingDown)));
        // The waiter that ends later finds nothing to answer.
        waits.settle(ticket, Err(internal()));
        assert!(sent.try_recv().is_err());
        assert!(waits.owe(answer()).is_none());
        assert_eq!(sent.try_recv(), Ok(Some(ErrorCode::ShuttingDown)));
    }
}
