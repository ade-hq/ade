//! Role mail (tasks.md 3): addresses, delivery and its states, reach, and
//! what follows a change. Waiting is in `wait.rs`.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use tokio::sync::watch;
use uuid::Uuid;

use super::{TaskFault, caller_holder, chain, conflict, invalid, missing, record};
use crate::{
    claude::Generation,
    events::Written,
    handover::RoleMessages,
    ipc::{Caller, internal},
    notifications::Asks,
    store::{
        Millis, Store, StoreError,
        tasks::{Inbox, NewMail, Notice, PlainNotice},
    },
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::parse_limit_timestamp,
        agents::{AdapterHandoverUnavailable as Unavailable, AdapterRole},
        common::{AuthScheme, Principal, PrincipalKind},
        control::ControlSet,
        events::SubscriptionData,
        tasks::*,
    },
};

pub(crate) const COMMAND_GUIDANCE: &str =
    "Put each command you suggest in a shell-labelled code block. Say where to run it.";
pub(crate) const PHONE_GUIDANCE: &str = "The owner may be away from the computer. Include the relevant details here. If a step requires the computer, say what it needs and ask whether the owner can reach it.";

/// An inbox answer without a limit, and the largest text one answer carries.
const PAGE: u64 = 20;
const PAGE_BYTES: usize = 512 * 1024;
const TEXT_BYTES: usize = 16 * 1024;

// Leave time for the connection and reply within the hook's one-second STOP_BOUND.
const STOP_DELIVERY_BOUND: Duration = Duration::from_millis(400);

#[cfg(test)]
pub(crate) mod delivery_test;

/// What the core keeps about mail between requests. Everything a message is
/// lives in the store; this tracks waits and in-flight deliveries.
pub(crate) struct Mail {
    pub(crate) waits: super::wait::Registry,
    pub(crate) claims: Arc<Claims>,
    /// `mail_lease_ms`: how long a delivery waits for its confirmation.
    pub(crate) lease_ms: Millis,
    #[cfg(test)]
    pub(crate) delivery_test: Mutex<Option<Arc<delivery_test::Gate>>>,
}

impl Default for Mail {
    fn default() -> Self {
        Self {
            waits: Default::default(),
            claims: Default::default(),
            lease_ms: 600_000,
            #[cfg(test)]
            delivery_test: Default::default(),
        }
    }
}

/// The mail that answers not yet written have selected (tasks.md 3.2): while an
/// answer holds a row, every wait skips it, and an inbox if the write confirms it.
#[derive(Default)]
pub(crate) struct Claims(Mutex<HeldState>);

#[derive(Default)]
struct HeldState {
    next: u64,
    held: HashMap<u64, Held>,
}

/// What one answer holds of one mailbox.
struct Held {
    project_id: String,
    holder: TaskHolder,
    generation: Option<(String, u64)>,
    dropped: watch::Sender<()>,
    /// The queued messages it carries.
    ids: Vec<String>,
    /// Those of them that are confirmed once it is written.
    confirmed: Vec<String>,
    /// The CI results it carries in `met`, which stand for their notices.
    receipts: Vec<String>,
}

impl Claims {
    fn claim(self: &Arc<Self>, held: Held) -> Claim {
        let mut state = self.state();
        state.next += 1;
        let ticket = state.next;
        state.held.insert(ticket, held);
        Claim {
            claims: self.clone(),
            ticket,
        }
    }

    /// The messages of this mailbox that are held now, the CI notices of held
    /// results among them.
    pub(crate) fn held(&self, store: &Store, inbox: Inbox<'_>) -> Result<Vec<String>, StoreError> {
        self.of(store, inbox, |held| &held.ids)
    }

    /// Those of them that no inbox shows again once the answer is written.
    fn confirmed(&self, store: &Store, inbox: Inbox<'_>) -> Result<Vec<String>, StoreError> {
        self.of(store, inbox, |held| &held.confirmed)
    }

    /// Listen for the claims already open for this role and generation.
    pub(crate) fn pending(
        &self,
        role: &str,
        terminal: &str,
        generation: u64,
    ) -> Vec<watch::Receiver<()>> {
        self.state()
            .held
            .values()
            .filter(|held| {
                matches!(&held.holder, TaskHolder::Role { role_id } if role_id == role)
                    && held
                        .generation
                        .as_ref()
                        .is_some_and(|(id, number)| id == terminal && *number == generation)
                    && !(held.ids.is_empty() && held.receipts.is_empty())
            })
            .map(|held| held.dropped.subscribe())
            .collect()
    }

    fn of(
        &self,
        store: &Store,
        inbox: Inbox<'_>,
        carried: impl Fn(&Held) -> &[String],
    ) -> Result<Vec<String>, StoreError> {
        let mut ids = Vec::new();
        let mut receipts = Vec::new();
        for held in self.state().held.values() {
            if held.project_id == inbox.project_id && held.holder == *inbox.holder {
                ids.extend_from_slice(carried(held));
                receipts.extend_from_slice(&held.receipts);
            }
        }
        if !receipts.is_empty() {
            ids.extend(store.mail_ci_notices(inbox, &receipts)?);
        }
        Ok(ids)
    }

    fn state(&self) -> MutexGuard<'_, HeldState> {
        self.0.lock().expect("mail claims poisoned")
    }
}

/// The lease of one pending write. Dropping it gives the rows back.
struct Claim {
    claims: Arc<Claims>,
    ticket: u64,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.claims.state().held.remove(&self.ticket);
    }
}

