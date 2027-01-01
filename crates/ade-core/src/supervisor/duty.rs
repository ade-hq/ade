//! The native recovery writer (recovery.md). The instance that holds the core
//! guard opens an episode for an opted-in role whose generation ended in a
//! qualifying way, waits for account eligibility, admits at most three exact
//! resumes per episode, verifies the resumed session and reports the outcome
//! to the project's PM and, on a give-up, to the owner.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use ade_platform::ExitStatus;
use uuid::Uuid;

use super::{
    Service,
    continuation::{self, GoingOn},
    now,
    recovery_reason::{FreshAfterBilling, RecoveryEndReason, RecoveryLaunch},
};
use crate::{
    accounts::{
        claude_usage, departure, extra_usage::RecoveryWait, gate, limits, recovery_payer::Waiting,
    },
    ipc::{control::grants::check_role_mutation, receipts::Receipt},
    notifications::{Language, recovery_words, successor_charge_words, unreadable_conversation},
    pick::CAPACITY_BLOCK_MS,
    pty::{
        ANTIGRAVITY_PROOF, EXTRA_CHARGES_UNANSWERED, KEY_LOCKED, NO_RESUME_ACCOUNT,
        RecoveryAttempt as Attempt, SESSION_OPEN, SIGN_IN_CHECK,
    },
    store::{
        AccountRecord, AfterExit, Change, EndReason, Episode, EpisodeState, GenerationRecord,
        HistoryRow, RecoveryMail, RecoveryPolicy, RecoveryWrite, Store, StoreError,
    },
    tasks::ended::{account_follows, failed_try, failed_try_waits, one_try_failed, reset_follows},
    wire::{
        JsonObject,
        accounts::{
            AccountLimitWindow, AccountOverage, LimitVerdict, SignInState, parse_limit_timestamp,
        },
        agents::{
            AccountClient, AdapterRole, AdapterVerification, RecoveryAuthority, RecoveryCause,
            RecoveryHistoryArgs, RecoveryHistoryKind, RecoveryHistoryResult, RelaunchArgs,
        },
        common::{AuthScheme, Error, ErrorCode, Principal, PrincipalKind},
        control::ControlSet,
        events::SubscriptionData,
        tasks::{TaskAssignmentState, TaskHolder, TaskNoticeEvent, TaskPurpose},
    },
};

/// Admitted launches in one episode (recovery.md, attempts).
pub(crate) const MAX_ATTEMPTS: u32 = 3;
/// Crash episodes with admitted launches per role in a rolling day.
const CRASH_EPISODES: u32 = 3;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// The absolute episode deadline after the qualifying stop.
pub(crate) const DEADLINE_MS: i64 = 8 * DAY_MS;
/// Probe delays while room stays unknown, each subject to the reader's interval.
pub(crate) const PROBE_DELAYS_MS: [i64; 3] = [60_000, 300_000, 900_000];
const FIRST_CHARGE_RECHECK_MS: i64 = 60_000;
const CHARGE_RECHECK_MS: i64 = 300_000;
const CHARGE_WAIT_NOTICE_MS: i64 = 30 * 60_000;
/// A dated wait still looks at the account this often, so a reading that shows
/// room early can wake recovery sooner.
pub(crate) const DATED_RECHECK_MS: i64 = 900_000;
const HISTORY_LIMIT: u32 = 100;
const HISTORY_MAX: u32 = 500;

/// The recovery writer's settings and its single runner.
pub(crate) struct Duty {
    /// How long the resumed session has to prove its identity without input.
    pub(crate) confirm_ms: i64,
    /// How long the verified generation has to stay live before success.
    pub(crate) watch_ms: i64,
    /// The delay after the first failed attempt; the second waits three times as long.
    pub(crate) retry_ms: i64,
    /// How often the writer looks at its due episodes.
    pub(crate) tick_ms: i64,
    scan: AtomicBool,
    /// The projects of the terminals that ended since the last pass; `None` is a terminal
    /// without one.
    closed: Mutex<HashSet<Option<String>>>,
    /// The accounts that a start was admitted on in the running pass.
    taken: Mutex<HashSet<String>>,
    /// Reservations only live for the current attempt and never survive a core restart.
    charge_looks: Mutex<HashSet<String>>,
    ready: AtomicBool,
    running: Mutex<()>,
    #[cfg(test)]
    watch_pause: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// How many passes have begun.
    #[cfg(test)]
    passes: std::sync::atomic::AtomicU64,
    /// The proved generations whose line is still on its way (recovery.md, going on with the
    /// work). They end with this instance, so nothing of this is saved.
    pub(super) going_on: Mutex<Vec<GoingOn>>,
}

impl Default for Duty {
    fn default() -> Self {
        Self {
            confirm_ms: 60_000,
            watch_ms: 600_000,
            retry_ms: 10_000,
            tick_ms: 1_000,
            scan: AtomicBool::new(false),
            closed: Mutex::default(),
            taken: Mutex::default(),
            charge_looks: Mutex::default(),
            ready: AtomicBool::new(false),
            running: Mutex::new(()),
            #[cfg(test)]
            watch_pause: Mutex::default(),
            #[cfg(test)]
            passes: std::sync::atomic::AtomicU64::default(),
            going_on: Mutex::default(),
        }
    }
}

