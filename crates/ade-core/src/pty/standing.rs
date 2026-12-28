//! The core's look at the roles that stand at their limit (docs/contracts/recovery.md, a role
//! that stands at its limit). Every such role is looked at, whatever its recovery switches say;
//! the switch decides only whether adehq makes it go on by itself: with the line in a dialogue,
//! with a restart in a terminal.

use std::sync::{Arc, atomic::Ordering};

use ade_platform::FileId;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Failure, Manager, Result, Running, Session, Store, StoreError,
    input::Writer,
    lifecycle::{
        SharedStore, check_own_account_pays, has_another_payer, limit_handover, paid_elsewhere,
    },
    store_failure, terminal as terminal_row,
};
use crate::{
    accounts::{
        gate::{self, Gates},
        moves::{metered_refusal, no_answer, unchecked},
        recovery_payer,
        sign_in_mark::Mark,
    },
    agents::{
        codex_binding,
        continuation::{self, leaves_standing},
        managed::{GoOn, conflict},
        standing::{Line, Outcome, Standing},
        turn_end::OwnWork,
        waits::Reset,
    },
    claude::{CarriedLimit, Generation},
    ipc::{error, not_found, object, receipts::Receipt},
    pick::Hold,
    store::{
        AccountRecord, Change, EndReason, HistoryRow, OperationRequest, OperationScope,
        RecoveryWrite, hash_arguments,
    },
    supervisor::{Service, duty, now},
    wire::{
        accounts::{
            AccountLimitReading, LimitVerdict, PaidElsewhere, ResolveArgs, parse_limit_timestamp,
        },
        agents::{
            AccountClient, AdapterSessionMode, AdapterState, AdapterVerification,
            RecoveryAuthority, RecoveryCause, RecoveryHistoryKind, RecoverySource, RelaunchArgs,
        },
        common::{AuthScheme, CoreState, ErrorCode, Principal, PrincipalKind},
        terminals::RestartObstacle as Obstacle,
    },
};

mod without_reset;

#[cfg(test)]
use super::tests_hook::Gate;

/// How long a restarted session may take to prove itself before its line is judged.
const PROOF_BOUND: i64 = 600_000;
/// How long after a refused restart the core tries again.
const RETRY_MS: i64 = 60_000;
/// Why a restart of the core's stopped before it took anything down: the next look decides again.
const LOOK_AGAIN: &str = "look_again";
/// Why a line that may go out does not: the client has to say first who pays.
const ASK_FIRST: &str = "ask_first";
/// The same: somebody has signed in there since the client said it.
const SIGNED_IN_SINCE: &str = "signed_in_since";

/// Who pays for the line to a dialogue, as far as this look knows.
enum Pays {
    /// The client has not been asked yet.
    Unasked,
    /// The plan, for as long as this sign-in is in the folder.
    Plan(SignedIn),
    Another,
}

/// The sign-in that an answer was given for.
struct SignedIn {
    folder: FileId,
    mark: Mark,
}

impl SignedIn {
    /// Whether the account still has it. Only the files are looked at, so this may run under a lock.
    fn still_stands(&self, service: &Service, row: Option<&AccountRecord>) -> bool {
        row.is_some_and(|row| {
            row.file_id == self.folder && self.mark.allows_start(&service.sign_in_mark(row))
        })
    }
}

/// Whether the core itself asks for this restart. No person and no agent has this kind, so every
/// admission that a person may pass by holds for the core.
pub(super) fn by_core(principal: &Principal) -> bool {
    principal.kind == PrincipalKind::Duty
}

fn look_again() -> Failure {
    error(
        ErrorCode::Conflict,
        "Something changed before the core restarted the agent",
        true,
        json!({"reason": LOOK_AGAIN}),
    )
}

fn ask_first() -> Failure {
    error(
        ErrorCode::Conflict,
        "The client has not said yet who pays for the agent's turn",
        true,
        json!({"reason": ASK_FIRST}),
    )
}

fn signed_in_since() -> Failure {
    error(
        ErrorCode::Conflict,
        "Somebody has signed in since the client said who pays for the agent's turn",
        true,
        json!({"reason": SIGNED_IN_SINCE}),
    )
}

fn failed_for(cause: &Failure, reason: &str) -> bool {
    cause.details.get("reason") == Some(&json!(reason))
}

fn wait_over() -> Failure {
    error(
        ErrorCode::Conflict,
        "The agent no longer waits after its limit",
        false,
        json!({"reason": "wait_over"}),
    )
}

/// A running role whose client is in `at_limit`.
struct AtLimit {
    terminal: String,
    role_id: String,
    generation: u64,
    since: i64,
    account: String,
    /// A move or a handover has it now.
    busy: bool,
    /// It writes in adehq's dialogue.
    dialogue: bool,
    submissions: u64,
    /// It came to the limit before its session was resumed.
    carried: Option<CarriedLimit>,
    /// The id of its wait after the reset.
    wait: String,
}

impl AtLimit {
    /// A person stopped it at this limit. adehq then shows that it stands and does no more
    /// (recovery.md, qualifying stops).
    fn by_person(&self) -> bool {
        self.carried.as_ref().is_some_and(|one| one.by_person)
    }
}

/// Whether adehq went on for room before, and no turn of the role has ended well since.
fn spent(store: &Store, role: &AtLimit) -> std::result::Result<bool, StoreError> {
    let Some((at, from)) = store.went_on_for_room(&role.role_id)? else {
        return Ok(false);
    };
    for generation in from.min(role.generation)..=role.generation {
        let ended = store
            .claude_generation(&role.terminal, generation)?
            .and_then(|one| one.ended_well_at());
        if ended.is_some_and(|end| end > at) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn put(store: &mut Store, row: HistoryRow) -> std::result::Result<(), StoreError> {
    store.apply(&[Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: None,
        history: &[row],
        mail: None,
    })])
}

impl Manager {
    fn at_limit(&self, store: &Store) -> std::result::Result<Vec<AtLimit>, StoreError> {
        let mut found = Vec::new();
        for session in self.all() {
            let Some(process) = session.running() else {
                continue;
            };
            let Some(adapter) = store.claude_generation(&session.id, process.generation)? else {
                continue;
            };
            let binding = &adapter.binding;
            if binding.state == AdapterState::AtLimit
                && let Some(since) = parse_limit_timestamp(&binding.state_since)
                && let Some(account) = store.claude_account(&session.id, process.generation)?
            {
                let busy = session.moving().is_some()
                    || process.writer.handover_held()
                    || store.unfinished_handover(&binding.role_id)?.is_some();
                found.push(AtLimit {
                    terminal: session.id.clone(),
                    role_id: binding.role_id.clone(),
                    generation: process.generation,
                    since,
                    account: account.account_id,
                    busy,
                    dialogue: super::managed::writes_in_dialogue(&adapter),
                    submissions: process.writer.owner_input().submissions,
                    carried: adapter.carried().cloned(),
                    wait: adapter.limit_reset_id(since),
                });
            }
        }
        Ok(found)
    }