impl Mail {
    pub(crate) async fn wait_for_delivery(&self, pending: Vec<watch::Receiver<()>>) {
        if pending.is_empty() {
            return;
        }
        let bound = STOP_DELIVERY_BOUND;
        #[cfg(test)]
        let bound = self.delivery_test().map_or(bound, |gate| {
            gate.stop_waiting.notify_one();
            gate.bound
        });
        let _ = tokio::time::timeout(bound, async {
            for mut dropped in pending {
                // Closing the channel signals that the claim is gone, with or without a record.
                let _ = dropped.changed().await;
            }
        })
        .await;
    }

    #[cfg(test)]
    fn delivery_test(&self) -> Option<Arc<delivery_test::Gate>> {
        self.delivery_test.lock().unwrap().clone()
    }
}

/// A mailbox that reads: a role, or a session, with its project.
#[derive(Clone)]
pub(crate) struct Reader {
    pub(crate) project_id: String,
    pub(crate) holder: TaskHolder,
    /// A role's generation as its connection names it.
    pub(crate) generation: Option<(String, u64)>,
    /// The answer ends a wait, which the agent can have left open between its turns.
    waits: bool,
}

impl Reader {
    pub(crate) fn of(store: &Store, caller: &Caller, op: &str) -> Result<Self, TaskFault> {
        let denied = || super::denied(caller, op, "outside_scope");
        let holder = caller_holder(caller).ok_or_else(denied)?;
        let (project_id, generation) = match caller {
            Caller::Role {
                role_id,
                terminal_id,
                generation,
                ..
            } => (
                store.task_role_project(role_id).map_err(|_| internal())?,
                Some((terminal_id.clone(), *generation)),
            ),
            Caller::Cli { project_id, .. } => (project_id.clone(), None),
            Caller::Owner => (None, None),
        };
        Ok(Self {
            project_id: project_id.ok_or_else(denied)?,
            holder,
            generation,
            waits: op == "event.wait",
        })
    }

    /// The agent stands between two turns, so its conversation gets only the word that the wait
    /// is over, and not yet what it brought (tasks.md 3.2).
    fn idle(&self, store: &Store) -> Result<bool, TaskFault> {
        let Some((terminal, number)) = self.generation.as_ref().filter(|_| self.waits) else {
            return Ok(false);
        };
        Ok(store
            .claude_generation(terminal, *number)
            .map_err(|_| internal())?
            .is_some_and(|adapter| adapter.turn.end.is_some()))
    }

    pub(crate) fn inbox<'a>(&'a self, task_id: Option<&'a str>) -> Inbox<'a> {
        Inbox {
            project_id: &self.project_id,
            holder: &self.holder,
            task_id,
        }
    }

    /// `messages` as they are once this answer is written, and what to record
    /// then. `receipts` are the CI results the answer carries in `met`.
    pub(crate) fn answer(
        &self,
        service: &Service,
        store: &Store,
        messages: Vec<TaskMail>,
        receipts: Vec<String>,
    ) -> Result<(Vec<TaskMail>, Delivery), TaskFault> {
        if let TaskHolder::Role { role_id } = &self.holder
            && store.live_generation(role_id).map_err(|_| internal())? != self.generation
        {
            return Err(crate::ipc::Fault::CapabilityRevoked.into_error());
        }
        let at = now();
        let idle = self.idle(store)?;
        let mut bytes = 0;
        let mut ids = Vec::new();
        let mut confirmed = Vec::new();
        let messages: Vec<TaskMail> = messages
            .into_iter()
            .take_while(|message| {
                let first = bytes == 0;
                bytes += message.text.len().max(1);
                first || bytes <= PAGE_BYTES
            })
            .map(|mut message| {
                if message.delivery.state == TaskMailDeliveryState::Queued {
                    ids.push(message.id.clone());
                    message.delivery.deliveries += 1;
                    message.delivery.delivered_at = Some(timestamp(at));
                    if message.kind == TaskMailKind::Notice && !idle {
                        confirmed.push(message.id.clone());
                        message.delivery.state = TaskMailDeliveryState::Acked;
                        message.delivery.acked_at = Some(timestamp(at));
                    } else {
                        message.delivery.state = TaskMailDeliveryState::Delivered;
                    }
                }
                shows_its_way(service, store, &mut message);
                message
            })
            .collect();
        // Claimed under the store lock the rows were selected under.
        let claim = service.mail.claims.claim(Held {
            project_id: self.project_id.clone(),
            holder: self.holder.clone(),
            generation: self.generation.clone(),
            dropped: watch::channel(()).0,
            ids: ids.clone(),
            confirmed,
            receipts: receipts.clone(),
        });
        let delivery = Delivery {
            reader: self.clone(),
            ids,
            receipts,
            idle,
            at,
            claim,
        };
        Ok((messages, delivery))
    }
}

/// What an answer records once it is written to its connection (tasks.md 3.2).
/// An answer that is never written records nothing, so its mail stays unread.
pub(crate) struct Delivery {
    reader: Reader,
    /// The queued messages the answer carries.
    ids: Vec<String>,
    receipts: Vec<String>,
    idle: bool,
    at: Millis,
    claim: Claim,
}

impl Delivery {
    pub(crate) fn after_write(self, service: &Arc<Service>) -> Written {
        let service = Arc::downgrade(service);
        Box::new(move || {
            if let Some(service) = service.upgrade() {
                self.commit(&service);
            }
        })
    }

