//! Reader-side ring and attachment delivery. Platform callbacks only append
//! bytes or settlements and wake the terminal worker.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};

use ade_platform::{OutputEnd, PtyOutput, Settled};
use tokio::sync::Notify;

use crate::{
    events::{ConnectionId, Hub},
    wire::{
        common::{Principal, Size},
        events::{ResyncReason, SnapshotEncoding, StreamData, StreamEndReason},
        terminals::{Mode, ModeUsed},
    },
};

use super::screen::Screen;

const CHUNK: usize = 65_536;
const MARKS: usize = 1024;
pub(super) type Key = (ConnectionId, u32);

pub(super) struct Ring {
    pub wake: Notify,
    capacity: usize,
    state: Mutex<Bytes>,
}

#[derive(Default)]
struct Bytes {
    data: VecDeque<u8>,
    head: u64,
    closed: bool,
    settled: Vec<Settled>,
    /// When the latest output arrived, in ms: the gates stop a role only
    /// after a quiet period (accounts.md 4.4).
    last_output: Option<i64>,
}

impl Bytes {
    fn base(&self) -> u64 {
        self.head - self.data.len() as u64
    }

    fn copy(&self, from: u64, end: u64) -> Vec<u8> {
        let base = self.base();
        let start = from.saturating_sub(base) as usize;
        let stop = end.saturating_sub(base) as usize;
        self.data.range(start..stop).copied().collect()
    }
}

impl Ring {
    pub fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            wake: Notify::new(),
            capacity,
            state: Mutex::default(),
        })
    }

    pub fn head(&self) -> u64 {
        self.state.lock().expect("PTY ring poisoned").head
    }

    pub(super) fn diagnostic_tail(&self) -> String {
        let state = self.state.lock().expect("PTY ring poisoned");
        let start = state.head.saturating_sub(4096).max(state.base());
        crate::project_run::plain_tail(&state.copy(start, state.head), start != 0)
    }

    pub fn is_closed(&self) -> bool {
        self.state.lock().expect("PTY ring poisoned").closed
    }

    pub fn last_output(&self) -> Option<i64> {
        self.state.lock().expect("PTY ring poisoned").last_output
    }

    pub fn next_generation(&self) -> u64 {
        let mut state = self.state.lock().expect("PTY ring poisoned");
        state.closed = false;
        state.settled.clear();
        state.head
    }

    pub fn take_settled(&self) -> Vec<Settled> {
        std::mem::take(&mut self.state.lock().expect("PTY ring poisoned").settled)
    }
}

pub(super) struct Sink(pub Arc<Ring>);

impl PtyOutput for Sink {
    fn bytes(&self, chunk: &[u8]) {
        let mut state = self.0.state.lock().expect("PTY ring poisoned");
        let tail = &chunk[chunk.len().saturating_sub(self.0.capacity)..];
        let excess = (state.data.len() + tail.len()).saturating_sub(self.0.capacity);
        state.data.drain(..excess);
        state.data.extend(tail);
        state.head += chunk.len() as u64;
        state.last_output = Some(crate::supervisor::now());
        self.0.wake.notify_one();
    }

    fn closed(&self, _: OutputEnd) {
        self.0.state.lock().expect("PTY ring poisoned").closed = true;
        self.0.wake.notify_one();
    }

    fn settled(&self, result: Settled) {
        self.0
            .state
            .lock()
            .expect("PTY ring poisoned")
            .settled
            .push(result);
        self.0.wake.notify_one();
    }
}

#[derive(Clone, Copy)]
pub(super) enum Mark {
    Size(Size),
    Generation(u64),
}

struct Attachment {
    mode: Mode,
    opened: bool,
    snap: u32,
    snap_acked: bool,
    snapshot_needed: bool,
    sent: u64,
    acked: u64,
    mark_next: u64,
    window: u64,
    /// The size this attachment's view asked for; only the size owner's reaches the PTY.
    wanted: Option<Size>,
    /// Ticks of the last attach, claim, input or resize, for handing the size on.
    touched: u64,
    /// Who attached; a successor to the size is checked against the revocation fence.
    principal: Principal,
}

/// A snapshot of who may own the size (`Streams::electorate`).
pub(super) struct Electorate {
    pub epoch: u64,
    pub owner: Option<Key>,
    pub candidates: Vec<(Key, Principal)>,
}