impl Duty {
    /// A generation ended: the next tick looks for a qualifying end.
    pub(crate) fn ended(&self) {
        self.scan.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn try_writer(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        self.running.try_lock().ok()
    }

    /// One pass runs at a time, so all but the last of them are over.
    #[cfg(test)]
    pub(crate) fn passes_begun(&self) -> u64 {
        self.passes.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn pause_next_watch(&self, pause: impl FnOnce() + Send + 'static) {
        *self.watch_pause.lock().expect("watch pause poisoned") = Some(Box::new(pause));
    }

    /// A terminal ended: what its session held is free, and the waits that it concerns look
    /// again.
    pub(crate) fn terminal_closed(&self, project: Option<&str>) {
        let mut closed = self.closed.lock().expect("closed terminals poisoned");
        closed.insert(project.map(str::to_owned));
    }

    pub(crate) fn took(&self, account: &str) {
        let mut taken = self.taken.lock().expect("recovery starts poisoned");
        taken.insert(account.to_owned());
    }

    /// Whether a recovery started on the account in this pass. Starts on one account go one
    /// pass apart (recovery.md, account eligibility).
    pub(crate) fn taken(&self, account: &str) -> bool {
        let taken = self.taken.lock().expect("recovery starts poisoned");
        taken.contains(account)
    }

    fn retry_delay(&self, attempts: u32) -> i64 {
        if attempts <= 1 {
            self.retry_ms
        } else {
            self.retry_ms.saturating_mul(3)
        }
    }
}

type Result<T> = std::result::Result<T, StoreError>;

/// Start-up, after settlement and the window-close restore and before Ready:
/// settle the previous instance's episodes and open episodes from qualifying
/// ends. The drain intents stay until the stops are told too (tasks.md 2.4).
pub(super) fn reconcile(service: &Arc<Service>, store: &Arc<Mutex<Store>>) -> Result<()> {
    let mut roles = HashSet::new();
    {
        let mut guard = store.lock().expect("store poisoned");
        let drains = guard.drains()?;
        for episode in guard.open_episodes()? {
            if held_at_restart(service, &guard, &episode.terminal_id)? {
                continue;
            }
            roles.insert((episode.project_id.clone(), episode.role_id.clone()));
            settle_after_restart(service, &mut guard, episode, &drains)?;
        }
        roles.extend(scan(service, &mut guard, &drains, None)?);
    }
    publish_roles(service, store, roles);
    service.recovery.ready.store(true, Ordering::Release);
    deliver_owner_notices(service, store);
    Ok(())
}

/// One pass of the writer: called every second; a pass still running skips it.
pub(crate) fn tick(service: &Arc<Service>) {
    let Ok(_turn) = service.recovery.running.try_lock() else {
        return;
    };
    if !service.recovery.ready.load(Ordering::Acquire)
        || service.status_data().core.state != crate::wire::common::CoreState::Ready
        || service.pty.check_stopping().is_err()
        || service.window_close_pending()
    {
        return;
    }
    let Some(store) = service.store_handle() else {
        return;
    };
    #[cfg(test)]
    service.recovery.passes.fetch_add(1, Ordering::AcqRel);
    service
        .recovery
        .taken
        .lock()
        .expect("recovery starts poisoned")
        .clear();
    let closed = std::mem::take(
        &mut *service
            .recovery
            .closed
            .lock()
            .expect("closed terminals poisoned"),
    );
    if !closed.is_empty() {
        // A terminal without a project can hold any project's conversation.
        let anywhere = closed.contains(&None);
        let woken = look_again_waiting(&mut store.lock().expect("store poisoned"), |_, episode| {
            let reason = episode.wait_reason.as_deref();
            let own = closed.contains(&Some(episode.project_id.clone()));
            (anywhere && reason == Some(SESSION_OPEN))
                || (own
                    && matches!(
                        reason,
                        Some(SESSION_OPEN | "busy" | "settling" | NO_RESUME_ACCOUNT)
                    ))
        });
        if woken.is_err() {
            service.trace("recovery.write_failed");
        }
    }
    if service.recovery.scan.swap(false, Ordering::AcqRel) {
        let opened = {
            let mut guard = store.lock().expect("store poisoned");
            scan(service, &mut guard, &HashMap::new(), None)
        };
        match opened {
            Ok(roles) => publish_roles(service, &store, roles),
            Err(_) => service.trace("recovery.scan_failed"),
        }
    }
    let episodes = store.lock().expect("store poisoned").open_episodes();
    let Ok(episodes) = episodes else {
        service.trace("recovery.read_failed");
        return;
    };
    let at = now();
    // An integrated duty's episode waits for the duty's request; the writer
    // looks at it only at its deadline.
    let duty_roles: HashSet<String> = if episodes.is_empty() {
        HashSet::new()
    } else {
        match store.lock().expect("store poisoned").recovery_policies() {
            Ok(policies) => policies
                .into_iter()
                .filter(|policy| policy.authority == RecoveryAuthority::Duty)
                .map(|policy| policy.role_id)
                .collect(),
            Err(_) => {
                service.trace("recovery.read_failed");
                return;
            }
        }
    };
    let mut stepped = false;
    let mut charge_waiters = false;
    let mut restore_accounts = HashSet::new();
    for episode in episodes {
        if service.gate_restart_covers(&episode.terminal_id) {
            let guard = store.lock().expect("store poisoned");
            match held_at_restart(service, &guard, &episode.terminal_id) {
                Ok(false) => {}
                Ok(true) => continue,
                Err(_) => {
                    service.trace("recovery.read_failed");
                    continue;
                }
            }
        }
        if episode.is_window_restore() && episode.state == EpisodeState::Waiting {
            use super::window_close::retry;
            let result = retry::ready(service, &store, &episode, at).and_then(|ready| {
                if ready {
                    stepped = true;
                    retry::step(service, &store, episode, &mut restore_accounts)?;
                }
                Ok(())
            });
            if result.is_err() {
                service.trace("window_close.retry_failed");
            }
            continue;
        }
        charge_waiters |= episode.wait_reason.as_deref() == Some(EXTRA_CHARGES_UNANSWERED);
        let due = match episode.state {
            EpisodeState::Waiting if duty_roles.contains(&episode.role_id) => {
                deadline_reached(&episode, at)
            }
            EpisodeState::Waiting => {
                episode.due_at.is_none_or(|due| due <= at)
                    || newer_evidence(service, &store.lock().expect("store poisoned"), &episode)
            }
            EpisodeState::Starting | EpisodeState::Verifying | EpisodeState::Watching => true,
            _ => false,
        };
        if due {
            stepped = true;
            if step(service, &store, episode).is_err() {
                service.trace("recovery.step_failed");
            }
        }
    }
    if charge_waiters {
        notify_charge_waiters(service, &store, at);
    }
    continuation::tick(service, &store);
    if stepped {
        // Publish the PM notices the steps committed.
        crate::tasks::mail::flush(service, &store.lock().expect("store poisoned"));
    }
    deliver_owner_notices(service, &store);
}

fn notify_charge_waiters(service: &Arc<Service>, store: &Mutex<Store>, at: i64) {
    let pending = {
        let db = store.lock().expect("store poisoned");
        let Ok(episodes) = db.extra_charge_waiters(None) else {
            service.trace("recovery.read_failed");
            return;
        };
        // The store returns the oldest open episode first, including across projects.
        let mut waiting = BTreeMap::new();
        for episode in episodes {
            if let Some(id) = &episode.account_id {
                let (_, count) = waiting.entry(id.clone()).or_insert_with(|| (episode, 0));
                *count += 1;
            }
        }
        let mut pending = Vec::new();
        for (id, (first, count)) in waiting {
            let notice = (|| -> Result<_> {
                let Some(row) = db
                    .account(&id)?
                    .filter(|row| row.account.overage == AccountOverage::Unknown)
                else {
                    return Ok(None);
                };
                let Some(mut wait) = row.extra_charge_recovery_wait().cloned().filter(|wait| {
                    !wait.notified && at.saturating_sub(wait.started_at) >= CHARGE_WAIT_NOTICE_MS
                }) else {
                    return Ok(None);
                };
                let single = if count == 1 {
                    let (Some(role), Some(project)) =
                        (db.role(&first.role_id)?, db.project(&first.project_id)?)
                    else {
                        return Ok(None);
                    };
                    Some((role.shown_title().to_owned(), project.name))
                } else {
                    None
                };
                wait.notified = true;
                db.save_extra_charge_recovery_wait(&row, Some(wait))?;
                Ok(Some((first, count, row.account, single)))
            })();
            match notice {
                Ok(Some(notice)) => pending.push(notice),
                Ok(None) => {}
                Err(_) => service.trace("recovery.notify_mark_failed"),
            }
        }
        pending
    };
    for (first, count, account, single) in pending {
        service.notifications.recovery_waiting_for_charges(
            service,
            &account,
            count,
            single
                .as_ref()
                .map(|(agent, project)| (agent.as_str(), project.as_str())),
            (&first.terminal_id, &first.project_id),
        );
    }
}

/// A wait wakes before its due time when an account of its plan has a reading or
/// an edit later than the ones its last attempt judged, and a wait on a hold
/// when it is lifted (recovery.md, account eligibility).
fn newer_evidence(service: &Service, store: &Store, episode: &Episode) -> bool {
    // No overload lasts longer than its block: a clock that was ahead has been set back since.
    let latest = now().saturating_add(CAPACITY_BLOCK_MS);
    if episode.wait_reason.as_deref() == Some("model_overloaded")
        && episode.wait_due_at.is_some_and(|until| until > latest)
    {
        return true;
    }
    let (Some(account), Some(checked)) = (episode.account_id.as_deref(), episode.checked_at) else {
        return false;
    };
    let reason = episode.wait_reason.as_deref();
    if reason == Some(EXTRA_CHARGES_UNANSWERED)
        && match store.account(account) {
            Ok(Some(row)) => row.changed_at() > checked,
            Ok(None) => true,
            Err(_) => false,
        }
    {
        return true;
    }
    if reason == Some(KEY_LOCKED) {
        return matches!(store.account(account), Ok(Some(record)) if record.changed_at() > checked);
    }
    let held = reason == Some("account_held");
    if held {
        if matches!(crate::pick::Hold::on(store, account, now()), Ok(None)) {
            return true;
        }
    } else if matches!(
        reason,
        Some(
            "limit"
                | "reading"
                | "gate"
                | "sign_in"
                | SIGN_IN_CHECK
                | NO_RESUME_ACCOUNT
                | ANTIGRAVITY_PROOF
                | "model_overloaded"
        )
    ) {
        if matches!(store.account(account), Ok(Some(record)) if record.changed_at() > checked) {
            return true;
        }
    } else if !matches!(reason, Some("busy" | EXTRA_CHARGES_UNANSWERED)) {
        // A busy wait hears the other accounts only: its own is looked at by its probe time.
        return false;
    }
    // Another account of the plan, changed since and not known to be full.
    other_accounts(store, &episode.project_id, account)
        .iter()
        .any(|other| {
            other.changed_at() > checked && service.start_verdict(other) != LimitVerdict::Full
        })
}

/// The accounts that the project's plan names, the default ones and the overflow.
pub(crate) fn plan_accounts(store: &Store, project: &str) -> Vec<String> {
    let Ok(plan) = store.effective_account_plan(project) else {
        return Vec::new();
    };
    let allowed = plan
        .plan
        .allowed
        .into_iter()
        .map(|one| one.account.account_id);
    let overflow = plan.plan.overflow.into_iter().map(|one| one.account_id);
    allowed.chain(overflow).collect()
}

/// The other accounts of the plan, where the project moves its agents by itself.
fn other_accounts(store: &Store, project: &str, own: &str) -> Vec<AccountRecord> {
    if !matches!(store.moves_by_itself(project), Ok(true)) {
        return Vec::new();
    }
    plan_accounts(store, project)
        .iter()
        .filter(|id| *id != own)
        .filter_map(|id| store.account(id).ok().flatten())
        .collect()
}

/// An alternative that recovery can still consider when the source cannot pay.
pub(crate) fn can_look_for_limit_successor(store: &Store, project: &str, own: &str) -> bool {
    other_accounts(store, project, own)
        .iter()
        .any(limit_successor_eligible)
}

/// A wait's account must still be among those the project can move to.
pub(crate) fn waiting_limit_successor(
    store: &Store,
    project: &str,
    account: &str,
) -> Result<Option<AccountRecord>> {
    if !store.moves_by_itself(project)?
        || !plan_accounts(store, project).iter().any(|id| id == account)
    {
        return Ok(None);
    }
    store.account(account)
}

pub(crate) fn limit_successor_eligible(row: &AccountRecord) -> bool {
    if row.account.client == AccountClient::Antigravity {
        return crate::accounts::billing_route::antigravity_candidate(row).is_ok();
    }
    row.account.client.definition().capabilities.payer_shown
        && crate::accounts::moves::metered_refusal(row).is_none()
        && !matches!(
            row.account.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        )
}

/// The newest change among those, as an attempt finds them before it picks: only a later one
/// wakes its wait.
pub(crate) fn others_changed_at(store: &Store, project: &str, own: &str) -> Option<i64> {
    other_accounts(store, project, own)
        .iter()
        .map(AccountRecord::changed_at)
        .max()
}

/// Makes the waiting episodes that `concerns` picks due now: something happened that can give
/// them room, and no time of it is kept to compare with (recovery.md, account eligibility).
pub(crate) fn look_again_waiting(
    store: &mut Store,
    concerns: impl Fn(&Store, &Episode) -> bool,
) -> Result<()> {
    let at = now();
    for mut episode in store.open_episodes()? {
        let window_before_reset =
            episode.is_window_restore() && episode.wait_due_at.is_some_and(|reset| reset > at);
        if episode.state == EpisodeState::Waiting
            && !window_before_reset
            && concerns(store, &episode)
        {
            episode.due_at = Some(at);
            write(store, &episode, Vec::new())?;
        }
    }
    Ok(())
}

fn step(service: &Arc<Service>, store: &Arc<Mutex<Store>>, episode: Episode) -> Result<()> {
    match episode.state {
        EpisodeState::Waiting => attempt(service, store, episode),
        EpisodeState::Starting | EpisodeState::Verifying => verify(service, store, episode),
        EpisodeState::Watching => watch(service, store, episode),
        _ => Ok(()),
    }
}

/// Open an episode for each opted-in role whose newest generation ended in a
/// qualifying way and has none yet. Returns the roles it opened one for.
fn scan(
    service: &Service,
    store: &mut Store,
    drains: &HashMap<(String, u64), bool>,
    settling: Option<&crate::store::gate_continuations::GateKey>,
) -> Result<Vec<(String, String)>> {
    let mut opened = Vec::new();
    let restoring: HashSet<_> = store
        .restore_list()?
        .filter(|list| list.committed)
        .into_iter()
        .flat_map(|list| list.roles)
        .map(|entry| entry.role_id)
        .collect();
    for policy in store.recovery_policies()? {
        if policy.writer().is_none() || !(policy.on_reboot || policy.on_reset || policy.on_crash) {
            continue;
        }
        if store.open_episode(&policy.role_id)?.is_some() || restoring.contains(&policy.role_id) {
            continue;
        }
        let Some(role) = store.role(&policy.role_id)? else {
            continue;
        };
        // A role on a person's own server is never brought back by itself: nothing is opened for it.
        if role.local.is_some() || store.person_stop(&role.id)?.is_some() {
            continue;
        }
        let Some(terminal) = role.terminal_id.as_deref() else {
            continue;
        };
        let Some(row) = store.terminal(terminal)? else {
            continue;
        };
        let Some(generation) = store.generation(terminal, row.generation)? else {
            continue;
        };
        if settling.is_some_and(|key| key.0 != terminal || key.1 != generation.n) {
            continue;
        }
        // Between its stop and its start a role that the core restarts is down on purpose.
        if generation.ended_at.is_none() || service.pty.restarts(terminal) {
            continue;
        }
        // Nor while the core moves it after a stop of its own. The move starts it or fails, and
        // what stands then is looked at by a later pass.
        if move_still_owns_stop(service, store, &role.id, terminal)?
            || settling.is_none() && service.gate_restart_held(terminal, generation.n)
        {
            service.recovery.ended();
            continue;
        }
        let Some(cause) = opens(store, &policy, &generation, drains, false)? else {
            continue;
        };
        open(service, store, &policy, &role, &generation, cause)?;
        opened.push((role.project_id.clone(), role.id.clone()));
    }
    Ok(opened)
}

/// An automatic move still owns this stop, even before it has a stored handover.
pub(crate) fn moving_after_stop(
    service: &Service,
    store: &Store,
    role: &str,
    terminal: &str,
) -> Result<bool> {
    Ok(held_at_restart(service, store, terminal)?
        || move_still_owns_stop(service, store, role, terminal)?)
}

fn move_still_owns_stop(
    service: &Service,
    store: &Store,
    role: &str,
    terminal: &str,
) -> Result<bool> {
    Ok(service.pty.gate_moves(terminal)
        || store
            .running_move(role)?
            .is_some_and(|one| one.op_id.is_none())
        || store
            .unfinished_handover(role)?
            .is_some_and(|one| one.op_id == one.id))
}

fn held_at_restart(service: &Service, store: &Store, terminal: &str) -> Result<bool> {
    Ok(service.gate_restart_covers(terminal)
        && store
            .terminal(terminal)?
            .is_some_and(|row| service.gate_restart_held(&row.id, row.generation)))
}

pub(super) fn current_gate_restart_role(
    store: &Store,
    (terminal, generation): &crate::store::gate_continuations::GateKey,
) -> Result<Option<String>> {
    let Some(row) = store
        .terminal(terminal)?
        .filter(|row| row.closed_at.is_none() && row.generation == *generation)
    else {
        return Ok(None);
    };
    let Some(role_id) = store.role_id(&row.id)? else {
        return Ok(None);
    };
    let Some(role) = store
        .role(&role_id)?
        .filter(|role| role.terminal_id.as_deref() == Some(terminal.as_str()))
    else {
        return Ok(None);
    };
    Ok(store
        .project(&role.project_id)?
        .filter(|project| project.removed_at.is_none())
        .map(|_| role_id))
}

pub(super) fn settle_gate_restart(
    service: &Service,
    store: &mut Store,
    key: &crate::store::gate_continuations::GateKey,
) -> Result<Vec<(String, String)>> {
    let Some(role) = current_gate_restart_role(store, key)? else {
        return Ok(Vec::new());
    };
    let drains = store.drains()?;
    let mut roles = Vec::new();
    if let Some(episode) = store.open_episode(&role)? {
        roles.push((episode.project_id.clone(), episode.role_id.clone()));
        settle_after_restart(service, store, episode, &drains)?;
    }
    roles.extend(scan(service, store, &drains, Some(key))?);
    Ok(roles)
}

/// Why a new episode opens for the ended generation of a role that has none open, if one does.
fn opens(
    store: &Store,
    policy: &RecoveryPolicy,
    generation: &GenerationRecord,
    drains: &HashMap<(String, u64), bool>,
    at_limit: bool,
) -> Result<Option<RecoveryCause>> {
    let role = &policy.role_id;
    if store.episode_of(role, generation.n)?.is_some() {
        return Ok(None);
    }
    // An attempt's own end belongs to the episode that launched it: a
    // given-up or cancelled episode keeps the role down.
    if let Some(last) = store.last_episode(role)?
        && (generation.n <= last.current_generation
            || (last.state != EpisodeState::Recovered
                && last
                    .target_generation
                    .is_some_and(|target| generation.n <= target)))
    {
        return Ok(None);
    }
    classify(store, policy, generation, drains, at_limit)
}

/// Whether the generation that an open episode watches ended in a way the episode goes on after.
fn ends_again(
    store: &Store,
    episode: &Episode,
    generation: &GenerationRecord,
    drains: &HashMap<(String, u64), bool>,
    at_limit: bool,
) -> Result<bool> {
    Ok(match store.recovery_policy(&episode.role_id)? {
        Some(policy) if policy.writer().is_some() && policy.revision == episode.revision => {
            classify(store, &policy, generation, drains, at_limit)?.is_some()
        }
        _ => false,
    })
}

/// What recovery makes of this end, asked before the end is written, so that whoever gave out the
/// work hears both at once (tasks.md 2.4). `at_limit` is the limit that the same transaction
/// records for the generation.
pub(crate) fn after_exit(
    store: &Store,
    generation: &GenerationRecord,
    drains: &HashMap<(String, u64), bool>,
    at_limit: bool,
) -> Result<AfterExit> {
    if !matches!(
        generation.end_reason,
        Some(EndReason::Exited | EndReason::CoreCrash | EndReason::Reboot)
    ) {
        return Ok(AfterExit::Stays);
    }
    let Some(role) = store.role_id(&generation.terminal_id)? else {
        return Ok(AfterExit::Stays);
    };
    if on_own_server(store, &role)? {
        return Ok(AfterExit::Stays);
    }
    // The core's own move runs this generation after a stop at a bound, or after its account was
    // taken from the plan, and is not over: what follows the move tells of that stop.
    if generation.end_reason == Some(EndReason::Exited)
        && let Some(left) =
            store.left_by_a_move(&role, &generation.terminal_id, generation.n, true)?
        && store
            .claude_generation(&generation.terminal_id, left)?
            .is_some_and(|adapter| adapter.binding.gate_stop.is_some() || adapter.removed_from_plan)
    {
        return Ok(AfterExit::MoveTells);
    }
    let at_limit = if at_limit {
        true
    } else if let Some(mut adapter) =
        store.claude_generation(&generation.terminal_id, generation.n)?
    {
        // At startup the task's exit decision precedes the adapter save.
        if adapter.binding.client == AccountClient::Codex
            && matches!(
                generation.end_reason,
                Some(EndReason::CoreCrash | EndReason::Reboot)
            )
            && let Some(at) = generation.ended_at
        {
            store.read_recovered_turn_end(&generation.terminal_id, &mut adapter, at)?;
        }
        adapter.profile.current() && crate::store::held_limit(&adapter).is_some()
    } else {
        false
    };
    if let Some(episode) = store.open_episode(&role)? {
        return Ok(if keeps(store, &episode, generation, drains, at_limit)? {
            AfterExit::SameStop
        } else {
            AfterExit::Stays
        });
    }
    let Some(policy) = store
        .recovery_policy(&role)?
        .filter(|policy| policy.writer().is_some())
    else {
        return Ok(AfterExit::Stays);
    };
    Ok(match opens(store, &policy, generation, drains, at_limit)? {
        Some(cause) if !given_up(store, &role, cause, now())? => AfterExit::GoesOn,
        _ => AfterExit::Stays,
    })
}

/// Whether the open episode made this ended generation and goes on after it.
fn keeps(
    store: &Store,
    episode: &Episode,
    generation: &GenerationRecord,
    drains: &HashMap<(String, u64), bool>,
    at_limit: bool,
) -> Result<bool> {
    if episode.target_generation != Some(generation.n) {
        return Ok(false);
    }
    match episode.state {
        EpisodeState::Starting | EpisodeState::Verifying => Ok(true),
        EpisodeState::Watching => ends_again(store, episode, generation, drains, at_limit),
        _ => Ok(false),
    }
}

/// Whether the core itself goes on with an agent that it has stopped, by the episode that is open
/// for this stop or that the next pass opens. An integrated duty decides for itself, so its
/// episode promises nothing (tasks.md 2.4).
pub(crate) fn brings_back(
    store: &Store,
    role: &str,
    generation: &GenerationRecord,
) -> Result<bool> {
    if let Some(episode) = store.open_episode(role)?.filter(Episode::is_window_restore) {
        return Ok(episode.state == EpisodeState::Waiting
            && episode.current_generation == generation.n
            && store.person_stop(role)?.is_none()
            && store.window_restore_revision(role)? == Some(episode.revision));
    }
    let Some(policy) = store
        .recovery_policy(role)?
        .filter(|policy| policy.authority == RecoveryAuthority::Ade)
    else {
        return Ok(false);
    };
    if on_own_server(store, role)? {
        return Ok(false);
    }
    let drains = HashMap::new();
    if let Some(episode) = store.open_episode(role)? {
        let begins = episode.current_generation == generation.n
            && matches!(
                episode.state,
                EpisodeState::Waiting | EpisodeState::Starting
            );
        return Ok(episode.revision == policy.revision
            && (begins || keeps(store, &episode, generation, &drains, false)?));
    }
    Ok(match opens(store, &policy, generation, &drains, false)? {
        Some(cause) => !given_up(store, role, cause, now())?,
        None => false,
    })
}

/// A role on a person's own server stands where it ended until somebody starts it.
fn on_own_server(store: &Store, role: &str) -> Result<bool> {
    Ok(store.role(role)?.is_some_and(|role| role.local.is_some()))
}

/// At the cap a new crash is given up at once and the role stays down.
fn given_up(store: &Store, role: &str, cause: RecoveryCause, at: i64) -> Result<bool> {
    Ok(cause == RecoveryCause::Crash
        && store.crash_admissions_since(role, at - DAY_MS, None)? >= CRASH_EPISODES)
}

/// Which switch an ended generation qualifies for, if any (recovery.md, qualifying stops).
fn classify(
    store: &Store,
    policy: &RecoveryPolicy,
    generation: &GenerationRecord,
    drains: &HashMap<(String, u64), bool>,
    at_limit: bool,
) -> Result<Option<RecoveryCause>> {
    let Some(ended_at) = generation.ended_at else {
        return Ok(None);
    };
    // Enablement applies to subsequent qualifying ends.
    if ended_at < policy.armed_at {
        return Ok(None);
    }
    let Some(reason) = generation.end_reason else {
        return Ok(None);
    };
    // What this very generation recorded: an explicit stop admitted for it,
    // even one that found the process already gone, suppresses every cause.
    let mark = store.recovery_mark(&generation.terminal_id, generation.n)?;
    if mark.stop.is_some() {
        return Ok(None);
    }
    let adapter = store.claude_generation(&generation.terminal_id, generation.n)?;
    let gate_stop = adapter
        .as_ref()
        .is_some_and(|adapter| adapter.binding.gate_stop.is_some());
    // A person stopped the agent at this limit and resumed it without a word: it stood there, and
    // that stop is still the person's.
    let persons = adapter.is_some_and(|adapter| adapter.stood_where_a_person_stopped());
    let drain = drains.get(&(generation.terminal_id.clone(), generation.n));
    // The gate stopped the role and the core moved it, and the start that the move made ran
    // nobody: the role stands at that bound still, whatever ended that start.
    let moved_off_a_bound = match store.left_by_a_move(
        &policy.role_id,
        &generation.terminal_id,
        generation.n,
        false,
    )? {
        Some(left) => store
            .claude_generation(&generation.terminal_id, left)?
            .is_some_and(|adapter| adapter.binding.gate_stop.is_some()),
        None => false,
    };
    // A verified limit stop takes precedence: the gate's stop is an ADE stop,
    // and an owner's stop of a role sitting at its limit is still the owner's.
    // The limit is the one the generation held when it ended, recorded before
    // the adapter's end cleared it, or when an orderly drain began.
    let limit = gate_stop
        || moved_off_a_bound
        || (reason != EndReason::Closed
            && !persons
            && (at_limit || mark.at_limit || drain == Some(&true)))
        // The core stopped the role at its limit to restart it, and the start failed.
        || (reason == EndReason::SpawnFailed
            && store.restarted_by_core(&policy.role_id, generation.n)?);
    let drained = drain.is_some();
    let cause = if limit {
        RecoveryCause::Reset
    } else {
        match reason {
            EndReason::Reboot => RecoveryCause::Reboot,
            EndReason::CoreStop if drained => RecoveryCause::Reboot,
            EndReason::CoreCrash if drained => RecoveryCause::Reboot,
            EndReason::CoreCrash => RecoveryCause::Crash,
            EndReason::Exited if crashed(generation.exit_status.as_ref()) => RecoveryCause::Crash,
            // A stop ADE asked for, a clean exit, an exit with missing evidence,
            // a stop the core never began to drain, or a failed spawn.
            _ => return Ok(None),
        }
    };
    Ok(policy.switch(cause).then_some(cause))
}

/// Whether the agent worked or stood idle in `generation` when adehq was restarted. One that a
/// limit, a ceiling or a share had stopped keeps waiting: a restart is no way round them. The
/// episode's own cause does not tell, since it stays when a later generation meets its limit.
pub(crate) fn ran_before_restart(
    store: &Store,
    episode: &Episode,
    generation: u64,
) -> Result<bool> {
    let terminal = &episode.terminal_id;
    Ok(episode.cause == RecoveryCause::Reboot
        && !store.recovery_mark(terminal, generation)?.at_limit
        && store
            .claude_generation(terminal, generation)?
            .is_some_and(|adapter| !adapter.stopped_by_plan()))
}

/// An unexpected nonzero or signaled exit. An unknown status stays undecided.
fn crashed(status: Option<&ExitStatus>) -> bool {
    match status {
        Some(ExitStatus::UnixCode { code }) => *code != 0,
        Some(ExitStatus::UnixSignal { .. }) => true,
        Some(ExitStatus::WindowsCode { code }) => *code != 0,
        Some(ExitStatus::Unknown) | None => false,
    }
}

fn open(
    service: &Service,
    store: &mut Store,
    policy: &RecoveryPolicy,
    role: &crate::wire::agents::AdapterRole,
    generation: &GenerationRecord,
    cause: RecoveryCause,
) -> Result<()> {
    let at = now();
    let stopped = generation.ended_at.unwrap_or(at);
    let deadline = stopped.saturating_add(DEADLINE_MS);
    // An integrated duty's episode waits for the duty's request, which may
    // come at once; the writer only enforces its deadline.
    let duty = policy.authority == RecoveryAuthority::Duty;
    let account = store
        .claude_account(&generation.terminal_id, generation.n)?
        .map(|binding| binding.account_id);
    let mut episode = Episode {
        id: Uuid::now_v7().to_string(),
        project_id: role.project_id.clone(),
        role_id: role.id.clone(),
        terminal_id: generation.terminal_id.clone(),
        generation: generation.n,
        current_generation: generation.n,
        cause,
        state: EpisodeState::Waiting,
        revision: policy.revision,
        attempts: 0,
        session: role
            .session
            .as_ref()
            .and_then(|session| Some((session.client, session.id.clone()?))),
        account_id: account,
        wait_reason: duty.then(|| "duty".into()),
        wait_due_at: None,
        wait_started_at: None,
        probe: 0,
        checked_at: None,
        due_at: Some(at),
        deadline_at: deadline,
        op_id: None,
        target_generation: None,
        confirmed_at: None,
        reason: None,
        mail_id: None,
        notice_id: None,
        notified_at: None,
        opened_at: at,
        closed_at: None,
    };
    let mut opened = HistoryRow::of(&episode, RecoveryHistoryKind::Opened, at);
    opened.reason = generation.end_reason.and_then(|reason| {
        serde_json::to_value(reason)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
    });
    service.trace("recovery.opened");
    if given_up(store, &role.id, cause, at)? {
        return finish_failed(
            service,
            store,
            &mut episode,
            &RecoveryEndReason::CrashBudget,
            vec![opened],
            at,
        );
    }
    store.apply(&[Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: Some(&episode),
        history: &[opened],
        mail: None,
    })])
}

