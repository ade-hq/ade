//! Whether an agent that no account can take goes on without anybody, and from when (tasks.md
//! 2.4). The record of `no_account` follows it, without a row and without a notice.
use super::*;
use crate::{
    supervisor::{duty, now},
    wire::accounts::{MoveSkipReason, Payer, SignInState},
};

/// The wait of a recovery whose end the tab's block follows, since a hold can be lifted.
const HELD: &str = "account_held";

#[derive(Default)]
pub(super) struct WayOn {
    /// When an account may take the agent.
    pub(super) until: Option<Timestamp>,
    /// The core then tries by itself.
    pub(super) goes_on: bool,
    /// Nothing but a model without capacity keeps the other accounts away.
    pub(super) overloaded: bool,
    /// A hold or an overload is over, no other one has an end to wait for, and nobody goes on: a new
    /// start can help now.
    pub(super) wait_over: bool,
    /// Another account is left out since this client did not say who is signed in there.
    pub(super) unanswered: Option<AccountClient>,
    /// A known successor retry is independent of who pays for the stopped account.
    tries_move: bool,
    /// A recovery is still eligible to look for another account.
    recovery_may_move: bool,
    /// An open recovery is waiting to look again at this account.
    waiting_account: Option<String>,
}

impl WayOn {
    /// `at`: the time of the look that asks, which goes by the same one.
    pub(super) fn of(
        store: &Store,
        role: &str,
        terminal: &str,
        block: Option<&AccountMoveBlocked>,
        at: Millis,
    ) -> Result<Self, StoreError> {
        let Some(row) = store.terminal(terminal)? else {
            return Ok(Self::default());
        };
        let block = block
            .map(|block| store.shown_move_block(block.clone()))
            .transpose()?;
        let block = block.as_ref();
        let Some(adapter) = store.claude_generation(terminal, row.generation)? else {
            return Ok(Self::default());
        };
        let ended = store
            .generation(terminal, row.generation)?
            .filter(|generation| generation.ended_at.is_some());
        let ordered = store
            .recovery_mark(terminal, row.generation)?
            .stop
            .is_some();
        let moves = match &row.project_id {
            Some(project) => store.moves_by_itself(project)?,
            None => false,
        };
        let recovers = !ordered
            && match &ended {
                Some(ended) => duty::brings_back(store, role, ended)?,
                // The core stops it and then recovers it, or starts it again after its reset.
                None => {
                    matches!(
                        adapter.binding.client,
                        AccountClient::ClaudeCode | AccountClient::Codex
                    ) && store
                        .recovery_policy(role)?
                        .is_some_and(|policy| policy.writes_after(RecoveryCause::Reset))
                }
            };
        let open = store.open_episode(role)?;
        let waiting_account = open
            .as_ref()
            .filter(|episode| {
                episode.terminal_id == terminal
                    && episode.current_generation == row.generation
                    && episode.state == crate::store::EpisodeState::Waiting
                    && episode.wait_reason.as_deref() == Some("limit")
                    && episode.wait_due_at.is_some()
            })
            .and_then(|episode| episode.account_id.clone());
        // The end of an overload or of a kept reserve gives one try (pick.md, "An overloaded
        // model"; accounts.md 5.3), and an open recovery looks by itself.
        let tries =
            moves && !ordered && (ended.is_none() || (adapter.stopped_by_plan() && open.is_none()));
        let held = first_end(block, MoveSkipReason::AccountHeld, true, at);
        let overload = first_end(block, MoveSkipReason::ModelOverloaded, true, at);
        // Only a project that moves its agents has a time here.
        let kept = [MoveSkipReason::Slowed, MoveSkipReason::ReadingUnknown]
            .map(|reason| first_end(block, reason, true, at));
        let kept = first(kept, at);
        let next = first([overload.clone(), kept.clone()], at);
        // The core tries again when another version of the client is installed, whenever that is.
        let another_version = block.is_some_and(|block| {
            block
                .skipped
                .iter()
                .any(|skip| skip.client_version.is_some())
        });
        let tries_move = tries && (next.is_some() || another_version);
        let (until, goes_on) = if recovers {
            let wait = open
                .filter(|_| ended.is_some())
                .and_then(|episode| Some((episode.wait_reason?, episode.wait_due_at)));
            let own = match wait {
                Some((reason, _)) if reason == HELD => None,
                Some((_, due)) => due.map(timestamp),
                // It has not looked yet.
                None => own_reset(&adapter),
            };
            // Another account takes the agent only where the project moves its agents.
            let held = first_end(block, MoveSkipReason::AccountHeld, moves, at);
            (
                first([own, held, overload.filter(|_| moves), kept.clone()], at),
                true,
            )
        } else if next.is_some() && tries {
            (next, true)
        } else if tries && another_version {
            (None, true)
        } else {
            (held, false)
        };
        let names = |reason: MoveSkipReason| {
            block.is_some_and(|block| block.skipped.iter().any(|skip| skip.reason == reason))
        };
        // The end leaves the block when it comes, so a skip without one is free again.
        let over = block.is_some_and(|block| {
            block.skipped.iter().any(|skip| {
                skip.until.is_none()
                    && matches!(
                        skip.reason,
                        MoveSkipReason::AccountHeld | MoveSkipReason::ModelOverloaded
                    )
            })
        });
        let passes = names(MoveSkipReason::AccountHeld)
            || names(MoveSkipReason::ModelOverloaded)
            || names(MoveSkipReason::Slowed);
        let unanswered = block.filter(|_| !passes && !recovers).and_then(|block| {
            block
                .skipped
                .iter()
                .find_map(|skip| skip.unanswered.as_ref())
        });
        Ok(Self {
            unanswered: unanswered.map(|unanswered| unanswered.client),
            wait_over: over && until.is_none() && !goes_on,
            until,
            goes_on,
            tries_move,
            recovery_may_move: moves && recovers,
            waiting_account,
            overloaded: names(MoveSkipReason::ModelOverloaded)
                && !names(MoveSkipReason::AccountHeld)
                && !names(MoveSkipReason::Slowed)
                && kept.is_none(),
        })
    }