pub(super) struct Streams {
    attachments: BTreeMap<Key, Attachment>,
    owner: Option<Key>,
    /// Counts every change of `owner`, so a choice made from a snapshot can be
    /// dropped when the slot changed since.
    owner_epoch: u64,
    tick: u64,
    marks: VecDeque<(u64, Mark)>,
    first_mark: u64,
    lost_mark: Option<u64>,
    pub screen: Screen,
    pub generation: u64,
    pub size: Size,
}

impl Streams {
    pub fn new(size: Size, generation: u64, history: usize) -> Self {
        Self {
            screen: Screen::new(size, history),
            size,
            generation,
            marks: VecDeque::new(),
            first_mark: 0,
            lost_mark: None,
            attachments: BTreeMap::new(),
            owner: None,
            owner_epoch: 0,
            tick: 0,
        }
    }

    pub fn count(&self) -> u64 {
        self.attachments.len() as u64
    }

    pub fn mode(&self, key: Key) -> Option<Mode> {
        self.attachments.get(&key).map(|attachment| attachment.mode)
    }

    pub fn mark(&mut self, seq: u64, mark: Mark) {
        match mark {
            Mark::Size(size) => {
                self.size = size;
                self.screen.resize(size);
            }
            Mark::Generation(generation) => {
                self.generation = generation;
                self.screen.new_generation(seq, self.size);
            }
        }
        self.marks.push_back((seq, mark));
        if self.marks.len() > MARKS {
            self.lost_mark = self.marks.pop_front().map(|(seq, _)| seq);
            self.first_mark += 1;
        }
    }

    pub fn attach(
        &mut self,
        ring: &Ring,
        key: Key,
        mode: Mode,
        resume: Option<u64>,
        window: u64,
        principal: &Principal,
    ) -> ModeUsed {
        self.tick += 1;
        let bytes = ring.state.lock().expect("PTY ring poisoned");
        let resume = resume.filter(|&seq| {
            seq >= bytes.base() && seq <= bytes.head && self.lost_mark.is_none_or(|lost| seq > lost)
        });
        let sent = resume.unwrap_or(bytes.head);
        let mark_next =
            self.first_mark + self.marks.iter().take_while(|(seq, _)| *seq < sent).count() as u64;
        self.attachments.insert(
            key,
            Attachment {
                mode,
                opened: false,
                snap: 0,
                snap_acked: true,
                snapshot_needed: resume.is_none(),
                sent,
                acked: sent,
                mark_next,
                window,
                wanted: None,
                touched: self.tick,
                principal: principal.clone(),
            },
        );
        if mode == Mode::Control && self.owner.is_none() {
            self.put_owner(Some(key));
        }
        if resume.is_some() {
            ModeUsed::Replay
        } else {
            ModeUsed::Snapshot
        }
    }

    pub fn open(&mut self, key: Key) {
        if let Some(attachment) = self.attachments.get_mut(&key) {
            attachment.opened = true;
        }
    }

    pub fn is_owner(&self, key: Key) -> bool {
        self.owner == Some(key)
    }

    /// Stores the size a view wants, claims the size when `claim` is set, and
    /// returns whether `key` owns it afterwards.
    pub fn want(&mut self, hub: &Hub, key: Key, size: Size, claim: bool) -> bool {
        self.tick += 1;
        let tick = self.tick;
        if let Some(attachment) = self.attachments.get_mut(&key) {
            attachment.wanted = Some(size);
            attachment.touched = tick;
        }
        if claim {
            self.take_ownership(hub, key);
        }
        self.is_owner(key)
    }

    /// An accepted input claims the size. Returns whether the ownership moved
    /// to `key`; the caller then applies the size its view wanted.
    pub fn touch(&mut self, hub: &Hub, key: Key) -> bool {
        self.tick += 1;
        let tick = self.tick;
        let Some(attachment) = self.attachments.get_mut(&key) else {
            return false;
        };
        attachment.touched = tick;
        self.take_ownership(hub, key)
    }

    /// A phone that comes back keeps the size: its attachment takes it from the connection that
    /// its own replaced. Called in the step that attaches it, so that no other view gets the
    /// size in between (core-ipc 4.5.6).
    pub fn succeed(&mut self, hub: &Hub, key: Key) {
        if self
            .owner
            .is_some_and(|(owner, _)| hub.is_replaced_by(owner, key.0))
        {
            self.take_ownership(hub, key);
        }
    }

