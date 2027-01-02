//! What the plan chose and why, as `pick.history` keeps it (pick.md, Decision history).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use uuid::Uuid;

use super::*;
use crate::{
    store::Change,
    supervisor::timestamp,
    wire::{
        accounts::AccountLimitReading,
        common::Principal,
        pick::{
            AssignmentMethod, DecisionRecord, DecisionResult, IntentLabel, LaunchState,
            OutcomeEvent,
        },
        tasks::TaskActor,
    },
};

/// An evaluation with what its record needs from that moment.
pub(super) struct Made {
    pub(super) decision: Decision,
    /// Absent when the choice belongs to a decision that is already kept.
    asked: Option<Asked>,
    id: String,
    at: i64,
    hold_revision: u64,
    journal_revision: Option<i64>,
}

impl Made {
    pub(super) fn now(
        store: &Store,
        criteria: &Criteria,
        decision: Decision,
        asked: Option<Asked>,
    ) -> Result<Self> {
        let at = now();
        let (hold_revision, _) = store.pick_holds(at).map_err(store_failure)?;
        let journal_revision = (criteria.inputs.review.as_ref())
            .map(|_| store.task_max_event().map_err(store_failure))
            .transpose()?
            .and_then(|revision| i64::try_from(revision).ok());
        Ok(Self {
            decision,
            asked,
            id: Uuid::now_v7().to_string(),
            at,
            hold_revision,
            journal_revision,
        })
    }

    fn record(&self, criteria: &Criteria, asked: &Asked, op_id: String) -> DecisionRecord {
        let decision = &self.decision;
        let review = criteria.inputs.review.as_ref();
        let result = match &decision.outcome {
            pick::Outcome::Selected(selection) => DecisionResult::Selected {
                selection: selection.clone(),
            },
            pick::Outcome::Refused { code, retry_at } => DecisionResult::Refused {
                code: (*code).into(),
                retry_at: retry_at.map(timestamp),
            },
        };
        DecisionRecord {
            decision_id: self.id.clone(),
            at: timestamp(self.at),
            op_id,
            actor: asked.actor.clone(),
            project_id: criteria.request.project_id.clone(),
            worktree_id: asked.worktree.clone(),
            role_id: Some(asked.role.clone()),
            task_id: review
                .map(|review| review.task_id.clone())
                .or_else(|| asked.task.clone()),
            subject: review.map(|review| review.subject.clone()),
            intent: match &criteria.request.intent {
                pick::Intent::New { .. } => IntentLabel::New,
                pick::Intent::Override { .. } => IntentLabel::Override,
                pick::Intent::Named(_) => IntentLabel::New,
                pick::Intent::Continue(_) => IntentLabel::Continue,
                // A failback leaves no limit behind: it is a choice among the accounts.
                pick::Intent::Successor(successor) if !successor.table => IntentLabel::New,
                pick::Intent::Retry(..) | pick::Intent::Successor(_) => IntentLabel::Retry,
            },
            // No request names an earlier decision yet.
            parent_id: None,
            assignment: AssignmentMethod::Rule,
            requested_kind: Some(decision.requested_kind),
            effective_kind: Some(decision.kind),
            risk: Some(decision.risk),
            needs: decision.needs.iter().copied().collect(),
            policy: decision.policy.clone(),
            hold_revision: self.hold_revision,
            plan_revision: decision.plan_revision,
            journal_revision: self.journal_revision,
            exception_id: decision.exception_id.clone(),
            result,
            slowed_from: decision.slowed_from.clone(),
            own: match (&criteria.request.intent, &decision.outcome) {
                (pick::Intent::Successor(successor), pick::Outcome::Selected(chosen)) => {
                    successor.given_up(chosen).cloned()
                }
                _ => None,
            },
            considered: decision
                .candidates
                .iter()
                .map(Candidate::recorded)
                .collect(),
            excluded_makers: decision.excluded_makers.clone(),
        }
    }
}

/// The stored numbers of each account of the plan, as the last refused choice saw them.
pub(in crate::pty::lifecycle) type Seen = Arc<Mutex<BTreeMap<String, Option<AccountLimitReading>>>>;

