//! The per-instance journal and the ordered outboxes of connected clients.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use serde::Serialize;
use tokio::sync::Notify;

use crate::{
    ipc::Fault,
    wire::{
        accounts::AccountMoveBlocked,
        common::{Cursor, ErrorCode, Seq, Topic},
        envelope::{EventTag, Failure, Success},
        events::{
            Lagged, NoticeName, StreamData, StreamEvent, SubscriptionData, SubscriptionNotice,
        },
        session::{Limits, SubscribeArgs, SubscribeResult, SubscriptionSnapshot},
        terminals::{LateWaits, Terminal},
    },
};

pub(crate) type ConnectionId = u64;

pub(crate) struct Hub {
    epoch: String,
    limits: Limits,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    head: Seq,
    floor: Seq,
    journal: VecDeque<Entry>,
    next_connection: ConnectionId,
    connections: BTreeMap<ConnectionId, Outbox>,
    // The last journaled view of each tab still at a vendor-limit stop.
    stopped_limits: BTreeMap<String, StoppedLimitView>,
}

#[derive(PartialEq, Eq)]
struct StoppedLimitView {
    generation: u64,
    answer: Option<bool>,
    block: Option<AccountMoveBlocked>,
}

impl StoppedLimitView {
    fn of(terminal: &Terminal) -> Option<Self> {
        terminal.stopped_at_vendor_limit().then(|| Self {
            generation: terminal.generation,
            answer: terminal.limit_goes_on,
            block: terminal.account_move_blocked.clone(),
        })
    }
}

#[cfg_attr(test, derive(Clone))]
struct Entry {
    ev: Seq,
    at: Instant,
    topic: Topic,
    project: Option<String>,
    data: SubscriptionData,
}

struct Subscription {
    agents: bool,
    accounts: bool,
    account_profile_recovery: bool,
    window_close: bool,
    late_waits: LateWaits,
    create_project: bool,
    control: bool,
    tasks: bool,
    owner_pages: bool,
    worktree_cleanup: bool,
    project_branches: bool,
    topics: Vec<Topic>,
    project: Option<String>,
    written: Seq,
    pending: usize,
    // What this window received before the first journal event for each stopped tab.
    stopped_limits_in_snapshot: BTreeMap<String, StoppedLimitView>,
}

impl Subscription {
    fn matches(&self, entry: &Entry) -> bool {
        let project_scoped = matches!(
            entry.topic,
            Topic::Worktrees
                | Topic::Terminals
                | Topic::Roles
                | Topic::Usage
                | Topic::Control
                | Topic::Tasks
                | Topic::OwnerPages
        ) || matches!(
            &entry.data,
            SubscriptionData::ProjectCiUpdated { .. }
                | SubscriptionData::ProjectBranchesUpdated { .. }
        );
        self.topics.contains(&entry.topic)
            && (self.control || entry.topic != Topic::Control)
            && (self.tasks
                || (entry.topic != Topic::Tasks
                    && !matches!(&entry.data,
                        SubscriptionData::OperationUpdated { operation } if crate::wire::tasks::OPS.contains(&operation.op.as_str())
                    )))
            && (self.accounts
                || !matches!(&entry.data,
                    SubscriptionData::OperationUpdated { operation } if crate::wire::accounts::OPS.contains(&operation.op.as_str())
                ))
            && (self.account_profile_recovery
                || !matches!(&entry.data,
                    SubscriptionData::OperationUpdated { operation } if crate::wire::accounts::PROFILE_RECOVERY_OPS.contains(&operation.op.as_str())
                ))
            && (self.agents
                || !matches!(&entry.data,
                    SubscriptionData::OperationUpdated { operation } if crate::wire::agents::OPS.contains(&operation.op.as_str())
                ))
            && (self.agents || !matches!(&entry.data, SubscriptionData::TerminalDialogueUpdated(_)))
            && (self.create_project
                || (!matches!(
                    &entry.data,
                    SubscriptionData::ProjectCreationAdded { .. }
                        | SubscriptionData::ProjectCreationUpdated { .. }
                        | SubscriptionData::ProjectCreationRemoved { .. }
                ) && !matches!(&entry.data,
                    SubscriptionData::OperationUpdated { operation } if crate::wire::projects::CREATE_OPS.contains(&operation.op.as_str())
                )))
            && (self.worktree_cleanup
                || !matches!(&entry.data, SubscriptionData::WorktreeCleanupPassed { .. }))
            && (self.project_branches
                || !matches!(&entry.data, SubscriptionData::ProjectBranchesUpdated { .. }))
            && (!project_scoped || self.project.is_none() || self.project == entry.project)
    }
}