    fn commit(self, service: &Service) {
        if self.ids.is_empty() && self.receipts.is_empty() {
            return;
        }
        #[cfg(test)]
        if let Some(gate) = service.mail.delivery_test()
            && matches!(&self.reader.holder, TaskHolder::Role { role_id } if *role_id == gate.role)
            && !gate.record()
        {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        let mut store = store.lock().expect("store poisoned");
        // The generation that got the answer has ended meanwhile: the mail
        // stays queued for the next one.
        if let TaskHolder::Role { role_id } = &self.reader.holder
            && !matches!(store.live_generation(role_id), Ok(live) if live == self.reader.generation)
        {
            return;
        }
        let generation = self
            .reader
            .generation
            .as_ref()
            .map(|(terminal, number)| (terminal.as_str(), *number));
        if store
            .consume_ci_notices(self.reader.inbox(None), &self.receipts, self.at)
            .and_then(|()| store.deliver_mail(&self.ids, generation, self.idle, self.at))
            .is_err()
        {
            service.trace("mail.delivery_failed");
        }
        // Recorded: the rows speak for themselves now.
        drop(self.claim);
        flush(service, &store);
    }
}

/// The unread notice of a changed step, for a prompt that the person has just sent in the terminal
/// of this generation, and what to record once the hook has it (adapters.md 6.6).
pub(crate) fn step_for_prompt(
    service: &Service,
    store: &Store,
    role: &AdapterRole,
    generation: (String, u64),
) -> Option<(String, Delivery)> {
    let reader = Reader {
        project_id: role.project_id.clone(),
        holder: TaskHolder::Role {
            role_id: role.id.clone(),
        },
        generation: Some(generation),
        waits: false,
    };
    let held = service.mail.claims.held(store, reader.inbox(None)).ok()?;
    let queued = store.role_queued_mail(&role.id).ok()?;
    let notice = queued.into_iter().find(|mail| {
        let event = mail.notice.as_ref().map(|notice| notice.event);
        event == Some(TaskNoticeEvent::StrictnessChanged) && !held.contains(&mail.id)
    })?;
    let answer = reader.answer(service, store, vec![notice], Vec::new());
    let (messages, delivery) = answer.ok()?;
    let text = messages.into_iter().next()?.text;
    Some((text, delivery))
}

fn read(service: &Service, store: &Store, ids: &[String]) -> Result<Vec<TaskMail>, TaskFault> {
    ids.iter()
        .map(|id| {
            let mut message = store
                .mail(id)
                .map_err(|_| internal())?
                .ok_or_else(internal)?;
            shows_its_way(service, store, &mut message);
            Ok(message)
        })
        .collect()
}

fn mailbox_holder(to: &TaskMailbox) -> Option<TaskHolder> {
    Some(match to {
        TaskMailbox::Owner => return None,
        TaskMailbox::Role { role_id } => TaskHolder::Role {
            role_id: role_id.clone(),
        },
        TaskMailbox::Cli { session } => TaskHolder::Cli {
            session: session.clone(),
        },
    })
}

/// What only the running core knows of a message: how it can arrive now, and what keeps it.
pub(crate) fn shows_its_way(service: &Service, store: &Store, message: &mut TaskMail) {
    let kept = kept(service, store, message);
    message.delivery.reach = reach(service, store, message, kept);
    message.delivery.kept = kept;
}

fn kept(service: &Service, store: &Store, message: &TaskMail) -> Option<TaskMailKept> {
    match &message.to {
        TaskMailbox::Role { role_id }
            if message.delivery.state == TaskMailDeliveryState::Queued =>
        {
            if service
                .pty
                .lets_through(service, store, role_id, &message.id)
            {
                return None;
            }
            service.pty.letter_kept(service, store, role_id)
        }
        _ => None,
    }
}

/// How the recipient can reach this message now (tasks.md 3.3), with what is `kept` from it.
fn reach(
    service: &Service,
    store: &Store,
    message: &TaskMail,
    kept: Option<TaskMailKept>,
) -> TaskMailDeliveryReach {
    use TaskMailDeliveryReach as Reach;
    let Some(holder) = mailbox_holder(&message.to) else {
        return Reach::Owner;
    };
    match &holder {
        TaskHolder::Role { role_id } => {
            if !matches!(store.live_generation(role_id), Ok(Some(_))) {
                return Reach::Stopped;
            }
        }
        TaskHolder::Cli { session } => {
            if !matches!(
                store.has_control_mailbox(&message.project_id, session, now()),
                Ok(true)
            ) {
                return Reach::Stopped;
            }
        }
    }
    if service
        .mail
        .waits
        .takes(&message.project_id, &holder, message)
        && !matches!(
            kept,
            Some(TaskMailKept::Key | TaskMailKept::KeySignIn | TaskMailKept::Unknown)
        )
    {
        Reach::Waiting
    } else {
        Reach::OnRead
    }
}

/// How much of a role's mail no open wait is about to take, and whether any came from the owner.
/// A stopped role's mail counts too: nothing wakes it.
pub(crate) fn role_unread(
    service: &Service,
    store: &Store,
    role: &str,
) -> std::result::Result<(u64, bool), crate::store::StoreError> {
    let queued = store.role_queued_mail(role)?;
    if queued.is_empty() {
        return Ok((0, false));
    }
    let kept = service.pty.letter_kept(service, store, role);
    Ok(unread_summary(queued.iter().filter(|mail| {
        reach(service, store, mail, kept) != TaskMailDeliveryReach::Waiting
    })))
}

pub(crate) fn unread_summary<'a>(mail: impl IntoIterator<Item = &'a TaskMail>) -> (u64, bool) {
    mail.into_iter().fold((0, false), |(count, owner), mail| {
        (count + 1, owner || mail.from == TaskActor::Owner)
    })
}
/// Publish a change of the task feature with the reach a message has now.
pub(crate) fn publish(service: &Service, store: &Store, mut data: SubscriptionData) {
    if let SubscriptionData::TaskUpdated(update) = &mut data
        && service
            .ci_receipts
            .show_ci(store, &mut update.task)
            .is_err()
    {
        service.trace("tasks.ci_failed");
    }
    let mail = matches!(data, SubscriptionData::MailUpdated(_));
    if let SubscriptionData::MailUpdated(update) = &mut data {
        shows_its_way(service, store, &mut update.message);
        if let TaskMailbox::Role { role_id } = &update.message.to {
            service.pty.publish_role_mail(service, store, role_id);
        }
    }
    service.hub.publish(data, None);
    if mail {
        service.mail.waits.changed.notify_waiters();
    }
}

