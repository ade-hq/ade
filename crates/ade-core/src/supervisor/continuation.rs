//! What becomes of the line that tells a recovered role to go on, once its session is proved
//! (docs/contracts/recovery.md, going on with the work).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{Service, duty, now};
use crate::{
    accounts::{gate, moves::metered_refusal},
    agents::{
        continuation::{self, Choice},
        managed::GoOn,
    },
    claude::Generation,
    pty::lifecycle::paid_elsewhere,
    store::{AccountRecord, Change, Episode, HistoryRow, RecoveryWrite, Store, StoreError},
    wire::{
        accounts::{LimitVerdict, ResolveArgs},
        agents::{RecoveryAuthority, RecoveryCause, RecoveryHistoryKind},
    },
};

type Result<T> = std::result::Result<T, StoreError>;

/// One proved generation whose line has not been decided yet.
#[derive(Clone)]
pub(crate) struct GoingOn {
    episode: Episode,
    target: u64,
    choice: Choice,
    /// When the wait for the transport or for the evidence ends.
    until: i64,
    /// A managed turn was written to Claude.
    submitted: bool,
    record: Option<PathBuf>,
}

fn row(episode: &Episode, reason: &str, at: i64) -> HistoryRow {
    let mut row = HistoryRow::of(episode, RecoveryHistoryKind::Continuation, at);
    row.reason = Some(reason.into());
    row
}

/// The session is proved: the row of a choice that is final now, to be written with the proof,
/// or nothing while the line is on its way.
pub(super) fn at_proof(
    service: &Service,
    store: &Store,
    episode: &Episode,
    target: u64,
    at: i64,
) -> Result<Option<HistoryRow>> {
    let choice = store
        .claude_generation(&episode.terminal_id, target)?
        .and_then(|adapter| adapter.continuation);
    // Every resume saves its choice, so a launch without one is a handover's fresh session.
    let Some(choice) = choice else {
        return Ok(Some(row(episode, "handover", at)));
    };
    if let Some(reason) = choice.settled() {
        return Ok(Some(row(episode, reason, at)));
    }
    let mut all = service
        .recovery
        .going_on
        .lock()
        .expect("continuations poisoned");
    all.retain(|one| one.episode.role_id != episode.role_id);
    all.push(GoingOn {
        episode: episode.clone(),
        target,
        choice,
        until: at.saturating_add(service.recovery.confirm_ms),
        submitted: false,
        record: None,
    });
    Ok(None)
}

impl duty::Duty {
    /// Whether unread mail waits for the decision about the line: from the launch until its row.
    pub(crate) fn holds_mail(&self, store: &Store, role: &str, generation: u64) -> bool {
        let same = |episode: &Episode| {
            episode.role_id == role && episode.target_generation == Some(generation)
        };
        self.going_on
            .lock()
            .expect("continuations poisoned")
            .iter()
            .any(|one| same(&one.episode))
            || store
                .open_episode(role)
                .is_ok_and(|open| open.is_some_and(|open| same(&open)))
                && store
                    .continuation(role, generation)
                    .is_ok_and(|row| row.is_none())
    }
}

/// One look at every line on its way, on the writer's tick and under its fence.
pub(super) fn tick(service: &Arc<Service>, store: &Arc<Mutex<Store>>) {
    let all = service
        .recovery
        .going_on
        .lock()
        .expect("continuations poisoned")
        .clone();
    for mut one in all {
        let done = match look(service, store, &mut one) {
            Ok(done) => done,
            Err(_) => {
                service.trace("recovery.continuation_failed");
                false
            }
        };
        let mut all = service
            .recovery
            .going_on
            .lock()
            .expect("continuations poisoned");
        if done {
            all.retain(|kept| kept.episode.role_id != one.episode.role_id);
        } else if let Some(kept) = all
            .iter_mut()
            .find(|kept| kept.episode.role_id == one.episode.role_id)
        {
            *kept = one;
        }
    }
}

/// Whether nothing is left to do for this generation.
fn look(service: &Service, store: &Arc<Mutex<Store>>, one: &mut GoingOn) -> Result<bool> {
    let at = now();
    let (adapter, kept, unread_dispatch) = {
        let guard = store.lock().expect("store poisoned");
        let live = guard
            .terminal(&one.episode.terminal_id)?
            .is_some_and(|row| row.generation == one.target)
            && guard
                .generation(&one.episode.terminal_id, one.target)?
                .is_some_and(|generation| generation.ended_at.is_none());
        let adapter = guard.claude_generation(&one.episode.terminal_id, one.target)?;
        let Some(adapter) = adapter.filter(|_| live) else {
            // The next launch looks for the line by itself.
            return Ok(true);
        };
        let (kept, unread_dispatch) = if one.choice == Choice::AfterProof && !one.submitted {
            (
                kept(service, &guard, &one.episode, one.target)?,
                one.episode.cause == RecoveryCause::Reset
                    && guard.has_unread_dispatch(&one.episode.role_id)?,
            )
        } else {
            (None, false)
        };
        (adapter, kept, unread_dispatch)
    };
    let reason = if one.choice == Choice::AfterProof {
        managed(service, one, &adapter, kept, unread_dispatch, at)
    } else if arrived(store, one, &adapter)? {
        Some("delivered")
    } else {
        (at >= one.until).then_some("unconfirmed")
    };
    let Some(reason) = reason else {
        return Ok(false);
    };
    store
        .lock()
        .expect("store poisoned")
        .apply(&[Change::PutRecovery(RecoveryWrite {
            policy: None,
            episode: None,
            history: &[row(&one.episode, reason, at)],
            mail: None,
        })])?;
    service.trace("recovery.continuation");
    duty::publish_role(service, store, &one.episode);
    Ok(true)
}

