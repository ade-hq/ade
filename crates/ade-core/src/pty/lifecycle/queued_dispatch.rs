use super::super::Failure;
use super::{
    Manager, Result, Service, SharedStore, Store, codex_rights, json, now,
    roles::{
        self, AntigravityPreflight, LaunchOptions, PayerApproval, TaskStart,
        roles_approval::resume_source,
    },
};
use crate::{
    accounts::gate::{
        Gates, VENDOR_UNKNOWN, allows_paid_work, asked_refusal, can_ask_limits,
        start_bound::{self, StartBound},
    },
    control::approvals::Request as ApprovalRequest,
    ipc::{Caller, receipts},
    pty::{Session, brought_back::waits_for_a_person, unread::no_first_turn},
    store::{
        AccountRecord, Change, GenerationState, MoveRecord, OperationLookup, TerminalRecord,
        dispatch_journal,
        tasks::{NewMail, dispatch_queue::QueuedDispatch},
    },
    strictness,
    tasks::{
        self, chain, dispatch_queue,
        independence::{Authors, Pool},
        record, returns, reviews,
    },
    wire::{
        accounts::{MoveOutcome, MoveState, parse_limit_timestamp},
        agents::{AdapterRole, AdapterSession, AdapterVerification},
        common::{ErrorCode, Principal},
        tasks::{
            TaskActor, TaskAssignArgs, TaskDispatchPurpose, TaskDispatchQueueReason,
            TaskDispatchQueueState, TaskMailKind, TaskMailbox, TaskSubject,
        },
        terminals::{State, Survivors},
    },
};
use serde_json::Value;
use std::{
    cell::Cell,
    collections::HashMap,
    sync::{Arc, TryLockError, Weak, atomic::Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;

/// How often a queued task is tried while a client has not answered a sign-in or billing
/// check. Then the one who gave the task is told, as after any other refusal.
const ASKED_AT_MOST: u32 = 10;
const INTERNAL_FAILURES: &str = "internal_failures";
const BEFORE_INTERNAL: &str = "before_internal";
/// In delays of a failed recovery attempt: a minute between two tries.
const ASK_AGAIN_AFTER: i64 = 6;

/// The same between two tries of a letter that waits for room: one minute, five, then each fifteen.
const ROOM_AGAIN_AFTER: [i64; 3] = [6, 30, 90];

/// A queued task whose client gave no answer, or whose account has no known room.
#[derive(Clone)]
pub(in crate::pty) struct Unanswered {
    times: u32,
    /// How often in a row the account's limit held it.
    at_limit: usize,
    tried_at: Instant,
    again_at: Instant,
    /// The revision of the project's account plan as it was saved right before that try, for a
    /// task that a limit holds. A plan saved since then, the yes to a copy of the conversation
    /// included, may open another account for the work.
    plan: Option<i64>,
    /// Each spare's last wake for this removal, before the queue tried the plan.
    room_at: HashMap<String, i64>,
    /// When the next try may come after a stale look that followed a question to a vendor's
    /// client or about the payer.
    look_again: Option<Instant>,
}

impl Unanswered {
    /// The same entry after such a look, with its counts and its limit hold as they were.
    fn stale(asked: Option<&Self>, pause: Duration) -> Self {
        let now = Instant::now();
        let kept = asked.cloned().unwrap_or_else(|| Self {
            times: 0,
            at_limit: 0,
            tried_at: now,
            again_at: now,
            plan: None,
            room_at: HashMap::new(),
            look_again: None,
        });
        Self {
            look_again: Some(now + pause),
            ..kept
        }
    }
}

enum Follow {
    Same,
    Deferred,
    Rebound,
    Settled,
}

/// What a try or `follow` tells the pass beside its refusal.
#[derive(Default)]
struct Told {
    /// The hold of the agent's own account, where the try went on to another one.
    own_hold: Option<super::Failure>,
    /// Its "changed" names a standing fact, which a later look would find again: it settles.
    standing: Cell<bool>,
    /// The try came as far as a question that a vendor's client or the payer may be asked.
    asked: Cell<bool>,
    /// The receipt whose transaction admits this letter along with the new generation.
    launch_receipt: Cell<Option<Uuid>>,
    /// This entry has approval given after the recorded stop.
    approved_after_stop: bool,
}

pub(crate) async fn watch(service: Weak<Service>) {
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let Some(service) = service.upgrade() else {
            break;
        };
        if tokio::task::spawn_blocking(move || service.pty.advance_dispatches(&service))
            .await
            .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
type LaunchFaults = std::sync::Mutex<
    HashMap<
        String,
        (
            bool,
            std::sync::mpsc::Sender<Arc<crate::pty::tests_hook::Gate>>,
        ),
    >,
>;

#[cfg(test)]
static LAUNCH_FAULTS: std::sync::LazyLock<LaunchFaults> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

#[cfg(test)]
pub(crate) fn fail_dispatch_launch(
    op: Uuid,
    after_admission: bool,
) -> std::sync::mpsc::Receiver<Arc<crate::pty::tests_hook::Gate>> {
    let (send, receive) = std::sync::mpsc::channel();
    let previous = LAUNCH_FAULTS
        .lock()
        .expect("launch faults poisoned")
        .insert(op.to_string(), (after_admission, send));
    assert!(previous.is_none());
    receive
}

#[cfg(test)]
fn launch_fault() -> super::Failure {
    dispatch_journal::internal(crate::store::StoreError::Io(std::io::Error::from(
        std::io::ErrorKind::PermissionDenied,
    )))
}

impl Manager {
    #[cfg(test)]
    pub(crate) fn park_before_dispatch_pass(
        &self,
        task: &str,
    ) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{task}/dispatch-before"))
    }

    /// Holds the start of this task on another account of the plan, after the plan has named the
    /// account and its client has said who pays, and before the start looks at it for the last
    /// time.
    #[cfg(test)]
    pub(crate) fn park_before_start_elsewhere(
        &self,
        task: &str,
    ) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{task}/dispatch-elsewhere"))
    }

    /// Holds the start of this task from the queue between its two looks at the agent.
    #[cfg(test)]
    pub(crate) fn park_between_dispatch_looks(
        &self,
        task: &str,
    ) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{task}/dispatch-source"))
    }

    /// Holds the start of this task from the queue after it asked who pays and before its last
    /// look at the agent.
    #[cfg(test)]
    pub(crate) fn park_after_dispatch_payer(
        &self,
        task: &str,
    ) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{task}/dispatch-payer"))
    }

    /// Holds the letter of this task after it is prepared and before the last look at its agent.
    #[cfg(test)]
    pub(crate) fn park_before_dispatch_letter(
        &self,
        task: &str,
    ) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{task}/dispatch-letter"))
    }

    #[cfg(test)]
    pub(crate) fn fail_dispatch_follow(&self, op: &str) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{op}/dispatch-follow-fault"))
    }

    #[cfg(test)]
    pub(crate) fn park_after_held_follow(&self, op: &str) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{op}/dispatch-held-follow"))
    }

    #[cfg(test)]
    pub(crate) fn park_after_dispatch_pass(&self, op: &str) -> Arc<crate::pty::tests_hook::Gate> {
        self.park_restart_of(&format!("{op}/dispatch-after"))
    }

    pub(in crate::pty) fn dispatch_key_refusal(
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
        binding: &AdapterSession,
    ) -> Result<Option<Failure>> {
        let Some(id) = resume_source(store, row, binding)? else {
            return Ok(None);
        };
        let account = store.account(&id).map_err(dispatch_journal::at!())?;
        Ok(account.and_then(|account| service.require_start_key(&account).err()))
    }

    pub(in crate::pty) fn idle_dispatch_account_allowed(
        &self,
        service: &Service,
        store: &Store,
        principal: &Principal,
        (row, role): (&TerminalRecord, &AdapterRole),
        binding: &AdapterSession,
        metered: Option<&str>,
    ) -> Result<bool> {
        // A task that a person gives puts the agent to work, as a message does.
        if !super::managed_plan::is_person(principal)
            && let Some(adapter) = store
                .claude_generation(&row.id, row.generation)
                .map_err(dispatch_journal::at!())?
            && waits_for_a_person(service, store, &row.id, &adapter).is_some()
        {
            return Ok(false);
        }
        let Some(plan) = super::managed_plan::read(store, &role.project_id)? else {
            return Ok(true);
        };
        let project = roles::role_project_record(store, &role.project_id)?;
        if project.origin == crate::wire::projects::ProjectOrigin::Sandbox {
            return Ok(true);
        }
        let Some(account_id) = resume_source(store, row, binding)? else {
            return Ok(true);
        };
        if store
            .role_choice(&role.id)
            .map_err(dispatch_journal::at!())?
            .is_some_and(|(client, account)| client == binding.client && account == account_id)
        {
            return Ok(true);
        }
        let account = store
            .account(&account_id)
            .map_err(dispatch_journal::at!())?;
        // A bare resume through the plan only keeps an unchosen source when the
        // plan includes it and permits its billing. Dispatch keeps the conversation
        // on its source, so leave the assignment as mail when that source is excluded.
        Ok(
            crate::accounts::gate::managed::entry(&plan.plan, &account_id).is_some()
                && account.is_some_and(|row| {
                    metered == Some(account_id.as_str())
                        || crate::accounts::moves::metered_refusal(&row).is_none()
                }),
        )
    }

    fn dispatch_waits_for_key(&self, store: &Store, row: &TerminalRecord) -> Result<bool> {
        if row.state == State::Running {
            return Ok(self.linked_key_holds(store, (&row.id, row.generation)));
        }
        let Some(binding) = store
            .claude_account(&row.id, row.generation)
            .map_err(dispatch_journal::at!())?
        else {
            return Ok(false);
        };
        crate::pty::key_sign_in::unattended_refused(
            store,
            &row.id,
            row.generation,
            &binding.account_id,
        )
        .map_err(dispatch_journal::at!())
    }

    fn advance_dispatches(&self, service: &Arc<Service>) {
        if self.check_stopping().is_err() || service.window_close_pending() {
            return;
        }
        let Some(shared) = service.store_handle() else {
            return;
        };
        let _journal = dispatch_journal::queued_pass();
        let Ok(ids) = shared.lock().expect("store poisoned").queued_dispatch_ids() else {
            return;
        };
        let mut unanswered = self.unanswered.lock().expect("unanswered poisoned");
        unanswered.retain(|id, _| ids.contains(id));
        let mut seen = self.seen_dispatches.lock().expect("dispatches poisoned");
        seen.retain(|id, _| ids.contains(id));
        for id in ids {
            let asked = unanswered.get(&id);
            if asked
                .and_then(|asked| asked.look_again)
                .is_some_and(|at| Instant::now() < at)
            {
                continue;
            }
            let early = asked.filter(|asked| Instant::now() < asked.again_at);
            let retry = |times: i64| {
                let pause = service.recovery.retry_ms.saturating_mul(times);
                Duration::from_millis(pause.unsigned_abs())
            };
            let mut entry = {
                let store = shared.lock().expect("store poisoned");
                let Ok(Some(entry)) = store.queued_dispatch(&id) else {
                    continue;
                };
                match store.running_move(&entry.view.target_role_id) {
                    Ok(None) => entry,
                    _ => continue,
                }
            };
            let held = entry.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson);
            if !held && early.is_some_and(|asked| asked.at_limit == 0) {
                continue;
            }
            let has_stop = shared
                .lock()
                .expect("store poisoned")
                .person_stop(&entry.view.target_role_id)
                .map_or(true, |stop| stop.is_some());
            let after_internal = internal_failures(entry.view.error.as_ref()) > 0;
            if after_internal {
                // Account holds still guide selection while the last error describes the retry.
                entry.view.error = before_internal(entry.view.error.as_ref());
            }
            let clear_internal = || {
                if after_internal {
                    let mut store = shared.lock().expect("store poisoned");
                    if clear_internal_failure(service, &mut store, &entry).is_err() {
                        service.trace("dispatch_queue.settlement_failed");
                    }
                }
            };
            let mut told = Told::default();
            #[cfg(test)]
            if held && has_stop {
                self.pass_gate(&format!("{id}/held-dispatch"));
            }
            if !has_stop {
                match self.follow(service, &shared, &entry, &told) {
                    Ok(Follow::Same) => {}
                    Ok(Follow::Deferred) => {
                        clear_internal();
                        continue;
                    }
                    Ok(Follow::Rebound) => {
                        clear_internal();
                        seen.remove(&id);
                        continue;
                    }
                    Ok(Follow::Settled) => {
                        clear_internal();
                        unanswered.remove(&id);
                        seen.remove(&id);
                        continue;
                    }
                    Err(error) => {
                        if error.code != ErrorCode::Internal {
                            clear_internal();
                        }
                        if is_changed(&error) {
                            name_changed(service, "dispatch_queue.changed.follow");
                            if !told.standing.get() {
                                if told.asked.get() {
                                    let pause = retry(ASK_AGAIN_AFTER);
                                    let retry_state = Unanswered::stale(asked, pause);
                                    unanswered.insert(id, retry_state);
                                }
                                continue;
                            }
                        }
                        let mut store = shared.lock().expect("store poisoned");
                        match settle(service, &mut store, &entry, error, &told) {
                            Ok(true) => {
                                let retry_state = Unanswered::stale(asked, retry(ASK_AGAIN_AFTER));
                                unanswered.insert(id, retry_state);
                            }
                            Ok(false) => {}
                            Err(_) => service.trace("dispatch_queue.settlement_failed"),
                        }
                        #[cfg(test)]
                        {
                            drop(store);
                            self.pass_gate(&format!("{}/dispatch-after", entry.view.op_id));
                        }
                        continue;
                    }
                }
            }
            let removal = removal_hold(&entry).is_some();
            let room_at = if removal {
                plan_room(service, &shared, &entry).unwrap_or_default()
            } else {
                HashMap::new()
            };
            if removal
                && let Some(asked) = asked
                && asked.at_limit > 0
                && asked.plan == plan_revision(&shared, &entry)
                && !room_at
                    .iter()
                    .any(|(id, at)| asked.room_at.get(id).is_none_or(|previous| at > previous))
            {
                clear_internal();
                #[cfg(test)]
                self.pass_gate(&format!("{id}/dispatch-held-follow"));
                continue;
            }
            if !removal
                && !held
                && let Some(asked) = early
                && (asked.tried_at.elapsed() < retry(1)
                    || !(limit_has_ended(service, &shared, &entry)
                        || asked.plan != plan_revision(&shared, &entry)))
            {
                clear_internal();
                #[cfg(test)]
                self.pass_gate(&format!("{id}/dispatch-held-follow"));
                continue;
            }
            // A stop or a removal since the first pass wins over the next one. Not so while the task
            // waits for the person's approval, which is the later word, or for this agent's own end,
            // which the stop brings: such a pass keeps no first reading.
            let first = seen.entry(id.clone()).or_default();
            if held {
                *first = roles::First::default();
            }
            let limit_retry_due =
                !removal && early.is_none() && asked.is_some_and(|asked| asked.at_limit > 0);
            #[cfg(test)]
            self.pass_gate(&format!("{}/dispatch-before", entry.view.task_id));
            // Read before the try, which reads the plan itself: a plan saved while the try runs
            // is newer than this and brings the next one forward, whether this try saw it or not.
            let plan = plan_revision(&shared, &entry);
            if let Err(error) =
                self.resume_dispatch(service, &shared, &entry, first, limit_retry_due, &mut told)
            {
                if error.code != ErrorCode::Internal {
                    clear_internal();
                }
                if error.code == ErrorCode::ApprovalRequired {
                    // The approval is a later word than a stop until then.
                    *first = roles::First::default();
                }
                // A move of the agent runs, or its handover is unfinished. The entry stays as it
                // is, and a later pass says where the work goes.
                if error.code == ErrorCode::Conflict
                    && matches!(
                        error.details.get("state").and_then(Value::as_str),
                        Some("moving" | "handing_over")
                    )
                {
                    continue;
                }
                if roles::changed_while_asked(&error) {
                    // The next pass takes the agent as it is then.
                    #[cfg(test)]
                    self.pass_choice();
                    continue;
                }
                if held_by_limit(&entry, &error) || held_by_removal(&entry, &error) {
                    let at_limit = asked.map_or(1, |asked| asked.at_limit + 1);
                    let step = at_limit.min(ROOM_AGAIN_AFTER.len()) - 1;
                    let tried_at = Instant::now();
                    unanswered.insert(
                        id,
                        Unanswered {
                            times: 0,
                            at_limit,
                            tried_at,
                            again_at: tried_at + retry(ROOM_AGAIN_AFTER[step]),
                            plan,
                            room_at,
                            look_again: None,
                        },
                    );
                    let at_start_bound = entry.idle_input.is_some() && held_at_start_bound(&error);
                    let mut store = shared.lock().expect("store poisoned");
                    if wait_for_room(service, &mut store, &entry, error).is_err() {
                        service.trace("dispatch_queue.settlement_failed");
                    }
                    drop(store);
                    // A project that moves moves first: the idle agent goes to another account of
                    // the plan, and the entry follows it there.
                    if at_start_bound {
                        let agent = (entry.view.target_role_id.as_str(), entry.target_generation);
                        self.move_off_start_bound(service, &shared, agent);
                    }
                    #[cfg(test)]
                    self.pass_gate(&format!("{}/dispatch-after", entry.view.op_id));
                    continue;
                }
                let times = asked.map_or(1, |asked| asked.times + 1);
                let silent = codex_rights::unanswered(&error)
                    || super::managed_plan::is_payer_unanswered(&error)
                    || error.details.get("reason").and_then(Value::as_str)
                        == Some(
                            crate::accounts::billing_route::AntigravityRefusal::SubscriptionUnverified
                                .reason(),
                        );
                if silent && times < ASKED_AT_MOST {
                    let tried_at = Instant::now();
                    unanswered.insert(
                        id,
                        Unanswered {
                            times,
                            at_limit: 0,
                            tried_at,
                            again_at: tried_at + retry(ASK_AGAIN_AFTER),
                            plan: None,
                            room_at: HashMap::new(),
                            look_again: None,
                        },
                    );
                    #[cfg(test)]
                    self.pass_choice();
                    continue;
                }
                if is_changed(&error) {
                    name_changed(service, "dispatch_queue.changed.try");
                }
                // A "changed" that only says the look is stale writes nothing and refuses
                // nothing: the next pass reads the agent afresh, after a pause where this one
                // had already asked.
                if !is_changed(&error) || told.standing.get() {
                    // Settlement leaves a person's stop in place. If an approved start fails
                    // before admission, give the held entry the same pause as any queued retry.
                    let pause_held = told.approved_after_stop
                        && error.code == ErrorCode::Internal
                        && !error.admitted;
                    let mut store = shared.lock().expect("store poisoned");
                    match settle(service, &mut store, &entry, error, &told) {
                        Ok(waiting) if waiting || pause_held => {
                            let retry_state = Unanswered::stale(asked, retry(ASK_AGAIN_AFTER));
                            unanswered.insert(id, retry_state);
                        }
                        Ok(_) => {}
                        Err(_) => service.trace("dispatch_queue.settlement_failed"),
                    }
                } else if told.asked.get() {
                    let retry_state = Unanswered::stale(asked, retry(ASK_AGAIN_AFTER));
                    unanswered.insert(id, retry_state);
                }
            } else {
                clear_internal();
                if self.warn_return_stop(service, &shared, &entry).is_err() {
                    service.trace("return_stop.notice_failed");
                }
            }
            #[cfg(test)]
            self.pass_gate(&format!("{}/dispatch-after", entry.view.op_id));
        }
    }

    /// The queue's own start for this entry. Where it went to another account of the plan and
    /// that account's start was refused, the entry keeps the hold of the agent's own account:
    /// nothing is told of an account that the work never reached, and no card is kept for it.
    /// That the agent or the work changed, moves or is handed over is answered as on the own
    /// account.
    fn resume_dispatch(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
        first: &mut roles::First,
        limit_retry_due: bool,
        told: &mut Told,
    ) -> Result<()> {
        let started = self.resume_dispatch_on(service, shared, entry, first, limit_retry_due, told);
        match (started, told.own_hold.take()) {
            (Err(refused), Some(hold))
                if refused.code != ErrorCode::Internal
                    && !roles::changed_while_asked(&refused)
                    && !is_changed(&refused)
                    && !matches!(
                        refused.details.get("state").and_then(Value::as_str),
                        Some("moving" | "handing_over")
                    ) =>
            {
                Err(hold)
            }
            (started, _) => started,
        }
    }

    fn resume_dispatch_on(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
        first: &mut roles::First,
        limit_retry_due: bool,
        told: &mut Told,
    ) -> Result<()> {
        let receipt = receipts::request(
            &entry.principal,
            service.status_data().core.instance_id,
            "task.dispatch",
            &Uuid::now_v7().to_string(),
            &crate::ipc::object(
                json!({"queue": entry.view.op_id, "revision": entry.approval_revision}),
            ),
        )?;
        let approval_request = ApprovalRequest::for_receipt(&receipt.request, None);
        // A refusal can settle before we need an idle source. A pending approval
        // still waits for the source checks below.
        let proof = match service.approvals.queued_proof(service, &approval_request) {
            Err(error) if error.code != ErrorCode::ApprovalRequired => return Err(error),
            proof => proof,
        };
        let stop = {
            let store = shared.lock().expect("store poisoned");
            store
                .person_stop(&entry.view.target_role_id)
                .map_err(dispatch_journal::at!())?
                .map(|stop| {
                    roles::live_role(&store, &entry.view.target_role_id).map(|role| (stop, role))
                })
                .transpose()?
        };
        let release = if let Some(((operation, at), role)) = stop
            && let Ok(Some(proof)) = &proof
            && service.approvals.approved_for_role_since(
                service,
                proof,
                &role.project_id,
                &role.key,
                at,
            )? {
            Some(operation)
        } else {
            None
        };
        told.approved_after_stop = release.is_some();
        let source = |store: &Store, before_probe: bool, metered: Option<&str>| -> Result<_> {
            let role = roles::live_role(store, &entry.view.target_role_id)?;
            if store
                .running_move(&role.id)
                .map_err(dispatch_journal::at!())?
                .is_some()
            {
                return Ok(None);
            }
            let row = roles::role_terminal(store, &role)?;
            if row.generation != entry.target_generation {
                // The agent has begun anew since the entry was bound to it: by a person's start
                // after a hold, by its own recovery, or while this start waited for its turn.
                // Nothing starts on what was read of the old generation, and the next pass has
                // `follow` say where the work goes.
                if row.generation > entry.target_generation {
                    return Ok(None);
                }
                return Err(standing(
                    service,
                    "dispatch_queue.changed.generation_behind",
                    &told.standing,
                ));
            }
            let generation = store
                .generation(&row.id, row.generation)
                .map_err(dispatch_journal::at!())?;
            let ended = generation.is_some_and(|generation| {
                generation.state == GenerationState::Ended
                    && generation.survivors == Survivors::None
            });
            let stopping = !ended
                && entry.idle_input.is_some()
                && matches!(row.state, State::Starting | State::Running);
            if !(ended || stopping) {
                return Ok(None);
            }
            if self.dispatch_waits_for_key(store, &row)? {
                return Ok(None);
            }
            let project_id = &role.project_id;
            let caller = dispatch_queue::caller(store, entry, project_id)?;
            let task = chain::find(store, &caller, "task.dispatch", &entry.view.task_id)?;
            record::require_open(&task)?;
            if let Some((operation, _)) = store
                .person_stop(&role.id)
                .map_err(dispatch_journal::at!())?
                && release.as_ref() != Some(&operation)
            {
                return Ok(None);
            }
            super::managed_plan::check_pause(service, store, &entry.principal, project_id)?;
            super::handovers::refuse(store, &role.id)?;
            let binding = if stopping {
                // A reserved end leaves no proof of idle to read: both looks wait for it. A gate
                // that still waits to stop is deferred before asking the vendor, and the final
                // lifecycle fence looks at it again before stopping the source.
                if self.get(&row.id).is_some_and(|session| {
                    end_reserved(&session, row.generation)
                        || before_probe && dispatch_gate_pending(&session, row.generation)
                }) {
                    return Ok(None);
                }
                let readiness = self.dispatch_idle_with_refusal(
                    service,
                    store,
                    &entry.principal,
                    (&row, &role),
                    &entry.view.task_id,
                    metered,
                )?;
                if matches!(readiness, crate::pty::DispatchReadiness::Removing(_)) {
                    return Ok(None);
                }
                readiness
                    .idle()?
                    .filter(|idle| Some(idle.position) == entry.idle_input)
                    .ok_or_else(|| match metered {
                        // The account is refused for extra charges: no later look finds it otherwise.
                        Some(_) => standing(
                            service,
                            "dispatch_queue.changed.metered_idle_proof",
                            &told.standing,
                        ),
                        None => stale(service, "dispatch_queue.changed.idle_proof"),
                    })?
                    .binding
            } else {
                let binding = roles::verified_binding(&role)?;
                if let Some(refusal) = Self::dispatch_key_refusal(service, store, &row, binding)? {
                    return Err(refusal);
                }
                binding.clone()
            };
            roles::check_lease(store, &role, &row, &binding, stopping)?;
            super::window_close::check_resume_limit(service, store, &row)?;
            // Work that kept its place through a move that lost its agent would take the session
            // up on an account that the plan chose then. The plan is asked as for an idle agent.
            let account = resume_source(store, &row, &binding)?;
            let removed = !stopping
                && entry.idle_input == Some(0)
                && store
                    .removed_after_move(&row.id, row.generation)
                    .map_err(dispatch_journal::at!())?
                    .is_some();
            // A gate owns the stop and the first move. Wait for its decision even if this
            // pass read the entry just before the hold and the notice were committed.
            if removed
                && (self.on_its_way(&row.id)
                    || entry.view.reason == Some(TaskDispatchQueueReason::AuthorRunning))
            {
                return Ok(None);
            }
            let outside = if removed
                && let Some(held) = removal_hold(entry)
                && let Some(id) = account.as_deref()
                && held.details.get("account_id").and_then(Value::as_str) == Some(id)
                && let Some(plan) = super::managed_plan::read(store, project_id)?
                && store
                    .outside_plan(&plan.plan, &role.id, id)
                    .map_err(dispatch_journal::at!())?
            {
                Some(held.clone())
            } else {
                None
            };
            if (entry.idle_input.is_some() || kept_after_lost_move(store, entry, &row)?)
                && !stopping
                && outside.is_none()
                && !self.idle_dispatch_account_allowed(
                    service,
                    store,
                    &entry.principal,
                    (&row, &role),
                    &binding,
                    metered,
                )?
            {
                return Err(standing(
                    service,
                    "dispatch_queue.changed.idle_account",
                    &told.standing,
                ));
            }
            Ok(Some((
                task, caller, role, row, binding, account, stopping, outside,
            )))
        };
        let (project_id, key, managed, antigravity_account) = {
            let store = shared.lock().expect("store poisoned");
            let Some((_, _, role, row, binding, account, _, _)) = source(&store, true, None)?
            else {
                return Ok(());
            };
            first.sees(self, &store, &role, Some(&row)).map_err(|_| {
                standing(service, "dispatch_queue.changed.first_seen", &told.standing)
            })?;
            let managed = role.client == crate::wire::agents::AccountClient::ClaudeCode
                && crate::pty::managed::inherited_mode(&store, &row.id, row.generation)?;
            let account = if binding.client == crate::wire::agents::AccountClient::Antigravity {
                account
                    .map(|id| store.account(&id))
                    .transpose()
                    .map_err(dispatch_journal::at!())?
                    .flatten()
            } else {
                None
            };
            (role.project_id, role.key, managed, account)
        };
        if managed {
            crate::claude::managed_package::prepare(service)?;
        }
        #[cfg(test)]
        self.pass_gate(&format!("{}/dispatch-source", entry.view.task_id));
        let proof = proof?;
        let own_turn = self.role_turn(&project_id, &key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let antigravity = AntigravityPreflight::read(service, antigravity_account)?;
        told.asked.set(antigravity.is_some());
        let operations = self.project_role_operations(&project_id);
        let order = operations.lock().expect("role operations poisoned");
        let turn = roles::repository_turn(service, shared, &project_id)?;
        let (
            task,
            checkout,
            caller,
            role,
            row,
            binding,
            location,
            project,
            account,
            stopping,
            outside,
        ) = {
            let store = shared.lock().expect("store poisoned");
            // The read can record that credits are on. Recheck the idle source and the plan
            // before reporting that refusal, even if billing would now keep the dispatch out.
            let metered = antigravity
                .as_ref()
                .and_then(AntigravityPreflight::metered_account);
            let Some((task, caller, role, row, binding, account, stopping, outside)) =
                source(&store, false, metered)?
            else {
                return Ok(());
            };
            if role.project_id != project_id {
                return Err(standing(
                    service,
                    "dispatch_queue.changed.role_project",
                    &told.standing,
                ));
            }
            if let Some(metered) = metered {
                if account.as_deref() != Some(metered) {
                    return Err(stale(service, "dispatch_queue.changed.metered_account"));
                }
                return Err(
                    crate::accounts::billing_route::AntigravityRefusal::ExtraCharges.error(metered),
                );
            }
            let checkout = returns::Checkout::load(&store, &task, None)?;
            let location =
                roles::role_location(service, &store, &project_id, &roles::role_cwd(&row))?;
            let project = roles::role_project_record(&store, &project_id)?;
            (
                task, checkout, caller, role, row, binding, location, project, account, stopping,
                outside,
            )
        };
        let session = self.session(&row)?;
        super::moves::refuse_moving(&session)?;
        let before = {
            let store = shared.lock().expect("store poisoned");
            roles::Basis::read(self, &store, &role, &row, &location, true)?
        };
        drop(turn);
        drop(order);
        // After the approval's state: a stop does not refuse a task that still waits for it.
        first.holds(&before).map_err(|_| {
            standing(
                service,
                "dispatch_queue.changed.before_start",
                &told.standing,
            )
        })?;
        // The reviewers' pool, the start's limits and its payer are asked from here on.
        told.asked.set(true);
        let start = task_start(
            service,
            shared,
            entry,
            (caller, &task),
            checkout,
            (&role, &row),
        )?;
        let brief = if entry.idle_input.is_some() || release.is_some() {
            with_mail(
                &shared.lock().expect("store poisoned"),
                &role.id,
                &start.prompt,
            )?
        } else {
            start.prompt.clone()
        };
        let gates = {
            let store = shared.lock().expect("store poisoned");
            let row = (account.as_deref().map(|id| store.account(id)))
                .transpose()
                .map_err(dispatch_journal::at!())?
                .flatten();
            letter_gates(service, &store, entry, row.as_ref(), &project.id)?
        };
        let mut limit_check = antigravity.as_ref().map(AntigravityPreflight::launch_read);
        if limit_retry_due
            && let Some(id) = entry
                .view
                .error
                .as_ref()
                .and_then(|error| error.details.get("account_id"))
                .and_then(Value::as_str)
        {
            limit_check.get_or_insert_with(Default::default).refresh_for = Some(id);
        }
        let source = row.clone();
        let on_own_account = if let Some(held) = outside {
            Err(held)
        } else {
            roles::plan_start(
                service,
                role.clone(),
                row,
                location,
                &project,
                LaunchOptions {
                    managed: None,
                    account_id: account.as_deref(),
                    registered_role: true,
                    prompt: Some(&brief),
                    mail: roles::LaunchMail::WithPrompt,
                    resume: Some(&binding),
                    gated: true,
                    gates_judged: false,
                    start_bound: automatic_work(entry),
                    limit_check,
                    gates,
                    codex_rights: None,
                },
                None,
                Some(&start.args),
            )
        };
        let (mut launch, account) = match on_own_account {
            Ok(launch) => (launch, account),
            // The agent's own account has no room for automatic work. Where the project moves,
            // the plan is asked for another one, and the stopped agent starts there.
            Err(held) => {
                // The agent has ended: a try comes here only for an ended agent or for an idle
                // one that it stops. The work may have been given while the agent stood idle.
                let stopped = !stopping;
                // A person's yes for this work names the agent's own account. It is not taken
                // elsewhere, and nothing there touches it: the work waits with its yes.
                let elsewhere = (stopped && proof.is_none())
                    .then(|| {
                        let agent = (&role, &source, &binding, &project);
                        let work = (entry, &start, brief.as_str());
                        self.start_elsewhere(
                            service,
                            shared,
                            agent,
                            work,
                            (&held, account.as_deref()),
                        )
                    })
                    .flatten();
                let Some((launch, other)) = elsewhere else {
                    return Err(held);
                };
                told.own_hold = Some(held);
                (launch, Some(other))
            }
        };
        launch.task_start = Some(start);
        let payer = match antigravity {
            Some(preflight) => preflight.payer(
                service,
                &mut launch,
                if super::managed_plan::route::asked_by_an_agent(&entry.principal) {
                    PayerApproval::SilentDispatch
                } else {
                    PayerApproval::None
                },
            )?,
            None => launch.ask_payer(service, shared, &entry.principal, false)?,
        };
        #[cfg(test)]
        self.pass_gate(&format!("{}/dispatch-payer", entry.view.task_id));
        let proof = proof.as_deref();
        let approval = launch.approval_check(&receipt, proof, account, true, Some(brief), payer);
        launch.approval = Some(approval);
        launch.person_stop_release = release;
        let _order = operations.lock().expect("role operations poisoned");
        let turn = roles::repository_turn(service, shared, &project_id)?;
        {
            let store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, &entry.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
            let location =
                roles::role_location(service, &store, &project_id, &roles::role_cwd(&row))?;
            let registered = role.removed_at.is_none();
            let now = roles::Basis::read(self, &store, &role, &row, &location, registered)?;
            first.holds(&now).map_err(|_| {
                standing(service, "dispatch_queue.changed.last_look", &told.standing)
            })?;
            before.stands(&now)?;
            // The attempt was fixed when the work was queued. One handed in since counts on, and
            // the start's admission would find the difference at every later try, after the idle
            // agent was stopped for it.
            let task = chain::find(&store, &Caller::Owner, "task.dispatch", &entry.view.task_id)?;
            let list = chain::assignments(&store, &task)?;
            if chain::attempt(&list, entry.args.purpose) != entry.view.attempt {
                return Err(standing(
                    service,
                    "dispatch_queue.changed.attempt",
                    &told.standing,
                ));
            }
        }
        super::moves::refuse_moving(&session)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        if entry.idle_input.is_none() {
            // The plan can have changed while the payer and the approval were asked. The last
            // look is made where nothing else can start the agent.
            let store = shared.lock().expect("store poisoned");
            // A handover that a person began while the payer was asked keeps the agent.
            super::handovers::refuse(&store, &launch.role.id)?;
            let current = roles::role_terminal(&store, &launch.role)?;
            if kept_after_lost_move(&store, entry, &current)?
                && !self.idle_dispatch_account_allowed(
                    service,
                    &store,
                    &entry.principal,
                    (&current, &launch.role),
                    &binding,
                    None,
                )?
            {
                return Err(standing(
                    service,
                    "dispatch_queue.changed.lost_move_account",
                    &told.standing,
                ));
            }
        }
        if entry.idle_input.is_some() {
            {
                let store = shared.lock().expect("store poisoned");
                if let Some((operation, _)) = store
                    .person_stop(&launch.role.id)
                    .map_err(dispatch_journal::at!())?
                    && launch.person_stop_release.as_ref() != Some(&operation)
                {
                    return Ok(());
                }
                if !store
                    .queued_dispatch(&entry.view.op_id)
                    .map_err(dispatch_journal::at!())?
                    .is_some_and(|current| current.approval_revision == entry.approval_revision)
                {
                    return Ok(());
                }
                super::managed_plan::check_pause(service, &store, &entry.principal, &project_id)?;
                super::handovers::refuse(&store, &launch.role.id)?;
                let current = roles::role_terminal(&store, &launch.role)?;
                if current.generation != source.generation {
                    return Err(stale(service, "dispatch_queue.changed.generation_moved"));
                }
                if self.dispatch_waits_for_key(&store, &current)? {
                    return Ok(());
                }
                roles::check_lease(&store, &launch.role, &current, &binding, stopping)?;
                super::window_close::check_resume_limit(service, &store, &current)?;
                if stopping && dispatch_gate_pending(&session, current.generation) {
                    return Ok(());
                }
                // Check the chosen account and approval while the source can still keep running.
                launch.check_idle_dispatch(service, &store, &entry.principal)?;
                if stopping {
                    roles::check_resume_binding(
                        service,
                        &store,
                        &launch.role,
                        &binding,
                        &launch.plan,
                    )?;
                    self.fence_dispatch_stop(
                        service,
                        &store,
                        entry,
                        (&current, &launch.role),
                        &binding,
                        &told.standing,
                    )?;
                }
            }
            if stopping {
                self.stop_role_process(service, shared, &session, None, None)?;
                let store = shared.lock().expect("store poisoned");
                let gone = store
                    .generation(&source.id, source.generation)
                    .map_err(dispatch_journal::at!())?
                    .is_some_and(|generation| {
                        generation.state == GenerationState::Ended
                            && generation.survivors == Survivors::None
                    });
                if !gone {
                    return Ok(());
                }
            }
        }
        #[cfg(test)]
        self.pass_gate(&source.id);
        #[cfg(test)]
        let fault = {
            let fault = LAUNCH_FAULTS
                .lock()
                .expect("launch faults poisoned")
                .remove(&entry.view.op_id);
            fault.map(|(after, send)| {
                let gate = self.park_after_dispatch_pass(&entry.view.op_id);
                let _ = send.send(gate);
                after
            })
        };
        told.launch_receipt.set(Some(receipt.request.op_id));
        #[cfg(test)]
        if fault == Some(false) {
            return Err(launch_fault());
        }
        self.launch_role(
            service,
            shared,
            Some(&receipt),
            &session,
            (launch, turn),
            false,
        )?;
        #[cfg(test)]
        if fault == Some(true) {
            return Err(launch_fault());
        }
        Ok(())
    }

    /// The start of a stopped agent on another account of the plan, for automatic work that its
    /// own account holds at a limit in a project that moves. The plan is asked the question that
    /// a move asks (`managed_plan::at_limit`): a permitted account with room under the move bound
    /// and a known payer, among the accounts of the conversation's own client. The client there
    /// is asked who is signed in before anything is written, as the recovery asks it. The
    /// conversation is copied as the recovery copies it, with the project's yes or the proof of
    /// one organization. Nobody is asked for such a start: terms that would need a person's yes
    /// refuse it. `None`: nothing goes there, and the work keeps its hold. A copy that was made
    /// stays, and the next try finds it.
    fn start_elsewhere(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        (role, row, binding, project): (
            &crate::wire::agents::AdapterRole,
            &TerminalRecord,
            &AdapterSession,
            &crate::store::ProjectRecord,
        ),
        (entry, start, brief): (&QueuedDispatch, &TaskStart, &str),
        (held, own): (&super::Failure, Option<&str>),
    ) -> Option<(roles::RoleLaunch, String)> {
        use super::{managed_plan, moves, roles::recovery};
        let look = || -> Result<Option<(roles::RoleLaunch, String)>> {
            let Some(from) = own else {
                return Ok(None);
            };
            let named = held.details.get("account_id").and_then(Value::as_str);
            let removal = held_by_removal(entry, held);
            if !(removal
                || automatic_work(entry) == StartBound::AutomaticWork && held_by_limit(entry, held))
                || named != Some(from)
                || binding.client != crate::wire::accounts::AccountClient::ClaudeCode
            {
                return Ok(None);
            }
            let Some(id) = (binding.id.as_deref())
                .filter(|_| binding.verification == AdapterVerification::Verified)
            else {
                return Ok(None);
            };
            let (plan, adapter) = {
                let store = shared.lock().expect("store poisoned");
                let Some(plan) = managed_plan::read_for_move(&store, &project.id)?
                    .filter(|plan| plan.plan.auto_move)
                else {
                    return Ok(None);
                };
                // The conversation stands where the agent's last generation ran.
                let there = store
                    .claude_account(&row.id, row.generation)
                    .map_err(dispatch_journal::at!())?
                    .is_some_and(|account| account.account_id == from);
                let adapter = store
                    .claude_generation(&row.id, row.generation)
                    .map_err(dispatch_journal::at!())?
                    .filter(|_| there);
                let Some(adapter) = adapter else {
                    return Ok(None);
                };
                (plan, adapter)
            };
            let cwd = row.cwd_canonical.as_path();
            let pick = managed_plan::at_limit(service, shared, &plan, role, binding.client, from)?
                .of_client(role, binding.client)
                .look(service, shared, plan, cwd, from)?;
            let chosen = pick.selected.account_id.as_str();
            // Who pays there is asked of the client itself, under no lock and before anything is
            // written into that home. Its answer also takes back a yes to the copy that was
            // given for another login. A refusal or no answer leaves the work where it waits.
            let asked = {
                let store = shared.lock().expect("store poisoned");
                store.account(chosen).map_err(dispatch_journal::at!())?
            };
            let Some(asked) = asked else {
                return Ok(None);
            };
            let env = moves::billing_environment(service, binding.client)?;
            let billing = crate::accounts::moves::BillingCheck {
                env: &env,
                codex_openai_thread: false,
            };
            if service.unpressed_route(&asked, cwd, billing).is_err() {
                service.trace("dispatch_queue.elsewhere_payer_refused");
                return Ok(None);
            }
            #[cfg(test)]
            self.pass_gate(&format!("{}/dispatch-elsewhere", entry.view.task_id));
            let same_organization = recovery::same_organization_target(
                service,
                shared,
                (&project.id, cwd),
                &adapter,
                chosen,
            )?;
            let session = self.session(row)?;
            let (target, location, gates) = {
                // Nothing else starts or moves the agent while its conversation is written.
                let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
                let mut store = shared.lock().expect("store poisoned");
                if roles::role_terminal(&store, role)?.generation != row.generation {
                    return Ok(None);
                }
                // The plan's look takes its time. A handover, a move or a person's stop that came
                // meanwhile leaves no copy behind, and a move may be copying this conversation.
                super::handovers::refuse(&store, &role.id)?;
                moves::refuse_moving(&session)?;
                let live = roles::live_role(&store, &role.id)?;
                let _ = roles::person_stop::check_release(&store, &live, None)?;
                let target = pick.recheck(service, &store, None)?;
                let before = recovery::previous_session_home(service, &store, row, &target, id)?;
                let (target, present) = if let Some(home) = before {
                    // The fence still holds while the conversation in that home is read. The
                    // account, its home and the yes are read anew after it.
                    drop(store);
                    let present = crate::claude::carry::already_present(&adapter.home, &home, id)
                        .unwrap_or(false);
                    store = shared.lock().expect("store poisoned");
                    let current = store.account(chosen).map_err(dispatch_journal::at!())?;
                    let Some(current) = current.filter(|current| {
                        current.account.id == target.account.id
                            && service.account_home(current).as_deref() == Some(home.as_path())
                    }) else {
                        return Ok(None);
                    };
                    (current, present)
                } else {
                    (target, false)
                };
                if !present
                    && !recovery::copy_allowed(
                        service,
                        &store,
                        &project.id,
                        &target,
                        same_organization.as_ref(),
                    )?
                {
                    return Ok(None);
                }
                let location =
                    roles::role_location(service, &store, &project.id, &roles::role_cwd(row))?;
                // The gates are those of the account that the work goes to.
                let gates = letter_gates(service, &store, entry, Some(&target), &project.id)?;
                drop(store);
                if !present {
                    moves::prepare_recovery_resume(service, &adapter, &target, id)?;
                }
                (target, location, gates)
            };
            let mut role = role.clone();
            pick.apply(&mut role);
            let mut launch = roles::plan_start(
                service,
                role,
                row.clone(),
                location,
                project,
                LaunchOptions {
                    managed: None,
                    account_id: Some(&target.account.id),
                    registered_role: true,
                    prompt: Some(brief),
                    mail: roles::LaunchMail::WithPrompt,
                    resume: Some(binding),
                    gated: true,
                    gates_judged: false,
                    start_bound: StartBound::AutomaticWork,
                    limit_check: None,
                    gates: pick.gates(gates),
                    codex_rights: None,
                },
                None,
                Some(&start.args),
            )?;
            pick.pin(service, &target, &mut launch.plan)?;
            // The person's choice of an account for this agent stays for their next press.
            launch.saves_account = false;
            launch.non_metered = true;
            launch.plan_copy = true;
            launch.account_pick = Some(Arc::new(pick));
            Ok(Some((launch, target.account.id)))
        };
        look().unwrap_or_else(|_| {
            service.trace("dispatch_queue.elsewhere_unavailable");
            None
        })
    }

    /// The letter that waits for room for this agent goes in with a start that somebody has pressed.
    /// A letter that cannot be given any more holds up no press, and the queue settles it.
    pub(super) fn waiting_letter(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        (row, role): (&TerminalRecord, &AdapterRole),
        release_stop: bool,
    ) -> Result<Option<(TaskStart, String)>> {
        let found = {
            let store = shared.lock().expect("store poisoned");
            if store
                .person_stop(&role.id)
                .map_err(dispatch_journal::at!())?
                .is_some()
                != release_stop
            {
                return Ok(None);
            }
            let mut found = None;
            for id in store
                .queued_dispatch_ids()
                .map_err(dispatch_journal::at!())?
            {
                let entry = store
                    .queued_dispatch(&id)
                    .map_err(dispatch_journal::at!())?;
                found = entry.filter(|entry| {
                    let selected = if release_stop {
                        entry.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson)
                    } else {
                        entry.view.reason != Some(TaskDispatchQueueReason::StoppedByPerson)
                            && has_other_hold(entry.view.error.as_ref())
                    };
                    selected
                        && entry.view.target_role_id == role.id
                        && entry.target_generation == row.generation
                });
                if found.is_some() {
                    break;
                }
            }
            let Some(entry) = found else { return Ok(None) };
            let Ok((caller, task)) = authority(&store, &entry, &role.project_id) else {
                return Ok(None);
            };
            let checkout = returns::Checkout::load(&store, &task, None)?;
            (entry, caller, task, checkout)
        };
        let (entry, caller, task, checkout) = found;
        let Ok(mut start) = task_start(
            service,
            shared,
            &entry,
            (caller, &task),
            checkout,
            (role, row),
        ) else {
            return Ok(None);
        };
        let store = shared.lock().expect("store poisoned");
        let brief = with_mail(&store, &role.id, &start.prompt)?;
        start.carried = true;
        Ok(Some((start, brief)))
    }

    /// The agent of queued work has begun anew without it. The work goes on to that generation as
    /// new work would: into its queue where it stands idle, else as mail. Where that generation
    /// has stopped again, the work stays bound to it for the queue's own start. Work that waits
    /// for a person's yes, or whose reviewer needs one, is never sent as mail, which asks nobody.
    /// The same goes for the generation that the work is bound to as idle, once that proof of idle
    /// no longer fits it. Nothing goes to a generation whose end is reserved.
    fn follow(
        &self,
        service: &Arc<Service>,
        shared: &SharedStore,
        entry: &QueuedDispatch,
        told: &Told,
    ) -> Result<Follow> {
        #[cfg(test)]
        if self.pass_gate(&format!("{}/dispatch-follow-fault", entry.view.op_id)) {
            return Err(launch_fault());
        }

        let (role, row, caller, task, checkout) = {
            let mut store = shared.lock().expect("store poisoned");
            let role = roles::live_role(&store, &entry.view.target_role_id)?;
            let row = roles::role_terminal(&store, &role)?;
            if store
                .person_stop(&role.id)
                .map_err(dispatch_journal::at!())?
                .is_some()
            {
                return Ok(Follow::Deferred);
            }
            if store
                .running_move(&role.id)
                .map_err(dispatch_journal::at!())?
                .is_some()
            {
                return Ok(Follow::Deferred);
            }
            let same = row.generation == entry.target_generation;
            if same && !self.left_bound_idle(service, &store, entry, (&row, &role))? {
                return Ok(Follow::Same);
            }
            if row.generation < entry.target_generation {
                return Err(standing(
                    service,
                    "dispatch_queue.changed.follow_behind",
                    &told.standing,
                ));
            }
            let after_removal = entry.idle_input == Some(0)
                && store
                    .removed_after_move(&row.id, entry.target_generation)
                    .map_err(dispatch_journal::at!())?
                    .is_some();
            // The move record can be finished while the gate or the session still owns the tab.
            if after_removal && self.on_its_way(&row.id) {
                return Ok(Follow::Deferred);
            }
            let held_by_person =
                entry.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson);
            // The person's stop is gone, and the agent began anew without this review. Its
            // reviewer needs the person's yes, so it is no letter for that agent and waits no
            // longer as held by the person: from the next pass it is work that has not asked yet,
            // and the start that brings it asks.
            if held_by_person && entry.args.same_maker.is_some() {
                let Some(mut current) = store
                    .queued_dispatch(&entry.view.op_id)
                    .map_err(dispatch_journal::at!())?
                    .filter(|current| current.view.reason == entry.view.reason)
                else {
                    return Ok(Follow::Deferred);
                };
                current.view.reason = None;
                let task_id = &current.view.task_id;
                let mut task = chain::find(&store, &Caller::Owner, "task.dispatch", task_id)?;
                let mut mutation = crate::store::tasks::TaskMutation::default();
                dispatch_queue::update(&mut task, &mut mutation, current.view, now());
                let since = store.task_max_event().map_err(dispatch_journal::at!())?;
                store
                    .apply(&[Change::MutateTask(&task, &mutation)])
                    .map_err(dispatch_journal::at!())?;
                tasks::publish(service, &store, since);
                return Ok(Follow::Deferred);
            }
            // The move that took the agent off the account of this hold has failed. A person's own
            // put the agent back there. adehq's own, made for automatic work at the start bound or
            // the project's threshold, left the agent stopped: the work keeps its place and its
            // hold with that agent, and no letter goes to a tab that nobody runs.
            let rolled_back = if let Some(held) = entry
                .view
                .error
                .as_ref()
                .filter(|error| !same && !held_by_person && held_by_limit(entry, error))
            {
                let account = held.details.get("account_id").and_then(Value::as_str);
                let moved = store
                    .latest_account_move(&row.id)
                    .map_err(dispatch_journal::at!())?
                    .filter(|moved| {
                        moved.generation == entry.target_generation
                            && account == Some(moved.from_account_id.as_str())
                    });
                match moved {
                    Some(moved) if moved.op_id.is_some() => {
                        moved.outcome == Some(MoveOutcome::RolledBack)
                            && row.generation.saturating_sub(moved.generation) <= 2
                            && store
                                .claude_account(&row.id, row.generation)
                                .map_err(dispatch_journal::at!())?
                                .is_some_and(|binding| account == Some(binding.account_id.as_str()))
                    }
                    Some(moved) => {
                        !held_by_vendor_limit(held) && lost_its_agent(&moved, row.generation)
                    }
                    None => false,
                }
            } else {
                false
            };
            let running = matches!(row.state, State::Starting | State::Running);
            // A letter that a person's stop held was for the start that the person made.
            if !rolled_back && !running && held_by_person {
                return Err(standing(
                    service,
                    "dispatch_queue.changed.held_stopped",
                    &told.standing,
                ));
            }
            let (caller, task) = authority(&store, entry, &role.project_id)?;
            // The end is on its way: the queue's own start takes the work after it.
            if self
                .get(&row.id)
                .is_some_and(|session| end_reserved(&session, row.generation))
            {
                return Ok(Follow::Deferred);
            }
            // The held role has already started. Deliver to that generation.
            let idle = if held_by_person {
                None
            } else {
                let readiness = self.dispatch_idle_with_refusal(
                    service,
                    &store,
                    &entry.principal,
                    (&row, &role),
                    &entry.view.task_id,
                    None,
                )?;
                if matches!(readiness, crate::pty::DispatchReadiness::Removing(_)) {
                    return Ok(Follow::Deferred);
                }
                readiness.idle()?
            };
            // The later generation has stopped again before the queue looked, as after a start
            // by the agent's own recovery that met its limit once more. The work is not lost with
            // it: it keeps its place and its hold, bound to the stopped agent, and its next due
            // try starts that agent.
            let ended = (rolled_back || !running)
                && store
                    .generation(&row.id, row.generation)
                    .map_err(dispatch_journal::at!())?
                    .is_some_and(|generation| {
                        generation.state == GenerationState::Ended
                            && generation.survivors == Survivors::None
                    });
            if (rolled_back || !running) && idle.is_none() && !ended {
                return Ok(Follow::Deferred);
            }
            if idle.is_some() || ended {
                let mut current = store
                    .queued_dispatch(&entry.view.op_id)
                    .map_err(dispatch_journal::at!())?
                    .ok_or_else(|| stale(service, "dispatch_queue.changed.rebind_entry"))?;
                current.target_generation = row.generation;
                current.idle_input = idle.map(|idle| idle.position);
                let mutation = crate::store::tasks::TaskMutation {
                    writes: vec![crate::store::tasks::TaskWrite::ReassignDispatch(Box::new(
                        current,
                    ))],
                    ..Default::default()
                };
                store
                    .apply(&[Change::MutateTask(&task, &mutation)])
                    .map_err(dispatch_journal::at!())?;
                // The same generation stays bound with what its limit hold has counted.
                return Ok(if same || rolled_back || ended {
                    Follow::Rebound
                } else {
                    Follow::Settled
                });
            }
            // A silent successor can still lack idle proof. Only a turn or a wait that
            // takes this notice lets a verified successor receive the ordinary letter.
            if after_removal {
                let Some(adapter) = store
                    .claude_generation(&row.id, row.generation)
                    .map_err(dispatch_journal::at!())?
                else {
                    return Ok(Follow::Deferred);
                };
                if adapter.binding.session.verification != AdapterVerification::Verified
                    || (no_first_turn(&adapter)
                        && !service.mail.waits.takes_notice_now(
                            &role.id,
                            &row.id,
                            row.generation,
                            Some(&entry.view.task_id),
                        ))
                {
                    return Ok(Follow::Deferred);
                }
            }
            // A letter asks nobody. Work that waits for a person's yes, or whose reviewer needs
            // one, is not sent past it, whether or not a limit holds it: the pass goes on, where
            // a no or the end of that wait settles as before, and the work starts the agent once
            // this generation stands idle or has ended.
            if entry.view.reason == Some(TaskDispatchQueueReason::ApprovalPending)
                || entry.args.same_maker.is_some()
            {
                return Ok(Follow::Same);
            }
            // A letter goes only to an agent that runs: nothing is prepared for another.
            if !self.lives(&row) {
                return Ok(Follow::Deferred);
            }
            let checkout = returns::Checkout::load(&store, &task, None)?;
            (role, row, caller, task, checkout)
        };
        // A review's letter asks the reviewers' pool.
        told.asked
            .set(entry.args.purpose == TaskDispatchPurpose::Review);
        let start = task_start(
            service,
            shared,
            entry,
            (caller, &task),
            checkout,
            (&role, &row),
        );
        #[cfg(test)]
        self.pass_gate(&format!("{}/dispatch-letter", entry.view.task_id));
        let mut store = shared.lock().expect("store poisoned");
        let role = roles::live_role(&store, &role.id)?;
        let mut current = store
            .queued_dispatch(&entry.view.op_id)
            .map_err(dispatch_journal::at!())?
            .filter(|current| current.approval_revision == entry.approval_revision)
            .ok_or_else(|| stale(service, "dispatch_queue.changed.letter_entry"))?;
        if store
            .running_move(&role.id)
            .map_err(dispatch_journal::at!())?
            .is_some()
            || store
                .person_stop(&role.id)
                .map_err(dispatch_journal::at!())?
                .is_some()
        {
            return Ok(Follow::Deferred);
        }
        // The stop of this generation can have begun, or come to its end, while the letter was
        // prepared outside the store lock. The gate reserves an end under this lock.
        let fresh = roles::role_terminal(&store, &role)?;
        if fresh.generation != row.generation || !self.lives(&fresh) {
            return Ok(Follow::Deferred);
        }
        let (caller, mut task) = authority(&store, &current, &role.project_id)?;
        let start = start?;
        returns::check_subject(&task, start.subject.as_ref())?;
        let mut plan = chain::dispatch(
            &store,
            &mut task,
            chain::Dispatch {
                caller: &caller,
                op: "task.dispatch",
                args: &start.args,
                to: current.args.to.clone(),
                role: Some(&role),
                launch: None,
                subject: start.subject,
                review_pool: start.review_pool.as_ref(),
                review_manifest: start.review_manifest.as_ref(),
                checks: start.checks,
                at: now(),
            },
        )?;
        current.view.state = TaskDispatchQueueState::Admitted;
        if current.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson) {
            current.view.reason = None;
        }
        current.view.error = None;
        current.view.assignment_id = Some(plan.id.clone());
        dispatch_queue::update(&mut task, &mut plan.mutation, current.view, now());
        let since = store.task_max_event().map_err(dispatch_journal::at!())?;
        store
            .apply(&[Change::MutateTask(&task, &plan.mutation)])
            .map_err(dispatch_journal::at!())?;
        tasks::publish(service, &store, since);
        tasks::mail::flush(service, &store);
        Ok(Follow::Settled)
    }

    /// Whether the agent that this entry was bound to as idle runs on with nothing ending it, and
    /// that proof of idle no longer fits it: it is idle anew, in a turn, or nothing proves which.
    /// Where the queue's own try would answer by a pause or a handover, it is left to the try.
    fn left_bound_idle(
        &self,
        service: &Service,
        store: &Store,
        entry: &QueuedDispatch,
        (row, role): (&TerminalRecord, &AdapterRole),
    ) -> Result<bool> {
        let Some(position) = entry.idle_input else {
            return Ok(false);
        };
        if entry.view.reason == Some(TaskDispatchQueueReason::StoppedByPerson)
            || !matches!(row.state, State::Starting | State::Running)
        {
            return Ok(false);
        }
        let Some(session) = self.get(&row.id) else {
            return Ok(false);
        };
        let Some(process) = session
            .running()
            .filter(|process| process.generation == row.generation)
        else {
            return Ok(false);
        };
        if end_reserved(&session, row.generation)
            || self.about_to_end(service, &session, &process)
            || process.keeps_stop()
            || self.linked_key_holds(store, (&row.id, row.generation))
            || super::managed_plan::check_pause(service, store, &entry.principal, &role.project_id)
                .is_err()
            || store
                .unfinished_handover(&role.id)
                .map_err(dispatch_journal::at!())?
                .is_some()
        {
            return Ok(false);
        }
        let readiness = self.dispatch_idle_with_refusal(
            service,
            store,
            &entry.principal,
            (row, role),
            &entry.view.task_id,
            None,
        )?;
        // The removal gate still owns this idle generation.
        if matches!(readiness, crate::pty::DispatchReadiness::Removing(_)) {
            return Ok(false);
        }
        Ok(readiness
            .idle()?
            .is_none_or(|idle| idle.position != position))
    }

    /// Whether the agent of this generation runs, its process is there, and no end of it is
    /// reserved.
    fn lives(&self, row: &TerminalRecord) -> bool {
        matches!(row.state, State::Starting | State::Running)
            && self.get(&row.id).is_some_and(|session| {
                session
                    .running()
                    .is_some_and(|process| process.generation == row.generation)
                    && !end_reserved(&session, row.generation)
            })
    }

    /// Run under the lifecycle and store locks, so the queue and its input proof still match.
    fn fence_dispatch_stop(
        &self,
        service: &Service,
        store: &Store,
        entry: &QueuedDispatch,
        (row, role): (&TerminalRecord, &AdapterRole),
        binding: &AdapterSession,
        settles: &Cell<bool>,
    ) -> Result<()> {
        let idle = self
            .dispatch_idle_with_refusal(
                service,
                store,
                &entry.principal,
                (row, role),
                &entry.view.task_id,
                None,
            )?
            .idle()?
            .filter(|idle| {
                Some(idle.position) == entry.idle_input
                    && idle.binding.id == binding.id
                    && idle.binding.client == binding.client
            })
            .ok_or_else(|| stale(service, "dispatch_queue.changed.fence_idle_proof"))?;
        let process = self
            .get(&row.id)
            .and_then(|session| session.running())
            .filter(|process| process.generation == row.generation)
            .ok_or_else(|| stale(service, "dispatch_queue.changed.fence_process"))?;
        if !process
            .writer
            .stop_for_dispatch(idle.position, idle.last_write)
        {
            // No stop is under way while this try holds the lifecycle lock, and the core's own
            // shutdown is told apart. A seal over a process that still runs, with no end begun, is
            // what a failed write left: no later look finds that input open again.
            if process.writer.is_stopped()
                && !process.writer.unsettled()
                && !process.end_started.load(Ordering::Acquire)
                && self.check_stopping().is_ok()
                && matches!(process.tree.try_wait(), Ok(None))
            {
                return Err(standing(service, "dispatch_queue.changed.sealed", settles));
            }
            return Err(stale(service, "dispatch_queue.changed.fence_input"));
        }
        Ok(())
    }
}