/// Publish every message that changed since the last call and wake the waits.
pub(crate) fn flush(service: &Service, store: &Store) {
    let Ok(changed) = store.take_mail_changes() else {
        service.trace("mail.publish_failed");
        return;
    };
    if changed.is_empty() {
        return;
    }
    for message in changed {
        if store.is_run_mail(&message.id).unwrap_or(false)
            && crate::project_run::publish(service, store, &message.project_id).is_err()
        {
            service.trace("project.run.publish_failed");
        }
        publish(
            service,
            store,
            SubscriptionData::MailUpdated(Box::new(TaskMailUpdatedData { message })),
        );
    }
}

/// The part of the mail that moves with time (tasks.md 3.2 and 3.6). Whether another program holds
/// the database: each write waits for it under the store lock, so the pass ends at the first one
/// refused for this, and the rest stays owed to the next pass.
pub(crate) fn tick(service: &Arc<Service>, store: &mut Store, at: Millis) -> bool {
    let expired = store.expire_mail(service.mail.lease_ms, at);
    if expired.is_err() {
        service.trace("mail.expiry_failed");
    }
    let held = expired.is_err_and(|error| error.busy()) || super::raised::tick(service, store, at);
    flush(service, store);
    held
}

impl Service {
    pub(crate) fn mail_tick(self: &Arc<Self>) {
        let Some(store) = self.store_handle() else {
            return;
        };
        let asked = Instant::now();
        let mut store = store.lock().expect("store poisoned");
        store.waited(asked.elapsed());
        if !tick(self, &mut store, now()) {
            self.approvals.retry(self, &store);
        }
    }
}

/// A message checked and ready to be written, with what its answer carries.
pub(crate) struct Outgoing {
    pub(crate) mail: NewMail,
    /// For the one who was asked, when somebody else answers.
    pub(crate) answered: Option<PlainNotice>,
    pub(crate) result: MailResult,
    pub(crate) comparison_assignment: Option<TaskAssignment>,
    /// What the person read beside the button about a client that does not say who pays.
    pub(crate) held_shown: Option<String>,
}