/// The previous instance stopped with this episode open.
fn settle_after_restart(
    service: &Service,
    store: &mut Store,
    mut episode: Episode,
    drains: &HashMap<(String, u64), bool>,
) -> Result<()> {
    let at = now();
    match episode.state {
        // The admitted attempt's result was lost or its proof never came: it
        // failed. Its generation was settled with every other before this.
        EpisodeState::Starting | EpisodeState::Verifying => {
            let generation = match store.terminal(&episode.terminal_id)? {
                Some(row) => row.generation.max(episode.current_generation),
                None => episode.current_generation,
            };
            episode.current_generation = episode
                .target_generation
                .filter(|target| *target <= generation)
                .unwrap_or(episode.current_generation);
            attempt_failed(service, store, episode, "core_restart", at)
        }
        EpisodeState::Watching => {
            let Some(target) = episode.target_generation else {
                return Ok(());
            };
            let Some(generation) = store.generation(&episode.terminal_id, target)? else {
                return Ok(());
            };
            if generation.ended_at.is_none() {
                return Ok(());
            }
            let policy = store.recovery_policy(&episode.role_id)?;
            let again = match &policy {
                Some(policy) if !episode.is_window_restore() => {
                    classify(store, policy, &generation, drains, false)?
                }
                Some(_) => None,
                None => None,
            };
            match again {
                // The same episode, with its remaining budget.
                Some(_) => {
                    episode.current_generation = target;
                    episode.state = EpisodeState::Waiting;
                    episode.due_at = Some(at);
                    episode.confirmed_at = None;
                    let mut row = HistoryRow::of(&episode, RecoveryHistoryKind::Waiting, at);
                    row.reason = Some("ended_again".into());
                    write(store, &episode, vec![row])
                }
                None => finish_cancelled(
                    service,
                    store,
                    &mut episode,
                    &RecoveryEndReason::CoreRestart,
                    at,
                ),
            }
        }
        _ => Ok(()),
    }
}

/// Who asks for an attempt (recovery.md, one recovery authority).
pub(crate) enum By<'a> {
    /// ADE's own writer, on its tick.
    Core,
    /// The assigned integrated duty, through `agent.relaunch`, with its receipt.
    Duty { role: &'a str, receipt: &'a Receipt },
}

fn deadline_reached(episode: &Episode, at: i64) -> bool {
    at >= episode.deadline_at && episode.wait_reason.as_deref() != Some(EXTRA_CHARGES_UNANSWERED)
}

fn deadline_reason(episode: &Episode) -> RecoveryEndReason {
    match episode.wait_reason.as_deref() {
        Some(KEY_LOCKED) => RecoveryEndReason::KeyLocked,
        _ => RecoveryEndReason::Deadline,
    }
}

/// An integrated duty's episode waits for its request. The core enforces its deadline
/// while the ordinary recovery clock is running.
fn attempt(service: &Arc<Service>, store: &Arc<Mutex<Store>>, episode: Episode) -> Result<()> {
    let authority = store
        .lock()
        .expect("store poisoned")
        .recovery_policy(&episode.role_id)?
        .map(|policy| policy.authority);
    if authority == Some(RecoveryAuthority::Duty) {
        if deadline_reached(&episode, now()) {
            return fail(service, store, &episode.id, &deadline_reason(&episode));
        }
        return Ok(());
    }
    advance(service, store, episode, &By::Core).map(|_| ())
}

/// Every check, then an admitted resume or a wait, recorded on the episode.
fn advance(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    episode: Episode,
    by: &By<'_>,
) -> Result<Attempt> {
    if service.window_close_pending()
        || service.gate_restart_covers(&episode.terminal_id)
            && held_at_restart(
                service,
                &store.lock().expect("store poisoned"),
                &episode.terminal_id,
            )?
    {
        return Ok(Attempt::Later);
    }
    let began = now();
    let exhausted = if deadline_reached(&episode, began) {
        Some(deadline_reason(&episode))
    } else if episode.attempts >= MAX_ATTEMPTS {
        Some(RecoveryEndReason::Attempts)
    } else {
        None
    };
    if let Some(reason) = exhausted {
        fail(service, store, &episode.id, &reason)?;
        return Ok(if service.pty.check_stopping().is_err() {
            Attempt::Later
        } else {
            Attempt::GiveUp(reason)
        });
    }
    let (op_id, duty) = match by {
        By::Core => (Uuid::now_v7().to_string(), None),
        By::Duty { role, receipt } => (receipt.request.op_id.to_string(), Some((*role, *receipt))),
    };
    let (result, seen, charge_look) = service
        .pty
        .recover_role(service, store, &episode, &op_id, duty);
    if matches!(result, Attempt::Later) {
        return Ok(result);
    }
    let mut guard = store.lock().expect("store poisoned");
    if service.window_close_pending() && !matches!(result, Attempt::Started { .. }) {
        return Ok(Attempt::Later);
    }
    // The outcome belongs to the state this attempt read: its own admission
    // for a start or an admitted failure, the unchanged wait otherwise. Any
    // other transition meanwhile (a stop, a supersede, another attempt) wins.
    let ours = |current: &Episode| match &result {
        Attempt::Started { .. } | Attempt::Failed(_) => {
            current.state == EpisodeState::Starting
                && current.op_id.as_deref() == Some(op_id.as_str())
        }
        Attempt::Wait { .. } | Attempt::GiveUp(_) | Attempt::Cancel(_) | Attempt::Later => {
            current.state == EpisodeState::Waiting && current.attempts == episode.attempts
        }
    };
    let Some(mut current) = guard
        .open_episode(&episode.role_id)?
        .filter(|current| current.id == episode.id && ours(current))
    else {
        return Ok(result);
    };
    // A core that is closing writes no end and no wait of a recovery: the next one works it out anew.
    if matches!(
        result,
        Attempt::GiveUp(_) | Attempt::Cancel(_) | Attempt::Failed(_) | Attempt::Wait { .. }
    ) && service.pty.check_stopping().is_err()
    {
        return Ok(Attempt::Later);
    }
    let at = now();
    match &result {
        // Returned above: nothing of it is written.
        Attempt::Later => {}
        Attempt::Started { target, .. } => {
            current.state = EpisodeState::Verifying;
            current.target_generation = Some(*target);
            current.due_at = Some(at.saturating_add(service.recovery.confirm_ms));
            service.trace("recovery.started");
            write(&mut guard, &current, Vec::new())?;
            drop(guard);
            publish_role(service, store, &current);
        }
        Attempt::Wait {
            reason,
            until,
            evidence,
            account,
        } => {
            schedule_wait(
                service,
                &mut guard,
                current,
                (*reason, *until, *evidence, account.clone()),
                (began, seen, episode.due_at),
                at,
                charge_look.as_deref(),
            )?;
            drop(guard);
            publish_role(service, store, &episode);
        }
        Attempt::GiveUp(reason) => {
            // A due time that changed since this pass read it: somebody gave room while it
            // judged, so the next pass judges again.
            if duty.is_some() || current.due_at == episode.due_at {
                finish_failed(service, &mut guard, &mut current, reason, Vec::new(), at)?;
                drop(guard);
                publish_role(service, store, &episode);
            }
        }
        Attempt::Cancel(reason) => {
            finish_cancelled(service, &mut guard, &mut current, reason, at)?;
            drop(guard);
            publish_role(service, store, &episode);
        }
        Attempt::Failed(reason) => {
            if let Some(target) = current.target_generation {
                current.current_generation = target;
            }
            attempt_failed(service, &mut guard, current, reason, at)?;
            drop(guard);
            publish_role(service, store, &episode);
        }
    }
    Ok(result)
}