/// The answer of a look that found the agent or the entry other than expected. The trace names the
/// place that gave it. It writes nothing on the entry: the next pass looks again.
fn stale(service: &Service, place: &'static str) -> tasks::TaskFault {
    name_changed(service, place);
    chain::conflict("changed")
}

/// The same words for a fact that a later look would find again. The entry settles with them.
fn standing(service: &Service, place: &'static str, settles: &Cell<bool>) -> tasks::TaskFault {
    settles.set(true);
    stale(service, place)
}

fn is_changed(error: &tasks::TaskFault) -> bool {
    error.code == ErrorCode::Conflict
        && error.details.get("reason").and_then(Value::as_str) == Some("changed")
}

fn name_changed(service: &Service, place: &'static str) {
    service.trace(place);
    // A failed case prints its own output, so the line names the place there.
    #[cfg(test)]
    eprintln!("queued dispatch: {place}");
}

/// Whether the end of this generation is reserved. The gate marks the end before it gives up the
/// store lock. Every other stop seals the input and marks the end only once the processes are
/// closed, and holds the tab's lifecycle lock all that time, but for the core's own shutdown. A
/// sealed input with that lock free has no end begun: a failed write left it, or the terminal has
/// closed and the monitor has yet to end it. Input that did not settle seals it too, and no end is
/// begun for it either. Never called by a holder of the lifecycle lock, and it does not wait.
fn end_reserved(session: &Session, generation: u64) -> bool {
    session.running().is_some_and(|process| {
        process.generation == generation
            && (process.end_started.load(Ordering::Acquire)
                || process.writer.is_stopped()
                    && !process.writer.unsettled()
                    && matches!(session.lifecycle.try_lock(), Err(TryLockError::WouldBlock)))
    })
}