    fn limit_answer(&self, billing: Option<bool>, move_pending: bool) -> Option<bool> {
        if self.tries_move {
            Some(true)
        } else if !self.goes_on || billing == Some(false) {
            (!move_pending).then_some(false)
        } else {
            billing
        }
    }
}

/// The same recovery decision, for a tab even if its agent has no assigned task. The tab can
/// say the agent stays stopped only when neither recovery nor a successor can take it.
pub(crate) fn limit_goes_on(
    service: &Service,
    store: &Store,
    role: &str,
    terminal: &str,
    block: Option<&AccountMoveBlocked>,
    account: Option<&str>,
) -> Result<Option<bool>, StoreError> {
    let way = WayOn::of(store, role, terminal, block, now())?;
    let pending = limit_move_pending(service, store, role, terminal, account, &way)?;
    if way.tries_move || !way.goes_on {
        return Ok(way.limit_answer(None, pending));
    }
    let Some(account) = account.map(|id| store.account(id)).transpose()?.flatten() else {
        return Ok(None);
    };
    let billing = limit_billing(&account);
    if billing == Some(false)
        && way.recovery_may_move
        && let Some(waiting) = &way.waiting_account
        && waiting != &account.account.id
        && let Some(role) = store.role(role)?
        && let Some(successor) = duty::waiting_limit_successor(store, &role.project_id, waiting)?
        && limit_billing(&successor) == Some(true)
    {
        return Ok(Some(true));
    }
    Ok(way.limit_answer(billing, pending))
}

fn limit_move_pending(
    service: &Service,
    store: &Store,
    role: &str,
    terminal: &str,
    account: Option<&str>,
    way: &WayOn,
) -> Result<bool, StoreError> {
    if duty::moving_after_stop(service, store, role, terminal)? {
        return Ok(true);
    }
    if way.recovery_may_move
        && let Some(account) = account
        && let Some(role) = store.role(role)?
    {
        return Ok(duty::can_look_for_limit_successor(
            store,
            &role.project_id,
            account,
        ));
    }
    Ok(false)
}