/// An integrated duty's `agent.relaunch` with the authority revision: the
/// recovery admission of the role's open episode, never an ordinary relaunch
/// (recovery.md, one recovery authority). The duty learns the outcome; the
/// episode records it as it would for the native writer.
pub(crate) fn duty_relaunch(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    receipt: &Receipt,
    args: &RelaunchArgs,
    revision: u64,
) -> std::result::Result<JsonObject, Error<ErrorCode>> {
    let plain = [
        ("/args/client", args.client.is_some()),
        ("/args/account_id", args.account_id.is_some()),
        ("/args/by_plan", args.by_plan),
        ("/args/model", args.model.is_some()),
        ("/args/effort", args.effort.is_some()),
        ("/args/prompt", args.prompt.is_some()),
        ("/args/handover", args.handover.is_some()),
        ("/args/go_on", args.go_on.is_some()),
    ];
    if let Some((pointer, _)) = plain.iter().find(|(_, given)| *given) {
        // A recovery resumes the saved session as it was: no prompt, no
        // other account or settings (recovery.md, reconcile and resume).
        return Err(crate::ipc::error(
            ErrorCode::InvalidArgument,
            "A recovery request resumes the saved session as it was",
            false,
            serde_json::json!({"pointer": pointer, "reason": "recovery_plain"}),
        ));
    }
    let caller = receipt
        .request
        .principal
        .role_id
        .clone()
        .unwrap_or_default();
    // The writer's own fence: the duty's checks, its due time and the attempt
    // run as one transition of the episode, so a repeated or overlapping
    // request reads the state the first one left (recovery.md, reconcile and
    // resume). The tick takes the same fence.
    let _turn = service
        .recovery
        .running
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let episode = {
        let guard = store.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*guard)? {
            return Ok(result);
        }
        check_role_mutation(
            &guard,
            &receipt.request.principal,
            "agent.relaunch",
            &args.role_id,
        )?;
        check_relaunch(
            &guard,
            &receipt.request.principal,
            &args.role_id,
            Some(revision),
            args.session == crate::wire::agents::AdapterSessionMode::Resume,
        )?;
        let episode = guard
            .open_episode(&args.role_id)
            .map_err(|_| crate::ipc::internal())?
            .ok_or_else(|| conflict("no_episode", false, serde_json::json!({})))?;
        if episode.state != EpisodeState::Waiting {
            return Err(conflict("attempt_in_flight", true, serde_json::json!({})));
        }
        if episode.current_generation != args.expect_generation {
            return Err(crate::ipc::error(
                ErrorCode::GenerationMismatch,
                "The terminal generation changed",
                false,
                serde_json::json!({"current": episode.current_generation}),
            ));
        }
        // A retry delay or a scheduled wait holds the duty as it holds the
        // writer; a newer account reading or an owner change wakes it sooner.
        if let Some(due) = episode.due_at
            && due > now()
            && !newer_evidence(service, &guard, &episode)
        {
            return Err(conflict(
                "recovery_waiting",
                true,
                serde_json::json!({
                    "wait": episode.wait_reason,
                    "until": super::timestamp(due),
                }),
            ));
        }
        episode
    };
    let outcome = advance(
        service,
        store,
        episode,
        &By::Duty {
            role: &caller,
            receipt,
        },
    )
    .map_err(|_| crate::ipc::internal())?;
    crate::tasks::mail::flush(service, &store.lock().expect("store poisoned"));
    match outcome {
        Attempt::Started {
            result: Some(result),
            ..
        } => Ok(result),
        Attempt::Later if service.pty.check_stopping().is_err() => {
            Err(crate::ipc::Fault::ShuttingDown.into_error())
        }
        // A running core never passes over a duty's request.
        Attempt::Started { result: None, .. } | Attempt::Later => Err(crate::ipc::internal()),
        Attempt::Wait { reason, until, .. } => Err(conflict(
            "recovery_waiting",
            true,
            serde_json::json!({
                "wait": reason,
                "until": until.filter(|_| reason != "sign_in").map(super::timestamp),
            }),
        )),
        Attempt::GiveUp(why) => Err(conflict(
            "recovery_failed",
            false,
            serde_json::json!({"why": why.code()}),
        )),
        Attempt::Cancel(why) => Err(conflict(
            "recovery_cancelled",
            false,
            serde_json::json!({"why": why.code()}),
        )),
        Attempt::Failed(why) => Err(conflict(
            "attempt_failed",
            true,
            serde_json::json!({"why": why}),
        )),
    }
}

fn conflict(reason: &str, retryable: bool, mut details: serde_json::Value) -> Error<ErrorCode> {
    details["reason"] = serde_json::json!(reason);
    crate::ipc::error(
        ErrorCode::Conflict,
        "The recovery request was not admitted",
        retryable,
        details,
    )
}

fn schedule_wait(
    service: &Service,
    store: &mut Store,
    mut episode: Episode,
    (reason, until, evidence, account): (&'static str, Option<i64>, bool, Option<String>),
    (began, seen, read): (i64, Option<i64>, Option<i64>),
    at: i64,
    charge_look: Option<&ChargeLook>,
) -> Result<()> {
    let undated_due = if reason == "limit"
        && evidence
        && let Some(account) = account.as_deref()
        && store
            .undated_limit(&episode.terminal_id, episode.current_generation)?
            .is_some_and(|(bound, _)| bound == account)
    {
        store
            .undated_limit_due(account)?
            .filter(|due| Some(*due) == until)
    } else {
        None
    };
    // A wait for a sign-in shows no time. It keeps the known end of another account all the same:
    // until then the day is not counted, and the next look comes by it.
    let shown = |until: Option<i64>| {
        until.filter(|_| {
            undated_due.is_none()
                && !matches!(reason, "sign_in" | SIGN_IN_CHECK | EXTRA_CHARGES_UNANSWERED)
        })
    };
    // The next step of the looks for which no time is known: 1, 5, then 15 minutes.
    let next_step = |episode: &mut Episode| {
        let step = (episode.probe as usize).min(PROBE_DELAYS_MS.len() - 1);
        episode.probe = episode
            .probe
            .saturating_add(1)
            .min(PROBE_DELAYS_MS.len() as u32);
        PROBE_DELAYS_MS[step].max(service.accounts.limits.min_interval_ms)
    };
    // The end of a hold has no time of its own, and the tab has other words after it.
    let was_held = matches!(
        episode.wait_reason.as_deref(),
        Some("account_held" | KEY_LOCKED | crate::pty::key_sign_in::REASON)
    );
    let was_timed_limit =
        episode.wait_reason.as_deref() == Some("limit") && episode.wait_due_at.is_some();
    let account_changed = account.is_some() && episode.account_id != account;
    let changed = episode.wait_reason.as_deref() != Some(reason)
        || episode.wait_due_at != shown(until)
        || account_changed;
    if reason != EXTRA_CHARGES_UNANSWERED {
        episode.finish_charge_wait(at);
    }
    // The reset that a kept try waits behind stays while the reading after it is still to come.
    let behind = until.filter(|until| reason == "reading" && *until <= began);
    // One that has come since the attempt began is due now.
    let until = until.filter(|until| *until > began);
    let due = if matches!(reason, KEY_LOCKED | crate::pty::key_sign_in::REASON) {
        episode.wait_started_at = None;
        at.saturating_add(next_step(&mut episode))
    } else if reason == EXTRA_CHARGES_UNANSWERED {
        let same_charge_wait =
            episode.wait_reason.as_deref() == Some(reason) && episode.account_id == account;
        if !same_charge_wait {
            episode.finish_charge_wait(at);
            episode.wait_started_at = Some(at);
        }
        let row = account
            .as_deref()
            .map(|id| store.account(id))
            .transpose()?
            .flatten();
        let shared = if let Some(row) = row.as_ref() {
            let shared = match charge_look.filter(|look| look.matches(row)) {
                Some(look) => look.finish(store, row)?,
                None => live_charge_wait(store, row)?.cloned(),
            };
            if shared.is_none() && row.account.overage == AccountOverage::Unknown {
                let wait = RecoveryWait {
                    home: row.canonical.clone(),
                    file_id: row.file_id.clone(),
                    started_at: at,
                    asked_at: 0,
                    next_at: at.saturating_add(FIRST_CHARGE_RECHECK_MS),
                    floor_until: None,
                    notified: false,
                };
                store.save_extra_charge_recovery_wait(row, Some(wait.clone()))?;
                Some(wait)
            } else {
                shared
            }
        } else {
            None
        };
        let next = shared.as_ref().map_or_else(
            || at.saturating_add(FIRST_CHARGE_RECHECK_MS),
            |wait| wait.next_at.max(at),
        );
        let next = until
            .filter(|reset| *reset > at)
            .map_or(next, |reset| next.min(reset));
        next.max(shared.and_then(|wait| wait.floor_until).unwrap_or(at))
    } else if let Some(next) = undated_due {
        // The account keeps asking after the handoff. Its room may come after the usual
        // episode deadline, and the ordinary recovery checks still decide then.
        episode.wait_started_at = None;
        episode.deadline_at = episode.deadline_at.max(next.saturating_add(DAY_MS));
        next
    } else if evidence && let Some(until) = until {
        // A known future reset: wait for it, looking again now and then.
        episode.wait_started_at = None;
        // The row of a kept try names the reset of the account that was left: nothing is made
        // before it, so no look between is named in its place. Any other wait is looked at again.
        let kept = reason == "limit"
            && only_the_kept_try_is_left(store, &episode)?
            && left_bound(store, &episode)?
                .is_some_and(|left| account.as_deref() == Some(left.account.as_str()));
        // A client that said nothing can answer in a minute, whatever is known of another account.
        let next = if matches!(reason, SIGN_IN_CHECK | ANTIGRAVITY_PROOF) {
            next_step(&mut episode)
        } else {
            episode.probe = 0;
            DATED_RECHECK_MS
        };
        if kept {
            until
        } else {
            until.min(at.saturating_add(next))
        }
    } else {
        // No usable evidence: such looks go on for a day at most.
        let started = *episode.wait_started_at.get_or_insert(at);
        if at.saturating_sub(started) >= DAY_MS {
            // A day on pause, with an invalid policy or beside an open terminal says nothing about
            // a reading.
            let why = match reason {
                "project_paused" => RecoveryEndReason::ProjectPaused,
                "sign_in" => RecoveryEndReason::SignIn,
                crate::pick::PolicyError::CODE => RecoveryEndReason::InvalidPickPolicy,
                SESSION_OPEN => RecoveryEndReason::SessionOpen,
                NO_RESUME_ACCOUNT => RecoveryEndReason::NoResumeAccount,
                _ => RecoveryEndReason::NoEvidence,
            };
            return finish_failed(service, store, &mut episode, &why, Vec::new(), at);
        }
        at.saturating_add(next_step(&mut episode))
    };
    episode.wait_reason = Some(reason.into());
    episode.wait_due_at = shown(until).or(behind);
    // What the attempt saw, not when it ended: a reading can come in between.
    episode.checked_at = Some(seen.unwrap_or(began));
    if account.is_some() {
        episode.account_id = account;
    }
    // A look asked for while this one was at work stands. A time that did not change is the one
    // this pass came for.
    let due = match episode.due_at {
        Some(asked) if Some(asked) != read => due.min(asked),
        _ => due,
    };
    episode.due_at = Some(if reason == EXTRA_CHARGES_UNANSWERED {
        due
    } else {
        due.min(episode.deadline_at)
    });
    let history = if changed {
        let mut row = HistoryRow::of(&episode, RecoveryHistoryKind::Waiting, at);
        row.reason = Some(reason.into());
        row.due_at = shown(until);
        vec![row]
    } else {
        Vec::new()
    };
    let timed = changed && episode.wait_due_at.is_some_and(|due| due > at);
    write(store, &episode, history)?;
    account_follows(service, store, &episode.terminal_id);
    reset_follows(service, store, &episode.terminal_id);
    leave_the_start_for_later(service, store, &episode)?;
    let publish_wait = timed
        || (was_held || was_timed_limit) && changed
        || changed && matches!(reason, KEY_LOCKED | crate::pty::key_sign_in::REASON)
        || account_changed && matches!(reason, "limit" | "reading");
    if publish_wait && let Ok(Some(row)) = store.terminal(&episode.terminal_id) {
        let _ = service.pty.publish_recovery_wait(service, store, row);
    }
    // A wait for a reading with no time to come, once the one try by time is spent: nothing would
    // be said for a day.
    if reason == "reading"
        && episode.wait_due_at.is_none_or(|due| due <= at)
        && time_try_spent(service, store, &episode)?
    {
        tell_try_failed(service, store, &mut episode, at)?;
    }
    Ok(())
}

fn live_charge_wait<'a>(store: &Store, row: &'a AccountRecord) -> Result<Option<&'a RecoveryWait>> {
    let Some(wait) = row.extra_charge_recovery_wait() else {
        return Ok(None);
    };
    Ok((!store
        .extra_charge_waiters(Some(&row.account.id))?
        .is_empty())
    .then_some(wait))
}

/// One due account question, reserved before the store lock is released. Its new schedule is
/// saved only after the reader ends and the attempt is still waiting for that same answer.
pub(crate) struct ChargeLook {
    service: Arc<Service>,
    account: AccountRecord,
    began: i64,
    finished: Option<(i64, bool, Option<i64>)>,
}

impl ChargeLook {
    pub(crate) fn account_id(&self) -> &str {
        &self.account.account.id
    }

    pub(crate) fn ask(&mut self, waiting: Option<Waiting>) {
        let (sent, floor) = self
            .service
            .read_recovery_charge_limits(self.account_id(), waiting);
        self.finished = Some((now(), sent, floor));
    }

    fn matches(&self, row: &AccountRecord) -> bool {
        row.account.id == self.account.account.id
            && row.account.overage == AccountOverage::Unknown
            && row.account.sign_in == self.account.account.sign_in
            && row.canonical == self.account.canonical
            && row.file_id.same_object(&self.account.file_id)
    }

    fn finish(&self, store: &Store, row: &AccountRecord) -> Result<Option<RecoveryWait>> {
        let previous = live_charge_wait(store, row)?;
        let Some((finished, sent, floor)) = self.finished else {
            return Ok(previous.cloned());
        };
        if self.service.pty.check_stopping().is_err() {
            return Ok(previous.cloned());
        }
        let asked = previous.map_or(0, |wait| wait.asked_at);
        let delay = if !sent || asked == 0 {
            FIRST_CHARGE_RECHECK_MS
        } else {
            CHARGE_RECHECK_MS
        };
        let next_at = floor.unwrap_or_else(|| {
            finished.saturating_add(delay.max(self.service.accounts.limits.min_interval_ms))
        });
        let wait = RecoveryWait {
            home: row.canonical.clone(),
            file_id: row.file_id.clone(),
            started_at: previous.map_or(self.began, |wait| wait.started_at),
            asked_at: if sent { finished } else { asked },
            next_at,
            // A reset that brought this look forward must not bypass its short retry too.
            floor_until: (!sent).then_some(next_at),
            notified: previous.is_some_and(|wait| wait.notified),
        };
        store.save_extra_charge_recovery_wait(row, Some(wait.clone()))?;
        Ok(Some(wait))
    }
}