fn dispatch_gate_pending(session: &Session, generation: u64) -> bool {
    session.running().is_some_and(|process| {
        process.generation == generation && process.gate_pending.load(Ordering::Acquire)
    })
}

/// Who gave the letter and its task, while both still stand.
fn authority(
    store: &Store,
    entry: &QueuedDispatch,
    project: &str,
) -> Result<(Caller, crate::store::tasks::TaskRecord)> {
    let caller = dispatch_queue::caller(store, entry, project)?;
    let task = chain::find(store, &caller, "task.dispatch", &entry.view.task_id)?;
    record::require_open(&task)?;
    Ok((caller, task))
}

/// The task of a queued letter as its agent begins with it.
fn task_start(
    service: &Arc<Service>,
    shared: &SharedStore,
    entry: &QueuedDispatch,
    (caller, task): (Caller, &crate::store::tasks::TaskRecord),
    checkout: Option<returns::Checkout>,
    (role, row): (&AdapterRole, &TerminalRecord),
) -> Result<TaskStart> {
    let args = TaskAssignArgs {
        task_id: entry.args.task_id.clone(),
        purpose: entry.args.purpose,
        note: entry.args.note.clone(),
        continues: entry.args.continues.clone(),
        same_maker: entry.args.same_maker.clone(),
        review_plan: entry.args.review_plan.clone(),
        review_part: entry.args.review_part.clone(),
    };
    let (subject, review_pool) = if args.purpose == TaskDispatchPurpose::Review {
        let subject = if let Some(head) = &task.summary.head {
            let checkout = checkout.as_ref().ok_or_else(returns::git_unavailable)?;
            returns::check_tip(head, &checkout.tip(service)?)?;
            Some(TaskSubject::Commit {
                base: checkout.base(service, head)?,
                head: head.to_owned(),
            })
        } else {
            returns::report_subject(&shared.lock().expect("store poisoned"), task)?
        };
        let authors = {
            let store = shared.lock().expect("store poisoned");
            let list = chain::assignments(&store, task)?;
            let policy = reviews::policy(&store, task)?;
            (reviews::ReviewDispatch {
                to: &entry.args.to,
                role: Some(role),
                same_maker: args.same_maker.as_ref(),
                pool: None,
            })
            .needs_pool(&policy, &list)
            .then(|| Authors::new(&list).vendors)
        };
        let pool = authors
            .map(|authors| Pool::read(service, &entry.principal, task, &authors))
            .transpose()?;
        (subject, pool)
    } else {
        (None, None)
    };
    let review_manifest = args
        .review_part
        .as_ref()
        .map(|_| crate::tasks::review_parts::manifest(service, checkout.as_ref(), subject.as_ref()))
        .transpose()?;
    let checks = strictness::checks_of_task(service, shared, &args.task_id);
    let prompt = {
        let store = shared.lock().expect("store poisoned");
        roles::task_dispatch_for_start(
            &store,
            &caller,
            &args,
            &mut task.clone(),
            role,
            row,
            subject.clone(),
            review_pool.as_ref(),
            review_manifest.as_ref(),
            checks,
        )?
        .prompt
    };
    Ok(TaskStart {
        caller,
        args,
        subject,
        prompt,
        review_pool,
        review_manifest,
        checks,
        queued: Some((entry.view.op_id.clone(), entry.approval_revision.clone())),
        carried: false,
    })
}