    fn take_ownership(&mut self, hub: &Hub, key: Key) -> bool {
        if self.owner == Some(key)
            || self
                .attachments
                .get(&key)
                .is_none_or(|attachment| attachment.mode != Mode::Control)
        {
            return false;
        }
        let previous = self.owner;
        self.put_owner(Some(key));
        if let Some(previous) = previous {
            self.tell_owner(hub, previous, false);
        }
        self.tell_owner(hub, key, true);
        true
    }

    fn tell_owner(&self, hub: &Hub, key: Key, owner: bool) {
        // An attachment that is not open yet learns it from its attach result.
        // Only a connection that negotiated `size-owner` is told (core-ipc 2.7).
        if self.attachments.get(&key).is_some_and(|a| a.opened) && hub.has_size_owner(key.0) {
            event(hub, key, StreamData::SizeOwner { owner });
        }
    }

    /// The size the owner's view asked for, and who the owner is.
    pub fn owner_wanted(&self) -> Option<(Size, Principal)> {
        let attachment = self.attachments.get(&self.owner?)?;
        Some((attachment.wanted?, attachment.principal.clone()))
    }

    fn put_owner(&mut self, owner: Option<Key>) {
        self.owner = owner;
        self.owner_epoch += 1;
    }

    /// The owner slot's epoch, the current owner, and the `control`
    /// attachments, most recently active first, for choosing who owns the size.
    pub fn electorate(&self) -> Electorate {
        let mut found: Vec<_> = self
            .attachments
            .iter()
            .filter(|(_, attachment)| attachment.mode == Mode::Control)
            .map(|(&key, attachment)| (attachment.touched, key, attachment.principal.clone()))
            .collect();
        found.sort_by_key(|(touched, _, _)| std::cmp::Reverse(*touched));
        let candidates = found
            .into_iter()
            .map(|(_, key, principal)| (key, principal))
            .collect();
        Electorate {
            epoch: self.owner_epoch,
            owner: self.owner,
            candidates,
        }
    }

    /// Gives the size to `key`, a `control` attachment that exists, only if
    /// the owner slot is unchanged since the snapshot of `epoch`: a claim or a
    /// departure committed in between wins and the choice is dropped.
    pub fn set_owner_at(&mut self, hub: &Hub, key: Key, epoch: u64) -> bool {
        self.owner_epoch == epoch && self.take_ownership(hub, key)
    }

    /// Nobody owns the size; the next `control` attachment to ask gets it.
    /// Dropped, like `set_owner_at`, when the slot changed since `epoch`.
    pub fn clear_owner_at(&mut self, epoch: u64) {
        if self.owner_epoch == epoch && self.owner.is_some() {
            self.put_owner(None);
        }
    }

    /// `false` when the attachment does not exist. If it owned the size, the
    /// size then belongs to nobody until the caller elects a successor.
    pub fn detach(&mut self, hub: &Hub, key: Key) -> bool {
        if self.attachments.remove(&key).is_none() {
            return false;
        }
        hub.discard_stream(key.0, key.1);
        if self.owner == Some(key) {
            self.put_owner(None);
        }
        true
    }

    /// Same, for every attachment of a closed connection.
    pub fn disconnect(&mut self, connection: ConnectionId) -> bool {
        let count = self.attachments.len();
        self.attachments.retain(|&(id, _), _| id != connection);
        if self.owner.is_some_and(|(id, _)| id == connection) {
            self.put_owner(None);
        }
        count != self.attachments.len()
    }

    pub fn ack(&mut self, key: Key, snap: u32, seq: u64) -> bool {
        let Some(attachment) = self.attachments.get_mut(&key) else {
            return true;
        };
        if snap == attachment.snap && seq <= attachment.sent {
            attachment.acked = attachment.acked.max(seq);
            attachment.snap_acked = true;
        }
        snap <= attachment.snap && seq <= attachment.sent
    }