    /// An agent has ended, or the record of an ended one has changed.
    pub(crate) fn look_for_ended_limits(&self) {
        self.standing.none_ended.store(false, Ordering::Release);
    }

    /// One pass over the standing roles: called every second, unless the last pass still waits for
    /// a vendor.
    pub(crate) fn look_at_limits(&self, service: &Arc<Service>) {
        if service.status_data().core.state != CoreState::Ready || self.check_stopping().is_err() {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        self.follow_lines(service, &store);
        if !self.standing.none_ended.load(Ordering::Acquire) {
            let mut store = store.lock().expect("store poisoned");
            let none = !crate::tasks::ended::resets_due(service, &mut store);
            self.standing.none_ended.store(none, Ordering::Release);
        }
        let found = self.at_limit(&store.lock().expect("store poisoned"));
        let Ok(found) = found else {
            service.trace("recovery.limit_look_failed");
            return;
        };
        self.standing
            .roles
            .lock()
            .expect("standing roles poisoned")
            .retain(|terminal, one| {
                found.iter().any(|role| {
                    role.terminal == *terminal
                        && role.generation == one.generation
                        && role.since == one.since
                })
            });
        let slow_accounts = without_reset::look(service, &store, now()).unwrap_or_else(|_| {
            service.trace("recovery.undated_limit_look_failed");
            Default::default()
        });
        for role in &found {
            if self
                .look_at_limit(service, &store, role, slow_accounts.contains(&role.account))
                .is_err()
            {
                service.trace("recovery.limit_look_failed");
            }
        }
        #[cfg(test)]
        self.standing
            .looks
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn test_look_at_undated_limits(&self, service: &Arc<Service>, at: i64) {
        let store = service.store_handle().unwrap();
        without_reset::look(service, &store, at).unwrap();
    }

    fn look_at_limit(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        role: &AtLimit,
        slow_account: bool,
    ) -> Result<()> {
        // Retained only for the same generation and limit, so what is there is this role's.
        let new = !self
            .standing
            .roles
            .lock()
            .expect("standing roles poisoned")
            .contains_key(&role.terminal);
        let (reading, answer_at, held, spent, restored_cut) = {
            let store = store.lock().expect("store poisoned");
            let account = store.account(&role.account).map_err(store_failure)?;
            let reading = account
                .as_ref()
                .and_then(|account| account.account.limits.as_ref());
            let answer_at = match reading {
                Some(reading) => store
                    .limit_evidence_at(&role.account, reading)
                    .map_err(store_failure)?,
                None => None,
            };
            if account
                .as_ref()
                .is_some_and(|account| account.account.client == AccountClient::ClaudeCode)
                && let Some(reading) = reading
                && answer_at.is_some_and(|at| at > role.since)
                && let Some(reset) = crate::agents::standing::claude_read_reset(reading, role.since)
            {
                store
                    .remember_live_limit_reset(&role.terminal, role.generation, role.since, reset)
                    .map_err(store_failure)?;
            }
            let reading = account.and_then(|account| account.account.limits);
            let hold = Hold::on(&store, &role.account, now()).map_err(store_failure)?;
            let spent = new && spent(&store, role).map_err(store_failure)?;
            let restored_cut =
                limit_handover::waiting_cut(&store, &role.role_id, &role.terminal, role.generation)
                    .map_err(store_failure)?
                    .is_some();
            (reading, answer_at, hold.is_some(), spent, restored_cut)
        };
        let (mut read, proved, stands, undecided) = self.with_standing(role, |one| {
            let at = now();
            one.spent |= spent;
            let before = one.proved();
            let read = one.observe(reading.as_ref(), answer_at, at);
            let stands = one.still_stands(role.busy, at);
            (
                read,
                !before && one.proved(),
                stands,
                one.undecided(held, at),
            )
        });
        if proved {
            service.trace("recovery.limit_reset_proved");
        }
        if stands {
            service.trace("recovery.stands_after_reset");
        }
        #[cfg(test)]
        if std::env::var_os("ADE_1061_TRACE").is_some() {
            eprintln!(
                "standing look generation={} dialogue={} restored_cut={restored_cut} proved={proved} stands={stands} undecided={undecided:?} busy={}",
                role.generation, role.dialogue, role.busy
            );
        }
        if !role.dialogue || restored_cut {
            read |= self.restart(service, store, role, reading.as_ref())?;
        } else if let Some(reset) = undecided {
            let outcome = self.decide(service, store, role, reset)?;
            if outcome.is_some() {
                let silent = outcome == Some(Outcome::Unanswered);
                self.with_standing(role, |one| {
                    one.outcome = outcome;
                    one.submissions = role.submissions;
                    one.obstacle = silent.then_some(Obstacle::SignInUnanswered);
                    one.retry_at = silent.then(|| now().saturating_add(RETRY_MS));
                    if silent {
                        one.paid_elsewhere = None;
                    }
                });
                self.wait_changed(&role.terminal, role.generation);
            }
        }
        if read && (!slow_account || self.with_standing(role, |one| one.resets_at().is_some())) {
            // Without the lock: a vendor may take seconds, and the tab reads this state.
            let _ = service.read_limits_beside_session(&role.account);
            let interval = service.accounts.limits.min_interval_ms;
            self.with_standing(role, |one| one.asked(now(), interval));
        }
        Ok(())
    }

    fn with_standing<T>(&self, role: &AtLimit, act: impl FnOnce(&mut Standing) -> T) -> T {
        let mut roles = self.standing.roles.lock().expect("standing roles poisoned");
        act(roles
            .entry(role.terminal.clone())
            .or_insert_with(|| match &role.carried {
                Some(carried) => Standing::carried(role.generation, carried),
                None => Standing::new(role.generation, role.since),
            }))
    }

    /// Restarts a terminal that stands after its reset, as the person's button does, or keeps why
    /// not. Nothing is typed into it. An obstacle that passes lets the next look restart it. Says
    /// whether the account has to be read first.
    fn restart(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        role: &AtLimit,
        reading: Option<&AccountLimitReading>,
    ) -> Result<bool> {
        let at = now();
        let (stood, refused) = self.with_standing(role, |one| {
            let waits = one.retry_at.is_some_and(|retry_at| at < retry_at);
            (one.stood(), one.obstacle.filter(|_| waits))
        });
        #[cfg(test)]
        let trace = std::env::var_os("ADE_1061_TRACE").is_some();
        #[cfg(test)]
        if trace {
            eprintln!(
                "standing restart generation={} stood={stood:?} paused={refused:?} busy={} by_person={}",
                role.generation,
                role.busy,
                role.by_person()
            );
        }
        let Some(reset) = stood.filter(|_| !role.busy) else {
            return Ok(false);
        };
        if role.by_person() {
            let begins = self.with_standing(role, |one| {
                let begins = one.outcome.is_none();
                if begins {
                    one.outcome = Some(Outcome::Waits);
                    one.submissions = role.submissions;
                }
                begins
            });
            if begins {
                self.wait_changed(&role.terminal, role.generation);
            }
            return Ok(false);
        }
        let target = (role.terminal.as_str(), role.generation);
        let mut retry_at = None;
        let obstacle = match refused {
            Some(_) => return Ok(false),
            None => {
                let store = store.lock().expect("store poisoned");
                self.find_obstacle(service, &store, target, reset, &role.account)?
            }
        };
        #[cfg(test)]
        if trace {
            eprintln!("standing restart obstacle before payer={obstacle:?}");
        }
        let read = self.with_standing(role, |one| {
            if obstacle == Some(Obstacle::NoReading) {
                return one.may_ask(at);
            }
            one.answered(used_up_until(service, reading, at), at);
            false
        });
        if read {
            return Ok(true);
        }
        // Asked under no lock, and the agent stands meanwhile: a key can have been signed in outside
        // adehq since the last check.
        let mut paid_elsewhere = None;
        let obstacle = match obstacle {
            Some(obstacle) => Some(obstacle),
            None => self
                .payer_obstacle(service, store, role)?
                .map(|(obstacle, named)| {
                    service.trace("recovery.standing_restart_unpaid");
                    retry_at = Some(now().saturating_add(RETRY_MS));
                    paid_elsewhere = named;
                    obstacle
                }),
        };
        #[cfg(test)]
        if trace {
            eprintln!("standing restart obstacle after payer={obstacle:?}");
        }
        let obstacle = match obstacle {
            Some(obstacle) => obstacle,
            None => match self.press(service, store, role) {
                Ok(()) => {
                    service.trace("recovery.standing_restart");
                    return Ok(false);
                }
                Err(refusal) => {
                    #[cfg(test)]
                    if trace {
                        eprintln!(
                            "standing restart launch refused code={:?} reason={}",
                            refusal.code, refusal.details["reason"]
                        );
                    }
                    service.trace("recovery.standing_restart_refused");
                    limit_handover::reset_failed(
                        service,
                        store,
                        &role.role_id,
                        &role.terminal,
                        role.generation,
                    )?;
                    // Only a role that is down by now is looked at there.
                    service.recovery.ended();
                    let Some(obstacle) = refused_for(&refusal) else {
                        return Ok(false);
                    };
                    retry_at = Some(at.saturating_add(RETRY_MS));
                    obstacle
                }
            },
        };
        let changed = self.with_standing(role, |one| {
            if one.outcome.is_none() {
                one.outcome = Some(Outcome::Waits);
                one.submissions = role.submissions;
            }
            one.retry_at = retry_at;
            let before = (one.obstacle, one.paid_elsewhere.take());
            one.obstacle = Some(obstacle);
            one.paid_elsewhere = paid_elsewhere;
            before != (one.obstacle, one.paid_elsewhere.clone())
        });
        if changed {
            self.wait_changed(&role.terminal, role.generation);
        }
        Ok(false)
    }

    /// Whether the line goes to a dialogue that stands after its reset. The client is asked who pays
    /// right before the line that nothing else keeps back, with no lock held: a key can have been
    /// signed in outside adehq while the agent stood. The answer counts only for the sign-in that it
    /// was given for, which is looked at once more as the line is written.
    fn decide(
        &self,
        service: &Service,
        store: &SharedStore,
        role: &AtLimit,
        reset: (i64, i64),
    ) -> Result<Option<Outcome>> {
        match self.tell(service, store, role, reset, &Pays::Unasked) {
            Err(cause) if failed_for(&cause, ASK_FIRST) => {}
            told => return told,
        }
        let record = (store.lock().expect("store poisoned"))
            .account(&role.account)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", &role.account))?;
        let before = service.sign_in_mark(&record);
        // A reusable answer with a readable mark can serve another dialogue.
        let refused = if service.plan_just_named(&record) {
            None
        } else {
            self.payer_obstacle(service, store, role)?
        };
        if let Some((Obstacle::SignInUnanswered, _)) = refused {
            service.trace("recovery.standing_line_unanswered");
            return Ok(Some(Outcome::Unanswered));
        }
        let pays = match refused {
            Some(_) => Pays::Another,
            // Where the settings name a token the client names no plan, so its answer has no mark.
            None => Pays::Plan(SignedIn {
                mark: if recovery_payer::scoped() {
                    before
                } else {
                    service.accounts.proofs.plan_mark(&record).unwrap_or(before)
                },
                folder: record.file_id,
            }),
        };
        #[cfg(test)]
        self.pass_gate(&format!("{}/line", role.terminal));
        match self.tell(service, store, role, reset, &pays) {
            Err(cause) if failed_for(&cause, SIGNED_IN_SINCE) => {
                service.trace("recovery.standing_line_signed_in_since");
                // The next look asks again. Where the sign-in is another one then too, or cannot be
                // read, nobody can say who pays, and the client is asked a minute later.
                let again = self.with_standing(role, |one| one.retry_at.replace(now()).is_some());
                Ok(again.then_some(Outcome::Unanswered))
            }
            told => told,
        }
    }

    /// What the settings, the environment and the client itself say now against a turn that the plan
    /// pays for.
    fn payer_obstacle(
        &self,
        service: &Service,
        store: &SharedStore,
        role: &AtLimit,
    ) -> Result<Option<(Obstacle, Option<PaidElsewhere>)>> {
        let (record, session, cwd) = {
            let store = store.lock().expect("store poisoned");
            let adapter = store
                .claude_generation(&role.terminal, role.generation)
                .map_err(store_failure)?
                .ok_or_else(look_again)?;
            let record = (store.account(&role.account).map_err(store_failure)?)
                .ok_or_else(|| not_found("account", &role.account))?;
            let session = adapter.binding.session.id.ok_or_else(look_again)?;
            let cwd = terminal_row(&store, &role.terminal)?.cwd_canonical;
            (record, session, cwd)
        };
        let checked = check_own_account_pays(service, &record, &session, cwd.as_path());
        Ok(checked.err().map(|cause| {
            let skipped = cause.details.get("skipped");
            let reason = skipped.and_then(|skipped| skipped["reason"].as_str());
            if no_answer(&cause) {
                (Obstacle::SignInUnanswered, None)
            } else if matches!(reason, Some("billing_route_unknown" | "metered")) {
                let named = paid_elsewhere(service, &record, Some(&session), cwd.as_path());
                if unchecked(&record) && named.as_ref().is_none_or(PaidElsewhere::is_unnamed) {
                    (Obstacle::ExtraChargesUnchecked, None)
                } else {
                    (Obstacle::Metered, named)
                }
            } else {
                (Obstacle::Refused, None)
            }
        }))
    }

    /// The restart of `agent.relaunch` with `go_on`, asked for by the core.
    fn press(&self, service: &Arc<Service>, store: &SharedStore, role: &AtLimit) -> Result<()> {
        let (role_id, project_id) = {
            let store = store.lock().expect("store poisoned");
            let adapter = store
                .claude_generation(&role.terminal, role.generation)
                .map_err(store_failure)?
                .ok_or_else(look_again)?;
            let row = terminal_row(&store, &role.terminal)?;
            (
                adapter.binding.role_id,
                row.project_id.ok_or_else(look_again)?,
            )
        };
        // Another role of the project can be waiting there for minutes, and so would every look.
        if self
            .project_role_operations(&project_id)
            .try_lock()
            .is_err()
        {
            return Err(look_again());
        }
        let args = RelaunchArgs {
            local: None,
            sandbox: None,
            profile: None,
            managed: None,
            role_id: role_id.clone(),
            expect_generation: role.generation,
            session: AdapterSessionMode::Resume,
            client: None,
            account_id: None,
            by_plan: false,
            expect_account_id: None,
            confirm_full_limit: None,
            confirm_unknown_limit: None,
            model: None,
            effort: None,
            prompt: None,
            wait_ms: None,
            grace_ms: None,
            handover: None,
            recovery_revision: None,
            go_on: Some(role.wait.clone()),
        };
        let receipt = Receipt {
            request: OperationRequest {
                op_id: Uuid::now_v7(),
                op: "agent.relaunch".into(),
                args_hash: hash_arguments(&object(&args)).map_err(store_failure)?,
                target: None,
                scope: OperationScope::default(),
                principal: Principal {
                    kind: PrincipalKind::Duty,
                    via: AuthScheme::RoleCapability,
                    role_id: Some(role_id),
                    project_id: Some(project_id),
                    generation: Some(role.generation),
                    device_id: None,
                    set: None,
                    session: None,
                },
                core_instance: service.status_data().core.instance_id,
            },
        };
        self.with_standing(role, |one| one.restarting = true);
        let restarted = self.relaunch_role(service, store, &receipt, &args, None);
        self.with_standing(role, |one| one.restarting = false);
        restarted.map(drop)
    }

    /// Whether the core is restarting this standing role now.
    pub(crate) fn restarts(&self, terminal: &str) -> bool {
        self.standing
            .roles
            .lock()
            .expect("standing roles poisoned")
            .get(terminal)
            .is_some_and(|one| one.restarting)
    }

    /// Why the core does not restart this generation by itself: the first thing that holds. What
    /// cannot be told holds too.
    fn find_obstacle(
        &self,
        service: &Service,
        store: &Store,
        (terminal, generation): (&str, u64),
        reset: i64,
        account: &str,
    ) -> Result<Option<Obstacle>> {
        let process = self
            .get(terminal)
            .and_then(|session| session.running())
            .filter(|process| process.generation == generation)
            .ok_or_else(look_again)?;
        let adapter = store
            .claude_generation(terminal, generation)
            .map_err(store_failure)?
            .ok_or_else(look_again)?;
        let binding = &adapter.binding;
        let since = parse_limit_timestamp(&binding.state_since).ok_or_else(look_again)?;
        let policy = store
            .recovery_policy(&binding.role_id)
            .map_err(store_failure)?;
        let other = policy.as_ref().is_some_and(|policy| {
            matches!(
                policy.authority,
                RecoveryAuthority::Duty | RecoveryAuthority::Outside
            )
        });
        if other {
            return Ok(Some(Obstacle::OtherAuthority));
        }
        let cut = limit_handover::waiting_cut(store, &binding.role_id, terminal, generation)
            .map_err(store_failure)?;
        let allowed = if let Some(cut) = &cut {
            let by_room = if let Some(stop) = cut.request.undated_cut {
                let source = store.account(account).map_err(store_failure)?;
                let reading = source.as_ref().and_then(|row| row.account.limits.as_ref());
                if let Some(reading) = reading {
                    let evidence_at = store
                        .limit_evidence_at(account, reading)
                        .map_err(store_failure)?;
                    crate::agents::standing::room_after_stop(reading, evidence_at, stop.since)
                } else {
                    false
                }
            } else {
                false
            };
            limit_handover::reset_enabled(store, cut, generation).map_err(store_failure)?
                && cut.request.from.account_id.as_deref() == Some(account)
                && cut.request.from.session_id == binding.session.id
                && !service.window_close_pending()
                && adapter.carried().is_some_and(|limit| {
                    !limit.by_person
                        && limit.generation == cut.request.cut_generation(cut.from_generation)
                        && (by_room || limit.resets_at.is_some_and(|reset| reset <= now()))
                })
        } else {
            policy.is_some_and(|policy| policy.writes_after(RecoveryCause::Reset))
        };
        if !allowed {
            return Ok(Some(Obstacle::Off));
        }
        if !matches!(
            binding.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) {
            return Ok(Some(Obstacle::Unsupported));
        }
        let saved_codex = binding.client == AccountClient::Codex
            && binding.session.verification == AdapterVerification::Pending
            && adapter.carried().is_some()
            && super::unread::verified_resume_source(&adapter).is_some();
        if binding.session.verification != AdapterVerification::Verified && !saved_codex {
            return Ok(Some(Obstacle::Unverified));
        }
        let record = store
            .account(account)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", account))?;
        if metered_refusal(&record).is_some() {
            if unchecked(&record) {
                let cwd = terminal_row(store, terminal)?.cwd_canonical;
                let named = paid_elsewhere(
                    service,
                    &record,
                    binding.session.id.as_deref(),
                    cwd.as_path(),
                );
                if named.as_ref().is_none_or(PaidElsewhere::is_unnamed) {
                    return Ok(Some(Obstacle::ExtraChargesUnchecked));
                }
            }
            return Ok(Some(Obstacle::Metered));
        }
        if Hold::on(store, account, now())
            .map_err(store_failure)?
            .is_some()
        {
            return Ok(Some(Obstacle::AccountHeld));
        }
        if service.require_account_home(&record).is_err() {
            return Ok(Some(Obstacle::Home));
        }
        let refused_again = self
            .standing
            .roles
            .lock()
            .expect("standing roles poisoned")
            .get(terminal)
            .is_some_and(|one| one.generation == generation && one.refused_again());
        if refused_again {
            return Ok(Some(Obstacle::LimitRefusedAgain));
        }
        if store
            .restarted_after(&binding.role_id, reset)
            .map_err(store_failure)?
        {
            return Ok(Some(Obstacle::AlreadyRestarted));
        }
        if process.writer.typed().is_some_and(|typed| typed >= since) {
            return Ok(Some(Obstacle::Typed));
        }
        if message_left(&process.writer, &adapter) {
            return Ok(Some(Obstacle::Unsent));
        }
        match own_work(service, &process, &adapter, terminal) {
            OwnWork::GoesOn => return Ok(Some(Obstacle::Background)),
            OwnWork::Unknown => return Ok(Some(Obstacle::BackgroundUnknown)),
            OwnWork::Nothing => {}
        }
        // Figures without room hold until their reset, however old they are. Only room has to be
        // fresh.
        let at = now();
        let verdict = service.start_verdict(&record);
        if verdict == LimitVerdict::Full
            || used_up_until(service, record.account.limits.as_ref(), at).is_some()
        {
            return Ok(Some(Obstacle::LimitAgain));
        }
        let project = terminal_row(store, terminal)?.project_id;
        let gates = |fresh_ms| {
            gate::checks(store, &record, project.as_deref(), at, fresh_ms).map_err(store_failure)
        };
        if gate::stopping(gates(i64::MAX)?).is_some() {
            return Ok(Some(Obstacle::Gate));
        }
        if verdict != LimitVerdict::Room {
            return Ok(Some(Obstacle::NoReading));
        }
        let unknown = gates(service.accounts.limits.fresh_ms)?
            .iter()
            .any(|check| check.reason().is_some());
        Ok(unknown.then_some(Obstacle::Gate))
    }

    /// The core's own stop before it restarts the role: only if nothing came to the terminal since
    /// `position` was read, before the last check. It is written down as the core's, so a start
    /// that fails after it leaves the role to its recovery (recovery.md, qualifying stops).
    pub(super) fn stop_to_restart(
        &self,
        service: &Service,
        store: &SharedStore,
        session: &Session,
        position: u64,
    ) -> Result<()> {
        #[cfg(test)]
        self.pass_gate(&session.id);
        let process = session.running().ok_or_else(look_again)?;
        {
            let mut db = store.lock().expect("store poisoned");
            let target = (session.id.as_str(), process.generation);
            let cut = db
                .role_id(target.0)
                .map_err(store_failure)?
                .map(|role| limit_handover::waiting_cut(&db, &role, target.0, target.1))
                .transpose()
                .map_err(store_failure)?
                .flatten();
            if cut.is_some() {
                self.check_stopping()?;
                let adapter = db
                    .claude_generation(target.0, target.1)
                    .map_err(store_failure)?
                    .ok_or_else(look_again)?;
                let since =
                    parse_limit_timestamp(&adapter.binding.state_since).ok_or_else(look_again)?;
                let reset = self
                    .stood(target.0, target.1, since)
                    .ok_or_else(look_again)?;
                let account = db
                    .claude_account(target.0, target.1)
                    .map_err(store_failure)?
                    .ok_or_else(look_again)?;
                if self
                    .find_obstacle(service, &db, target, reset, &account.account_id)?
                    .is_some()
                {
                    return Err(look_again());
                }
            }
            if !process.writer.stop_after_return(position) {
                return Err(look_again());
            }
            if let Some(mut cut) = cut {
                cut.request.cut_reset_attempted = true;
                db.apply(&[Change::PutHandover(&cut)])
                    .map_err(store_failure)?;
            }
        }
        let exit = (EndReason::CoreStop, None, self.grace);
        self.finalize(service, store, session, process, exit, None)
            .map(drop)
    }

    /// Gives a dialogue that stands after the reset the line, where the person allowed that.
    /// `None` while something else has the dialogue, or its transport is not ready yet. A line that
    /// nothing else keeps back fails with `ASK_FIRST` before the client was asked, and with
    /// `SIGNED_IN_SINCE` where its answer was given for another sign-in.
    fn tell(
        &self,
        service: &Service,
        store: &SharedStore,
        role: &AtLimit,
        (resets_at, stands_at): (i64, i64),
        pays: &Pays,
    ) -> Result<Option<Outcome>> {
        let offline = || conflict("managed_dialogue_offline");
        let session = self.get(&role.terminal).ok_or_else(offline)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let process = session
            .running()
            .filter(|process| process.generation == role.generation)
            .ok_or_else(offline)?;
        // The store before the transport, as everywhere else.
        let mut guard = store.lock().expect("store poisoned");
        let adapter = guard
            .claude_generation(&role.terminal, role.generation)
            .map_err(store_failure)?
            .ok_or_else(offline)?;
        let binding = &adapter.binding;
        if binding.state != AdapterState::AtLimit
            || parse_limit_timestamp(&binding.state_since) != Some(role.since)
        {
            // A turn began after this pass had read the state.
            return Ok(None);
        }
        let tab = terminal_row(&guard, &role.terminal)?;
        let project = tab.project_id.ok_or_else(offline)?;
        let allowed = !role.by_person()
            && guard
                .recovery_policy(&binding.role_id)
                .map_err(store_failure)?
                .is_some_and(|policy| policy.writes_after(RecoveryCause::Reset));
        let told = guard.told_reset(&binding.role_id).map_err(store_failure)?;
        let (by_room, refused_again) =
            self.with_standing(role, |one| (one.by_room(), one.refused_again()));
        let record = guard.account(&role.account).map_err(store_failure)?;
        let (open, cwd) = (binding.session.id.as_deref(), tab.cwd_canonical.as_path());
        let kept = if !allowed {
            Some("policy")
        } else if refused_again || told.is_some_and(|told| told >= resets_at) {
            Some("already_sent")
        } else if binding.session.verification != AdapterVerification::Verified
            || match &record {
                None => true,
                Some(record) => {
                    let target = ResolveArgs {
                        account_id: Some(role.account.clone()),
                        client: binding.client,
                        role_id: Some(binding.role_id.clone()),
                        project_id: Some(project.clone()),
                    };
                    let refused = service.refuses_turn(&guard, record, &target, false);
                    refused.map_err(store_failure)?
                        || match pays {
                            Pays::Unasked => has_another_payer(service, record, cwd),
                            Pays::Plan(_) => paid_elsewhere(service, record, open, cwd).is_some(),
                            Pays::Another => true,
                        }
                }
            }
        {
            Some("account")
        } else {
            None
        };
        let held = kept == Some("account")
            && Hold::on(&guard, &role.account, now())
                .map_err(store_failure)?
                .is_some();
        if kept == Some("account") && !held {
            let reading = guard
                .account(&role.account)
                .map_err(store_failure)?
                .and_then(|account| account.account.limits);
            let answer_at = match &reading {
                Some(reading) => guard
                    .limit_evidence_at(&role.account, reading)
                    .map_err(store_failure)?,
                None => None,
            };
            if self.with_standing(role, |one| {
                one.starts_over(reading.as_ref(), answer_at, now())
            }) {
                self.wait_changed(&role.terminal, role.generation);
                return Ok(None);
            }
        }
        let at = now();
        let row = |reason: &str, turn: Option<Uuid>| HistoryRow {
            role_id: binding.role_id.clone(),
            project_id: project.clone(),
            episode_id: None,
            at,
            kind: RecoveryHistoryKind::Continuation,
            source: RecoverySource::Core,
            cause: Some(RecoveryCause::Reset),
            from_generation: Some(role.generation),
            to_generation: Some(role.generation),
            account_id: Some(role.account.clone()),
            reason: Some(reason.into()),
            due_at: (!by_room).then_some(resets_at),
            op_id: turn.map(|turn| turn.to_string()),
        };
        let turn = Uuid::now_v7();
        let sent = row("sent", Some(turn));
        let mut text = continuation::launch_line(RecoveryCause::Reset);
        if guard
            .has_unread_dispatch(&binding.role_id)
            .map_err(store_failure)?
        {
            text = continuation::with_unread_dispatch(text);
        }
        let taken = process.writer.handover_held() || session.moving().is_some();
        let step = process
            .managed
            .lock()
            .expect("managed transport poisoned")
            .as_mut()
            .ok_or_else(offline)?
            .go_on_with(turn, &text, (taken, false), kept, || {
                match pays {
                    Pays::Unasked => return Err(ask_first()),
                    Pays::Plan(answer) if !answer.still_stands(service, record.as_ref()) => {
                        return Err(signed_in_since());
                    }
                    Pays::Plan(_) | Pays::Another => {}
                }
                // Before the turn is saved: a core that stops in between leaves a row whose turn
                // the queue does not have, so the line was never sent.
                put(&mut guard, sent.clone()).map_err(store_failure)
            })?;
        let until = service.recovery.confirm_ms;
        let kept = match step {
            GoOn::Submitted | GoOn::Received => {
                self.standing.follow(Line {
                    terminal: role.terminal.clone(),
                    turn: Some(turn),
                    record: None,
                    sent,
                    until: at.saturating_add(until),
                });
                service.trace("recovery.standing_line");
                None
            }
            GoOn::Kept(reason) if leaves_standing(reason) => Some(reason),
            GoOn::Later if at.saturating_sub(stands_at) >= until => Some("not_ready"),
            // The person's message, a request or a turn has the dialogue.
            GoOn::Kept(_) | GoOn::Later => return Ok(None),
        };
        if let Some(reason) = kept.filter(|_| allowed) {
            put(&mut guard, row(reason, None)).map_err(store_failure)?;
        }
        // The row says why the line was kept, as it does for a terminal.
        let named = if kept == Some("account") && !held {
            record.and_then(|record| paid_elsewhere(service, &record, open, cwd))
        } else {
            None
        };
        self.with_standing(role, |one| one.paid_elsewhere = named);
        Ok(Some(match kept {
            Some("account") if held => Outcome::Held,
            Some(_) => Outcome::Waits,
            None => Outcome::Told,
        }))
    }

    /// Writes down what became of each line on its way. A generation that ended leaves that to
    /// the next episode, which looks in the queue and the transcript.
    fn follow_lines(&self, service: &Service, store: &SharedStore) {
        let lines =
            std::mem::take(&mut *self.standing.lines.lock().expect("standing lines poisoned"));
        let mut on_the_way = Vec::new();
        for mut line in lines {
            let generation = line.sent.to_generation;
            let process = self
                .get(&line.terminal)
                .and_then(|session| session.running())
                .filter(|process| Some(process.generation) == generation);
            let Some(process) = process else {
                continue;
            };
            let at = now();
            let received = match line.turn {
                Some(turn) => process
                    .managed
                    .lock()
                    .expect("managed transport poisoned")
                    .as_ref()
                    .is_some_and(|runtime| runtime.received(turn)),
                None => restarted(service, store, &mut line, process.generation, at),
            };
            if !received && at < line.until {
                on_the_way.push(line);
                continue;
            }
            let row = HistoryRow {
                at,
                reason: Some(if received { "delivered" } else { "unconfirmed" }.into()),
                ..line.sent.clone()
            };
            if put(&mut store.lock().expect("store poisoned"), row).is_err() {
                service.trace("recovery.continuation_failed");
                on_the_way.push(line);
                continue;
            }
            service.trace("recovery.continuation");
            if !received
                && let Some(one) = self
                    .standing
                    .roles
                    .lock()
                    .expect("standing roles poisoned")
                    .get_mut(&line.terminal)
                    .filter(|one| Some(one.generation) == generation)
                    .filter(|one| one.outcome == Some(Outcome::Told))
            {
                one.outcome = Some(Outcome::Waits);
            }
            self.wait_changed(&line.terminal, process.generation);
            duty::publish_roles(service, store, [(line.sent.project_id, line.sent.role_id)]);
        }
        self.standing
            .lines
            .lock()
            .expect("standing lines poisoned")
            .extend(on_the_way);
    }
}

/// Why a restart that was refused before its stop leaves the role standing. `None`: the next look
/// decides again.
fn refused_for(refusal: &Failure) -> Option<Obstacle> {
    let named = refusal.details.get("obstacle").cloned();
    if let Some(obstacle) = named.and_then(|named| serde_json::from_value(named).ok()) {
        return Some(obstacle);
    }
    match refusal.details.get("reason").and_then(Value::as_str) {
        Some(LOOK_AGAIN | "wait_over") => None,
        Some("project_paused") => Some(Obstacle::Paused),
        _ => Some(Obstacle::Refused),
    }
}

/// When the windows that the last reading shows as used up will all have reset, if they have not.
fn used_up_until(service: &Service, reading: Option<&AccountLimitReading>, at: i64) -> Option<i64> {
    let until = service.accounts.limits.closed_until(reading?)?;
    (until > at).then_some(until)
}

/// Whether a text of the person's may be lost with the process: one that was not sent, or one that
/// the client still holds in its queue.
fn message_left(writer: &Writer, adapter: &Generation) -> bool {
    if adapter.binding.client == AccountClient::Codex {
        // Codex reports no message. One sent before the turn is the turn's own; a line begun under
        // it is not, and nothing says that it was sent.
        return writer.line_begun()
            || writer.typed().is_some_and(|typed| {
                codex_binding::turn_began(adapter).is_none_or(|began| typed > began)
            });
    }
    writer.line_stands() || writer.message_queued()
}

/// Whether work of the agent's own would be cut. Its own open `event.wait` is none: the line tells
/// it to open one again.
fn own_work(service: &Service, process: &Running, adapter: &Generation, terminal: &str) -> OwnWork {
    if !adapter.began_turn() && adapter.carried().is_some() {
        // What the earlier process ran ended with it, and this one has had no turn.
        return OwnWork::Nothing;
    }
    let work = adapter.turn.own_work();
    #[cfg(test)]
    if std::env::var_os("ADE_1061_TRACE").is_some() {
        eprintln!(
            "standing own work generation={} turn={work:?} asks_processes={}",
            process.generation,
            adapter.turn.asks_processes()
        );
    }
    if work == OwnWork::Nothing || !adapter.turn.asks_processes() {
        return work;
    }
    let calls = service.mail.waits.calls(terminal, process.generation);
    let waits = service
        .control_roles
        .peers(terminal, process.generation, &calls);
    #[cfg(test)]
    if std::env::var_os("ADE_1061_TRACE").is_some() {
        eprintln!(
            "standing own work generation={} turn={work:?} event_waits={} peers={}",
            process.generation,
            calls.len(),
            waits.len()
        );
    }
    if waits.is_empty() {
        return work;
    }
    process.left_by_turns(&waits).own_work()
}

/// Whether the line of a restart is in the client's own record. Its wait begins with the proof of
/// the session: a client can stand at a question of its own before that.
fn restarted(
    service: &Service,
    store: &SharedStore,
    line: &mut Line,
    generation: u64,
    at: i64,
) -> bool {
    let adapter = store
        .lock()
        .expect("store poisoned")
        .claude_generation(&line.terminal, generation);
    let Ok(Some(adapter)) = adapter else {
        return false;
    };
    let session = &adapter.binding.session;
    if session.verification == AdapterVerification::Pending
        && at.saturating_sub(line.sent.at) < PROOF_BOUND
    {
        line.until = at.saturating_add(service.recovery.confirm_ms);
    }
    let Some(id) = &session.id else {
        return false;
    };
    if line.record.is_none() {
        line.record = continuation::record(&adapter, id);
    }
    line.record.as_ref().is_some_and(|path| {
        continuation::arrived(
            adapter.binding.client,
            path,
            RecoveryCause::Reset,
            line.sent.at,
        )
    })
}

impl Manager {
    /// Where the core is with the reset of the limit this generation stands at.
    pub(super) fn limit_reset(&self, terminal: &str, process: &Running) -> Option<Reset> {
        let (at, outcome, submissions) = {
            let roles = self.standing.roles.lock().expect("standing roles poisoned");
            let one = roles
                .get(terminal)
                .filter(|one| one.generation == process.generation)?;
            (one.resets_at()?, one.outcome, one.submissions)
        };
        Some(Reset {
            at,
            stands: matches!(
                outcome,
                Some(Outcome::Waits | Outcome::Held | Outcome::Unanswered)
            ),
            written: process.writer.owner_input().submissions > submissions,
        })
    }

    /// Whether room alone ended the limit this generation stands at.
    pub(super) fn by_room(&self, terminal: &str, generation: u64) -> bool {
        let roles = self.standing.roles.lock().expect("standing roles poisoned");
        roles
            .get(terminal)
            .is_some_and(|one| one.generation == generation && one.by_room())
    }

    /// Why the core did not restart this generation after its reset.
    pub(super) fn obstacle(
        &self,
        terminal: &str,
        generation: u64,
    ) -> (Option<Obstacle>, Option<PaidElsewhere>) {
        let roles = self.standing.roles.lock().expect("standing roles poisoned");
        (roles.get(terminal))
            .filter(|one| one.generation == generation)
            .map(|one| (one.obstacle, one.paid_elsewhere.clone()))
            .unwrap_or_default()
    }

    /// The earlier generation that came to the limit this one stands at.
    pub(super) fn limit_of(&self, terminal: &str, generation: u64) -> Option<u64> {
        let roles = self.standing.roles.lock().expect("standing roles poisoned");
        roles
            .get(terminal)
            .filter(|one| one.generation == generation)?
            .limit_of
    }

    /// The reset after which this generation was found standing at the limit it reached at `since`.
    fn stood(&self, terminal: &str, generation: u64, since: i64) -> Option<i64> {
        let roles = self.standing.roles.lock().expect("standing roles poisoned");
        roles
            .get(terminal)
            .filter(|one| one.generation == generation && one.since == since)?
            .stood()
    }

    /// Everything that can refuse the restart, asked before the process is stopped: the wait still
    /// holds, and the account may start a turn. `Strict` says that nobody pressed the button: then
    /// nothing may stand in the way of the core's own restart. Returns the reset.
    pub(super) fn check_go_on(
        &self,
        service: &Service,
        store: &Store,
        (terminal, generation): (&str, u64),
        (wait, gates): (&str, Gates),
        account: Option<&str>,
    ) -> Result<i64> {
        let adapter = store
            .claude_generation(terminal, generation)
            .map_err(store_failure)?
            .ok_or_else(wait_over)?;
        let binding = &adapter.binding;
        let core = gates == Gates::Strict;
        let cut = core
            && limit_handover::waiting_cut(store, &binding.role_id, terminal, generation)
                .map_err(store_failure)?
                .is_some();
        if (super::managed::writes_in_dialogue(&adapter) && !cut)
            || !matches!(
                binding.client,
                AccountClient::ClaudeCode | AccountClient::Codex
            )
        {
            // A dialogue is written to, and another client cannot take the line.
            return Err(error(
                ErrorCode::Unsupported,
                "This agent cannot be restarted with a message",
                false,
                json!({"what": "agent.relaunch.go_on"}),
            ));
        }
        let since = parse_limit_timestamp(&binding.state_since).ok_or_else(wait_over)?;
        let reset = if core {
            // The core restarts a role before anybody waits for the person.
            self.stood(terminal, generation, since)
        } else {
            self.asked(terminal, generation)
                .reset
                .filter(|reset| reset.stands && !reset.written)
                .map(|reset| reset.at)
        };
        let reset = reset
            .filter(|_| binding.state == AdapterState::AtLimit)
            .filter(|_| wait == adapter.limit_reset_id(since))
            .ok_or_else(wait_over)?;
        if let Some(account) = account {
            gate::refuse_held(store, account)?;
            let record = store
                .account(account)
                .map_err(store_failure)?
                .ok_or_else(|| not_found("account", account))?;
            service.require_account_home(&record)?;
            let project = terminal_row(store, terminal)?.project_id;
            let (project, at) = (project.as_deref(), now());
            let confirmed = gate::confirmed_full_at(service, &record, at, gates).is_some()
                || gate::confirmed_unknown(service, store, &record, project, at, gates)
                    .map_err(store_failure)?;
            let metered = if confirmed {
                None
            } else {
                metered_refusal(&record)
            };
            let limit_press = gates.confirmation_pointer().is_some()
                || gate::can_offer_unknown(service, store, &record, project, at, gates)
                    .map_err(store_failure)?
                || (gates.direct_press()
                    && gate::can_offer_full_confirmation(service, store, &record, project, at)
                        .map_err(store_failure)?);
            if !limit_press && let Some(refusal) = metered.as_ref() {
                return Err(refusal.clone());
            }
            let refused = if core {
                gate::start_refusal(
                    store,
                    &record,
                    project,
                    at,
                    service.accounts.limits.fresh_ms,
                )
            } else {
                gate::asked_refusal(service, store, &record, project, at, gates)
            };
            if let Some(refusal) = refused.map_err(store_failure)? {
                return Err(refusal);
            }
            if let Some(refusal) = metered {
                return Err(refusal);
            }
            let target = (terminal, generation);
            if core
                && let Some(obstacle) =
                    self.find_obstacle(service, store, target, reset, account)?
            {
                return Err(error(
                    ErrorCode::Conflict,
                    "Something keeps the core from restarting the agent",
                    true,
                    json!({"reason": "restart_obstacle", "obstacle": obstacle}),
                ));
            }
        }
        Ok(reset)
    }
}

/// What the cases read and move instead of waiting for a clock.
#[cfg(test)]
impl Manager {
    pub(crate) fn limit_looks(&self) -> u64 {
        self.standing
            .looks
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Holds this core's own restart of the terminal between its last check and its stop, a move
    /// or a handover of the running agent between its stop and its start, a person's handover
    /// between its checks and the plan of the start, or a start on another account right after it
    /// fetched a package.
    pub(crate) fn park_restart_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(terminal)
    }

    /// Holds a handover just after the source has stopped, before it builds the pack.
    pub(crate) fn park_handover_pack_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(&format!("{terminal}/handover-pack"))
    }

    /// Holds the role's next recovery attempt between its last look at the account and what is
    /// written of it, or right after it fetched a package. Or holds the check of the agent that is
    /// to take the role over while the old one still stands.
    pub(crate) fn park_attempt_of(&self, role: &str) -> Arc<Gate> {
        self.park(role)
    }

    /// Holds a move between its start of the next generation and its first look at it.
    pub(crate) fn park_check_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(&format!("{terminal}/check"))
    }