/// Who a choice is made for.
#[derive(Clone)]
pub(in crate::pty::lifecycle) struct Asked {
    /// `None` when the core moves an agent by itself: the move or the handover gives the id.
    op: Option<String>,
    actor: TaskActor,
    /// Nobody waits for the answer, and the same question comes again and again.
    unattended: bool,
    role: String,
    /// A refused first start leaves no role behind.
    registered: bool,
    worktree: Option<String>,
    task: Option<String>,
    seen: Seen,
}

impl Asked {
    pub fn seen(&self) -> Seen {
        self.seen.clone()
    }

    /// By an admitted request, for this role as it stands.
    pub fn by(store: &Store, principal: &Principal, op: Uuid, role: &AdapterRole) -> Result<Self> {
        Ok(Self {
            op: Some(op.to_string()),
            actor: crate::pty::managed::prompt_from(false, Some(principal))
                .unwrap_or(TaskActor::Owner),
            unattended: false,
            ..Self::core(store, role)?
        })
    }

    /// By the core itself.
    pub fn core(store: &Store, role: &AdapterRole) -> Result<Self> {
        let mut tasks = store
            .task_open_for_role(&role.id)
            .map_err(crate::store::dispatch_journal::at!())?;
        Ok(Self {
            op: None,
            actor: TaskActor::Core,
            unattended: true,
            role: role.id.clone(),
            registered: store
                .role(&role.id)
                .map_err(crate::store::dispatch_journal::at!())?
                .is_some(),
            worktree: role.worktree_id.clone(),
            // With several it is not known which of them this is for.
            task: tasks.pop().filter(|_| tasks.is_empty()),
            seen: Seen::default(),
        })
    }

    /// By a recovery attempt, which has an id of its own or the duty's operation.
    pub fn recovery(
        store: &Store,
        duty: Option<&Principal>,
        op: &str,
        role: &AdapterRole,
    ) -> Result<Self> {
        let asked = Self::core(store, role)?;
        Ok(Self {
            op: Some(op.into()),
            actor: duty
                .and_then(|duty| crate::pty::managed::prompt_from(false, Some(duty)))
                .unwrap_or(TaskActor::Core),
            ..asked
        })
    }

    /// The task and the checkout this start names.
    pub fn at(mut self, worktree: Option<&str>, task: Option<&str>) -> Self {
        self.worktree = worktree.map(str::to_owned);
        self.task = task.map(str::to_owned).or(self.task);
        self
    }
}

/// The record of an admitted choice, for the transaction that admits it.
pub(in crate::pty::lifecycle) struct Admitted {
    decision: DecisionRecord,
    event: OutcomeEvent,
}

impl Admitted {
    fn changes(&self) -> [Change<'_>; 2] {
        [
            Change::AppendPickDecision(&self.decision),
            Change::AppendPickOutcome(&self.event),
        ]
    }

    pub fn assigned(mut self, assignment: Option<&str>) -> Self {
        self.event.assignment_id = assignment.map(str::to_owned);
        self
    }
}

/// The changes of a choice that may have no record of its own.
pub(in crate::pty::lifecycle) fn changes(admitted: Option<&Admitted>) -> Vec<Change<'_>> {
    admitted.map_or_else(Vec::new, |admitted| admitted.changes().to_vec())
}

impl Pick {
    /// What the generation keeps, so that its row leads to the decision that started it.
    pub(in crate::pty::lifecycle) fn decision_id(&self) -> &str {
        &self.made.id
    }

    /// Go on with the decision a waiting replacement was admitted with.
    pub(in crate::pty::lifecycle) fn continues(mut self, decision: String) -> Self {
        self.made.id = decision;
        self
    }

    /// The record of this choice as it is admitted. `own` is the id of the core's own move or
    /// handover; without one the choice belongs to the operation that asked for it.
    pub(in crate::pty::lifecycle) fn admitted(
        &self,
        own: Option<&str>,
        generation: u64,
    ) -> Option<Admitted> {
        let asked = self.made.asked.as_ref()?;
        let op = own.or(asked.op.as_deref()).unwrap_or(&self.made.id);
        Some(Admitted {
            decision: self.made.record(&self.criteria, asked, op.to_owned()),
            event: OutcomeEvent {
                decision_id: self.made.id.clone(),
                at: timestamp(now()),
                state: LaunchState::Admitted,
                generation: Some(generation),
                assignment_id: None,
                reason: None,
            },
        })
    }
}