impl Drop for ChargeLook {
    fn drop(&mut self) {
        self.service
            .recovery
            .charge_looks
            .lock()
            .expect("recovery charge looks poisoned")
            .remove(&self.account.account.id);
    }
}

pub(crate) fn claim_charge_look(
    service: &Arc<Service>,
    store: &Store,
    row: &AccountRecord,
    reset: Option<i64>,
    at: i64,
) -> Result<Option<ChargeLook>> {
    if live_charge_wait(store, row)?.is_some_and(|wait| {
        wait.floor_until.is_some_and(|floor| floor > at)
            || wait.next_at > at && !reset.is_some_and(|reset| wait.asked_at < reset && reset <= at)
    }) {
        return Ok(None);
    }
    let claimed = service
        .recovery
        .charge_looks
        .lock()
        .expect("recovery charge looks poisoned")
        .insert(row.account.id.clone());
    Ok(claimed.then(|| ChargeLook {
        service: Arc::clone(service),
        account: row.clone(),
        began: at,
        finished: None,
    }))
}

/// Whether the account that this wait is for has had the one try that its announced time allowed.
fn time_try_spent(service: &Service, store: &Store, episode: &Episode) -> Result<bool> {
    let Some(account) = episode.account_id.as_deref() else {
        return Ok(false);
    };
    let since = match left_bound(store, episode)?.filter(|left| left.account == account) {
        Some(left) => Some(left.reset),
        None => match store.account(account)? {
            Some(row) => awaited_reset(service, store, episode, &row)?,
            None => None,
        },
    };
    let Some(since) = since else {
        return Ok(false);
    };
    let proof = reset_proof(service, store, episode, account, since)?;
    Ok(matches!(proof, ResetProof::Spent))
}

/// Says once for a try, on the record of the stop and to the PM and whoever gave out the work, that
/// the one try failed and a person has to start the agent. Where no agent gets that letter, the tab
/// says it to the person. The recovery goes on waiting for a reading.
fn tell_try_failed(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    at: i64,
) -> Result<()> {
    one_try_failed(service, store, episode);
    if store
        .try_failed(&episode.role_id, episode.current_generation)?
        .is_some()
    {
        return Ok(());
    }
    let work = open_work(store, &episode.role_id)?;
    let mut history = Vec::new();
    let (mail, given) = failure_mails(store, episode, work, at, &mut history)?;
    // The person is no reader of this letter: an agent is.
    let to_agent = |mail: &Option<RecoveryMail>| {
        matches!(
            mail,
            Some(RecoveryMail {
                to: TaskHolder::Role { .. },
                ..
            })
        )
    };
    // A notice, not another proof: the history counts its proofs by the tries.
    let (kind, reason) = if to_agent(&mail) || to_agent(&given) {
        (RecoveryHistoryKind::PmNotice, "try_failed")
    } else {
        (RecoveryHistoryKind::OwnerNotice, "try_failed_unheard")
    };
    let mut said = HistoryRow::of(episode, kind, at);
    said.reason = Some(reason.into());
    history.push(said);
    let mut changes = vec![Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: Some(episode),
        history: &history,
        mail: mail.as_ref(),
    })];
    if let Some(mail) = &given {
        changes.push(Change::PutRecovery(RecoveryWrite {
            policy: None,
            episode: None,
            history: &[],
            mail: Some(mail),
        }));
    }
    store.apply(&changes)?;
    publish_tab(service, store, &episode.terminal_id);
    Ok(())
}

/// A person has to act before any start: after a failed try nothing asks for the start meanwhile.
fn leave_the_start_for_later(
    service: &Service,
    store: &mut Store,
    episode: &Episode,
) -> Result<()> {
    let (role, generation) = (&episode.role_id, episode.current_generation);
    if episode.waits_for_a_person() && store.try_failed(role, generation)?.is_some() {
        failed_try_waits(service, store, episode);
        publish_tab(service, store, &episode.terminal_id);
    }
    Ok(())
}

/// Sends a tab that does not run to the windows again: nothing else looks at what it waits with.
/// What there is to show is saved by now, so a failure here ends no pass: a window reads the tab
/// with its next list.
fn publish_tab(service: &Service, store: &Store, terminal: &str) {
    if let Ok(Some(row)) = store.terminal(terminal) {
        let _ = service.pty.publish_updated(service, store, row);
    }
}

/// What the PM hears of a role that was not brought back, and once more whoever gave out its work.
fn failure_mails(
    store: &Store,
    episode: &mut Episode,
    work: Option<(String, Option<TaskHolder>)>,
    at: i64,
    history: &mut Vec<HistoryRow>,
) -> Result<(Option<RecoveryMail>, Option<RecoveryMail>)> {
    let mail = pm_notice(store, episode, TaskNoticeEvent::RecoveryFailed, at, history)?;
    // Once, when the PM gave out the work itself.
    let given = work
        .and_then(|(_, dispatcher)| dispatcher)
        .filter(|to| mail.as_ref().is_none_or(|mail| &mail.to != to))
        .map(|to| -> Result<_> {
            let text = outcome_text(store, episode, TaskNoticeEvent::RecoveryFailed, &to)?;
            Ok(RecoveryMail {
                id: Uuid::now_v7().to_string(),
                project_id: episode.project_id.clone(),
                to,
                event: TaskNoticeEvent::RecoveryFailed,
                text,
                at,
            })
        })
        .transpose()?;
    Ok((mail, given))
}

/// The admitted attempt failed: retry after its delay while the budget lasts.
fn attempt_failed(
    service: &Service,
    store: &mut Store,
    mut episode: Episode,
    reason: &str,
    at: i64,
) -> Result<()> {
    if service.pty.check_stopping().is_err() {
        return Ok(());
    }
    service.trace("recovery.attempt_failed");
    if episode.is_window_restore() {
        return finish_failed(
            service,
            store,
            &mut episode,
            &RecoveryEndReason::Unverified,
            Vec::new(),
            at,
        );
    }
    let mut row = HistoryRow::of(&episode, RecoveryHistoryKind::Proof, at);
    row.reason = Some(reason.into());
    row.op_id = episode.op_id.clone();
    // Admission notes here whether the reset of an account that a move left was proven as the try
    // began. The field says nothing else while a try runs.
    let proven = episode.wait_due_at.take().is_some();
    // A try that had shown its session and ends within its watch has an end of its own. Any other
    // gives the task the stop back that it was made for.
    let never_shown = episode.confirmed_at.is_none();
    if episode.attempts >= MAX_ATTEMPTS {
        // By when the launch that failed began: it can be written off long after that.
        let began = store
            .generation(&episode.terminal_id, episode.current_generation)?
            .map(|launched| launched.started_at);
        // The last try is used up only by one that began after that proof, or by one made while
        // the left account is signed out: no reset of it is waited for then.
        let mut kept = left_bound(store, &episode)?.filter(|_| !proven).zip(began);
        if let Some((bound, _)) = &kept
            && signed_out(store, &bound.account)?
        {
            kept = None;
        }
        let Some((bound, began)) = kept else {
            return finish_episode(
                service,
                store,
                &mut episode,
                Finish::Failed {
                    reason: &RecoveryEndReason::Attempts,
                    history: vec![row],
                    restore_stop: never_shown,
                },
                at,
            );
        };
        // A try from before the reset waits for that one, due at once if it is over. A later one
        // waits for the next that the left account names.
        let next = if began < bound.reset {
            Some(bound.reset)
        } else {
            read_since(service, store, &episode, &bound.account, bound.reset)?
                .and_then(|read| read.next)
                .filter(|next| *next > began)
        };
        let retry = at.saturating_add(service.recovery.retry_delay(episode.attempts));
        episode.attempts = MAX_ATTEMPTS - 1;
        episode.state = EpisodeState::Waiting;
        episode.op_id = None;
        episode.target_generation = None;
        episode.confirmed_at = None;
        episode.due_at = Some(next.unwrap_or(retry).min(episode.deadline_at));
        episode.wait_reason = Some("limit".into());
        episode.wait_due_at = next;
        episode.account_id = Some(bound.account);
        episode.checked_at = Some(at);
        write(store, &episode, vec![row])?;
        if never_shown {
            failed_try(service, store, &episode);
        }
        account_follows(service, store, &episode.terminal_id);
        return Ok(());
    }
    episode.state = EpisodeState::Waiting;
    episode.op_id = None;
    episode.target_generation = None;
    episode.confirmed_at = None;
    episode.due_at = Some(at.saturating_add(service.recovery.retry_delay(episode.attempts)));
    write(store, &episode, vec![row])?;
    if never_shown {
        failed_try(service, store, &episode);
    }
    account_follows(service, store, &episode.terminal_id);
    Ok(())
}

/// The account that the core moved the agent off at a bound, with the reset of that bound, where
/// the episode goes on from an account that the move or a later try chose.
pub(crate) struct LeftBound {
    pub(crate) account: String,
    pub(crate) reset: i64,
}

pub(crate) fn left_bound(store: &Store, episode: &Episode) -> Result<Option<LeftBound>> {
    let Some(bound) = moved_off(store, episode)? else {
        return Ok(None);
    };
    // A start that was refused holds no account: the recovery goes by the one that was left.
    let current = store.claude_account(&episode.terminal_id, episode.current_generation)?;
    Ok(current
        .filter(|current| current.account_id != bound.account)
        .map(|_| bound))
}

pub(crate) fn conversation_generation(store: &Store, episode: &Episode) -> Result<u64> {
    match &episode.session {
        Some((client, session)) => store.conversation_generation(
            &episode.terminal_id,
            episode.current_generation,
            *client,
            Some(session),
        ),
        None => Ok(episode.current_generation),
    }
}

/// The account that a move left, with its reset, wherever the episode goes on.
fn moved_off(store: &Store, episode: &Episode) -> Result<Option<LeftBound>> {
    let terminal = &episode.terminal_id;
    if episode.cause != RecoveryCause::Reset {
        return Ok(None);
    }
    let Some(left) = store.left_by_a_move(&episode.role_id, terminal, episode.generation, false)?
    else {
        return Ok(None);
    };
    let Some(stop) = store
        .claude_generation(terminal, left)?
        .and_then(|adapter| adapter.binding.gate_stop)
    else {
        return Ok(None);
    };
    let Some(account) = store.claude_account(terminal, left)? else {
        return Ok(None);
    };
    Ok(stop
        .resets_at
        .and_then(|at| parse_limit_timestamp(&at))
        .map(|reset| LeftBound {
            account: account.account_id,
            reset,
        }))
}

/// Whether a reading has shown room on the account that was left since its reset.
fn room_since(
    service: &Service,
    store: &Store,
    episode: &Episode,
    bound: &LeftBound,
) -> Result<bool> {
    Ok(
        match reset_proof(service, store, episode, &bound.account, bound.reset)? {
            ResetProof::Reading(read) => !read.full,
            ResetProof::Time { .. } => true,
            ResetProof::Spent | ResetProof::Not => false,
        },
    )
}

/// Whether the reset of an account that was awaited for `since` is proven by now.
pub(crate) enum ResetProof {
    /// A reading taken since then shows what holds now, and it alone decides.
    Reading(Since),
    /// Nobody can ask the account for its limits, and the time has passed.
    Time {
        /// The client named that time. Else adehq worked it out from the length of the window.
        #[allow(
            dead_code,
            reason = "ADE-858 goes on only by a time that the client announced"
        )]
        announced: bool,
    },
    /// The one try that the time allowed has been made, and nothing was read since.
    Spent,
    Not,
}

/// The one place that decides it. An account that can be asked proves a reset by a reading. One that
/// cannot proves it by the time: signed in, nothing read since, and no try on it begun since.
pub(crate) fn reset_proof(
    service: &Service,
    store: &Store,
    episode: &Episode,
    account: &str,
    since: i64,
) -> Result<ResetProof> {
    if let Some(read) = read_since(service, store, episode, account, since)? {
        return Ok(ResetProof::Reading(read));
    }
    let Some(row) = store.account(account)? else {
        return Ok(ResetProof::Not);
    };
    let reading = row.account.limits.as_ref();
    // This vetoes a clock-only try. Even numbers that cannot prove a reset can veto it.
    let read_after = reading
        .and_then(|reading| parse_limit_timestamp(&reading.read_at))
        .is_some_and(|at| at >= since);
    if since > now()
        || read_after
        || row.account.client != AccountClient::ClaudeCode
        || row.account.sign_in.state != SignInState::SignedIn
        || !cannot_be_asked(&row)
    {
        return Ok(ResetProof::Not);
    }
    if tried_since(store, episode, account, since)? {
        return Ok(ResetProof::Spent);
    }
    let named = |at: Option<&str>| at.is_some_and(|at| parse_limit_timestamp(at) == Some(since));
    let mark = store.recovery_mark(&episode.terminal_id, episode.generation)?;
    let announced = mark.resets_at == Some(since)
        || reading.is_some_and(|reading| {
            let mut windows = reading.windows.iter();
            windows.any(|window| named(window.resets_at.as_deref()))
        });
    Ok(ResetProof::Time { announced })
}

/// Test builds only. The accounts for which a case says that Claude Code can be asked for their
/// limits where it never is, as on Windows: the cases of a wait for a reading are about code that
/// every system runs.
#[cfg(test)]
pub(crate) static ASKABLE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Test builds only. The accounts whose next admission is judged by a clock put forward past what an
/// answer about their sign-in proves.
#[cfg(test)]
pub(crate) static AGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn aged(account: &str) -> i64 {
    let mut aged = AGED.lock().expect("aged accounts poisoned");
    let found = aged.iter().position(|one| one == account);
    found.map_or(0, |found| {
        aged.remove(found);
        claude_usage::PROOF_MS + 1
    })
}