    /// Holds a try to leave a limit between its choice, which found no account, and what is written
    /// of it.
    pub(crate) fn park_left_out_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(&format!("{terminal}/left-out"))
    }

    /// Holds one more try to bring a stopped agent back before its first question.
    pub(crate) fn park_try_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(&format!("{terminal}/tries"))
    }

    /// Holds the next request whose agent changed while its client was asked, before it chooses again.
    pub(crate) fn park_choice(&self) -> Arc<Gate> {
        self.park("a choice")
    }

    pub(super) fn pass_choice(&self) {
        self.pass_gate("a choice");
    }

    /// Holds a move between its copy of the conversation and its start.
    pub(crate) fn park_carried_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(&format!("{terminal}/carried"))
    }

    /// Holds a start on another account once this conversation is copied, before the copy is put in
    /// its place.
    pub(crate) fn park_copy_of(&self, conversation: &str) -> Arc<Gate> {
        self.park(&format!("{conversation}/copied"))
    }

    /// Holds the next read beside the store's lock between its rows and its answer.
    pub(crate) fn park_read(&self) -> Arc<Gate> {
        self.park("a read")
    }

    pub(crate) fn pass_read(&self) {
        self.pass_gate("a read");
    }

    /// Holds the look at a dialogue between the answer to who pays and the line.
    pub(crate) fn park_line_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(&format!("{terminal}/line"))
    }

    fn park(&self, id: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        let mut parked = self.standing.parked.lock().expect("gates poisoned");
        parked.insert(id.to_owned(), gate.clone());
        gate
    }

    pub(super) fn pass_gate(&self, id: &str) {
        let mut parked = self.standing.parked.lock().expect("gates poisoned");
        let gate = parked.remove(id);
        drop(parked);
        if let Some(gate) = gate {
            gate.park();
        }
    }

    pub(crate) fn age_reset_asks(&self, by: i64) {
        let mut roles = self.standing.roles.lock().expect("standing roles poisoned");
        roles.values_mut().for_each(|one| one.age_asks(by));
    }

    pub(crate) fn age_reset_proofs(&self, by: i64) {
        let mut roles = self.standing.roles.lock().expect("standing roles poisoned");
        roles.values_mut().for_each(|one| one.age_proof(by));
    }

    pub(crate) fn age_typing(&self, terminal: &str, by: i64) {
        let process = self.get(terminal).unwrap().running().unwrap();
        process.writer.age_typing(by);
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use ade_platform::{PlatformError, PtyInput, fake};

    use super::*;
    use crate::{
        supervisor::timestamp,
        wire::agents::{AdapterBinding, AdapterSession},
    };

    #[test]
    fn a_refused_restart_says_what_the_person_is_told() {
        let refusal = |details| refused_for(&error(ErrorCode::Conflict, "", false, details));
        let paused = refusal(json!({"reason": "project_paused"}));
        assert_eq!(paused, Some(Obstacle::Paused));
        let other = refusal(json!({"reason": "missing"}));
        assert_eq!(other, Some(Obstacle::Refused));
        let named = refusal(json!({"reason": "restart_obstacle", "obstacle": "typed"}));
        assert_eq!(named, Some(Obstacle::Typed));
        assert_eq!(refused_for(&look_again()), None);
        assert_eq!(refused_for(&wait_over()), None);
    }

    struct Input;
    impl PtyInput for Input {
        fn write(
            &mut self,
            bytes: &[u8],
            _: Duration,
        ) -> std::result::Result<usize, PlatformError> {
            Ok(bytes.len())
        }
    }

    /// A Codex session whose last turn began at `began`.
    fn codex(home: &Path, began: i64) -> Generation {
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let records = [
            json!({"type": "session_meta", "payload": {"id": "s-1"}}),
            json!({"type": "event_msg", "timestamp": timestamp(began),
                   "payload": {"type": "task_started", "turn_id": "turn-1"}}),
        ];
        std::fs::write(
            sessions.join("rollout-2026-12-11T00-00-00-s-1.jsonl"),
            records.map(|record| format!("{record}\n")).concat(),
        )
        .unwrap();
        let binding = AdapterBinding {
            role_id: "019c0000-0000-7000-8000-000000000004".into(),
            client: AccountClient::Codex,
            session_mode: AdapterSessionMode::New,
            model: None,
            effort: None,
            session: AdapterSession {
                client: AccountClient::Codex,
                id: Some("s-1".into()),
                bound_by: None,
                verification: AdapterVerification::Verified,
                resumable: true,
                bound_at: None,
            },
            state: AdapterState::AtLimit,
            state_since: "2026-12-11T00:00:00.000Z".into(),
            idle_confirmed_at: None,
            limit: None,
            last_error: None,
            usage: None,
            notes: vec![],
            gate_stop: None,
            profile: None,
        };
        Generation::new_unbound(binding, 1, home.to_path_buf())
    }

    #[test]
    fn a_line_begun_under_a_queued_one_is_left_when_codex_takes_the_queued_one() {
        const MINUTE: i64 = 60_000;
        let temp = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(temp.path())).unwrap();
        let writer = Writer::start(
            Box::new(Input),
            64,
            "codex-fixture".into(),
            platform.trace,
            Arc::default(),
        );
        let turn = codex(&temp.path().join("codex"), now() - MINUTE);
        // Everything is typed before the turn began.
        let types = |data: &[u8]| {
            let input = writer.reserve_input(data.len()).unwrap();
            drop(input.submit(data.to_vec()).unwrap());
            writer.age_typing(2 * MINUTE);
        };
        types(b"And run the tests\r");
        assert!(!message_left(&writer, &turn), "the turn is this message's");
        types(b"Then look at");
        assert!(message_left(&writer, &turn), "nobody sent this line");
        types(b" the docs\r");
        assert!(!message_left(&writer, &turn), "it went before the turn");
        writer.stop();
    }
}