/// Keep a refusal. Nothing starts either way, so one that cannot be kept is still returned.
pub(super) fn refused(service: &Service, store: &mut Store, criteria: &Criteria, made: &Made) {
    let Some(asked) = &made.asked else {
        return;
    };
    // The store is locked since the evaluation, so these are the numbers it went by.
    *asked.seen.lock().expect("seen numbers poisoned") =
        crate::accounts::gate::managed::entries(&criteria.plan.plan)
            .filter_map(|(id, _)| Some((id.to_owned(), store.account(id).ok()??.account.limits)))
            .collect();
    let op = asked.op.clone().unwrap_or_else(|| made.id.clone());
    let mut record = made.record(criteria, asked, op);
    if !asked.registered {
        record.role_id = None;
    }
    let kept = (|| {
        if asked.unattended
            && let Some(last) = store.last_pick(&record.project_id, &asked.role)?
            && same_refusal(&last, &record)
        {
            return Ok(());
        }
        store.apply(&[Change::AppendPickDecision(&record)])
    })();
    if kept.is_err() {
        service.trace("pick.refusal_not_recorded");
    }
}

/// Whether both refuse with the same code, the same accounts and the same reasons. A reset that
/// moved is no news, and an admitted choice between them is not a refusal, so it ends the row.
fn same_refusal(last: &DecisionRecord, next: &DecisionRecord) -> bool {
    type Reasons<'a> = BTreeSet<(Option<&'a str>, Vec<&'a str>)>;
    fn told(record: &DecisionRecord) -> Option<(&str, Reasons<'_>)> {
        let DecisionResult::Refused { code, .. } = &record.result else {
            return None;
        };
        let rows = record.considered.iter().map(|row| {
            let reasons = row.blockers.iter().map(|blocker| blocker.reason.as_str());
            (row.account_id.as_deref(), reasons.collect())
        });
        Some((code, rows.collect()))
    }
    told(last).is_some_and(|last| told(next) == Some(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(code: &str, account: &str, reason: &str, until: i64) -> DecisionRecord {
        let tuple = json!({"client":"claude_code", "model":"claude-opus-5-6", "effort":"high"});
        let considered = json!([{
            "kind":"implementation", "tuple":tuple, "tier":0, "effort":"high",
            "launch_effort":"high", "account_id":account, "pool":"primary", "session":"new",
            "blockers":[{"reason":reason, "lifts":{"at":until}}], "windows":[], "read_at":null,
            "gates":[], "pace":[], "reserve":null,
        }]);
        serde_json::from_value(json!({
            "decision_id":Uuid::now_v7(), "at":timestamp(until), "op_id":Uuid::now_v7(),
            "actor":{"kind":"core"}, "project_id":"project", "worktree_id":null,
            "role_id":"role", "task_id":null, "subject":null, "intent":"retry",
            "parent_id":null, "assignment":{"method":"rule"}, "requested_kind":null,
            "effective_kind":null, "risk":null, "needs":[],
            "policy":{"policy":"release", "engine":1}, "hold_revision":0, "plan_revision":0,
            "journal_revision":null, "exception_id":null,
            "result":{"kind":"refused", "code":code, "retry_at":timestamp(until)},
            "considered":considered, "excluded_makers":[],
        }))
        .unwrap()
    }

    /// Event: a role waits for a limit all night and the core asks the plan again at every look.
    #[test]
    fn only_a_new_code_account_or_reason_is_a_new_refusal() {
        let last = refusal("no_account", "first", "no_room", 1_000);
        assert!(same_refusal(
            &last,
            &refusal("no_account", "first", "no_room", 9_000)
        ));
        for next in [
            refusal("account_held", "first", "no_room", 1_000),
            refusal("no_account", "second", "no_room", 1_000),
            refusal("no_account", "first", "account_held", 1_000),
        ] {
            assert!(!same_refusal(&last, &next));
        }
    }
}