/// Test builds only. What the next admissions on these accounts are refused with, as when something
/// has changed since the choice.
#[cfg(test)]
pub(crate) static REFUSED: Mutex<Vec<(String, &'static str)>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn refusal(account: &str) -> Option<&'static str> {
    let mut refused = REFUSED.lock().expect("refused admissions poisoned");
    let found = refused.iter().position(|one| one.0 == account)?;
    Some(refused.remove(found).1)
}

/// Test builds only. Each start that a recovery has admitted: the account, when, whether the
/// announced reset of that account let it go on, and whether Claude Code was asked for it first.
#[cfg(test)]
pub(crate) static ADMITTED: Mutex<Vec<(String, i64, bool, bool)>> = Mutex::new(Vec::new());

/// Whether nobody can ask Claude Code for the limits of the account. What stands in its way, as the
/// settings of an organisation or Windows, says nothing of another client's account.
pub(crate) fn cannot_be_asked(row: &AccountRecord) -> bool {
    #[cfg(test)]
    if ASKABLE
        .lock()
        .expect("askable accounts poisoned")
        .contains(&row.account.id)
    {
        return false;
    }
    row.account.client == AccountClient::ClaudeCode && claude_usage::unaskable(row).is_some()
}

/// Whether a start of this agent on the account has begun since `since`.
fn tried_since(store: &Store, episode: &Episode, account: &str, since: i64) -> Result<bool> {
    let terminal = &episode.terminal_id;
    for n in (1..=episode.current_generation).rev() {
        let Some(launched) = store.generation(terminal, n)? else {
            continue;
        };
        if launched.started_at < since {
            break;
        }
        let ran = store.claude_account(terminal, n)?;
        if ran.is_some_and(|ran| ran.account_id == account) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The reset that the agent awaits on its own account: of the closed windows of the stored reading,
/// else of the limit or of the stop on record.
pub(crate) fn awaited_reset(
    service: &Service,
    store: &Store,
    episode: &Episode,
    row: &AccountRecord,
) -> Result<Option<i64>> {
    let closed = service.start_closed_until(row, now());
    if closed.is_some() {
        return Ok(closed);
    }
    let terminal = &episode.terminal_id;
    let mark = store.recovery_mark(terminal, episode.generation)?.resets_at;
    if mark.is_some() {
        return Ok(mark);
    }
    Ok(store
        .claude_generation(terminal, episode.generation)?
        .and_then(|adapter| adapter.binding.gate_stop)
        .and_then(|stop| stop.resets_at)
        .and_then(|at| parse_limit_timestamp(&at)))
}

/// The account that a move left, where nobody can ask it and its reset is proven by time: the choice
/// of another account takes it as it stands after that time.
pub(crate) fn left_proven_by_time(
    service: &Service,
    store: &Store,
    episode: &Episode,
) -> Result<Option<String>> {
    let Some(bound) = left_bound(store, episode)? else {
        return Ok(None);
    };
    // After a try that met the limit again, the reset that the recovery waits for on that account.
    let since = episode
        .wait_due_at
        .filter(|_| episode.account_id.as_deref() == Some(bound.account.as_str()))
        .unwrap_or(bound.reset);
    let proof = reset_proof(service, store, episode, &bound.account, since)?;
    Ok(matches!(proof, ResetProof::Time { .. }).then_some(bound.account))
}

/// Whether some window of the stored reading has ended: what the record says of it is over.
pub(crate) fn reset_passed(row: &AccountRecord, at: i64) -> bool {
    let Some(reading) = &row.account.limits else {
        return false;
    };
    let read = parse_limit_timestamp(&reading.read_at);
    (reading.windows.iter()).any(|window| window_end(window, read).is_some_and(|end| end <= at))
}

/// When a window of a reading taken at `read` ends.
fn window_end(window: &AccountLimitWindow, read: Option<i64>) -> Option<i64> {
    match window.resets_at.as_deref() {
        Some(reset) => parse_limit_timestamp(reset),
        None => read
            .zip(gate::length_ms(window).filter(|length| *length > 0))
            .map(|(read, length)| read.saturating_add(length)),
    }
}

/// The account's record as it stands after the announced time: a window whose end has passed is
/// empty, and its next end is a whole length later. It serves one admission and the choice of it,
/// and is never stored as a reading.
pub(crate) fn as_after_reset(
    limits: &limits::Policy,
    row: &AccountRecord,
    at: i64,
) -> AccountRecord {
    let mut row = row.clone();
    let Some(reading) = row.account.limits.take() else {
        return row;
    };
    let read = parse_limit_timestamp(&reading.read_at);
    let windows = reading
        .windows
        .into_iter()
        .map(|mut window| {
            let length = gate::length_ms(&window).filter(|length| *length > 0);
            if let Some(end) = window_end(&window, read).filter(|end| *end <= at) {
                window.used_percent = Some(serde_json::Number::from(0_u8));
                window.reached = false;
                window.resets_at =
                    length.map(|length| super::timestamp(end + ((at - end) / length + 1) * length));
            }
            window
        })
        .collect();
    row.account.limits = Some(limits.reading(reading.source, windows, !reading.incomplete, at));
    row
}

/// The reset of the account that a move left, if a reading has proven it by now.
pub(crate) fn proven_reset(
    service: &Service,
    store: &Store,
    episode: &Episode,
) -> Result<Option<i64>> {
    let Some(bound) = moved_off(store, episode)? else {
        return Ok(None);
    };
    // A try made on the proof of an early reset is one made after it: it uses up the last one.
    let proven = left_is_back(service, store, episode, &bound)?
        || room_since(service, store, episode, &bound)?;
    Ok(proven.then_some(bound.reset))
}

/// What a reading says of an account that a move left.
pub(crate) struct Since {
    /// It takes no start: the vendor's limit, or a bound of the person's, is reached.
    full: bool,
    /// When it takes one again, if all that is reached says when.
    next: Option<i64>,
}

/// The account's reading, if one that says something was taken since `since`.
fn read_since(
    service: &Service,
    store: &Store,
    episode: &Episode,
    account: &str,
    since: i64,
) -> Result<Option<Since>> {
    let Some(row) = store.account(account)? else {
        return Ok(None);
    };
    let Some(reading) = row.account.limits.as_ref() else {
        return Ok(None);
    };
    if store
        .limit_evidence_at(account, reading)?
        .is_none_or(|at| at < since)
    {
        return Ok(None);
    }
    let Some(at) = parse_limit_timestamp(&reading.read_at) else {
        return Ok(None);
    };
    let limits = &service.accounts.limits;
    let proved_off = row.vendor_off(now()).is_some();
    let verdict = limits.start_verdict_at(Some(reading), at, proved_off);
    if verdict == LimitVerdict::Unknown {
        return Ok(None);
    }
    let project = Some(episode.project_id.as_str());
    let mut reached: Vec<Option<i64>> =
        gate::start_blockers(store, &row, project, now(), limits.fresh_ms)?
            .into_iter()
            .filter(|(reason, _)| !reason.ends_with("_unknown"))
            .map(|(_, reset)| reset)
            .collect();
    if verdict == LimitVerdict::Full {
        reached.push(limits.closed_until(reading, proved_off));
    }
    let full = !reached.is_empty();
    let next = reached
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .and_then(|resets| resets.into_iter().max());
    Ok(Some(Since { full, next }))
}

/// Its client says that nobody is signed in: it gives no number until a person signs in. A state
/// that is only unknown is not that.
pub(crate) fn signed_out(store: &Store, account: &str) -> Result<bool> {
    Ok(store.account(account)?.is_some_and(|row| {
        matches!(
            row.account.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        )
    }))
}

/// Whether the account that was left is proven reset before its announced time (accounts.md 5.3,
/// check 2).
pub(crate) fn left_is_back(
    service: &Service,
    store: &Store,
    episode: &Episode,
    bound: &LeftBound,
) -> Result<bool> {
    if bound.reset <= now() {
        return Ok(false);
    }
    let by = departure::By::Itself {
        project: Some(&episode.project_id),
    };
    service.reset_early(store, &episode.role_id, &bound.account, by)
}

/// The try that is left goes to another account than the one that a move left only behind a reset
/// of that one. A reading with room proves it. Else one try is made for each reset that was
/// announced, and only on a reading of the account taken since.
/// `None`: the try can be made. Else the reason and the time to wait for.
pub(crate) fn kept_try_waits(
    service: &Service,
    store: &Store,
    episode: &Episode,
    bound: &LeftBound,
) -> Result<Option<(&'static str, Option<i64>)>> {
    // A signed-out account gives no number, so nobody waits for one.
    if signed_out(store, &bound.account)?
        || left_is_back(service, store, episode, bound)?
        || room_since(service, store, episode, bound)?
    {
        return Ok(None);
    }
    // The time of a wait for that account, not of one for the account where the agent is.
    let behind = episode
        .wait_due_at
        .filter(|_| episode.account_id.as_deref() == Some(bound.account.as_str()))
        .unwrap_or(bound.reset);
    if behind > now() {
        return Ok(Some(("limit", Some(behind))));
    }
    let read = match reset_proof(service, store, episode, &bound.account, behind)? {
        ResetProof::Reading(read) => read,
        ResetProof::Time { .. } => return Ok(None),
        ResetProof::Spent | ResetProof::Not => return Ok(Some(("reading", Some(behind)))),
    };
    let began = store
        .generation(&episode.terminal_id, episode.current_generation)?
        .map(|launched| launched.started_at);
    // No try since that time: this is the one for it.
    if began.is_none_or(|began| began < behind) {
        return Ok(None);
    }
    Ok(Some(("limit", read.next.filter(|next| *next > now()))))
}

/// Whether the one launch left is the one that is kept: the episode has made its three.
fn only_the_kept_try_is_left(store: &Store, episode: &Episode) -> Result<bool> {
    Ok(episode.attempts + 1 >= MAX_ATTEMPTS && store.launches_of(&episode.id)? >= MAX_ATTEMPTS)
}

/// The account that was left and the time of its reset, while the kept try is behind it: until
/// then nothing is started by itself, whatever woke the wait. Its client saying that nobody is
/// signed in ends that (`kept_try_waits`), and so does the proof that it was reset early.
pub(crate) fn kept_try_behind(
    service: &Service,
    store: &Store,
    episode: &Episode,
) -> Result<Option<(LeftBound, i64)>> {
    if !only_the_kept_try_is_left(store, episode)? {
        return Ok(None);
    }
    let Some(left) = left_bound(store, episode)? else {
        return Ok(None);
    };
    Ok(match kept_try_waits(service, store, episode, &left)? {
        Some(("limit", Some(until))) if until > now() => Some((left, until)),
        _ => None,
    })
}

/// What the attempted generation proved about its session.
enum Proof {
    /// The expected session, by the adapter's trusted hook or, for an idle
    /// Codex resume, by its native process and matching rollout.
    Same,
    /// Nothing yet.
    Pending,
    OwnershipQuestion,
    /// Another session, or a later conflicting report.
    Other,
}

fn proof(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    episode: &Episode,
    target: u64,
) -> Result<Option<(bool, Proof)>> {
    let (ended, session, copied_from, fresh) = {
        let guard = store.lock().expect("store poisoned");
        if service.pty.check_stopping().is_err() {
            return Ok(None);
        }
        let ended = guard
            .generation(&episode.terminal_id, target)?
            .is_none_or(|generation| generation.ended_at.is_some());
        let (session, copied_from) = guard
            .claude_generation(&episode.terminal_id, target)?
            .map(|adapter| (Some(adapter.binding.session), adapter.ownership_copied_from))
            .unwrap_or_default();
        let fresh = guard
            .handovers_of(&episode.role_id)?
            .into_iter()
            .find(|row| {
                row.to_generation == Some(target)
                    && row.phase == crate::wire::agents::AdapterHandoverPhase::Done
                    && episode.op_id.as_deref() == Some(row.op_id.as_str())
                    && row.terminal_id == episode.terminal_id
            });
        (ended, session, copied_from, fresh)
    };
    if !ended
        && service
            .pty
            .waits_for_ownership(&episode.terminal_id, target)
    {
        return Ok(Some((false, Proof::OwnershipQuestion)));
    }
    let expected = episode.session.as_ref();
    let same = |session: &crate::wire::agents::AdapterSession| {
        if let Some(row) = &fresh {
            return session.client == row.request.to.client
                && session.id.is_some()
                && (row.request.from.client != session.client
                    || row.request.from.session_id != session.id);
        }
        expected.is_some_and(|(client, id)| {
            session.client == *client
                && (session.id.as_deref() == Some(id.as_str())
                    || (*client == AccountClient::ClaudeCode && copied_from.as_ref() == Some(id)))
        })
    };
    let proof = match session {
        None => Proof::Pending,
        Some(session) => match session.verification {
            AdapterVerification::Verified if same(&session) => Proof::Same,
            AdapterVerification::Verified | AdapterVerification::Unverified => Proof::Other,
            // Codex reports SessionStart only on its first turn: an idle
            // resume is proved by its native process and rollout, as a move's.
            _ if fresh.is_none() && session.client == AccountClient::Codex && !ended => {
                match service
                    .pty
                    .codex_idle_proof(service, store, episode, target)
                {
                    Some(true) => Proof::Same,
                    Some(false) => Proof::Other,
                    None => Proof::Pending,
                }
            }
            _ => Proof::Pending,
        },
    };
    Ok(Some((ended, proof)))
}

/// A launched attempt: wait for the adapter's same-ID proof without input.
fn verify(service: &Arc<Service>, store: &Arc<Mutex<Store>>, episode: Episode) -> Result<()> {
    let Some(target) = episode.target_generation else {
        return Ok(());
    };
    let at = now();
    let Some((ended, proof)) = proof(service, store, &episode, target)? else {
        return Ok(());
    };
    if ended {
        let mut guard = store.lock().expect("store poisoned");
        let Some(mut current) = reread(service, &guard, &episode)? else {
            return Ok(());
        };
        current.current_generation = target;
        attempt_failed(service, &mut guard, current, "ended_before_proof", at)?;
        drop(guard);
        publish_role(service, store, &episode);
        return Ok(());
    }
    match proof {
        Proof::OwnershipQuestion => Ok(()),
        Proof::Pending if episode.due_at.is_none_or(|due| due > at) => Ok(()),
        Proof::Same => {
            let mut guard = store.lock().expect("store poisoned");
            let Some(mut current) = reread(service, &guard, &episode)? else {
                return Ok(());
            };
            current.state = EpisodeState::Watching;
            current.confirmed_at = Some(at);
            current.due_at = Some(at.saturating_add(service.recovery.watch_ms));
            let mut row = HistoryRow::of(&current, RecoveryHistoryKind::Proof, at);
            row.reason = Some("verified".into());
            row.op_id = current.op_id.clone();
            service.trace("recovery.verified");
            let mut rows = vec![row];
            rows.extend(continuation::at_proof(
                service, &guard, &current, target, at,
            )?);
            write(&mut guard, &current, rows)?;
            drop(guard);
            publish_role(service, store, &current);
            Ok(())
        }
        // An identity failure needs the owner: stop the attempt and give up.
        Proof::Other => identity_failed(service, store, &episode, target, at),
        Proof::Pending => {
            if service.pty.check_stopping().is_err() {
                return Ok(());
            }
            service
                .pty
                .stop_recovery_attempt(service, store, &episode, target);
            let mut guard = store.lock().expect("store poisoned");
            let Some(mut current) = reread(service, &guard, &episode)? else {
                return Ok(());
            };
            current.current_generation = target;
            attempt_failed(service, &mut guard, current, "unconfirmed", at)?;
            drop(guard);
            publish_role(service, store, &episode);
            Ok(())
        }
    }
}

fn identity_failed(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    episode: &Episode,
    target: u64,
    at: i64,
) -> Result<()> {
    if service.pty.check_stopping().is_err() {
        return Ok(());
    }
    service
        .pty
        .stop_recovery_attempt(service, store, episode, target);
    let mut guard = store.lock().expect("store poisoned");
    if let Some(mut current) = reread(service, &guard, episode)? {
        current.current_generation = target;
        finish_failed(
            service,
            &mut guard,
            &mut current,
            &RecoveryEndReason::IdentityMismatch,
            Vec::new(),
            at,
        )?;
    }
    drop(guard);
    publish_role(service, store, episode);
    Ok(())
}

/// The verified generation runs: success after the watch, or the same
/// episode again on a qualifying end within it. A later conflicting report
/// during the watch is an identity failure.
fn watch(service: &Arc<Service>, store: &Arc<Mutex<Store>>, episode: Episode) -> Result<()> {
    let Some(target) = episode.target_generation else {
        return Ok(());
    };
    let at = now();
    #[cfg(test)]
    {
        let pause = service
            .recovery
            .watch_pause
            .lock()
            .expect("watch pause poisoned")
            .take();
        if let Some(pause) = pause {
            pause();
        }
    }
    let mut guard = store.lock().expect("store poisoned");
    let Some(mut current) = reread(service, &guard, &episode)? else {
        return Ok(());
    };
    let row = guard.terminal(&episode.terminal_id)?;
    if row.is_none_or(|row| row.generation != target) {
        finish_cancelled(
            service,
            &mut guard,
            &mut current,
            &RecoveryEndReason::Superseded,
            at,
        )?;
        drop(guard);
        publish_role(service, store, &episode);
        return Ok(());
    }
    let Some(generation) = guard.generation(&episode.terminal_id, target)? else {
        return Ok(());
    };
    if generation.ended_at.is_some() {
        // The mail successor closes this watch in its admission transaction. If admission
        // refuses and releases the replacement, the next look handles the ordinary end.
        if service.pty.replaced(&episode.terminal_id, target).is_some()
            && guard
                .claude_generation(&episode.terminal_id, target)?
                .is_some_and(|adapter| adapter.mail_resume_refusal.is_some())
        {
            return Ok(());
        }
        if !episode.is_window_restore()
            && ends_again(&guard, &episode, &generation, &HashMap::new(), false)?
        {
            current.current_generation = target;
            current.state = EpisodeState::Waiting;
            current.confirmed_at = None;
            current.op_id = None;
            current.target_generation = None;
            current.due_at = Some(at);
            let mut row = HistoryRow::of(&current, RecoveryHistoryKind::Waiting, at);
            row.reason = Some("ended_again".into());
            write(&mut guard, &current, vec![row])?;
        } else {
            let reason = if generation.end_reason == Some(EndReason::Closed) {
                RecoveryEndReason::Stopped
            } else {
                RecoveryEndReason::Ended
            };
            finish_cancelled(service, &mut guard, &mut current, &reason, at)?;
        }
        drop(guard);
        publish_role(service, store, &episode);
        return Ok(());
    }
    drop(guard);
    let Some((_, proof)) = proof(service, store, &episode, target)? else {
        return Ok(());
    };
    match proof {
        Proof::OwnershipQuestion => Ok(()),
        Proof::Other => identity_failed(service, store, &episode, target, at),
        proof if episode.due_at.is_some_and(|due| due <= at) => {
            let mut guard = store.lock().expect("store poisoned");
            let Some(mut current) = reread(service, &guard, &episode)? else {
                return Ok(());
            };
            if matches!(proof, Proof::Same) {
                finish_episode(service, &mut guard, &mut current, Finish::Recovered, at)?;
            } else {
                drop(guard);
                service
                    .pty
                    .stop_recovery_attempt(service, store, &episode, target);
                guard = store.lock().expect("store poisoned");
                let Some(mut current) = reread(service, &guard, &episode)? else {
                    return Ok(());
                };
                current.current_generation = target;
                attempt_failed(service, &mut guard, current, "unconfirmed", at)?;
            }
            drop(guard);
            publish_role(service, store, &episode);
            Ok(())
        }
        _ => Ok(()),
    }
}

fn reread(service: &Service, store: &Store, episode: &Episode) -> Result<Option<Episode>> {
    // The old writer can already be past tick's admission check. Leave what it
    // was watching to startup, which reads the orderly drain as well as the end.
    if service.pty.check_stopping().is_err() {
        return Ok(None);
    }
    Ok(store
        .open_episode(&episode.role_id)?
        .filter(|current| current.id == episode.id && current.state == episode.state))
}

/// Give up on an open episode by id, with its notices.
fn fail(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    id: &str,
    reason: &RecoveryEndReason,
) -> Result<()> {
    let mut guard = store.lock().expect("store poisoned");
    if service.window_close_pending() {
        return Ok(());
    }
    let Some(mut episode) = guard
        .open_episodes()?
        .into_iter()
        .find(|episode| episode.id == id)
    else {
        return Ok(());
    };
    let at = now();
    if guard.person_stop(&episode.role_id)?.is_some() {
        finish_cancelled(
            service,
            &mut guard,
            &mut episode,
            &RecoveryEndReason::Stopped,
            at,
        )?;
    } else {
        finish_failed(service, &mut guard, &mut episode, reason, Vec::new(), at)?;
    }
    drop(guard);
    publish_role(service, store, &episode);
    Ok(())
}

fn write(store: &mut Store, episode: &Episode, history: Vec<HistoryRow>) -> Result<()> {
    store.apply(&[Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: Some(episode),
        history: &history,
        mail: None,
    })])
}

enum Finish<'a> {
    Recovered,
    Failed {
        reason: &'a RecoveryEndReason,
        history: Vec<HistoryRow>,
        restore_stop: bool,
    },
    Cancelled(&'a RecoveryEndReason),
    ExplicitStop(&'a RecoveryEndReason),
}

/// Judge automatic outcomes with the store held. An already admitted owner
/// stop still closes the episode while the terminal drain is in progress.
fn finish_episode(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    finish: Finish<'_>,
    at: i64,
) -> Result<()> {
    if service.pty.check_stopping().is_err() && !matches!(finish, Finish::ExplicitStop(_)) {
        return Ok(());
    }
    match finish {
        Finish::Recovered => return write_recovered(service, store, episode, at),
        Finish::Failed {
            reason,
            history,
            restore_stop,
        } => {
            if restore_stop {
                failed_try(service, store, episode);
            }
            write_failed(service, store, episode, reason, history, at)?;
        }
        Finish::Cancelled(reason) => {
            write_cancelled(service, store, episode, reason.code(), at)?;
        }
        Finish::ExplicitStop(reason) => {
            return write_cancelled(service, store, episode, reason.code(), at);
        }
    }
    service
        .pty
        .publish_limit_answer_change(service, store, &episode.terminal_id);
    Ok(())
}

/// Close the episode as recovered and tell the PM in the same transaction.
fn write_recovered(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    at: i64,
) -> Result<()> {
    if let Some(reason) = store.recovery_launch_reason(episode)? {
        episode.reason = Some(reason);
    }
    episode.state = EpisodeState::Recovered;
    episode.closed_at = Some(at);
    episode.due_at = None;
    let mut history = vec![HistoryRow::of(episode, RecoveryHistoryKind::Recovered, at)];
    if FreshAfterBilling::from_reason(episode.reason.as_deref()).is_some() {
        owner_notice(episode, at, &mut history);
    }
    let mail = pm_notice(store, episode, TaskNoticeEvent::Recovered, at, &mut history)?;
    service.trace("recovery.recovered");
    store.apply(&[Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: Some(episode),
        history: &history,
        mail: mail.as_ref(),
    })])
}