/// The task, and that other letters wait beside it.
fn with_mail(store: &Store, role: &str, prompt: &str) -> Result<String> {
    let count = store
        .role_queued_mail(role)
        .map_err(dispatch_journal::at!())?
        .len() as u64;
    Ok(if count == 0 {
        prompt.to_owned()
    } else {
        format!("{prompt}\n\n{}", crate::agents::open_wait::read_mail(count))
    })
}

/// The vendor's limit refused it, and neither a gate of the person nor a payer.
pub(super) fn held_by_vendor_limit(error: &tasks::TaskFault) -> bool {
    error.code == ErrorCode::AccountUnusable
        && error
            .details
            .get("reason")
            .and_then(Value::as_str)
            .is_some_and(|reason| reason == VENDOR_UNKNOWN || reason == "vendor_limit_reached")
}

/// What keeps an entry in the queue until the account has room: the vendor's limit, and for work
/// that no person gave the start bound and the project's threshold as well.
fn held_by_limit(entry: &QueuedDispatch, error: &tasks::TaskFault) -> bool {
    held_by_vendor_limit(error)
        || automatic_work(entry) == StartBound::AutomaticWork
            && error.code == ErrorCode::AccountUnusable
            && error
                .details
                .get("reason")
                .and_then(Value::as_str)
                .is_some_and(|reason| {
                    reason == start_bound::REACHED || reason == "project_threshold_reached"
                })
}