fn limit_billing(account: &crate::store::AccountRecord) -> Option<bool> {
    if account.account.client == AccountClient::Antigravity {
        // Recovery still needs fresh proof from the exact client it would launch.
        return crate::accounts::billing_route::antigravity_candidate(account)
            .is_err()
            .then_some(false);
    }
    // An unattended restart is refused for metered accounts and for clients that
    // cannot show who pays (accounts/billing_route.rs).
    if crate::accounts::moves::metered_refusal(account).is_some()
        || !account.account.client.definition().capabilities.payer_shown
    {
        return Some(false);
    }
    let account = &account.account;
    (account.payer() != Payer::Untold && account.sign_in.state == SignInState::SignedIn)
        .then_some(true)
}

pub(crate) fn limit_account_terms(account: &crate::store::AccountRecord) -> (Option<bool>, bool) {
    (
        limit_billing(account),
        duty::limit_successor_eligible(account),
    )
}

fn own_reset(adapter: &Generation) -> Option<Timestamp> {
    let binding = &adapter.binding;
    match &binding.gate_stop {
        Some(stop) => stop.resets_at.clone(),
        None => binding.limit.as_ref()?.resets_at.clone(),
    }
}

/// When the first account that is skipped for this reason is free again: any of them, or only the
/// one that the agent ran on.
fn first_end(
    block: Option<&AccountMoveBlocked>,
    reason: MoveSkipReason,
    any: bool,
    at: Millis,
) -> Option<Timestamp> {
    let block = block?;
    let skipped = block
        .skipped
        .iter()
        .filter(|skip| skip.reason == reason && (any || skip.account_id == block.from_account_id));
    first(skipped.map(|skip| skip.until.clone()), at)
}

/// The first of these times that is still to come at this one.
fn first(times: impl IntoIterator<Item = Option<Timestamp>>, at: Millis) -> Option<Timestamp> {
    let ahead = times
        .into_iter()
        .flatten()
        .filter_map(|time| Some((millis(&time).ok().filter(|time| *time > at)?, time)));
    ahead.min_by_key(|(at, _)| *at).map(|(_, time)| time)
}

/// The hold, the overload, the kept reserve or the recovery behind this tab's `no_account` has
/// changed: what stands on the work follows. Nobody hears of it a second time.
pub(crate) fn account_follows(service: &Service, store: &mut Store, terminal: &str) {
    account_follows_at(service, store, terminal, now());
}

/// The same for a look that has a time of its own.
pub(crate) fn account_follows_at(service: &Service, store: &mut Store, terminal: &str, at: Millis) {
    if follow_account(service, store, terminal, at).is_err() {
        service.trace("tasks.account_follow_failed");
    }
}

fn follow_account(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    at: Millis,
) -> Result<(), TaskFault> {
    let Some(role) = store.role_id(terminal).map_err(|_| internal())? else {
        return Ok(());
    };
    for id in store.task_open_for_role(&role).map_err(|_| internal())? {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let told = assignments.iter().find_map(|one| {
            let mine = one.state == TaskAssignmentState::Open
                && matches!(one.purpose, TaskPurpose::Work | TaskPurpose::Review)
                && matches!(&one.holder, TaskHolder::Role { role_id } if *role_id == role);
            let ended = one.worker_ended.as_ref().filter(|_| mine)?;
            (ended.reason == TaskWorkerEndedReason::NoAccount).then_some((one, ended))
        });
        let Some((assignment, previous)) = told else {
            continue;
        };
        let block = store.active_move_block(terminal).map_err(|_| internal())?;
        let way = WayOn::of(store, &role, terminal, block.as_ref(), at).map_err(|_| internal())?;
        let ended = TaskWorkerEnded {
            until: way.until,
            goes_on: way.goes_on.then_some(true),
            wait_over: way.wait_over.then_some(true),
            unanswered: way.unanswered,
            ..previous.clone()
        };
        // Nobody is told that the agent stays down while a move has it or a try of the core asks for
        // an account. Each looks again once it is over.
        let ends = previous.goes_on == Some(true) && ended.goes_on.is_none();
        if ends && service.pty.on_its_way(terminal) {
            continue;
        }
        if ended != *previous {
            write(service, store, &task, assignment, Some(ended))?;
        }
    }
    Ok(())
}