pub(super) fn finish_failed(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    reason: &RecoveryEndReason,
    history: Vec<HistoryRow>,
    at: i64,
) -> Result<()> {
    finish_episode(
        service,
        store,
        episode,
        Finish::Failed {
            reason,
            history,
            restore_stop: false,
        },
        at,
    )
}

/// Close the episode as failed with the PM notice and the owner's outcome in
/// one transaction; the owner's delivery follows the commit.
fn write_failed(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    reason: &RecoveryEndReason,
    mut history: Vec<HistoryRow>,
    at: i64,
) -> Result<()> {
    episode.state = EpisodeState::Failed;
    let code = reason.code();
    episode.reason = Some(match reason {
        RecoveryEndReason::SuccessorCharges(charges) => charges.stored_reason(),
        _ => code.into(),
    });
    episode.closed_at = Some(at);
    episode.due_at = None;
    let mut failed = HistoryRow::of(episode, RecoveryHistoryKind::Failed, at);
    failed.reason = Some(code.into());
    history.push(failed);
    let work = open_work(store, &episode.role_id)?;
    let (mail, given) = failure_mails(store, episode, work.clone(), at, &mut history)?;
    owner_notice(episode, at, &mut history);
    service.trace("recovery.failed");
    let mut changes = vec![Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: Some(episode),
        history: &history,
        mail: mail.as_ref(),
    })];
    if let Some(mail) = &given {
        changes.push(Change::PutRecovery(RecoveryWrite {
            policy: None,
            episode: None,
            history: &[],
            mail: Some(mail),
        }));
    }
    changes.push(Change::StaysStopped {
        role: &episode.role_id,
        at,
    });
    store.apply(&changes)?;
    leave_the_start_for_later(service, store, episode)?;
    // A hold that stands without the recovery still has its end.
    account_follows(service, store, &episode.terminal_id);
    if let Some((task, _)) = work {
        crate::tasks::ended::show(service, store, &task);
    }
    Ok(())
}

/// The task a role works on or reviews, and who gave it out.
fn open_work(store: &Store, role: &str) -> Result<Option<(String, Option<TaskHolder>)>> {
    for task in store.task_open_for_role(role)? {
        let list = store.task_assignments(&task)?;
        let own = list.iter().find(|assignment| {
            assignment.state == TaskAssignmentState::Open
                && matches!(assignment.purpose, TaskPurpose::Work | TaskPurpose::Review)
                && matches!(&assignment.holder, TaskHolder::Role { role_id } if role_id == role)
        });
        if let Some(own) = own {
            let dispatcher = crate::tasks::chain::dispatcher(&list, own);
            return Ok(Some((task, dispatcher)));
        }
    }
    Ok(None)
}

fn finish_cancelled(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    reason: &RecoveryEndReason,
    at: i64,
) -> Result<()> {
    finish_episode(service, store, episode, Finish::Cancelled(reason), at)
}

/// Close the episode without a notice: an owner's stop, a superseding start,
/// a policy or authority change.
fn write_cancelled(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    reason: &str,
    at: i64,
) -> Result<()> {
    let row = cancel_episode(episode, reason, at);
    service.trace("recovery.cancelled");
    store.apply(&[
        Change::PutRecovery(RecoveryWrite {
            policy: None,
            episode: Some(episode),
            history: &[row],
            mail: None,
        }),
        Change::WaitsNoMore(&episode.role_id),
    ])?;
    called_off(service, store, episode);
    Ok(())
}

fn cancel_episode(episode: &mut Episode, reason: &str, at: i64) -> HistoryRow {
    episode.state = EpisodeState::Cancelled;
    episode.reason = Some(reason.into());
    episode.closed_at = Some(at);
    episode.due_at = None;
    let mut row = HistoryRow::of(episode, RecoveryHistoryKind::Cancelled, at);
    row.reason = Some(reason.into());
    row
}

/// Finalize a close without restore and the recoveries it cancelled in one transaction.
pub(super) fn commit_quit(
    service: &Service,
    store: &mut Store,
    operation: &str,
    list: &str,
) -> Result<()> {
    let at = now();
    let mut cancelled = Vec::new();
    for mut episode in store.open_episodes()? {
        if store
            .person_stop(&episode.role_id)?
            .is_some_and(|(id, _)| id == operation)
        {
            let row = cancel_episode(&mut episode, RecoveryEndReason::Stopped.code(), at);
            cancelled.push((episode, row));
        }
    }
    let mut changes = vec![Change::PutWindowClose { list }];
    for (episode, row) in &cancelled {
        changes.push(Change::PutRecovery(RecoveryWrite {
            policy: None,
            episode: Some(episode),
            history: std::slice::from_ref(row),
            mail: None,
        }));
        changes.push(Change::WaitsNoMore(&episode.role_id));
    }
    store.apply(&changes)?;
    for (episode, _) in &cancelled {
        service.trace("recovery.cancelled");
        called_off(service, store, episode);
    }
    Ok(())
}

/// Shows the work whose record changed with the end of this episode. A hold that stands without
/// the recovery still has its end.
pub(crate) fn called_off(service: &Service, store: &mut Store, episode: &Episode) {
    if episode.is_window_restore() {
        service.publish_window_retry(store, &episode.terminal_id);
    }
    account_follows(service, store, &episode.terminal_id);
    if let Ok(Some((task, _))) = open_work(store, &episode.role_id) {
        crate::tasks::ended::show(service, store, &task);
    }
}

/// The PM role mailbox's notice, or a history row naming the missing recipient.
fn pm_notice(
    store: &Store,
    episode: &mut Episode,
    event: TaskNoticeEvent,
    at: i64,
    history: &mut Vec<HistoryRow>,
) -> Result<Option<RecoveryMail>> {
    let pm = pm_of(store, &episode.project_id, Some(&episode.role_id))?;
    let mut row = HistoryRow::of(episode, RecoveryHistoryKind::PmNotice, at);
    let Some(pm) = pm else {
        row.reason = Some("no_recipient".into());
        history.push(row);
        return Ok(None);
    };
    let to = TaskHolder::Role { role_id: pm };
    let text = outcome_text(store, episode, event, &to)?;
    let id = Uuid::now_v7().to_string();
    episode.mail_id = Some(id.clone());
    row.op_id = Some(id.clone());
    history.push(row);
    Ok(Some(RecoveryMail {
        id,
        project_id: episode.project_id.clone(),
        to,
        event,
        text,
        at,
    }))
}

/// What the reader of the notice can do after a failed try by time: the command that goes on with
/// the role's session, where the core lets this reader send it. Where it refuses the reader
/// outright, only a person can.
fn after_one_try(
    store: &Store,
    episode: &Episode,
    to: &TaskHolder,
    role: Option<&AdapterRole>,
) -> Result<String> {
    Ok(match start_way(store, &episode.project_id, to, role)? {
        StartWay::Command(command) => command,
        StartWay::Person | StartWay::Unread => PERSON.into(),
    })
}

const PERSON: &str = "A person has to start it.";

/// What the core answers a reader who would start a role again.
enum StartWay {
    /// The command that goes on with the role's session.
    Command(String),
    /// The core refuses this reader, or the session is not verified.
    Person,
    /// The check could not read what it needs, so it decided nothing.
    Unread,
}