fn removal_hold(entry: &QueuedDispatch) -> Option<&tasks::TaskFault> {
    entry.view.error.as_ref().filter(|error| {
        entry.idle_input == Some(0)
            && error.code == ErrorCode::AccountUnusable
            && error.details.get("reason").and_then(Value::as_str) == Some("outside_plan")
    })
}

fn held_by_removal(entry: &QueuedDispatch, error: &tasks::TaskFault) -> bool {
    removal_hold(entry).is_some_and(|hold| hold.code == error.code && hold.details == error.details)
}

/// A move of adehq's own that lost its agent: the agent it started on the other account never
/// answered, or the core ended while the move ran. Either leaves the agent stopped on the
/// generation after the one that the move took, `stopped`.
fn lost_its_agent(moved: &MoveRecord, stopped: u64) -> bool {
    moved.op_id.is_none()
        && moved.state == MoveState::Failed
        && moved.generation + 1 == stopped
        && (moved.outcome == Some(MoveOutcome::OldLost)
            || moved.outcome.is_none()
                && moved
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.code == "interrupted"))
}

/// Whether this entry kept its place through such a move and is bound to the stopped generation
/// that the move left. The move's record says so, as `follow` reads it: the entry is older than
/// the move. Work given later to the stopped agent is an ordinary task for it.
fn kept_after_lost_move(
    store: &Store,
    entry: &QueuedDispatch,
    row: &TerminalRecord,
) -> Result<bool> {
    if entry.idle_input.is_some() || entry.target_generation != row.generation {
        return Ok(false);
    }
    let moved = store
        .latest_account_move(&row.id)
        .map_err(dispatch_journal::at!())?
        .filter(|moved| lost_its_agent(moved, row.generation));
    Ok(moved.is_some_and(|moved| {
        crate::wire::accounts::parse_limit_timestamp(&entry.view.created_at)
            .is_some_and(|given| given <= moved.created_at)
    }))
}