pub(crate) fn prepare_send(
    service: &Service,
    store: &Store,
    caller: &Caller,
    principal: &Principal,
    args: &MailSendArgs,
) -> Result<Outgoing, TaskFault> {
    const OP: &str = "mail.send";
    let project = super::project(store, caller, OP, &args.project_id)?;
    if args.text.len() > TEXT_BYTES {
        return Err(invalid("/args/text", "A message holds at most 16 KiB"));
    }
    let to = recipient(store, caller, args)?;
    let mut kind = match args.kind {
        None | Some(MailSendArgsKind::Note) => TaskMailKind::Note,
        Some(MailSendArgsKind::Question) => TaskMailKind::Question,
        Some(MailSendArgsKind::Answer) => TaskMailKind::Answer,
    };
    let comparison_assignment = if let Some(task_id) = &args.task_id {
        let task = chain::find(store, caller, OP, task_id)?;
        if task.summary.project_id != project.id {
            return Err(missing(caller, OP, "task", task_id));
        }
        match &args.expected_task {
            Some(expected) => check_expected_task(store, &task, &to, expected)?,
            None => None,
        }
    } else if args.expected_task.is_some() {
        return Err(invalid("/args/task_id", "A guarded message needs a task"));
    } else {
        None
    };
    let replied = args
        .reply_to
        .as_ref()
        .map(|id| replied_to(store, caller, OP, id, &project.id))
        .transpose()?;
    let at = now();
    let from = record::actor(caller)?;
    let mut answered = None;
    if kind == TaskMailKind::Answer {
        let question = replied
            .filter(|message| message.kind == TaskMailKind::Question)
            .ok_or_else(|| invalid("/args/reply_to", "An answer replies to a question"))?;
        let asker = chain::actor_holder(&question.from);
        if asker.is_some() && asker != mailbox_holder(&to) {
            return Err(invalid("/args/to", "An answer goes to the one who asked"));
        }
        if store
            .question_is_open(&question.id)
            .map_err(|_| internal())?
        {
            answered = super::raised::answered(store, &question, &from, &args.text, at)?;
        } else {
            // Somebody was first, or the work it was about is over (tasks.md 3.6).
            kind = TaskMailKind::Note;
        }
    }
    // A question to whoever gave the task is about that task, named or not.
    let task_id = match &args.task_id {
        None if kind == TaskMailKind::Question => dispatcher(store, caller)?
            .filter(|(holder, _)| mailbox_holder(&to).as_ref() == Some(holder))
            .map(|(_, task)| task),
        named => named.clone(),
    };
    let owner_source = match (&from, principal.kind, principal.via) {
        (TaskActor::Owner, PrincipalKind::Owner, AuthScheme::Peer) => {
            Some(TaskMailSource::Computer)
        }
        (
            TaskActor::Owner,
            PrincipalKind::Phone,
            AuthScheme::PhoneSession | AuthScheme::RemoteSession,
        ) => Some(TaskMailSource::Phone),
        _ => None,
    };
    let mail = NewMail {
        id: Uuid::now_v7().to_string(),
        project_id: project.id,
        task_id,
        from,
        owner_source,
        to,
        kind,
        text: args.text.clone(),
        reply_to: args.reply_to.clone(),
        sent_at: at,
    };
    let mut message = TaskMail {
        id: mail.id.clone(),
        project_id: mail.project_id.clone(),
        task_id: mail.task_id.clone(),
        origin: TaskMailOrigin {
            installation_id: store.installation_id().to_string(),
        },
        from: mail.from.clone(),
        owner_source: mail.owner_source,
        proposal_verdict: None,
        to: mail.to.clone(),
        kind,
        notice: None,
        text: mail.text.clone(),
        reply_to: mail.reply_to.clone(),
        sent_at: timestamp(at),
        raised: None,
        delivery: TaskMailDelivery {
            state: TaskMailDeliveryState::Queued,
            reach: TaskMailDeliveryReach::OnRead,
            deliveries: 0,
            delivered_at: None,
            acked_at: None,
            nudge: None,
            failed: None,
            kept: None,
        },
    };
    shows_its_way(service, store, &mut message);
    Ok(Outgoing {
        mail,
        answered,
        result: MailResult { message },
        comparison_assignment,
        held_shown: (args.held_shown.clone())
            .filter(|_| kind == TaskMailKind::Answer && matches!(caller, Caller::Owner)),
    })
}

/// A returned assignment needs a live comparison. A stored subject is
/// sufficient only when it pins the assignment or covers the current head.
fn check_expected_task(
    store: &Store,
    task: &crate::store::tasks::TaskRecord,
    to: &TaskMailbox,
    expected: &ExpectedTask,
) -> Result<Option<TaskAssignment>, TaskFault> {
    let stale = || conflict("changed");
    let summary = &task.summary;
    let current = summary.holder.as_ref().ok_or_else(stale)?;
    let recipient = mailbox_holder(to).ok_or_else(stale)?;
    if summary.state != TaskState::Open
        || summary.head.as_ref() != Some(&expected.head)
        || current.assignment_id != expected.assignment_id
        || current.holder != recipient
    {
        return Err(stale());
    }
    let assignment = chain::assignments(store, task)?
        .into_iter()
        .find(|item| {
            item.id == current.assignment_id
                && item.holder == current.holder
                && item.purpose == current.purpose
                && item.state == TaskAssignmentState::Open
        })
        .ok_or_else(stale)?;
    let matches = |subject: &TaskSubject| {
        matches!(subject, TaskSubject::Commit { base, head }
            if base == &expected.base && head == &expected.head)
    };
    if let Some(subject) = &assignment.subject {
        return matches(subject).then_some(None).ok_or_else(stale);
    }
    if assignment.purpose == TaskPurpose::Review {
        return Err(stale());
    }
    let mut stored = false;
    let mut check = |subject: &TaskSubject| {
        if let TaskSubject::Commit { head, .. } = subject
            && head == &expected.head
        {
            if !matches(subject) {
                return Err(stale());
            }
            stored = true;
        }
        Ok(())
    };
    if let Some(merge) = store.task_merge(task).map_err(|_| internal())? {
        let mut members = merge
            .members
            .into_iter()
            .filter(|member| member.task_id == summary.id);
        let member = members.next().ok_or_else(stale)?;
        if members.next().is_some() {
            return Err(stale());
        }
        check(&member.subject)?;
    }
    let journal = store.task_reviews(&summary.id).map_err(|_| internal())?;
    if let Some(review) = journal.latest(task) {
        check(
            journal
                .verification(review)
                .map_or(&review.subject, |fix| &fix.subject),
        )?;
    }
    Ok((!stored).then_some(assignment))
}