    pub fn render(&mut self, ring: &Ring) -> bool {
        let end = ring.head();
        let mut overrun = false;
        while self.screen.scan() < end {
            let (base, next, data) = {
                let bytes = ring.state.lock().expect("PTY ring poisoned");
                let base = bytes.base();
                let from = if self.screen.cut() < base {
                    base
                } else {
                    self.screen.scan()
                };
                let next = from.max(end.min(from + CHUNK as u64));
                (base, next, bytes.copy(from, next))
            };
            overrun |= self.screen.render(base, next, &data, self.size);
        }
        overrun
    }

    pub fn pump(&mut self, hub: &Hub, ring: &Ring, snapshot_lines: usize, max_snapshot: usize) {
        let mut snapshot = None;
        for (&key, attachment) in &mut self.attachments {
            if !attachment.opened {
                continue;
            }
            let (base, head) = {
                let bytes = ring.state.lock().expect("PTY ring poisoned");
                (bytes.base(), bytes.head)
            };
            let lagged = !attachment.snapshot_needed
                && (attachment.sent < base || attachment.mark_next < self.first_mark);
            if attachment.snapshot_needed || lagged {
                // A second snapshot waits until the first has been applied.
                if !attachment.snap_acked || self.screen.cut() < base {
                    continue;
                }
                if lagged {
                    hub.discard_stream(key.0, key.1);
                    event(
                        hub,
                        key,
                        StreamData::Resync {
                            reason: ResyncReason::Lagged,
                        },
                    );
                }
                let payload = snapshot
                    .get_or_insert_with(|| self.screen.snapshot(snapshot_lines, max_snapshot));
                let seq = self.screen.cut();
                attachment.snap += 1;
                attachment.snap_acked = false;
                attachment.acked = seq;
                attachment.sent = seq;
                attachment.snapshot_needed = false;
                attachment.mark_next = self.first_mark + self.marks.len() as u64;
                event(
                    hub,
                    key,
                    StreamData::Snapshot {
                        snap: attachment.snap,
                        seq,
                        generation: self.generation,
                        cols: self.size.cols,
                        rows: self.size.rows,
                        encoding: SnapshotEncoding::VtReplay1,
                        bytes: payload.len() as u32,
                    },
                );
                let chunks = payload.chunks(CHUNK);
                let count = chunks.len();
                for (index, chunk) in chunks.enumerate() {
                    binary(hub, key, 2, u8::from(index + 1 == count), seq, chunk);
                }
            }
            loop {
                let mark = self
                    .marks
                    .get(attachment.mark_next.saturating_sub(self.first_mark) as usize);
                if let Some(&(seq, mark)) = mark
                    && seq <= attachment.sent
                {
                    event(
                        hub,
                        key,
                        match mark {
                            Mark::Size(size) => StreamData::Resized {
                                seq,
                                cols: size.cols,
                                rows: size.rows,
                            },
                            Mark::Generation(generation) => {
                                StreamData::Generation { seq, generation }
                            }
                        },
                    );
                    attachment.mark_next += 1;
                    continue;
                }
                let end = head
                    .min(attachment.acked + attachment.window)
                    .min(attachment.sent + CHUNK as u64)
                    .min(mark.map_or(u64::MAX, |(seq, _)| *seq));
                if end <= attachment.sent {
                    break;
                }
                let data = {
                    let bytes = ring.state.lock().expect("PTY ring poisoned");
                    if attachment.sent < bytes.base() {
                        // The reader advanced while this attachment was being pumped.
                        break;
                    }
                    bytes.copy(attachment.sent, end)
                };
                binary(hub, key, 1, 0, attachment.sent, &data);
                attachment.sent = end;
            }
        }
    }

    pub fn end(&mut self, hub: &Hub, reason: StreamEndReason, final_seq: u64) {
        self.put_owner(None);
        for (key, _) in std::mem::take(&mut self.attachments) {
            event(hub, key, StreamData::Ended { reason, final_seq });
        }
    }
}

fn event(hub: &Hub, (connection, stream): Key, event: StreamData) {
    hub.stream_event(connection, stream, event);
}

fn binary(hub: &Hub, (connection, stream): Key, kind: u8, flags: u8, seq: u64, bytes: &[u8]) {
    let mut data = Vec::with_capacity(16 + bytes.len());
    data.extend([kind, flags, 0, 0]);
    data.extend(stream.to_be_bytes());
    data.extend(seq.to_be_bytes());
    data.extend(bytes);
    hub.stream_binary(connection, stream, data);
}