fn held_at_start_bound(error: &tasks::TaskFault) -> bool {
    error.code == ErrorCode::AccountUnusable
        && error.details.get("reason").and_then(Value::as_str) == Some(start_bound::REACHED)
}

/// Whether automatic work waits in the queue at the start bound for this generation of the role,
/// which stood idle when the work was given.
pub(super) fn waits_at_start_bound(store: &Store, role: &str, generation: u64) -> Result<bool> {
    for id in store
        .queued_dispatch_ids()
        .map_err(dispatch_journal::at!())?
    {
        let Some(entry) = store
            .queued_dispatch(&id)
            .map_err(dispatch_journal::at!())?
        else {
            continue;
        };
        if entry.view.target_role_id == role
            && entry.target_generation == generation
            && entry.idle_input.is_some()
            && entry.view.reason != Some(TaskDispatchQueueReason::StoppedByPerson)
            && automatic_work(&entry) == StartBound::AutomaticWork
            && entry.view.error.as_ref().is_some_and(held_at_start_bound)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the entry keeps the start bound: a person's own dispatch goes on to the vendor's stop.
fn automatic_work(entry: &QueuedDispatch) -> StartBound {
    if super::managed_plan::is_person(&entry.principal) {
        StartBound::Open
    } else {
        StartBound::AutomaticWork
    }
}

/// A letter for an idle agent passes as a start by whoever gave it. One for an agent that has
/// stopped after its hand-in keeps the strict gates, and a stop at the limit holds it as well,
/// unless an agent gave it where the person has allowed paid work after the limit.
fn letter_gates(
    service: &Service,
    store: &Store,
    entry: &QueuedDispatch,
    account: Option<&AccountRecord>,
    project: &str,
) -> Result<Gates> {
    let asked = Gates::of(&entry.principal).without_full_confirmation();
    if entry.idle_input.is_some() {
        return Ok(asked);
    }
    let allowed = account
        .map(|row| allows_paid_work(service, store, row, Some(project), asked))
        .transpose()
        .map_err(dispatch_journal::at!())?
        .unwrap_or(false);
    Ok(if allowed {
        Gates::Strict
    } else {
        Gates::StrictHandover
    })
}

/// Whether what is stored of the account lets the letter go now. Nobody is asked.
fn limit_has_ended(service: &Service, shared: &SharedStore, entry: &QueuedDispatch) -> bool {
    let store = shared.lock().expect("store poisoned");
    let account = (entry.view.error.as_ref())
        .and_then(|error| error.details.get("account_id"))
        .and_then(Value::as_str)
        .and_then(|id| store.account(id).ok().flatten());
    let role = store.role(&entry.view.target_role_id).ok().flatten();
    let Some((account, role)) = account.zip(role) else {
        return false;
    };
    let Ok(gates) = letter_gates(service, &store, entry, Some(&account), &role.project_id) else {
        return false;
    };
    let project = Some(role.project_id.as_str());
    let at = now();
    matches!(
        asked_refusal(service, &store, &account, project, at, gates),
        Ok(None)
    ) && start_bound::refusal(service, &account, at, automatic_work(entry)).is_none()
}

/// A reading showing room or a passed reset wakes the same selection as a plan edit.
/// The reset only brings the next look forward. The plan still has to find room.
fn plan_room(
    service: &Service,
    shared: &SharedStore,
    entry: &QueuedDispatch,
) -> Option<HashMap<String, i64>> {
    let store = shared.lock().expect("store poisoned");
    let role = store.role(&entry.view.target_role_id).ok().flatten()?;
    let plan = super::managed_plan::read(&store, &role.project_id)
        .ok()
        .flatten()?;
    if !plan.plan.auto_move {
        return None;
    }
    let at = now();
    let room = crate::accounts::gate::managed::entries(&plan.plan)
        .filter_map(|(id, _)| {
            let account = store.account(id).ok().flatten()?;
            if account.account.client != role.client {
                return None;
            }
            let gates =
                letter_gates(service, &store, entry, Some(&account), &role.project_id).ok()?;
            let available = service.start_verdict_at(&account, at)
                == crate::wire::accounts::LimitVerdict::Room
                && asked_refusal(service, &store, &account, Some(&role.project_id), at, gates)
                    .ok()?
                    .is_none()
                && start_bound::refusal(service, &account, at, StartBound::AutomaticWork).is_none();
            let wake = if available {
                store.limits_stored_at(id).ok().flatten()?
            } else {
                account
                    .account
                    .limits
                    .as_ref()?
                    .windows
                    .iter()
                    .filter_map(|window| {
                        window.resets_at.as_deref().and_then(parse_limit_timestamp)
                    })
                    .filter(|reset| *reset <= at)
                    .max()?
            };
            Some((id.to_owned(), wake))
        })
        .collect();
    Some(room)
}

/// The revision of the account plan of the project that this work belongs to, as it is saved now.
/// Nobody is asked, and nothing is written.
fn plan_revision(shared: &SharedStore, entry: &QueuedDispatch) -> Option<i64> {
    let store = shared.lock().expect("store poisoned");
    let role = store.role(&entry.view.target_role_id).ok().flatten()?;
    let saved = store.project_account_plan(&role.project_id).ok()?;
    Some(saved.revision)
}

/// The letter stays in the queue, which says for what: the refusal of the start, with the account
/// and the reset where one is known.
fn wait_for_room(
    service: &Service,
    store: &mut Store,
    entry: &QueuedDispatch,
    mut error: tasks::TaskFault,
) -> Result<()> {
    let Some(mut current) = store
        .queued_dispatch(&entry.view.op_id)
        .map_err(dispatch_journal::at!())?
        .filter(|current| {
            current.approval_revision == entry.approval_revision
                && (current.view.reason != Some(TaskDispatchQueueReason::StoppedByPerson)
                    || entry.view.reason == current.view.reason)
        })
    else {
        return Ok(());
    };
    if store
        .person_stop(&current.view.target_role_id)
        .map_err(dispatch_journal::at!())?
        .is_some()
    {
        return Ok(());
    }
    let account = (error.details.get("account_id").and_then(Value::as_str))
        .map(|id| store.account(id))
        .transpose()
        .map_err(dispatch_journal::at!())?
        .flatten();
    if account.is_some_and(|row| !can_ask_limits(&row)) {
        error.details.insert("unaskable".into(), json!(true));
    }
    let same = |old: &tasks::TaskFault| {
        ["reason", "account_id", "resets_at", "unaskable"]
            .iter()
            .all(|key| old.details.get(*key) == error.details.get(*key))
    };
    if current.view.error.as_ref().is_some_and(same) {
        return Ok(());
    }
    current.view.reason = None;
    current.view.error = Some(error);
    let mut task = chain::find(
        store,
        &Caller::Owner,
        "task.dispatch",
        &current.view.task_id,
    )?;
    let mut mutation = crate::store::tasks::TaskMutation::default();
    dispatch_queue::update(&mut task, &mut mutation, current.view, now());
    let since = store.task_max_event().map_err(dispatch_journal::at!())?;
    store
        .apply(&[Change::MutateTask(&task, &mutation)])
        .map_err(dispatch_journal::at!())?;
    tasks::publish(service, store, since);
    Ok(())
}

fn internal_failures(error: Option<&tasks::TaskFault>) -> u64 {
    error
        .filter(|error| error.code == ErrorCode::Internal)
        .and_then(|error| error.details.get(INTERNAL_FAILURES))
        .and_then(Value::as_u64)
        .filter(|count| (1..3).contains(count))
        .unwrap_or(0)
}

fn before_internal(error: Option<&tasks::TaskFault>) -> Option<tasks::TaskFault> {
    let previous = error?.details.get(BEFORE_INTERNAL)?;
    serde_json::from_value(previous.clone()).ok()
}

fn has_other_hold(error: Option<&tasks::TaskFault>) -> bool {
    if internal_failures(error) == 0 {
        error.is_some()
    } else {
        before_internal(error).is_some()
    }
}

fn current_wait(store: &Store, entry: &QueuedDispatch) -> Result<Option<QueuedDispatch>> {
    let Some(current) = store
        .queued_dispatch(&entry.view.op_id)
        .map_err(dispatch_journal::at!())?
        .filter(|current| {
            current.approval_revision == entry.approval_revision
                && (current.view.reason != Some(TaskDispatchQueueReason::StoppedByPerson)
                    || entry.view.reason == current.view.reason)
        })
    else {
        return Ok(None);
    };
    if store
        .person_stop(&current.view.target_role_id)
        .map_err(dispatch_journal::at!())?
        .is_some()
    {
        return Ok(None);
    }
    Ok(Some(current))
}

fn clear_internal_failure(
    service: &Service,
    store: &mut Store,
    entry: &QueuedDispatch,
) -> Result<()> {
    let Some(mut current) = current_wait(store, entry)? else {
        return Ok(());
    };
    if internal_failures(current.view.error.as_ref()) == 0 {
        return Ok(());
    }
    current.view.error = before_internal(current.view.error.as_ref());
    let mut task = chain::find(
        store,
        &Caller::Owner,
        "task.dispatch",
        &current.view.task_id,
    )?;
    let mut mutation = crate::store::tasks::TaskMutation::default();
    dispatch_queue::update(&mut task, &mut mutation, current.view, now());
    let since = store.task_max_event().map_err(dispatch_journal::at!())?;
    store
        .apply(&[Change::MutateTask(&task, &mutation)])
        .map_err(dispatch_journal::at!())?;
    tasks::publish(service, store, since);
    Ok(())
}

fn settle(
    service: &Service,
    store: &mut Store,
    entry: &QueuedDispatch,
    mut error: tasks::TaskFault,
    told: &Told,
) -> Result<bool> {
    let reason = error.details.get("reason").and_then(Value::as_str);
    if matches!(
        error.code,
        ErrorCode::ShuttingDown | ErrorCode::StoreUnavailable | ErrorCode::NotReady
    ) || (error.code == ErrorCode::NotResumable && reason == Some("lease_held"))
    {
        return Ok(false);
    }
    let Some(mut current) = current_wait(store, entry)? else {
        return Ok(false);
    };
    let mut task = chain::find(
        store,
        &Caller::Owner,
        "task.dispatch",
        &current.view.task_id,
    )?;
    let mut letter = None;
    let mut waiting = false;
    if error.code == ErrorCode::ApprovalRequired {
        letter = payer_letter(store, &current, &task, &error)?;
        if current.view.reason == Some(TaskDispatchQueueReason::ApprovalPending) {
            if let Some(letter) = letter {
                store.put_mail(&letter).map_err(dispatch_journal::at!())?;
                tasks::mail::flush(service, store);
            }
            return Ok(false);
        }
        current.view.reason = Some(TaskDispatchQueueReason::ApprovalPending);
        current.view.error = None;
    } else if error.code == ErrorCode::ApprovalInvalid && reason == Some("terms_changed") {
        // New terms require a fresh approval identity.
        current.approval_revision = Uuid::now_v7().to_string();
        let mutation = crate::store::tasks::TaskMutation {
            writes: vec![crate::store::tasks::TaskWrite::ReassignDispatch(Box::new(
                current,
            ))],
            ..Default::default()
        };
        return store
            .apply(&[Change::MutateTask(&task, &mutation)])
            .map_err(dispatch_journal::at!())
            .map(|()| false);
    } else if task.summary.state == crate::wire::tasks::TaskState::Closed
        || !store
            .role(&entry.view.target_role_id)
            .map_err(dispatch_journal::at!())?
            .is_some_and(|role| role.removed_at.is_none())
    {
        current.view.reason = None;
        current.view.state = TaskDispatchQueueState::Withdrawn;
    } else {
        let failures = internal_failures(current.view.error.as_ref()) + 1;
        waiting = error.code == ErrorCode::Internal
            && failures < 3
            && current.target_generation == entry.target_generation
            && !error.admitted
            && told.launch_receipt.get().is_none_or(|id| {
                // Admission records this receipt and marks the letter admitted before spawn.
                // A failed receipt lookup cannot prove that a launch stayed before admission.
                matches!(
                    store.operation(id, now()).map_err(dispatch_journal::at!()),
                    Ok(OperationLookup::Missing)
                )
            });
        if waiting {
            let prior = if failures == 1 {
                current.view.error.take()
            } else {
                before_internal(current.view.error.as_ref())
            };
            if let Some(prior) = prior {
                error.details.insert(BEFORE_INTERNAL.into(), json!(prior));
            }
            error
                .details
                .insert(INTERNAL_FAILURES.into(), json!(failures));
        } else {
            current.view.reason = None;
            current.view.state = TaskDispatchQueueState::Refused;
        }
        current.view.error = Some(error);
    }
    let mut mutation = crate::store::tasks::TaskMutation::default();
    dispatch_queue::update(&mut task, &mut mutation, current.view, now());
    let since = store.task_max_event().map_err(dispatch_journal::at!())?;
    let mut changes = vec![Change::MutateTask(&task, &mutation)];
    changes.extend(letter.as_ref().map(Change::PutMail));
    store.apply(&changes).map_err(dispatch_journal::at!())?;
    tasks::publish(service, store, since);
    if letter.is_some() {
        tasks::mail::flush(service, store);
    }
    Ok(waiting)
}

fn payer_letter(
    store: &Store,
    entry: &QueuedDispatch,
    task: &crate::store::tasks::TaskRecord,
    error: &tasks::TaskFault,
) -> Result<Option<NewMail>> {
    let TaskActor::Role { role_id, .. } = &entry.view.dispatcher else {
        return Ok(None);
    };
    if !error
        .details
        .get("reasons")
        .and_then(Value::as_array)
        .is_some_and(|reasons| {
            reasons
                .iter()
                .any(|reason| reason.as_str() == Some("payer_unknown"))
        })
    {
        return Ok(None);
    }
    let Some(id) = error.details.get("approval_id").and_then(Value::as_str) else {
        return Ok(None);
    };
    if !store
        .role(&entry.view.target_role_id)
        .map_err(dispatch_journal::at!())?
        .is_some_and(|role| role.client == crate::wire::agents::AccountClient::Antigravity)
        || store.mail(id).map_err(dispatch_journal::at!())?.is_some()
    {
        return Ok(None);
    }
    // The approval ID also identifies this letter, even when the queue is already marked pending.
    Ok(Some(NewMail {
        id: id.to_owned(),
        project_id: task.summary.project_id.clone(),
        task_id: Some(entry.view.task_id.clone()),
        from: TaskActor::Core,
        owner_source: None,
        to: TaskMailbox::Role {
            role_id: role_id.clone(),
        },
        kind: TaskMailKind::Note,
        text: format!(
            "Dispatch for {} needs a person to approve who pays for Antigravity. \
             adehq will continue the queued dispatch after the answer.",
            task.summary.key
        ),
        reply_to: None,
        sent_at: now(),
    }))
}
