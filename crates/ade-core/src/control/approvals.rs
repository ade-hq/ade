//! In-memory owner decisions. Callers check and consume under the store lock
//! that admits the operation, after the operation's own preconditions. A role
//! whose command has ended hears the answer by mail (control.md 5.2).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::json;
use tokio::time::{Instant, sleep_until};
use uuid::Uuid;

use crate::{
    events::ConnectionId,
    ipc::{Caller, Fault, error, internal, not_found, receipts::requester},
    store::{Change, Millis, OperationRequest, Store, StoreError, hash_arguments, tasks::NewMail},
    strictness,
    supervisor::{Service, now, timestamp},
    wire::{
        JsonObject,
        common::{Error, ErrorCode, Principal},
        control::{
            ApprovalDecideArgs, ApprovalDecideResult, ApprovalInvalidDetails, ApprovalListArgs,
            ApprovalListResult, ApprovalRequiredDetails, ApprovalResult, ApprovalWaitArgs,
            ControlApproval, ControlApprovalInvalidReason as Invalid,
            ControlApprovalReason as Reason, ControlApprovalState as State, ControlApprovalSubject,
            ControlDecision, ControlReceiptRequester, ControlRequester, ControlSet,
            ControlStrictness, ControlTerms,
        },
        events::SubscriptionData,
        tasks::{TaskActor, TaskMailKind, TaskMailbox, TaskRef, TaskState},
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;
const DENIED_MS: Millis = 600_000;
pub(crate) const DEFAULT_PENDING_MS: Millis = 43_200_000;

#[derive(Clone, PartialEq, Eq)]
struct Key {
    caller: ControlReceiptRequester,
    op: String,
    args_hash: [u8; 32],
}

#[derive(Clone)]
pub(crate) struct Request {
    key: Option<Key>,
    id: Option<String>,
    promotion: Option<(String, u64)>,
}

impl Request {
    pub(crate) fn for_receipt(receipt: &OperationRequest, id: Option<&str>) -> Self {
        Self::new(&receipt.principal, &receipt.op, receipt.args_hash, id)
    }

    pub(crate) fn by_value(
        principal: &Principal,
        op: &str,
        args: &JsonObject,
        id: Option<&str>,
    ) -> Result<Self> {
        Ok(Self::new(
            principal,
            op,
            hash_arguments(args).map_err(|_| internal())?,
            id,
        ))
    }

    pub(crate) fn outside(&self) -> bool {
        self.key
            .as_ref()
            .is_some_and(|key| key.caller == ControlReceiptRequester::Outside)
    }

    pub(crate) fn for_promotion(&mut self, role: &str, generation: u64) {
        self.promotion = Some((role.into(), generation));
    }

    pub(crate) fn promotes_role(&self) -> bool {
        self.promotion.is_some()
    }

    pub(crate) fn cli_write(&self) -> Vec<Reason> {
        self.outside()
            .then_some(Reason::CliWrite)
            .into_iter()
            .collect()
    }

    pub(crate) fn role_terms(&self, role: &crate::wire::agents::AdapterRole) -> Terms {
        Terms {
            project: role.project_id.clone(),
            subject: ControlApprovalSubject {
                terms: ControlTerms {
                    set: role.control.as_ref().map(|control| control.set),
                    ..Default::default()
                },
                role_key: Some(role.key.clone()),
                role_title: Some(role.shown_title().into()),
                ..Default::default()
            },
            reasons: self.cli_write(),
        }
    }

    fn new(principal: &Principal, op: &str, args_hash: [u8; 32], id: Option<&str>) -> Self {
        Self {
            key: requester(principal).map(|caller| Key {
                caller,
                op: op.into(),
                args_hash,
            }),
            id: id.map(str::to_owned),
            promotion: None,
        }
    }
}

struct Entry {
    key: Key,
    card: ControlApproval,
    promotion: Option<(String, u64)>,
    expires: Millis,
    decided: Option<Millis>,
    /// The connections of the commands that were told to wait here. `ade` holds one for its whole
    /// run, so nobody waits once none of them is open. Empty: no command ever waited, as with a
    /// queued dispatch, which the core carries out itself.
    asked: Vec<ConnectionId>,
    /// The command as `ade` quotes it for the shell it runs in.
    command: Option<String>,
    /// A command came back for the answer.
    heard: bool,
    /// The role has its letter of the answer.
    written: bool,
    /// The yes ran out unused.
    lapsed: bool,
    lapse_written: bool,
}

#[derive(Clone, Copy)]
enum Letter {
    Allowed,
    Denied,
    /// The yes to a proposed step, which set it at once.
    Set,
    Lapsed,
}

impl Entry {
    /// The letter the role is owed now. One place says it, so a command gets its answer or the
    /// role its letter. `open` says whether a connection is still there.
    fn due(&self, open: impl Fn(ConnectionId) -> bool) -> Option<Letter> {
        if self.asked.is_empty() || !matches!(self.key.caller, ControlReceiptRequester::Role { .. })
        {
            return None;
        }
        if self.lapsed {
            return (!self.lapse_written).then_some(Letter::Lapsed);
        }
        if self.written || self.heard || self.asked.iter().any(|id| open(*id)) {
            return None;
        }
        match self.card.state {
            State::Approved => Some(Letter::Allowed),
            State::Denied => Some(Letter::Denied),
            State::Used if self.card.subject.terms.strictness.is_some() => Some(Letter::Set),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Approvals {
    entries: Mutex<HashMap<String, Entry>>,
    /// The store refused a letter at the last post.
    refused: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct Terms {
    pub project: String,
    pub subject: ControlApprovalSubject,
    pub reasons: Vec<Reason>,
}

#[derive(Clone)]
pub(crate) struct Checked {
    id: Option<String>,
    terms: Terms,
}

impl Checked {
    /// The person was asked about this request and said yes.
    pub(crate) fn approved(&self) -> bool {
        self.id.is_some()
    }

    pub(crate) fn approved_payer(&self) -> bool {
        self.approved()
            && self
                .terms
                .reasons
                .iter()
                .any(|reason| matches!(reason, Reason::PayerUnknown | Reason::ApiAccount))
    }

    pub(crate) fn recheck(&self, service: &Service, current: &Terms) -> Result<()> {
        let changed = self.terms.changed(current);
        let Some(id) = &self.id else {
            if changed
                .iter()
                .any(|field| matches!(field.as_str(), "sandbox" | "sandbox_by"))
            {
                return Err(error(
                    ErrorCode::Conflict,
                    "The worktree sandbox preference changed",
                    true,
                    json!({"state": "terms_changed"}),
                ));
            }
            return Ok(());
        };
        if changed.is_empty() {
            return Ok(());
        }
        service.approvals.set_state(service, id, State::Expired);
        Err(invalid(id, Invalid::TermsChanged, Some(changed)))
    }
}

impl Terms {
    fn changed(&self, new: &Self) -> Vec<String> {
        let old = serde_json::to_value(&self.subject.terms).expect("terms serialize");
        let new_fields = serde_json::to_value(&new.subject.terms).expect("terms serialize");
        let old = old.as_object().expect("terms are an object");
        let new_fields = new_fields.as_object().expect("terms are an object");
        let mut changed = old
            .keys()
            .chain(new_fields.keys())
            .filter(|key| old.get(*key) != new_fields.get(*key))
            .cloned()
            .collect::<Vec<_>>();
        if self.project != new.project {
            changed.push("project_id".into());
        }
        changed.extend(
            new.reasons
                .iter()
                .filter(|reason| !self.reasons.contains(reason))
                .map(|reason| {
                    serde_json::to_value(reason)
                        .expect("reason serializes")
                        .as_str()
                        .expect("reason name")
                        .into()
                }),
        );
        changed.sort_unstable();
        changed.dedup();
        changed
    }
}

impl Approvals {
    pub(crate) fn validate_token(&self, service: &Service, request: &Request) -> Result<()> {
        let Some(id) = request.id.as_deref() else {
            return Ok(());
        };
        let store = service.store_handle().ok_or_else(internal)?;
        let _store = store.lock().expect("store poisoned");
        let mut entries = self.entries.lock().expect("approvals poisoned");
        refresh(service, &mut entries, now());
        token(&mut entries, request, id).map(|_| ())
    }

    pub(crate) fn approved_for_role_since(
        &self,
        service: &Service,
        id: &str,
        project: &str,
        role_key: &str,
        stopped_at: Millis,
    ) -> Result<bool> {
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        super::consent::require_project(&store, project)?;
        let mut entries = self.entries.lock().expect("approvals poisoned");
        refresh(service, &mut entries, now());
        Ok(entries.get(id).is_some_and(|entry| {
            entry.card.state == State::Approved
                && entry.card.project_id.as_deref() == Some(project)
                && entry.card.subject.role_key.as_deref() == Some(role_key)
                && entry.decided.is_some_and(|decided| decided >= stopped_at)
        }))
    }

    pub(crate) fn queued_proof(
        &self,
        service: &Service,
        request: &Request,
    ) -> Result<Option<String>> {
        let Some(key) = &request.key else {
            return Ok(None);
        };
        let mut entries = self.entries.lock().expect("approvals poisoned");
        refresh(service, &mut entries, now());
        if let Some(entry) = entries
            .values()
            .find(|entry| &entry.key == key && entry.card.state == State::Approved)
        {
            return Ok(Some(entry.card.id.clone()));
        }
        if let Some(entry) = entries
            .values()
            .find(|entry| &entry.key == key && entry.card.state == State::Pending)
        {
            return Err(required(&entry.card));
        }
        if let Some(entry) = entries
            .values()
            .find(|entry| &entry.key == key && entry.card.state == State::Denied)
        {
            return Err(invalid(&entry.card.id, Invalid::Denied, None));
        }
        if let Some(entry) = entries
            .values()
            .find(|entry| &entry.key == key && entry.card.state == State::Expired)
        {
            return Err(invalid(&entry.card.id, Invalid::Expired, None));
        }
        Ok(None)
    }

    pub(crate) fn check(
        &self,
        service: &Arc<Service>,
        store: &Store,
        request: &Request,
        terms: Terms,
    ) -> Result<Checked> {
        let Some(key) = &request.key else {
            return if let Some(id) = &request.id {
                Err(invalid(id, Invalid::Mismatch, None))
            } else {
                Ok(Checked { id: None, terms })
            };
        };
        let at = now();
        let mut entries = self.entries.lock().expect("approvals poisoned");
        refresh(service, &mut entries, at);
        if let Some(id) = &request.id {
            let entry = token(&mut entries, request, id)?;
            let approved = Terms {
                project: entry.card.project_id.clone().unwrap_or_default(),
                subject: entry.card.subject.clone(),
                reasons: entry.card.reasons.clone(),
            };
            let mut changed = approved.changed(&terms);
            if entry.promotion != request.promotion {
                changed.push("role_generation".into());
            }
            if !changed.is_empty() {
                transition(service, entry, State::Expired, at);
                return Err(invalid(id, Invalid::TermsChanged, Some(changed)));
            }
            return Ok(Checked {
                id: Some(id.clone()),
                terms,
            });
        }
        if terms.reasons.is_empty() {
            return Ok(Checked { id: None, terms });
        }
        if let Some(entry) = entries
            .values()
            .find(|entry| &entry.key == key && entry.card.state == State::Denied)
        {
            return Err(invalid(&entry.card.id, Invalid::Denied, None));
        }
        if let Some(entry) = entries.values().find(|entry| {
            &entry.key == key && matches!(entry.card.state, State::Pending | State::Approved)
        }) {
            return Err(required(&entry.card));
        }
        let requester = match &key.caller {
            ControlReceiptRequester::Role { role_id } => {
                let role = store
                    .role(role_id)
                    .map_err(crate::store::dispatch_journal::at!())?
                    .filter(|role| role.removed_at.is_none())
                    .ok_or_else(|| Fault::CapabilityRevoked.into_error())?;
                ControlRequester::Role {
                    title: role.shown_title().into(),
                    role_id: role.id,
                    key: role.key,
                }
            }
            ControlReceiptRequester::Session { name, .. } => ControlRequester::Cli {
                session: Some(name.clone()),
            },
            ControlReceiptRequester::Outside => ControlRequester::Cli { session: None },
        };
        let expires = at.saturating_add(service.approval_pending_ms);
        let card = ControlApproval {
            id: Uuid::now_v7().to_string(),
            project_id: Some(terms.project),
            requester,
            op: key.op.clone(),
            reasons: terms.reasons,
            subject: terms.subject,
            state: State::Pending,
            created_at: timestamp(at),
            expires_at: timestamp(expires),
            decided_at: None,
        };
        publish(service, &card);
        service
            .notifications
            .control_approval(service, store, &card);
        let refusal = required(&card);
        entries.insert(
            card.id.clone(),
            Entry {
                key: key.clone(),
                card,
                promotion: request.promotion.clone(),
                expires,
                decided: None,
                asked: Vec::new(),
                command: None,
                heard: false,
                written: false,
                lapsed: false,
                lapse_written: false,
            },
        );
        drop(entries);
        let service = Arc::downgrade(service);
        tokio::spawn(async move {
            let delay = Duration::from_millis(expires.saturating_sub(now()).max(0) as u64);
            if let Some(deadline) = Instant::now().checked_add(delay) {
                sleep_until(deadline).await;
                if let Some(service) = service.upgrade() {
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Some(store) = service.store_handle() {
                            let store = store.lock().expect("store poisoned");
                            service.approvals.post(&service, &store, false);
                        }
                    })
                    .await;
                }
            }
        });
        Err(refusal)
    }

    /// Nobody waits any more for an answer about the step of this branch or task, when it holds
    /// what the PM named last.
    pub(crate) fn proposal_held(&self, service: &Service, project: &str, place: Place<'_>) {
        self.forget_proposals(service, project, place, None);
    }

    /// `kept`: the request that asks now, and what a yes to it would change by what counts now.
    fn forget_proposals(
        &self,
        service: &Service,
        project: &str,
        place: Place<'_>,
        kept: Option<(&Key, &ControlStrictness)>,
    ) {
        let mut entries = self.entries.lock().expect("approvals poisoned");
        for entry in entries.values_mut().filter(|entry| {
            let proposed = entry.card.subject.terms.strictness.as_ref();
            entry.card.state == State::Pending
                && entry.card.project_id.as_deref() == Some(project)
                && proposed.is_some_and(|proposed| {
                    Place::of(proposed) == place && kept != Some((&entry.key, proposed))
                })
        }) {
            transition(service, entry, State::Expired, now());
        }
    }

    /// Asks the person about the step of a branch, and gives the refusal that says so. A newer
    /// proposal takes the place of the one before, so that no card for an older wish is left. The same
    /// one keeps its card as long as the card still says what a yes would change.
    pub(crate) fn propose(
        &self,
        service: &Arc<Service>,
        store: &Store,
        request: &Request,
        terms: Terms,
    ) -> Error<ErrorCode> {
        if let Some(proposed) = &terms.subject.terms.strictness {
            let kept = request.key.as_ref().map(|key| (key, proposed));
            self.forget_proposals(service, &terms.project, Place::of(proposed), kept);
        }
        // The yes itself sets the step, so no request ever goes through with one.
        match self.check(service, store, request, terms) {
            Ok(_) => internal(),
            Err(refusal) => refusal,
        }
    }

    pub(crate) fn consume(&self, service: &Service, checked: &Checked) {
        if let Some(id) = &checked.id {
            self.set_state(service, id, State::Used);
        }
    }

    fn set_state(&self, service: &Service, id: &str, state: State) {
        if let Some(entry) = self.entries.lock().expect("approvals poisoned").get_mut(id) {
            transition(service, entry, state, now());
        }
    }

    pub(crate) fn list(
        &self,
        service: &Service,
        args: &ApprovalListArgs,
    ) -> Result<ApprovalListResult> {
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        if let Some(project) = &args.project_id {
            super::consent::require_project(&store, project)?;
        }
        let mut entries = self.entries.lock().expect("approvals poisoned");
        refresh(service, &mut entries, now());
        let mut pending = Vec::new();
        let mut decided = Vec::new();
        for entry in entries.values().filter(|entry| {
            args.project_id
                .as_ref()
                .is_none_or(|project| entry.card.project_id.as_ref() == Some(project))
        }) {
            if entry.card.state == State::Pending {
                pending.push(entry.card.clone());
            } else {
                decided.push(entry.card.clone());
            }
        }
        pending.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        decided.sort_unstable_by(|a, b| {
            b.decided_at
                .cmp(&a.decided_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        pending.extend(decided.into_iter().take(50));
        Ok(ApprovalListResult { approvals: pending })
    }

    pub(crate) fn decide(
        &self,
        service: &Service,
        principal: &Principal,
        args: &ApprovalDecideArgs,
    ) -> Result<ApprovalDecideResult> {
        let store = service.store_handle().ok_or_else(internal)?;
        let mut store = store.lock().expect("store poisoned");
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        let mut entries = self.entries.lock().expect("approvals poisoned");
        let at = now();
        refresh(service, &mut entries, at);
        let entry = entries
            .get_mut(&args.approval_id)
            .ok_or_else(|| not_found("approval", &args.approval_id))?;
        if entry.card.state != State::Pending {
            return Err(error(
                ErrorCode::Conflict,
                "The approval was already decided",
                false,
                json!({"state": entry.card.state}),
            ));
        }
        match (args.decision, &entry.card.subject.terms.strictness) {
            (ControlDecision::Deny, _) => transition(service, entry, State::Denied, at),
            (ControlDecision::Approve, None) => transition(service, entry, State::Approved, at),
            (ControlDecision::Approve, Some(proposed)) => {
                let (proposed, project) = (proposed.clone(), entry.card.project_id.clone());
                let project = project.ok_or_else(internal)?;
                press(service, &mut store, entry, &project, &proposed, at)?;
            }
        }
        let card = entry.card.clone();
        let told = match (entry.due(|id| service.hub.is_open(id)), &entry.key.caller) {
            (Some(Letter::Allowed), ControlReceiptRequester::Role { role_id }) => {
                Some(role_id.clone())
            }
            _ => None,
        };
        drop(entries);
        // Read before the letter is written: an open wait takes it at once.
        let letter = told.map(|role| service.pty.letter_reader(service, &store, &role));
        // The window says its sentence only of a letter that stands.
        let answered = self.post(service, &store, false);
        Ok(ApprovalDecideResult {
            letter: letter.filter(|_| answered.contains(&card.id)),
            approval: card,
        })
    }

    /// A command was told to wait for the owner here.
    pub(crate) fn listens(&self, service: &Service, id: &str, connection: ConnectionId) {
        let Some(store) = service.store_handle() else {
            return;
        };
        let store = store.lock().expect("store poisoned");
        if let Some(entry) = self.entries.lock().expect("approvals poisoned").get_mut(id)
            && !entry.asked.contains(&connection)
        {
            entry.asked.push(connection);
        }
        self.post(service, &store, false);
    }

    /// The role whose command asked for this approval. Takes no store lock.
    pub(crate) fn asker(&self, id: &str) -> Option<String> {
        let entries = self.entries.lock().expect("approvals poisoned");
        match &entries.get(id)?.key.caller {
            ControlReceiptRequester::Role { role_id } => Some(role_id.clone()),
            _ => None,
        }
    }

    fn quoted(&self, id: &str, command: &str) {
        if let Some(entry) = self.entries.lock().expect("approvals poisoned").get_mut(id) {
            entry.command = Some(command.to_owned());
        }
    }

    /// A command has its answer once its request comes again after it. One whose connection is
    /// gone by now is refused, since its role reads the letter instead. Takes no store lock.
    pub(crate) fn came_back(
        &self,
        service: &Service,
        request: &Request,
        connection: ConnectionId,
    ) -> Result<()> {
        let Some(key) = &request.key else {
            return Ok(());
        };
        let mut entries = self.entries.lock().expect("approvals poisoned");
        for entry in entries.values_mut().filter(|entry| {
            &entry.key == key
                && entry.card.state != State::Pending
                && request.id.as_ref().is_none_or(|id| *id == entry.card.id)
        }) {
            if !service.hub.is_open(connection) {
                return Err(Fault::ShuttingDown.into_error());
            }
            entry.heard = true;
        }
        Ok(())
    }

    /// A connection closed: what it waited for goes by mail.
    pub(crate) fn gone(&self, service: &Service, connection: ConnectionId) {
        let waited = self
            .entries
            .lock()
            .expect("approvals poisoned")
            .values()
            .any(|entry| entry.asked.contains(&connection));
        if waited && let Some(store) = service.store_handle() {
            let store = store.lock().expect("store poisoned");
            self.post(service, &store, false);
        }
    }

    /// The core is about to close every connection, and forgets the approvals with its memory.
    pub(crate) fn stopping(&self, service: &Service) {
        if let Some(store) = service.store_handle() {
            let store = store.lock().expect("store poisoned");
            self.post(service, &store, true);
        }
    }

    /// The mail tick: writes again what the store refused.
    pub(crate) fn retry(&self, service: &Service, store: &Store) {
        if self.refused.load(Ordering::Relaxed) {
            self.post(service, store, false);
        }
    }

    /// Writes the letters that are due and names the requests whose letter of the answer now
    /// stands in the mailbox; that of a yes which ran out is not one. The caller holds the store
    /// lock, so no other post runs beside this one. A letter the store refused stays owed to the
    /// next post.
    ///
    /// A yes whose end has passed is ended here first. Its timer needs the store lock too, and a
    /// tick or a press may get that before it.
    ///
    /// Where another connection holds the store, each insert waits for it under that lock, so the
    /// post ends at the first one it refuses for this, whether the tick or a person's press
    /// brought it. The post at the core's stop is the last, and tries them all.
    fn post(&self, service: &Service, store: &Store, stopping: bool) -> Vec<String> {
        let open = |id| !stopping && service.hub.is_open(id);
        let mut answered = Vec::new();
        let mut wrote = false;
        let mut refused = false;
        let mut entries = self.entries.lock().expect("approvals poisoned");
        refresh(service, &mut entries, now());
        let mut due = entries
            .values_mut()
            .filter_map(|entry| entry.due(open).map(|letter| (letter, entry)))
            .collect::<Vec<_>>();
        due.sort_unstable_by(|a, b| a.1.card.id.cmp(&b.1.card.id));
        for (letter, entry) in due {
            let ControlReceiptRequester::Role { role_id } = &entry.key.caller else {
                continue;
            };
            let text = letter_text(letter, &entry.card, entry.command.as_deref());
            let stands = match write_letter(store, role_id, text) {
                Ok(stands) => stands,
                Err(error) => {
                    // After the stop's pass nothing writes it: the approvals go with the memory.
                    service.trace(if stopping {
                        "approval.letter_lost"
                    } else {
                        "approval.letter_failed"
                    });
                    refused = true;
                    // Any other failure is this letter's own, and shuts out none behind it.
                    if error.busy() && !stopping {
                        break;
                    }
                    continue;
                }
            };
            wrote |= stands;
            match letter {
                Letter::Lapsed => entry.lapse_written = true,
                _ => {
                    entry.written = true;
                    if stands {
                        answered.push(entry.card.id.clone());
                    }
                }
            }
        }
        self.refused.store(refused, Ordering::Relaxed);
        drop(entries);
        if wrote {
            crate::tasks::mail::flush(service, store);
        }
        answered
    }

    fn status(
        &self,
        service: &Service,
        caller: &ControlReceiptRequester,
        id: &str,
    ) -> Result<(ApprovalResult, Millis)> {
        let store = service.store_handle().ok_or_else(internal)?;
        let _store = store.lock().expect("store poisoned");
        let mut entries = self.entries.lock().expect("approvals poisoned");
        refresh(service, &mut entries, now());
        let entry = entries
            .get(id)
            .filter(|entry| &entry.key.caller == caller)
            .ok_or_else(|| not_found("approval", id))?;
        Ok((
            ApprovalResult {
                approval: entry.card.clone(),
            },
            entry.expires,
        ))
    }
}

pub(crate) struct Wait {
    service: Arc<Service>,
    caller: ControlReceiptRequester,
    id: String,
    deadline: Instant,
    _slot: crate::pty::WaitSlot,
    _role_wait: Option<crate::tasks::wait::RoleWait>,
}

impl Wait {
    pub(crate) fn prepare(
        service: &Arc<Service>,
        principal: &Principal,
        args: &ApprovalWaitArgs,
        identity: &Caller,
    ) -> Result<Self> {
        let caller =
            requester(principal).ok_or_else(|| not_found("approval", &args.approval_id))?;
        service
            .approvals
            .status(service, &caller, &args.approval_id)?;
        if let Some(command) = &args.command {
            service.approvals.quoted(&args.approval_id, command);
        }
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        Ok(Self {
            service: service.clone(),
            caller,
            id: args.approval_id.clone(),
            deadline: Instant::now() + Duration::from_millis(u64::from(args.wait_ms)),
            _slot: service.pty.wait_slot()?,
            _role_wait: crate::tasks::wait::RoleWait::track(service, &store, identity)?,
        })
    }

    pub(crate) async fn finish(self, connection: ConnectionId) -> Result<ApprovalResult> {
        // A command that lost its connection asks again from a new one.
        self.service
            .approvals
            .listens(&self.service, &self.id, connection);
        loop {
            let changed = self.service.pty.wait_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            self.service.pty.check_stopping()?;
            if !self.service.hub.is_open(connection) {
                return Err(Fault::ShuttingDown.into_error());
            }
            let (result, expires) =
                self.service
                    .approvals
                    .status(&self.service, &self.caller, &self.id)?;
            let clock = Instant::now();
            if result.approval.state != State::Pending || clock >= self.deadline {
                return Ok(result);
            }
            let next = self.deadline.min(
                clock
                    + Duration::from_millis(
                        u64::try_from(expires.saturating_sub(now()))
                            .unwrap_or_default()
                            .min(60_000),
                    ),
            );
            tokio::select! {
                _ = changed => {}
                _ = sleep_until(next) => {}
            }
        }
    }
}

/// What a proposed step is for. A task keeps its proposal when it is merged elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place<'a> {
    Branch(&'a str),
    Task(&'a str),
}

impl<'a> Place<'a> {
    fn of(proposed: &'a ControlStrictness) -> Self {
        match &proposed.task {
            Some(task) => Self::Task(&task.task_id),
            None => Self::Branch(&proposed.branch),
        }
    }
}

fn terms_changed(service: &Service, entry: &mut Entry, at: Millis) -> Error<ErrorCode> {
    transition(service, entry, State::Expired, at);
    let changed = vec!["strictness".into()];
    invalid(&entry.card.id, Invalid::TermsChanged, Some(changed))
}

/// The yes to the proposed step of a task. The task is open, its PM may still propose in the
/// project, and a yes would change what the card says: anything else is a changed term.
fn press_task(
    service: &Service,
    store: &mut Store,
    entry: &mut Entry,
    project: &str,
    proposed: &ControlStrictness,
    task_id: &str,
    at: Millis,
) -> Result<()> {
    let reference = TaskRef::Id {
        task_id: task_id.into(),
    };
    let task = store.task(&reference).map_err(|_| internal())?;
    let asker_proposes = match &entry.key.caller {
        ControlReceiptRequester::Role { role_id } => store
            .roles(Some(project), false)
            .map_err(|_| internal())?
            .into_iter()
            .find(|role| role.id == *role_id)
            .is_some_and(|role| {
                let set = role.control.as_ref().map_or_else(
                    || ControlSet::for_owner_key(&role.key),
                    |control| control.set,
                );
                set == ControlSet::Pm
            }),
        // A session is bound to its project and its seat until it ends.
        _ => true,
    };
    let Some(task) = task.filter(|task| {
        asker_proposes
            && task.summary.project_id == project
            && task.summary.state == TaskState::Open
    }) else {
        return Err(terms_changed(service, entry, at));
    };
    let now = strictness::proposed_for_task(store, &task, proposed.step);
    if now.map_err(|_| internal())? != *proposed {
        return Err(terms_changed(service, entry, at));
    }
    let moved = strictness::task_step(store, task, proposed.step, at)?;
    let Some(row) = &moved.entry else {
        return Err(terms_changed(service, entry, at));
    };
    let since = store.task_max_event().map_err(|_| internal())?;
    store
        .apply(&[Change::UpdateTask(&moved.task, row)])
        .map_err(|_| internal())?;
    transition(service, entry, State::Used, at);
    crate::tasks::publish(service, store, since);
    service.hub.publish(
        SubscriptionData::StrictnessUpdated {
            project_id: project.into(),
        },
        None,
    );
    Ok(())
}

/// The yes to a proposed step sets it at once, in the person's name: the command that asked may
/// have given up long before (strictness.md 4).
fn press(
    service: &Service,
    store: &mut Store,
    entry: &mut Entry,
    project: &str,
    proposed: &ControlStrictness,
    at: Millis,
) -> Result<()> {
    if let Some(task) = &proposed.task {
        return press_task(service, store, entry, project, proposed, &task.task_id, at);
    }
    let branch = proposed.branch.as_str();
    let now = strictness::proposed(store, project, branch, proposed.step);
    if now.map_err(|_| internal())? != *proposed {
        return Err(terms_changed(service, entry, at));
    }
    let step = strictness::accepted(store, project, proposed.step, at)?;
    let change = Change::SetStrictness {
        project,
        branch: Some(branch),
        strictness: step.as_ref(),
    };
    store.apply(&[change]).map_err(|_| internal())?;
    transition(service, entry, State::Used, at);
    service.hub.publish(
        SubscriptionData::StrictnessUpdated {
            project_id: project.into(),
        },
        None,
    );
    Ok(())
}

fn token<'a>(
    entries: &'a mut HashMap<String, Entry>,
    request: &Request,
    id: &str,
) -> Result<&'a mut Entry> {
    let key = request
        .key
        .as_ref()
        .ok_or_else(|| invalid(id, Invalid::Mismatch, None))?;
    let entry = entries
        .get_mut(id)
        .ok_or_else(|| invalid(id, Invalid::Unknown, None))?;
    if &entry.key != key {
        return Err(invalid(id, Invalid::Mismatch, None));
    }
    let invalid_reason = match entry.card.state {
        State::Pending => Invalid::Pending,
        State::Denied => Invalid::Denied,
        State::Expired => Invalid::Expired,
        State::Used => Invalid::Used,
        State::Approved => return Ok(entry),
    };
    Err(invalid(id, invalid_reason, None))
}

fn refresh(service: &Service, entries: &mut HashMap<String, Entry>, at: Millis) {
    entries.retain(|_, entry| {
        if entry.card.state == State::Denied {
            return entry
                .decided
                .is_some_and(|decided| at.saturating_sub(decided) < DENIED_MS);
        }
        if at >= entry.expires && matches!(entry.card.state, State::Pending | State::Approved) {
            entry.lapsed = entry.card.state == State::Approved;
            transition(service, entry, State::Expired, at);
        }
        true
    });
}

fn transition(service: &Service, entry: &mut Entry, state: State, at: Millis) {
    entry.card.state = state;
    entry.card.decided_at = Some(timestamp(at));
    entry.decided = Some(at);
    publish(service, &entry.card);
}

fn publish(service: &Service, card: &ControlApproval) {
    service.hub.publish(
        SubscriptionData::ControlApprovalUpdated(ApprovalResult {
            approval: card.clone(),
        }),
        card.project_id.clone(),
    );
    service.pty.wait_changed.notify_waiters();
    service.platform.trace.emit(
        "ade-core",
        None,
        ade_platform::Stage::ControlApproval {
            op: card.op.clone(),
            reasons: card
                .reasons
                .iter()
                .map(|reason| {
                    serde_json::to_value(reason)
                        .expect("reason serializes")
                        .as_str()
                        .expect("reason name")
                        .to_owned()
                })
                .collect::<Vec<_>>(),
            decision: serde_json::to_value(card.state)
                .expect("state serializes")
                .as_str()
                .expect("state name")
                .into(),
        },
    );
}

/// One note of the core to a role, and whether it stands. A role that was removed has nobody to
/// read it, so nothing is owed to it.
fn write_letter(
    store: &Store,
    role_id: &str,
    text: String,
) -> std::result::Result<bool, StoreError> {
    let Some(role) = store
        .role(role_id)?
        .filter(|role| role.removed_at.is_none())
    else {
        return Ok(false);
    };
    store.put_mail(&NewMail {
        id: Uuid::now_v7().to_string(),
        project_id: role.project_id,
        task_id: None,
        from: TaskActor::Core,
        owner_source: None,
        to: TaskMailbox::Role { role_id: role.id },
        kind: TaskMailKind::Note,
        text,
        reply_to: None,
        sent_at: now(),
    })?;
    Ok(true)
}

/// What the role reads. The command is quoted as the agent's own shell reads it, or not at all.
fn letter_text(letter: Letter, card: &ControlApproval, command: Option<&str>) -> String {
    if matches!(letter, Letter::Set) {
        return "The owner allowed your proposal and adehq has set the step. Do not run the \
                command again."
            .into();
    }
    let subject = &card.subject;
    let strictness = subject.terms.strictness.as_ref();
    let about = subject
        .role_key
        .as_deref()
        .or_else(|| {
            strictness.map(|proposed| match &proposed.task {
                Some(task) => task.key.as_str(),
                None => proposed.branch.as_str(),
            })
        })
        .or(subject.worktree_path.as_deref());
    let what = about.map_or_else(|| card.op.clone(), |about| format!("{} ({about})", card.op));
    let line = command.map_or_else(String::new, |line| format!("\n{line}"));
    match letter {
        Letter::Allowed => {
            let again = match command {
                None => "Run exactly the same command again.\n".into(),
                // `ade` marks a command that it had to cut.
                Some(cut) if cut.ends_with('…') => format!(
                    "Run the same command with the same brief. It is long and cut here:\n{cut}\n"
                ),
                Some(line) => {
                    let stdin = line
                        .lines()
                        .any(|line| line.ends_with(" --brief -") || line.contains(" --brief - "));
                    let brief = if stdin {
                        "Run it with the same brief on standard input.\n"
                    } else {
                        ""
                    };
                    format!("Run exactly this command again:\n{line}\n{brief}")
                }
            };
            format!(
                "The owner allowed your request: {what}. Your command has ended, so nothing has \
                 happened yet. {again}A changed text or brief is a new request and asks the owner \
                 again. The yes holds until {}. If adehq has restarted since, the owner is asked \
                 again.",
                card.expires_at
            )
        }
        Letter::Denied => format!(
            "The owner did not allow your request: {what}. Do not run this command again unless \
             the owner asks you to.{line}"
        ),
        Letter::Lapsed => format!(
            "The owner's yes for {what} expired unused. Running this command would ask the owner \
             again.{line}"
        ),
        Letter::Set => unreachable!("returned above"),
    }
}

fn required(card: &ControlApproval) -> Error<ErrorCode> {
    error(
        ErrorCode::ApprovalRequired,
        "The owner must approve this request",
        false,
        json!(ApprovalRequiredDetails {
            approval_id: card.id.clone(),
            reasons: card.reasons.clone(),
            expires_at: card.expires_at.clone(),
        }),
    )
}

fn invalid(id: &str, reason: Invalid, changed: Option<Vec<String>>) -> Error<ErrorCode> {
    error(
        ErrorCode::ApprovalInvalid,
        "The approval cannot be used",
        false,
        json!(ApprovalInvalidDetails {
            approval_id: id.into(),
            reason,
            changed,
        }),
    )
}