/// The address of tasks.md 3.1. Who may write to whom is the request's scope;
/// here the address must name somebody who is there.
fn recipient(
    store: &Store,
    caller: &Caller,
    args: &MailSendArgs,
) -> Result<TaskMailbox, TaskFault> {
    const OP: &str = "mail.send";
    let project = &args.project_id;
    let role = |id: &str| -> Result<TaskMailbox, TaskFault> {
        let role = store
            .role(id)
            .map_err(|_| internal())?
            .filter(|role| role.project_id == *project)
            .ok_or_else(|| missing(caller, OP, "role", id))?;
        Ok(TaskMailbox::Role { role_id: role.id })
    };
    let session = |name: &str| -> Result<TaskMailbox, TaskFault> {
        if !store
            .has_control_mailbox(project, name, now())
            .map_err(|_| internal())?
        {
            return Err(missing(caller, OP, "role", name));
        }
        Ok(TaskMailbox::Cli {
            session: name.into(),
        })
    };
    let to = match &args.to {
        TaskMailTo::Role { role_id } => role(role_id)?,
        TaskMailTo::RoleKey { key } => {
            let found = store
                .roles(Some(project), false)
                .map_err(|_| internal())?
                .into_iter()
                .find(|role| role.key == *key)
                .ok_or_else(|| missing(caller, OP, "role", key))?;
            TaskMailbox::Role { role_id: found.id }
        }
        TaskMailTo::Cli { session: name } => session(name)?,
        TaskMailTo::Owner => TaskMailbox::Owner,
        TaskMailTo::Dispatcher => match dispatcher(store, caller)?.map(|(holder, _)| holder) {
            Some(TaskHolder::Role { role_id }) => role(&role_id)?,
            Some(TaskHolder::Cli { session: name }) => session(&name)?,
            // The owner has no mailbox for this: the agent returns the task as blocked.
            None => return Err(conflict("no_mailbox")),
        },
    };
    let own = match (&to, caller) {
        (TaskMailbox::Role { role_id }, Caller::Role { role_id: own, .. }) => role_id == own,
        (TaskMailbox::Cli { session }, Caller::Cli { session: own, .. }) => {
            Some(session) == own.as_ref()
        }
        _ => false,
    };
    if own {
        return Err(super::denied(caller, OP, "self"));
    }
    Ok(to)
}

/// Who gave the caller its open `work` or `review` assignment, and the task it is of.
fn dispatcher(store: &Store, caller: &Caller) -> Result<Option<(TaskHolder, String)>, TaskFault> {
    let Caller::Role { role_id, .. } = caller else {
        return Ok(None);
    };
    Ok(work_dispatcher(store, role_id)?.map(|(holder, task, _)| (holder, task)))
}

fn work_dispatcher(
    store: &Store,
    role_id: &str,
) -> Result<Option<(TaskHolder, String, String)>, TaskFault> {
    for id in store.task_open_for_role(role_id).map_err(|_| internal())? {
        let task = chain::find(store, &Caller::Owner, "mail.send", &id)?;
        let assignments = chain::assignments(store, &task)?;
        if let Some(assignment) = assignments.iter().find(|assignment| {
            assignment.state == TaskAssignmentState::Open
                && matches!(assignment.purpose, TaskPurpose::Work | TaskPurpose::Review)
                && matches!(&assignment.holder, TaskHolder::Role { role_id: held } if held == role_id)
        }) {
            return Ok(chain::dispatcher(&assignments, assignment)
                .map(|holder| (holder, id, assignment.id.clone())));
        }
    }
    Ok(None)
}

pub(crate) enum UnreadRecipient {
    Owner,
    RoleMail {
        to: TaskHolder,
        work: Option<(String, String)>,
    },
}

pub(crate) fn unread_recipient(
    store: &Store,
    adapter: &Generation,
    queued: &[TaskMail],
    at: Millis,
) -> Result<UnreadRecipient, TaskFault> {
    // A person already told of this wait still sees it until the letter changes.
    if let Some(told) = &adapter.turn.told_unread
        && !told.role_mail
        && queued
            .first()
            .is_some_and(|letter| letter.id == told.letter)
    {
        return Ok(UnreadRecipient::Owner);
    }
    let role_id = &adapter.binding.role_id;
    let role = store.role(role_id).map_err(|_| internal())?;
    let Some(role) = role.filter(|role| {
        role.control
            .as_ref()
            .is_some_and(|control| matches!(control.set, ControlSet::Worker | ControlSet::Reviewer))
    }) else {
        return Ok(UnreadRecipient::Owner);
    };

    let reachable = |to: &TaskHolder| recipient_reachable(store, &role.project_id, to, at);
    let (dispatcher, work) = work_dispatcher(store, role_id)?
        .map_or((None, None), |(to, task, assignment)| {
            (Some(to), Some((task, assignment)))
        });
    let to = if let Some(to) = dispatcher
        && reachable(&to)?
    {
        to
    } else {
        let Some(pm) = crate::supervisor::duty::pm_of(store, &role.project_id, None)
            .map_err(|_| internal())?
        else {
            return Ok(UnreadRecipient::Owner);
        };
        let to = TaskHolder::Role { role_id: pm };
        if !reachable(&to)? {
            return Ok(UnreadRecipient::Owner);
        }
        to
    };
    if told_unreachable(store, role_id, queued, reachable)? {
        return Ok(UnreadRecipient::Owner);
    }
    Ok(UnreadRecipient::RoleMail { to, work })
}

fn recipient_reachable(
    store: &Store,
    project: &str,
    holder: &TaskHolder,
    at: Millis,
) -> Result<bool, TaskFault> {
    match holder {
        TaskHolder::Role { role_id } => store.live_generation(role_id).map(|live| live.is_some()),
        TaskHolder::Cli { session } => store.has_control_mailbox(project, session, at),
    }
    .map_err(|_| internal())
}