/// How the reader of a notice starts a role that nobody brings back: the command, where the core
/// lets this reader send it for a verified session, and otherwise that a person has to. `None`
/// where the check could not be read: that is no refusal, and nothing is said of a person.
pub(crate) fn start_advice(
    store: &Store,
    project: &str,
    to: &TaskHolder,
    role: Option<&AdapterRole>,
) -> Result<Option<String>> {
    Ok(match start_way(store, project, to, role)? {
        StartWay::Command(command) => Some(command),
        StartWay::Person => Some(PERSON.into()),
        StartWay::Unread => None,
    })
}

fn start_way(
    store: &Store,
    project: &str,
    to: &TaskHolder,
    role: Option<&AdapterRole>,
) -> Result<StartWay> {
    let verified = |role: &&AdapterRole| {
        let session = role.session.as_ref();
        session.is_some_and(|one| one.verification == AdapterVerification::Verified)
    };
    let Some(role) = role.filter(verified) else {
        return Ok(StartWay::Person);
    };
    let (kind, via, role_id, session, set) = match to {
        TaskHolder::Role { role_id } => (
            PrincipalKind::Role,
            AuthScheme::RoleCapability,
            Some(role_id.clone()),
            None,
            None,
        ),
        TaskHolder::Cli { session } => (
            PrincipalKind::Cli,
            AuthScheme::CliApproval,
            None,
            Some(session.clone()),
            store.task_session_seat(project, session, now())?,
        ),
    };
    let reader = Principal {
        kind,
        via,
        role_id,
        project_id: Some(project.to_owned()),
        generation: None,
        device_id: None,
        set,
        session,
    };
    match check_role_mutation(store, &reader, "agent.relaunch", &role.id) {
        // A recovery starts no account that can bill past its plan, so nobody is asked about one
        // here.
        Ok(()) => Ok(StartWay::Command(format!(
            "To start it: `ade role relaunch {} --resume`.",
            role.key
        ))),
        Err(cause) if cause.code == ErrorCode::Internal => Ok(StartWay::Unread),
        Err(_) => Ok(StartWay::Person),
    }
}

fn outcome_text(
    store: &Store,
    episode: &Episode,
    event: TaskNoticeEvent,
    to: &TaskHolder,
) -> Result<String> {
    let role = store.role(&episode.role_id)?;
    let title = role.as_ref().map_or("A role", |role| role.shown_title());
    if let Some(charges) =
        crate::wire::agents::RecoverySuccessorCharges::from_stored_reason(episode.reason.as_deref())
    {
        return Ok(format!(
            "{title}: {}",
            successor_charge_words(&charges, Language::English)
        ));
    }
    Ok(match event {
        TaskNoticeEvent::Recovered => {
            let launch = RecoveryLaunch::from_stored_reason(episode.reason.as_deref());
            if let Some(words) = launch.and_then(RecoveryLaunch::fresh_words) {
                let next_task = if matches!(
                    launch,
                    Some(RecoveryLaunch::FreshAfterBilling(
                        FreshAfterBilling::WithoutContext
                    ))
                ) {
                    " Give the agent its task again."
                } else {
                    ""
                };
                return Ok(format!("{title}: {words}{next_task}"));
            }
            let cause = english_recovery_cause(episode.cause);
            let resumed = if matches!(launch, Some(RecoveryLaunch::Resume)) {
                " and resumed its session"
            } else {
                ""
            };
            format!("{title} was recovered after {cause}{resumed}.")
        }
        // A recovery that still waits has failed only its one try by time.
        _ if episode.state == EpisodeState::Waiting => format!(
            "{title} was not started again after the limit reset: the one try failed. {}",
            after_one_try(store, episode, to, role.as_ref())?
        ),
        _ if episode.reason.as_deref()
            == Some(RecoveryEndReason::HandoverTranscriptUnavailable.code()) =>
        {
            format!("{title}: {}", unreadable_conversation(Language::English))
        }
        _ => failed_recovery_letter(
            title,
            episode.cause,
            episode.reason.as_deref().unwrap_or("unknown"),
            recovery_client(episode, role.as_ref()),
        ),
    })
}

fn english_recovery_cause(cause: RecoveryCause) -> &'static str {
    match cause {
        RecoveryCause::Reboot => "a reboot or core restart",
        RecoveryCause::Reset => "a limit reset",
        RecoveryCause::Crash => "a crash",
    }
}

/// The PM and dispatcher receive this English letter for a final failure.
pub(crate) fn failed_recovery_letter(
    title: &str,
    cause: RecoveryCause,
    code: &str,
    client: Option<AccountClient>,
) -> String {
    let why = recovery_words(code, Language::English, client);
    let cause = english_recovery_cause(cause);
    let why = why.as_deref().unwrap_or(code);
    format!("{title} was not recovered after {cause}: {why}.")
}

/// The stopped session supplies the program name even if the role was edited later.
fn recovery_client(episode: &Episode, role: Option<&AdapterRole>) -> Option<AccountClient> {
    episode
        .session
        .as_ref()
        .map(|(client, _)| *client)
        .or_else(|| role.map(|role| role.client))
}

/// The PM who hears about a role: the one its recovery policy names, else the
/// project's one PM.
pub(crate) fn pm_of(store: &Store, project: &str, role: Option<&str>) -> Result<Option<String>> {
    let policy = match role {
        Some(role) => store.recovery_policy(role)?,
        None => None,
    };
    Ok(match policy.and_then(|policy| policy.pm_role_id) {
        Some(pm) => store.role(&pm)?.map(|role| role.id),
        None => project_pm(store, project)?.ok().flatten(),
    })
}

/// The project's one PM role. `Err(())` when several are configured.
pub(crate) fn project_pm(
    store: &Store,
    project: &str,
) -> Result<std::result::Result<Option<String>, ()>> {
    let pms: Vec<_> = store
        .roles(Some(project), false)?
        .into_iter()
        .filter(|role| {
            role.control
                .as_ref()
                .is_some_and(|control| control.set == ControlSet::Pm)
        })
        .map(|role| role.id)
        .collect();
    Ok(match pms.as_slice() {
        [] => Ok(None),
        [pm] => Ok(Some(pm.clone())),
        _ => Err(()),
    })
}

fn owner_notice(episode: &mut Episode, at: i64, history: &mut Vec<HistoryRow>) {
    let notice = Uuid::now_v7().to_string();
    episode.notice_id = Some(notice.clone());
    let mut owner = HistoryRow::of(episode, RecoveryHistoryKind::OwnerNotice, at);
    owner.reason = if crate::wire::agents::RecoverySuccessorCharges::from_stored_reason(
        episode.reason.as_deref(),
    )
    .is_some()
    {
        Some(crate::wire::agents::RecoverySuccessorCharges::display_reason().into())
    } else {
        episode.reason.clone()
    };
    owner.op_id = Some(notice);
    history.push(owner);
}

/// Deliver the owner notifications whose outcome is committed and whose
/// delivery is not; a restart after the commit delivers them once.
fn deliver_owner_notices(service: &Arc<Service>, store: &Arc<Mutex<Store>>) {
    let pending = store
        .lock()
        .expect("store poisoned")
        .undelivered_owner_notices();
    let Ok(pending) = pending else {
        return;
    };
    for episode in pending {
        let (names, client) = {
            let guard = store.lock().expect("store poisoned");
            let project = guard
                .project(&episode.project_id)
                .ok()
                .flatten()
                .map(|project| project.name);
            let role = guard.role_record(&episode.role_id, true).ok().flatten();
            let client = recovery_client(&episode, role.as_ref());
            (
                (project, role.map(|role| role.shown_title().into())),
                client,
            )
        };
        let link = service
            .remote
            .terminal_link(&episode.terminal_id, &episode.project_id);
        let reason = episode.reason.as_deref();
        if let Some(outcome) = FreshAfterBilling::from_reason(reason) {
            service
                .notifications
                .recovery_replaced(service, names, outcome, link);
        } else if let Some(charges) =
            crate::wire::agents::RecoverySuccessorCharges::from_stored_reason(reason)
        {
            service
                .notifications
                .recovery_successor_charges(service, names, &charges, link);
        } else {
            service
                .notifications
                .recovery_failed(service, names, reason, client, link);
        }
        let marked = store
            .lock()
            .expect("store poisoned")
            .mark_owner_notified(&episode.id, now());
        if marked.is_err() {
            service.trace("recovery.notify_mark_failed");
        }
    }
}

pub(super) fn publish_role(service: &Service, store: &Arc<Mutex<Store>>, episode: &Episode) {
    publish_roles(
        service,
        store,
        [(episode.project_id.clone(), episode.role_id.clone())],
    );
}

pub(crate) fn publish_roles(
    service: &Service,
    store: &Arc<Mutex<Store>>,
    roles: impl IntoIterator<Item = (String, String)>,
) {
    let guard = store.lock().expect("store poisoned");
    for (project, role) in roles {
        if let Ok(Some(mut role)) = guard.role(&role) {
            service.pty.live_role_view(&guard, &mut role);
            service
                .hub
                .publish(SubscriptionData::RoleUpdated { role }, Some(project));
        }
    }
}

/// A manual start, relaunch or completed move supersedes the role's pending
/// episode in its own spawn transaction (recovery.md, qualifying stops).
pub(crate) fn supersede(
    store: &Store,
    role: &str,
    at: i64,
) -> Result<Option<(Episode, HistoryRow)>> {
    let Some(mut episode) = store.open_episode(role)? else {
        return Ok(None);
    };
    episode.state = EpisodeState::Cancelled;
    episode.reason = Some(RecoveryEndReason::Superseded.code().into());
    episode.closed_at = Some(at);
    episode.due_at = None;
    let mut row = HistoryRow::of(&episode, RecoveryHistoryKind::Cancelled, at);
    row.reason = Some(RecoveryEndReason::Superseded.code().into());
    Ok(Some((episode, row)))
}

/// The role's waiting episode, due now: its person let it run on every client of the plan.
pub(crate) fn look_again(store: &Store, role: &str, at: i64) -> Result<Option<Episode>> {
    let episode = store.open_episode(role)?;
    let waiting = episode.filter(|episode| episode.state == EpisodeState::Waiting);
    Ok(waiting.map(|episode| Episode {
        due_at: Some(at),
        ..episode
    }))
}

/// An explicit stop, removal or reap cancels the role's pending recovery
/// before the process ends (recovery.md, qualifying stops).
pub(crate) fn cancel_on_stop(
    service: &Service,
    store: &mut Store,
    role: &str,
    reason: RecoveryEndReason,
) -> Result<bool> {
    let at = now();
    // The stop's intent for the role's newest generation, recorded with its
    // admission and before the process ends: an end that came first, and
    // the scan that has not seen it yet, no longer qualify.
    let terminal = store.role(role)?.and_then(|role| role.terminal_id);
    if let Some(terminal) = terminal.as_deref()
        && let Some(row) = store.terminal(terminal)?
        && store.generation(terminal, row.generation)?.is_some()
    {
        store.mark_stop(terminal, row.generation, reason.code(), at)?;
        if matches!(reason, RecoveryEndReason::Stopped)
            && let Some(account) = store.claude_account(terminal, row.generation)?
        {
            store.clear_undated_handoff_if_idle(&account.account_id)?;
        }
    }
    let mut episode = store.open_episode(role)?;
    if let Some(episode) = episode.as_mut() {
        finish_episode(service, store, episode, Finish::ExplicitStop(&reason), at)?;
    }
    if let Some(terminal) = terminal {
        service
            .pty
            .publish_limit_answer_change(service, store, &terminal);
    }
    Ok(episode.is_some())
}

/// The durable history of one role's recovery, for the owner and its
/// project's duty readers after a reconnect.
pub(crate) fn history(
    store: &Store,
    args: &RecoveryHistoryArgs,
) -> std::result::Result<RecoveryHistoryResult, Error<ErrorCode>> {
    if store
        .role_record(&args.role_id, true)
        .map_err(|_| crate::ipc::internal())?
        .is_none()
    {
        return Err(crate::ipc::not_found("role", &args.role_id));
    }
    let limit = args.limit.unwrap_or(HISTORY_LIMIT).clamp(1, HISTORY_MAX);
    let (entries, more) = store
        .recovery_history(&args.role_id, args.after.unwrap_or(0), limit)
        .map_err(|_| crate::ipc::internal())?;
    Ok(RecoveryHistoryResult { entries, more })
}

/// The duty path's relaunch against the role's recovery authority
/// (recovery.md, one recovery authority).
pub(crate) fn check_relaunch(
    store: &Store,
    principal: &crate::wire::common::Principal,
    role: &str,
    revision: Option<u64>,
    resume: bool,
) -> std::result::Result<(), Error<ErrorCode>> {
    let policy = store
        .recovery_policy(role)
        .map_err(|_| crate::ipc::internal())?;
    let authority = policy
        .as_ref()
        .map_or(RecoveryAuthority::None, |policy| policy.authority);
    let duty = matches!(
        principal.kind,
        crate::wire::common::PrincipalKind::Role | crate::wire::common::PrincipalKind::Cli
    ) && crate::ipc::control::grants::current_set(store, principal)
        .ok()
        .and_then(|principal| principal.set)
        == Some(ControlSet::Duty);
    let refuse = |reason: &str| {
        crate::ipc::error(
            ErrorCode::Conflict,
            "Another recovery authority owns this role",
            false,
            serde_json::json!({"reason": reason, "authority": authority}),
        )
    };
    match revision {
        Some(revision) => {
            if !duty {
                return Err(crate::ipc::control::grants::denied(
                    principal.set,
                    "agent.relaunch",
                    "recovery_duty_only",
                ));
            }
            if !resume {
                return Err(crate::ipc::error(
                    ErrorCode::InvalidArgument,
                    "A recovery request resumes the saved session",
                    false,
                    serde_json::json!({"pointer": "/args/session", "reason": "recovery_resume"}),
                ));
            }
            if authority != RecoveryAuthority::Duty
                || policy
                    .as_ref()
                    .is_none_or(|policy| policy.revision != revision)
            {
                return Err(refuse("stale_revision"));
            }
            // The duty role the owner assigned, not any duty of the project.
            if policy
                .as_ref()
                .and_then(|policy| policy.duty_role_id.as_deref())
                != principal.role_id.as_deref()
            {
                return Err(crate::ipc::control::grants::denied(
                    principal.set,
                    "agent.relaunch",
                    "recovery_duty_not_assigned",
                ));
            }
            Ok(())
        }
        None if duty && authority == RecoveryAuthority::Ade => Err(refuse("recovery_authority")),
        None if duty && authority == RecoveryAuthority::Duty && resume => {
            Err(refuse("revision_required"))
        }
        None => Ok(()),
    }
}
