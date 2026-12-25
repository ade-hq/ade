//! In-memory owner decisions. Callers check and consume under the store lock
//! that admits the operation, after the operation's own preconditions.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::json;
use tokio::time::{Instant, sleep_until};
use uuid::Uuid;

use crate::{
    events::ConnectionId,
    ipc::{Caller, Fault, error, internal, not_found, receipts::requester},
    store::{Change, Millis, OperationRequest, Store, hash_arguments},
    strictness,
    supervisor::{Service, now, timestamp},
    wire::{
        JsonObject,
        common::{Error, ErrorCode, Principal},
        control::{
            ApprovalDecideArgs, ApprovalInvalidDetails, ApprovalListArgs, ApprovalListResult,
            ApprovalRequiredDetails, ApprovalResult, ApprovalWaitArgs, ControlApproval,
            ControlApprovalInvalidReason as Invalid, ControlApprovalReason as Reason,
            ControlApprovalState as State, ControlApprovalSubject, ControlDecision,
            ControlReceiptRequester, ControlRequester, ControlStrictness, ControlTerms,
        },
        events::SubscriptionData,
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
                role_title: Some(role.title.clone()),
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
        }
    }
}

struct Entry {
    key: Key,
    card: ControlApproval,
    expires: Millis,
    decided: Option<Millis>,
}

#[derive(Default)]
pub(crate) struct Approvals {
    entries: Mutex<HashMap<String, Entry>>,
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
            let changed = approved.changed(&terms);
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
                    .map_err(|_| internal())?
                    .filter(|role| role.removed_at.is_none())
                    .ok_or_else(|| Fault::CapabilityRevoked.into_error())?;
                ControlRequester::Role {
                    role_id: role.id,
                    key: role.key,
                    title: role.title,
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
                expires,
                decided: None,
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
                            let _store = store.lock().expect("store poisoned");
                            let mut entries = service
                                .approvals
                                .entries
                                .lock()
                                .expect("approvals poisoned");
                            refresh(&service, &mut entries, now());
                        }
                    })
                    .await;
                }
            }
        });
        Err(refusal)
    }

    /// Nobody waits any more for an answer about the step of this branch, when the branch holds what
    /// the PM named last.
    pub(crate) fn proposal_held(&self, service: &Service, project: &str, branch: &str) {
        self.forget_proposals(service, project, branch, None);
    }

    /// `kept`: the request that asks now, and what a yes to it would change by what counts now.
    fn forget_proposals(
        &self,
        service: &Service,
        project: &str,
        branch: &str,
        kept: Option<(&Key, &ControlStrictness)>,
    ) {
        let mut entries = self.entries.lock().expect("approvals poisoned");
        for entry in entries.values_mut().filter(|entry| {
            let proposed = entry.card.subject.terms.strictness.as_ref();
            entry.card.state == State::Pending
                && entry.card.project_id.as_deref() == Some(project)
                && proposed.is_some_and(|proposed| {
                    proposed.branch == branch && kept != Some((&entry.key, proposed))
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
            self.forget_proposals(service, &terms.project, &proposed.branch, kept);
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
    ) -> Result<ApprovalResult> {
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
        let state = match (args.decision, &entry.card.subject.terms.strictness) {
            (ControlDecision::Deny, _) => State::Denied,
            (ControlDecision::Approve, None) => State::Approved,
            (ControlDecision::Approve, Some(proposed)) => {
                let (proposed, project) = (proposed.clone(), entry.card.project_id.clone());
                let project = project.ok_or_else(internal)?;
                return press(service, &mut store, entry, &project, &proposed, at);
            }
        };
        transition(service, entry, state, at);
        Ok(ApprovalResult {
            approval: entry.card.clone(),
        })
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

/// The yes to a proposed step sets it at once, in the person's name: the command that asked may
/// have given up long before (strictness.md 4).
fn press(
    service: &Service,
    store: &mut Store,
    entry: &mut Entry,
    project: &str,
    proposed: &ControlStrictness,
    at: Millis,
) -> Result<ApprovalResult> {
    let branch = proposed.branch.as_str();
    let now = strictness::proposed(store, project, branch, proposed.step);
    if now.map_err(|_| internal())? != *proposed {
        transition(service, entry, State::Expired, at);
        let changed = vec!["strictness".into()];
        return Err(invalid(
            &entry.card.id,
            Invalid::TermsChanged,
            Some(changed),
        ));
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
    Ok(ApprovalResult {
        approval: entry.card.clone(),
    })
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