#[derive(Default)]
struct Outbox {
    agents: bool,
    accounts: bool,
    account_profile_recovery: bool,
    window_close: bool,
    late_waits: LateWaits,
    /// The connection negotiated feature `create_project` (projects.md 2).
    create_project: bool,
    control: bool,
    local_owner: bool,
    tasks: bool,
    owner_pages: bool,
    worktree_cleanup: bool,
    project_branches: bool,
    /// The connection negotiated feature `size-owner` (core-ipc 4.5.6).
    size_owner: bool,
    /// A later connection of the same phone took this one's place (core-ipc 4.8).
    replaced_by: Option<ConnectionId>,
    notify: Arc<Notify>,
    abort_write: Arc<Notify>,
    next_stream: u32,
    queue: VecDeque<Output>,
    bytes: usize,
    writing: usize,
    closing: bool,
    inflight: HashSet<u32>,
    next_sub: u32,
    subscriptions: BTreeMap<u32, Subscription>,
    #[cfg(test)]
    probe_limit: Option<(u32, String, Entry)>,
    #[cfg(test)]
    probe_held_limit: Option<(u32, Entry)>,
    #[cfg(test)]
    probe_late_limit: Option<(u32, Entry, Option<Instant>)>,
}

pub(crate) enum Output {
    Response {
        id: u32,
        text: String,
        /// What the answer changes once it is written to its connection.
        written: Option<Written>,
    },
    Event {
        sub: u32,
        ev: Option<Seq>,
        text: String,
    },
    Stream {
        stream: u32,
        text: String,
    },
    Binary {
        stream: u32,
        data: Vec<u8>,
    },
    Close(Fault),
}

/// Run by the connection's writer after its frame was written, and dropped with
/// a frame that was not.
pub(crate) type Written = Box<dyn FnOnce() + Send + Sync>;

pub(crate) enum RequestSlot {
    Tracked,
    Full,
    Duplicate,
    Closed,
}

impl Output {
    pub(crate) fn take_written(&mut self) -> Option<Written> {
        match self {
            Self::Response { written, .. } => written.take(),
            _ => None,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Binary { data, .. } => data.len(),
            _ => self.text().map_or(0, str::len),
        }
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Response { text, .. } | Self::Event { text, .. } | Self::Stream { text, .. } => {
                Some(text)
            }
            Self::Binary { .. } | Self::Close(_) => None,
        }
    }
}

impl Hub {
    pub(crate) fn new(epoch: String, limits: Limits) -> Self {
        Self {
            epoch,
            limits,
            state: Mutex::new(State::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("event hub poisoned")
    }

    pub(crate) fn has_subscribers(&self, topic: Topic) -> bool {
        self.lock().connections.values().any(|outbox| {
            !outbox.closing
                && outbox
                    .subscriptions
                    .values()
                    .any(|subscription| subscription.topics.contains(&topic))
        })
    }

    #[cfg(test)]
    pub(crate) fn attach(&self) -> (ConnectionId, Arc<Notify>) {
        self.attach_with_features(false, false)
    }

    pub(crate) fn attach_with_features(
        &self,
        agents: bool,
        accounts: bool,
    ) -> (ConnectionId, Arc<Notify>) {
        let mut state = self.lock();
        let id = state.next_connection;
        state.next_connection += 1;
        let outbox = state.connections.entry(id).or_default();
        outbox.agents = agents;
        outbox.accounts = accounts;
        (id, outbox.notify.clone())
    }

    /// Marks the connection as one that negotiated `size-owner`.
    pub(crate) fn enable_size_owner(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.size_owner = true;
        }
    }

    pub(crate) fn enable_profile_recovery(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.account_profile_recovery = true;
        }
    }