/// A notice that has already gone to a mailbox that is now unreachable falls to the person.
fn told_unreachable(
    store: &Store,
    role: &str,
    queued: &[TaskMail],
    reachable: impl Fn(&TaskHolder) -> Result<bool, TaskFault>,
) -> Result<bool, TaskFault> {
    let Some(since) = queued
        .iter()
        .filter_map(|letter| parse_limit_timestamp(&letter.sent_at))
        .min()
    else {
        return Ok(false);
    };
    for told in store
        .unread_notice_recipients(role, since)
        .map_err(|_| internal())?
    {
        for letter in queued {
            if let Some(to) = told.get(&letter.id)
                && !reachable(to)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The idle agent's unread mail has a notice in its recipient's normal mailbox.
pub(crate) fn unread_notice(
    to: TaskHolder,
    work: Option<(String, String)>,
    title: &str,
    oldest: &TaskMail,
    count: usize,
    at: Millis,
) -> PlainNotice {
    let (task_id, assignment_id) = work.map_or((None, None), |(task, assignment)| {
        (Some(task), Some(assignment))
    });
    PlainNotice {
        project_id: oldest.project_id.clone(),
        task_id,
        at,
        notice: Notice {
            to: Some(to),
            text: format!(
                "{title} has been idle and has not read its mail. Unread messages: {count}."
            ),
            data: TaskNotice {
                queued_dispatch_id: None,
                error: None,
                subject: None,
                message_id: Some(oldest.id.clone()),
                event: TaskNoticeEvent::Unread,
                n: None,
                assignment_id,
                receipt_id: None,
                result: None,
                run: None,
            },
            event_index: 0,
        },
    }
}

/// A message that the caller may reply to: its own, or a question that went up to it because nobody
/// answered (tasks.md 3.6).
fn replied_to(
    store: &Store,
    caller: &Caller,
    op: &str,
    id: &str,
    project: &str,
) -> Result<TaskMail, TaskFault> {
    let raised = store
        .mail(id)
        .map_err(|_| internal())?
        .filter(|message| message.project_id == project && message.kind == TaskMailKind::Question)
        .filter(|question| {
            question.raised.as_ref().is_some_and(|raised| {
                if *caller == Caller::Owner {
                    raised.to == TaskRaisedTo::Owner
                } else {
                    raised.pm.is_some() && caller.seat() == Some(ControlSet::Pm)
                }
            })
        });
    match raised {
        Some(question) => Ok(question),
        None => addressed_to(store, caller, op, id, project),
    }
}

/// A direct note or answer can go back to the sender without a task grant.
pub(crate) fn is_direct_reply(caller: &Caller, args: &MailSendArgs) -> bool {
    matches!(
        caller.seat(),
        Some(ControlSet::Worker | ControlSet::Reviewer)
    ) && args.reply_to.is_some()
        && args.task_id.is_none()
        && args.expected_task.is_none()
        && args.kind != Some(MailSendArgsKind::Question)
        && matches!(
            args.to,
            TaskMailTo::Role { .. } | TaskMailTo::RoleKey { .. } | TaskMailTo::Cli { .. }
        )
}

pub(crate) fn reply_sender(
    store: &Store,
    caller: &Caller,
    args: &MailSendArgs,
) -> Result<Option<TaskHolder>, TaskFault> {
    let Some(id) = &args.reply_to else {
        return Ok(None);
    };
    Ok(store
        .mail(id)
        .map_err(|_| internal())?
        .filter(|message| message.project_id == args.project_id && own_mail(message, caller))
        .and_then(|message| chain::actor_holder(&message.from)))
}

/// A message of this project that is the caller's: to confirm, or to reply to.
fn addressed_to(
    store: &Store,
    caller: &Caller,
    op: &str,
    id: &str,
    project: &str,
) -> Result<TaskMail, TaskFault> {
    let message = store
        .mail(id)
        .map_err(|_| internal())?
        .filter(|message| message.project_id == project)
        .ok_or_else(|| missing(caller, op, "message", id))?;
    if !own_mail(&message, caller) {
        return Err(super::denied(caller, op, "outside_scope"));
    }
    Ok(message)
}

fn own_mail(message: &TaskMail, caller: &Caller) -> bool {
    match (&message.to, caller) {
        (TaskMailbox::Owner, Caller::Owner) => true,
        (TaskMailbox::Role { role_id }, Caller::Role { role_id: own, .. }) => role_id == own,
        (TaskMailbox::Cli { session }, Caller::Cli { session: own, .. }) => {
            Some(session) == own.as_ref()
        }
        _ => false,
    }
}

/// What follows a stored message: the owner hears of a question, and the
/// question's task shows that it waits.
pub(crate) fn sent(service: &Arc<Service>, store: &Store, mail: &NewMail) {
    flush(service, store);
    let question = mail.kind == TaskMailKind::Question && mail.to == TaskMailbox::Owner;
    if question {
        notify_owner(service, store, &mail.project_id, &mail.from, &mail.id);
    }
    if !(question || mail.kind == TaskMailKind::Answer) {
        return;
    }
    let task_id = if question {
        mail.task_id.clone()
    } else {
        mail.reply_to
            .as_ref()
            .and_then(|id| store.mail(id).ok().flatten())
            .and_then(|question| question.task_id)
    };
    if let Some(task_id) = task_id
        && let Ok(Some(task)) = store.task(&TaskRef::Id { task_id })
    {
        publish(
            service,
            store,
            SubscriptionData::TaskUpdated(Box::new(TaskUpdatedData {
                task: task.summary,
                event: None,
            })),
        );
    }
}

/// Who a notice about a question names, with the tab the question came from: a
/// role by its title and tab, a session by its name, which has no tab.
pub(super) fn asker(store: &Store, from: &TaskActor) -> Option<(String, Option<String>)> {
    match from {
        TaskActor::Role {
            role_id,
            terminal_id,
            ..
        } => {
            let (_, title, _) = store.mail_role(role_id).ok()??;
            Some((title, terminal_id.clone()))
        }
        TaskActor::Cli { session } => Some((session.clone(), None)),
        TaskActor::Owner | TaskActor::Core => None,
    }
}

/// The notice of core-ipc 4.9. It names who asks and never what, and opens the
/// question in the list of what waits.
pub(super) fn notify_owner(
    service: &Arc<Service>,
    store: &Store,
    project: &str,
    from: &TaskActor,
    question: &str,
) {
    let (Ok(Some(project)), Some((name, _))) = (store.project(project), asker(store, from)) else {
        service.trace("notifications.question_unreadable");
        return;
    };
    service
        .notifications
        .owner_asked(service, Asks::Question, (&project.name, &name), question);
}

pub(crate) fn inbox(
    service: &Service,
    store: &Store,
    caller: &Caller,
    args: &MailInboxArgs,
) -> Result<(MailInboxResult, Delivery), TaskFault> {
    const OP: &str = "mail.inbox";
    let reader = Reader::of(store, caller, OP)?;
    if super::is_solo(store, &reader.project_id)? {
        if args.task_id.is_some() {
            return Err(super::team_required());
        }
    } else {
        super::project(store, caller, OP, &reader.project_id)?;
    }
    let inbox = reader.inbox(args.task_id.as_deref());
    // What a wait has just brought is read here, also before its record (tasks.md 3.2).
    let confirmed = service
        .mail
        .claims
        .confirmed(store, reader.inbox(None))
        .map_err(|_| internal())?;
    let held = reader
        .generation
        .as_ref()
        .is_some_and(|(terminal, generation)| {
            service.pty.linked_key_holds(store, (terminal, *generation))
        });
    let found = if held {
        Vec::new()
    } else {
        store
            .mail_open(inbox, false, args.limit.unwrap_or(PAGE), &confirmed)
            .map_err(|_| internal())?
    };
    let total = store
        .mail_open_count(inbox, &confirmed)
        .map_err(|_| internal())?;
    let (messages, delivery) = reader.answer(service, store, found, Vec::new())?;
    let more = total.saturating_sub(messages.len() as u64);
    Ok((MailInboxResult { messages, more }, delivery))
}

pub(crate) fn ack(
    service: &Service,
    store: &mut Store,
    caller: &Caller,
    args: &MailAckArgs,
) -> Result<MailAckResult, TaskFault> {
    const OP: &str = "mail.ack";
    for id in &args.message_ids {
        let project = store
            .task_mail_project(id)
            .map_err(|_| internal())?
            .ok_or_else(|| missing(caller, OP, "message", id))?;
        addressed_to(store, caller, OP, id, &project)?;
        if super::is_solo(store, &project)?
            && !store.is_run_mail(id).map_err(|_| internal())?
            && !store
                .mail(id)
                .map_err(|_| internal())?
                .is_some_and(|mail| mail.proposal_verdict.is_some())
        {
            return Err(super::denied(caller, OP, "outside_scope"));
        }
    }
    store
        .ack_mail(&args.message_ids, now())
        .map_err(|_| internal())?;
    let messages = read(service, store, &args.message_ids)?;
    flush(service, store);
    Ok(MailAckResult { messages })
}

pub(crate) fn list(
    service: &Service,
    store: &Store,
    caller: &Caller,
    args: &MailListArgs,
) -> Result<MailListResult, TaskFault> {
    super::project(store, caller, "mail.list", &args.project_id)?;
    let mut result = store.mail_list(args).map_err(|_| internal())?;
    for message in &mut result.messages {
        shows_its_way(service, store, message);
    }
    Ok(result)
}

/// Handover's `messages` part (handover.md 6): what a role has not confirmed,
/// left in the mailbox for the new agent to confirm itself.
impl RoleMessages for Service {
    fn open_for(&self, role_id: &str) -> Result<Vec<String>, Unavailable> {
        let store = self.store_handle().ok_or(Unavailable::Unreadable)?;
        let store = store.lock().map_err(|_| Unavailable::Unreadable)?;
        let unreadable = |_: StoreError| Unavailable::Unreadable;
        let Some(project_id) = store.task_role_project(role_id).map_err(unreadable)? else {
            return Ok(Vec::new());
        };
        let holder = TaskHolder::Role {
            role_id: role_id.into(),
        };
        let inbox = Inbox {
            project_id: &project_id,
            holder: &holder,
            task_id: None,
        };
        store
            .mail_open(inbox, false, u64::MAX, &[])
            .map_err(unreadable)?
            .into_iter()
            .map(|message| {
                let from = match &message.from {
                    TaskActor::Owner => "the owner".into(),
                    TaskActor::Core => "adehq".into(),
                    TaskActor::Cli { session } => format!("command line session {session}"),
                    TaskActor::Role { role_id, .. } => store
                        .mail_role(role_id)
                        .map_err(unreadable)?
                        .map_or_else(|| "a removed role".into(), |(_, title, _)| title),
                };
                Ok(format!(
                    "Message {} from {from}, sent {}:\n{}",
                    message.id, message.sent_at, message.text
                ))
            })
            .collect()
    }
}