/// The launch's line is in the client's own record.
fn arrived(store: &Arc<Mutex<Store>>, one: &mut GoingOn, adapter: &Generation) -> Result<bool> {
    let Some((client, session)) = &one.episode.session else {
        return Ok(false);
    };
    if let Some(delivered) = adapter.ownership_copy_delivery(session) {
        return Ok(delivered);
    }
    if one.record.is_none() {
        one.record = continuation::record(adapter, session);
    }
    let Some(path) = &one.record else {
        return Ok(false);
    };
    let carried = store
        .lock()
        .expect("store poisoned")
        .carried_line(&one.episode.role_id, &one.episode.id)?;
    Ok(carried.is_some_and(|(generation, since, _)| {
        generation == one.target && continuation::arrived(*client, path, one.episode.cause, since)
    }))
}

fn managed(
    service: &Service,
    one: &mut GoingOn,
    adapter: &Generation,
    kept: Option<&'static str>,
    unread_dispatch: bool,
    at: i64,
) -> Option<&'static str> {
    let step = service
        .pty
        .go_on(&one.episode, adapter, kept, unread_dispatch);
    match step {
        Ok(GoOn::Received) => return Some("delivered"),
        Ok(GoOn::Kept(reason)) => return Some(reason),
        Ok(GoOn::Submitted) if !one.submitted => {
            one.submitted = true;
            one.until = at.saturating_add(service.recovery.confirm_ms);
        }
        Ok(GoOn::Submitted | GoOn::Later) | Err(_) => {}
    }
    (at >= one.until).then_some(if one.submitted {
        "unconfirmed"
    } else {
        "not_ready"
    })
}

/// Why the line may not start a turn now although the launch was admitted: the owner took the
/// recovery away, or the account may no longer start one (accounts.md 4.4 and 5.3).
fn kept(
    service: &Service,
    store: &Store,
    episode: &Episode,
    target: u64,
) -> Result<Option<&'static str>> {
    let allowed = store
        .recovery_policy(&episode.role_id)?
        .is_some_and(|policy| {
            policy.revision == episode.revision
                && policy.authority == RecoveryAuthority::Ade
                && policy.switch(episode.cause)
        });
    if !allowed {
        return Ok(Some("policy"));
    }
    let (Some(id), Some((client, session))) = (&episode.account_id, &episode.session) else {
        return Ok(Some("account"));
    };
    let Some(tab) = store.terminal(&episode.terminal_id)? else {
        return Ok(Some("account"));
    };
    // What let the role go on lets it have its line too.
    let undated = duty::ran_before_restart(store, episode, target.saturating_sub(1))?;
    let refused = service.refuses_line(
        store,
        ResolveArgs {
            account_id: Some(id.clone()),
            client: *client,
            role_id: Some(episode.role_id.clone()),
            project_id: Some(episode.project_id.clone()),
        },
        (Some(session), tab.cwd_canonical.as_path()),
        undated,
    )?;
    Ok(refused.then_some("account"))
}

impl Service {
    /// Whether adehq may not start a turn on this account by itself now (accounts.md 4.4 and
    /// 5.3; pick.md, holds). `open`: the session there and its folder, whose settings can name
    /// another payer. `undated`: room by numbers of an unknown time counts.
    pub(crate) fn refuses_line(
        &self,
        store: &Store,
        target: ResolveArgs,
        open: (Option<&str>, &Path),
        undated: bool,
    ) -> Result<bool> {
        let account = match &target.account_id {
            Some(id) => store.account(id)?,
            None => None,
        };
        let Some(account) = account else {
            return Ok(true);
        };
        Ok(self.refuses_turn(store, &account, &target, undated)?
            || paid_elsewhere(self, &account, open.0, open.1).is_some())
    }

    /// The same without the question who pays there.
    pub(crate) fn refuses_turn(
        &self,
        store: &Store,
        account: &AccountRecord,
        target: &ResolveArgs,
        undated: bool,
    ) -> Result<bool> {
        let (project, fresh_ms) = (target.project_id.as_deref(), self.accounts.limits.fresh_ms);
        let refused = match self.start_verdict(account) {
            LimitVerdict::Room => {
                gate::start_refusal(store, account, project, now(), fresh_ms)?.is_some()
            }
            LimitVerdict::Unknown if undated && self.undated_room(account) => {
                gate::undated_refusal(store, account, project, now(), fresh_ms)?.is_some()
            }
            _ => true,
        };
        Ok(refused
            || crate::accounts::select(store, target).is_err()
            || gate::refuse_held(store, &account.account.id).is_err()
            || self.require_start_key(account).is_err()
            || self.require_account_home(account).is_err()
            || metered_refusal(account).is_some())
    }
}