    pub(crate) fn enable_window_close(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.window_close = true;
        }
    }

    /// Which of the later reasons of a wait this connection knows (waiting.md 2).
    pub(crate) fn enable_late_waits(&self, id: ConnectionId, known: LateWaits) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.late_waits = known;
        }
    }

    /// Marks the connection as one that negotiated `create_project`.
    pub(crate) fn enable_create_project(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.create_project = true;
        }
    }

    pub(crate) fn enable_control(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.control = true;
        }
    }

    pub(crate) fn enable_local_owner(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.local_owner = true;
        }
    }

    pub(crate) fn enable_tasks(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.tasks = true;
        }
    }

    pub(crate) fn enable_owner_pages(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.owner_pages = true;
        }
    }

    pub(crate) fn enable_worktree_cleanup(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.worktree_cleanup = true;
        }
    }

    pub(crate) fn enable_project_branches(&self, id: ConnectionId) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.project_branches = true;
        }
    }

    pub(crate) fn has_size_owner(&self, id: ConnectionId) -> bool {
        self.lock()
            .connections
            .get(&id)
            .is_some_and(|outbox| outbox.size_owner)
    }

    /// The connection exists and is not closing.
    pub(crate) fn is_open(&self, id: ConnectionId) -> bool {
        self.lock()
            .connections
            .get(&id)
            .is_some_and(|outbox| !outbox.closing)
    }

    /// Marks `older` as connections whose place `by` has taken. They stay open.
    pub(crate) fn replace(&self, older: &[ConnectionId], by: ConnectionId) {
        let mut state = self.lock();
        for id in older {
            if let Some(outbox) = state.connections.get_mut(id) {
                outbox.replaced_by = Some(by);
            }
        }
    }

    pub(crate) fn is_replaced_by(&self, id: ConnectionId, by: ConnectionId) -> bool {
        self.lock()
            .connections
            .get(&id)
            .is_some_and(|outbox| outbox.replaced_by == Some(by))
    }

    /// Closes the connections whose place `by` still has. One that a later connection has
    /// replaced meanwhile is that one's to close: its terminals may still pass their size on.
    pub(crate) fn close_replaced_by(&self, by: ConnectionId) {
        for outbox in self.lock().connections.values_mut() {
            if outbox.replaced_by == Some(by) {
                outbox.close(Fault::SlowConsumer, true);
            }
        }
    }

    pub(crate) fn write_abort(&self, id: ConnectionId) -> Arc<Notify> {
        self.lock().connections[&id].abort_write.clone()
    }

    pub(crate) fn allocate_stream(&self, id: ConnectionId) -> Option<u32> {
        let mut state = self.lock();
        let outbox = state
            .connections
            .get_mut(&id)
            .filter(|outbox| !outbox.closing)?;
        outbox.next_stream = outbox.next_stream.checked_add(1)?;
        Some(outbox.next_stream)
    }

    pub(crate) fn stream_event(&self, id: ConnectionId, stream: u32, event: StreamData) {
        let text = encode(&StreamEvent {
            t: EventTag::Evt,
            stream,
            event,
        });
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.push(Output::Stream { stream, text }, &self.limits);
        }
    }

    pub(crate) fn stream_binary(&self, id: ConnectionId, stream: u32, data: Vec<u8>) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.push(Output::Binary { stream, data }, &self.limits);
        }
    }

    pub(crate) fn discard_stream(&self, id: ConnectionId, stream: u32) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.queue.retain(|item| {
                if matches!(item,
                    Output::Stream { stream: queued, .. } | Output::Binary { stream: queued, .. }
                    if *queued == stream)
                {
                    outbox.bytes -= item.len();
                    false
                } else {
                    true
                }
            });
        }
    }

    pub(crate) fn detach(&self, id: ConnectionId) {
        self.lock().connections.remove(&id);
    }

    pub(crate) fn begin_request(&self, id: ConnectionId, request: u32) -> RequestSlot {
        let mut state = self.lock();
        let Some(outbox) = state
            .connections
            .get_mut(&id)
            .filter(|outbox| !outbox.closing)
        else {
            return RequestSlot::Closed;
        };
        if outbox.inflight.contains(&request) {
            return RequestSlot::Duplicate;
        }
        let full = outbox.inflight.len() as u64 >= self.limits.max_inflight;
        outbox.inflight.insert(request);
        if full {
            RequestSlot::Full
        } else {
            RequestSlot::Tracked
        }
    }

    pub(crate) fn finish_write(&self, id: ConnectionId, output: &Output) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.writing = 0;
            if let Output::Response { id: request, .. } = output {
                outbox.inflight.remove(request);
            }
        }
    }

    pub(crate) fn next(&self, id: ConnectionId) -> Option<Output> {
        let mut state = self.lock();
        let outbox = state.connections.get_mut(&id)?;
        let output = outbox.queue.pop_front()?;
        outbox.writing = output.len();
        outbox.bytes -= outbox.writing;
        // Each connection has one writer. This frame precedes any notice queued
        // after this point, or the writer fails and the connection ends.
        if let Output::Event {
            sub, ev: Some(ev), ..
        } = &output
            && let Some(subscription) = outbox.subscriptions.get_mut(sub)
        {
            subscription.written = *ev;
            subscription.pending -= 1;
        }
        Some(output)
    }

    /// The number of the last event.
    pub(crate) fn head(&self) -> Seq {
        self.lock().head
    }

    pub(crate) fn respond<T: Serialize>(
        &self,
        connection: ConnectionId,
        id: u32,
        frame: impl FnOnce(Seq) -> T,
    ) -> bool {
        self.respond_then(connection, id, frame, None)
    }

    /// `respond` with what the answer commits once it is written. An answer
    /// that is too large, or never sent, commits nothing.
    pub(crate) fn respond_then<T: Serialize>(
        &self,
        connection: ConnectionId,
        id: u32,
        frame: impl FnOnce(Seq) -> T,
        mut written: Option<Written>,
    ) -> bool {
        let mut state = self.lock();
        let ev = state.head;
        let frame = frame(ev);
        let Some(outbox) = state.connections.get_mut(&connection) else {
            return false;
        };
        let mut text = encode(&frame);
        let too_large = text.len() as u64 > self.limits.max_frame_bytes;
        if too_large {
            written = None;
            text = encode(&response_failure(
                id,
                ev,
                Fault::ResponseTooLarge(self.limits.max_frame_bytes),
            ));
        }
        #[cfg(test)]
        match outbox.probe_late_limit.as_ref().map(|(_, _, due)| *due) {
            Some(None) => {
                outbox.probe_late_limit.as_mut().unwrap().2 =
                    Some(Instant::now() + Duration::from_millis(50));
                eprintln!("ADE1071 armed third update after the final event before response {id}");
            }
            Some(Some(due)) if Instant::now() >= due => {
                let (sub, entry, _) = outbox.probe_late_limit.take().unwrap();
                eprintln!("ADE1071 released late third update before response {id}");
                outbox.event(sub, &entry, &self.epoch, &self.limits);
            }
            _ => {}
        }
        outbox.push(Output::Response { id, text, written }, &self.limits);
        #[cfg(test)]
        if let Some((sub, entry)) = outbox.probe_held_limit.take() {
            eprintln!("ADE1071 released update {} after response {id}", entry.ev);
            outbox.event(sub, &entry, &self.epoch, &self.limits);
        }
        too_large
    }

    pub(crate) fn close(&self, id: ConnectionId, fault: Fault) {
        if let Some(outbox) = self.lock().connections.get_mut(&id) {
            outbox.close(fault, true);
        }
    }

    pub(crate) fn shutdown(&self) {
        for outbox in self.lock().connections.values_mut() {
            outbox.close(Fault::ShuttingDown, false);
        }
    }

    fn evict(&self, state: &mut State, now: Instant) {
        let age = Duration::from_millis(self.limits.journal_ms);
        while state.journal.front().is_some_and(|entry| {
            state.journal.len() as u64 > self.limits.journal_events
                || now.duration_since(entry.at) >= age
        }) {
            state.floor = state.journal.pop_front().expect("journal head exists").ev;
        }
    }

    /// Publish after the corresponding store transaction commits. Project
    /// identity is supplied for terminal exit/removal events that only carry an id.
    #[cfg_attr(test, track_caller)]
    pub(crate) fn publish(&self, data: SubscriptionData, project: Option<String>) {
        self.publish_event(data, project, false);
    }

    #[cfg_attr(test, track_caller)]
    pub(crate) fn publish_if_limit_changed(&self, terminal: Terminal) -> bool {
        self.publish_event(SubscriptionData::TerminalUpdated { terminal }, None, true)
    }

    #[cfg_attr(test, track_caller)]
    fn publish_event(
        &self,
        data: SubscriptionData,
        project: Option<String>,
        only_limit_change: bool,
    ) -> bool {
        use SubscriptionData::*;
        let (topic, project) = match &data {
            OperationUpdated { operation } if crate::ipc::is_internal(&operation.op) => {
                return false;
            }
            CoreUpdated(_) => (Topic::Core, None),
            MachineLoadUpdated(_) => (Topic::Machine, None),
            ProjectAdded { .. }
            | ProjectUpdated { .. }
            | ProjectRemoved { .. }
            | ProjectCreationAdded { .. }
            | ProjectCreationUpdated { .. }
            | ProjectCreationRemoved { .. } => (Topic::Projects, None),
            ProjectCiUpdated { project_id, .. } => (Topic::Projects, Some(project_id.clone())),
            ProjectBranchesUpdated { project_id, .. } => {
                (Topic::Projects, Some(project_id.clone()))
            }
            WorktreeAdded { worktree } | WorktreeUpdated { worktree } => {
                (Topic::Worktrees, Some(worktree.project_id.clone()))
            }
            WorktreeRemoved { project_id, .. } | WorktreeCleanupPassed { project_id, .. } => {
                (Topic::Worktrees, Some(project_id.clone()))
            }
            TerminalAdded { terminal } | TerminalUpdated { terminal } => {
                (Topic::Terminals, terminal.project_id.clone())
            }
            TerminalExited { .. } | TerminalRemoved { .. } | TerminalDialogueUpdated(_) => {
                (Topic::Terminals, project)
            }
            OperationUpdated { .. } => (Topic::Operations, None),
            RoleAdded { role } | RoleUpdated { role } => {
                (Topic::Roles, Some(role.project_id.clone()))
            }
            RoleRemoved { project_id, .. } => (Topic::Roles, Some(project_id.clone())),
            ControlApprovalUpdated(data) => (Topic::Control, data.approval.project_id.clone()),
            ControlSessionUpdated(data) => (Topic::Control, Some(data.session.project_id.clone())),
            UsageChanged(data) => (Topic::Usage, Some(data.project_id.clone())),
            TaskUpdated(data) => (Topic::Tasks, Some(data.task.project_id.clone())),
            SprintChanged { project_id, .. }
            | SprintMembershipChanged { project_id }
            | StrictnessUpdated { project_id } => (Topic::Tasks, Some(project_id.clone())),
            OwnerPagesChanged { project_id, .. } => (Topic::OwnerPages, Some(project_id.clone())),
            MailUpdated(data) => (Topic::Tasks, Some(data.message.project_id.clone())),
            AccountAdded { .. }
            | AccountUpdated { .. }
            | AccountClientVersionUpdated { .. }
            | AccountRemoved { .. }
            | AccountProjectUpdated { .. }
            | AccountInstallUpdated { .. }
            | AccountMoveUpdated { .. }
            | AccountMoveBlocked { .. }
            | AccountProjectionUpdated { .. } => (Topic::Accounts, None),
        };
        let mut state = self.lock();
        let now = Instant::now();
        let entry = Entry {
            ev: state.head + 1,
            at: now,
            topic,
            project,
            data,
        };
        let (id, next) = match &entry.data {
            TerminalAdded { terminal } | TerminalUpdated { terminal } => {
                (Some(terminal.id.as_str()), StoppedLimitView::of(terminal))
            }
            TerminalRemoved { terminal_id } => (Some(terminal_id.as_str()), None),
            _ => (None, None),
        };
        let last = id.and_then(|id| state.stopped_limits.get(id));
        if only_limit_change {
            let id = id.expect("a limit update has a terminal");
            let mut matching = state
                .connections
                .values()
                .flat_map(|outbox| outbox.subscriptions.values())
                .filter(|filter| filter.matches(&entry))
                .peekable();
            if (last.is_some() || matching.peek().is_some())
                && (last.is_none() || last == next.as_ref())
                && matching.all(|filter| {
                    filter.stopped_limits_in_snapshot.get(id).or(last) == next.as_ref()
                })
            {
                return false;
            }
        }
        let last = id.and_then(|id| state.stopped_limits.remove(id));
        for outbox in state.connections.values_mut() {
            let matches: Vec<_> = outbox
                .subscriptions
                .iter_mut()
                .filter_map(|(&sub, filter)| {
                    let snapshot = id.and_then(|id| filter.stopped_limits_in_snapshot.remove(id));
                    (filter.matches(&entry)
                        && (!only_limit_change
                            || snapshot.as_ref().or(last.as_ref()) != next.as_ref()))
                    .then_some(sub)
                })
                .collect();
            for sub in matches {
                #[cfg(test)]
                if only_limit_change
                    && let TerminalUpdated { terminal } = &entry.data
                    && terminal.limit_goes_on == Some(true)
                    && terminal.account_move_blocked.as_ref().is_some_and(|block| {
                        block
                            .skipped
                            .iter()
                            .any(|skip| skip.client_version.is_some())
                    })
                    && outbox
                        .probe_limit
                        .as_ref()
                        .is_some_and(|(target, _, _)| *target == sub)
                    && let Some((_, mode, earlier)) = outbox.probe_limit.take()
                {
                    eprintln!("ADE1071 forwarding update {} in {mode} order", entry.ev);
                    match mode.as_str() {
                        "read-first" => {
                            outbox.probe_held_limit = Some((sub, entry.clone()));
                            continue;
                        }
                        "duplicate" => {
                            let mut repeated = entry.clone();
                            repeated.data = earlier.data;
                            outbox.event(sub, &repeated, &self.epoch, &self.limits);
                            continue;
                        }
                        "no-successor" => {
                            let mut missing = entry.clone();
                            if let TerminalUpdated { terminal } = &mut missing.data
                                && let Some(block) = &mut terminal.account_move_blocked
                            {
                                block.skipped.retain(|skip| skip.client_version.is_none());
                            }
                            outbox.event(sub, &missing, &self.epoch, &self.limits);
                            continue;
                        }
                        "drop-final" => continue,
                        "late-third" => {
                            outbox.probe_late_limit = Some((sub, entry.clone(), None));
                        }
                        "third-update" => {
                            outbox.event(sub, &entry, &self.epoch, &self.limits);
                        }
                        _ => {}
                    }
                }
                outbox.event(sub, &entry, &self.epoch, &self.limits);
            }
        }
        if let (Some(id), Some(next)) = (id, next) {
            state.stopped_limits.insert(id.into(), next);
        }
        #[cfg(test)]
        if let TerminalUpdated { terminal } = &entry.data
            && std::env::var_os("ADE_1071_TRACE").is_some()
        {
            let caller = std::panic::Location::caller();
            eprintln!(
                "ADE1071 publish {}",
                serde_json::json!({
                    "at": crate::supervisor::now(),
                    "thread": format!("{:?}", std::thread::current().id()),
                    "ev": entry.ev,
                    "tab": terminal.id,
                    "caller": format!("{}:{}", caller.file(), caller.line()),
                    "only_limit_change": only_limit_change,
                    "limit_goes_on": terminal.limit_goes_on,
                    "shown_skips": terminal.account_move_blocked.as_ref().map(|block| &block.skipped),
                })
            );
        }
        state.head = entry.ev;
        state.journal.push_back(entry);
        self.evict(&mut state, now);
        true
    }

    #[cfg(test)]
    pub(crate) fn published_stopped_limits(&self) -> usize {
        self.lock().stopped_limits.len()
    }

    /// The caller serializes snapshot reads with mutations. The response
    /// enters the outbox before the subscription is exposed to any publisher.
    pub(crate) fn subscribe(
        &self,
        connection: ConnectionId,
        id: u32,
        args: SubscribeArgs,
        snapshot: Option<SubscriptionSnapshot>,
    ) -> Result<(), Fault> {
        let mut state = self.lock();
        self.evict(&mut state, Instant::now());
        let head = state.head;
        let start = args.cursor.as_ref().map_or(head, |cursor| cursor.ev);
        // Match the earlier stopped-tab fact used in the original order probe.
        #[cfg(test)]
        let probe = std::env::var("ADE_1071_ORDER").ok().and_then(|mode| {
            if args.cursor.is_some() || args.topics.as_slice() != [Topic::Terminals] {
                return None;
            }
            state
                .journal
                .iter()
                .rfind(|entry| {
                    matches!(&entry.data, SubscriptionData::TerminalUpdated { terminal }
                    if terminal.limit_goes_on == Some(true)
                    && terminal.account_move_blocked.as_ref().is_some_and(|block| {
                        block.skipped.iter().any(|skip| skip.until.is_some())
                    }))
                })
                .cloned()
                .map(|entry| (mode, entry))
        });
        #[cfg(test)]
        let start = probe.as_ref().map_or(start, |(_, entry)| {
            eprintln!("ADE1071 replaying update {}", entry.ev);
            entry.ev - 1
        });
        if args
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.epoch != self.epoch)
            || start < state.floor
            || start > head
        {
            return Err(Fault::CursorExpired);
        }

        let State {
            connections,
            journal,
            ..
        } = &mut *state;
        let Some(outbox) = connections
            .get_mut(&connection)
            .filter(|outbox| !outbox.closing)
        else {
            return Ok(());
        };
        let sub = outbox.next_sub.checked_add(1).ok_or(Fault::SlowConsumer)?;
        let stopped_limits_in_snapshot = snapshot
            .as_ref()
            .filter(|_| args.cursor.is_none())
            .and_then(|snapshot| snapshot.terminals.as_ref())
            .into_iter()
            .flatten()
            .filter_map(|terminal| {
                StoppedLimitView::of(terminal).map(|view| (terminal.id.clone(), view))
            })
            .collect();
        let frame = Success::new(
            id,
            head,
            SubscribeResult {
                sub,
                cursor: Cursor {
                    epoch: self.epoch.clone(),
                    ev: start,
                },
                snapshot,
            },
        );
        let text = encode(&frame);
        if text.len() as u64 > self.limits.max_frame_bytes {
            return Err(Fault::ResponseTooLarge(self.limits.max_frame_bytes));
        }

        let written = None;
        outbox.push(Output::Response { id, text, written }, &self.limits);
        if outbox.closing {
            return Ok(());
        }
        outbox.next_sub = sub;
        #[cfg(test)]
        {
            outbox.probe_limit = probe.map(|(mode, entry)| (sub, mode, entry));
        }
        let filter = Subscription {
            agents: outbox.agents,
            accounts: outbox.accounts,
            account_profile_recovery: outbox.account_profile_recovery,
            window_close: outbox.window_close,
            late_waits: outbox.late_waits,
            create_project: outbox.create_project,
            control: outbox.control,
            tasks: outbox.tasks,
            owner_pages: outbox.owner_pages,
            worktree_cleanup: outbox.worktree_cleanup,
            project_branches: outbox.project_branches,
            topics: args.topics,
            project: args.project_id,
            written: start,
            pending: 0,
            stopped_limits_in_snapshot,
        };
        let replay = journal
            .iter()
            .filter(|entry| entry.ev > start && filter.matches(entry));
        let events: Vec<_> = replay.collect();
        outbox.subscriptions.insert(sub, filter);
        for entry in events {
            outbox.event(sub, entry, &self.epoch, &self.limits);
            if !outbox.subscriptions.contains_key(&sub) {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn unsubscribe(&self, connection: ConnectionId, sub: u32) -> bool {
        self.lock()
            .connections
            .get_mut(&connection)
            .is_some_and(|outbox| outbox.subscriptions.remove(&sub).is_some())
    }
}

fn encode(frame: &impl Serialize) -> String {
    serde_json::to_string(frame).expect("wire frame serializes")
}

impl Outbox {
    fn push(&mut self, output: Output, limits: &Limits) {
        if self.closing {
            return;
        }
        self.bytes += output.len();
        if (self.bytes + self.writing) as u64 > limits.max_outbound_bytes {
            self.close(Fault::SlowConsumer, true);
        } else {
            self.queue.push_back(output);
            self.notify.notify_one();
        }
    }

    fn close(&mut self, fault: Fault, discard: bool) {
        if self.closing {
            return;
        }
        self.closing = true;
        if discard {
            self.queue.clear();
            self.bytes = 0;
            if self.writing != 0 {
                self.abort_write.notify_one();
            }
        }
        self.subscriptions.clear();
        self.queue.push_back(Output::Close(fault));
        self.notify.notify_one();
    }

    fn event(&mut self, sub: u32, entry: &Entry, epoch: &str, limits: &Limits) {
        let Some(subscription) = self.subscriptions.get_mut(&sub) else {
            return;
        };
        if subscription.pending as u64 >= limits.max_sub_pending {
            self.lag(sub, epoch, limits);
            return;
        }
        // SubscriptionData is flattened into the envelope, as in the public wire type.
        #[derive(Serialize)]
        struct Frame<'a> {
            t: EventTag,
            sub: u32,
            ev: Seq,
            #[serde(flatten)]
            event: &'a SubscriptionData,
        }
        let Subscription {
            agents,
            accounts,
            window_close,
            late_waits,
            create_project,
            control,
            owner_pages,
            worktree_cleanup,
            ..
        } = *subscription;
        let visible = match &entry.data {
            SubscriptionData::MailUpdated(update)
                if !owner_pages && update.message.proposal_verdict.is_some() =>
            {
                let mut update = update.clone();
                update.message.proposal_verdict = None;
                Some(SubscriptionData::MailUpdated(update))
            }
            // Without feature `create_project` a project shows no creation (core-ipc 15.4).
            SubscriptionData::ProjectAdded { project }
                if !create_project && project.creation.is_some() =>
            {
                let mut project = project.clone();
                project.creation = None;
                Some(SubscriptionData::ProjectAdded { project })
            }
            SubscriptionData::ProjectUpdated { project }
                if !create_project && project.creation.is_some() =>
            {
                let mut project = project.clone();
                project.creation = None;
                Some(SubscriptionData::ProjectUpdated { project })
            }
            SubscriptionData::TerminalAdded { terminal }
                if !agents || !accounts || !window_close || !late_waits.all() =>
            {
                let mut terminal = terminal.clone();
                terminal.filter_features((agents, accounts, window_close, late_waits));
                Some(SubscriptionData::TerminalAdded { terminal })
            }
            SubscriptionData::TerminalUpdated { terminal }
                if !agents || !accounts || !window_close || !late_waits.all() =>
            {
                let mut terminal = terminal.clone();
                terminal.filter_features((agents, accounts, window_close, late_waits));
                Some(SubscriptionData::TerminalUpdated { terminal })
            }
            SubscriptionData::RoleAdded { role }
                if (!control || !self.local_owner) && role.control.is_some() =>
            {
                let mut role = role.clone();
                role.filter_control(control, self.local_owner);
                Some(SubscriptionData::RoleAdded { role })
            }
            SubscriptionData::RoleUpdated { role }
                if (!control || !self.local_owner) && role.control.is_some() =>
            {
                let mut role = role.clone();
                role.filter_control(control, self.local_owner);
                Some(SubscriptionData::RoleUpdated { role })
            }
            SubscriptionData::WorktreeAdded { worktree } if !worktree_cleanup => {
                let mut worktree = worktree.clone();
                worktree.pinned_at = None;
                Some(SubscriptionData::WorktreeAdded { worktree })
            }
            SubscriptionData::WorktreeUpdated { worktree } if !worktree_cleanup => {
                let mut worktree = worktree.clone();
                worktree.pinned_at = None;
                Some(SubscriptionData::WorktreeUpdated { worktree })
            }
            SubscriptionData::OperationUpdated { operation }
                if !accounts || !control || !self.local_owner || !worktree_cleanup =>
            {
                let mut operation = operation.clone();
                if !worktree_cleanup {
                    crate::wire::worktrees::hide_cleanup(&mut operation);
                }
                if !accounts {
                    crate::wire::accounts::strip_receipt_bindings(&mut operation);
                }
                crate::wire::control::filter_operation(&mut operation, control, self.local_owner);
                Some(SubscriptionData::OperationUpdated { operation })
            }
            _ => None,
        };
        let text = encode(&Frame {
            t: EventTag::Evt,
            sub,
            ev: entry.ev,
            event: visible.as_ref().unwrap_or(&entry.data),
        });
        if text.len() as u64 > limits.max_frame_bytes {
            self.lag(sub, epoch, limits);
            return;
        }
        subscription.pending += 1;
        self.push(
            Output::Event {
                sub,
                ev: Some(entry.ev),
                text,
            },
            limits,
        );
    }

    fn lag(&mut self, sub: u32, epoch: &str, limits: &Limits) {
        let previous = self
            .subscriptions
            .remove(&sub)
            .expect("subscription active");
        let text = encode(&SubscriptionNotice {
            t: EventTag::Evt,
            sub,
            name: NoticeName::EventsLagged,
            data: Lagged {
                cursor: Cursor {
                    epoch: epoch.into(),
                    ev: previous.written,
                },
            },
        });
        let mut first = None;
        let mut kept = 0;
        self.queue.retain(|item| {
            if matches!(item, Output::Event { sub: pending, ev: Some(_), .. } if *pending == sub) {
                first.get_or_insert(kept);
                self.bytes -= item.len();
                false
            } else {
                kept += 1;
                true
            }
        });
        // Insert exactly where the first discarded event used to be.
        self.bytes += text.len();
        if (self.bytes + self.writing) as u64 > limits.max_outbound_bytes {
            self.close(Fault::SlowConsumer, true);
        } else {
            self.queue.insert(
                first.unwrap_or(kept),
                Output::Event {
                    sub,
                    ev: None,
                    text,
                },
            );
            self.notify.notify_one();
        }
    }
}

pub(crate) fn response_failure(id: u32, ev: Seq, fault: Fault) -> Failure<ErrorCode> {
    Failure::new(id, ev, fault.into_error())
}

#[cfg(test)]
mod tests;
