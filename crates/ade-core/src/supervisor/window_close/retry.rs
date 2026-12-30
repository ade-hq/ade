//! A refused window restore waits on the recovery writer and resumes only its original session.

use std::{collections::HashSet, sync::Arc};

use crate::{
    accounts::{
        billing_route::{self, AntigravityRefusal},
        gate,
    },
    store::{Change, Episode, EpisodeState, HistoryRow, RecoveryWrite, Store, StoreError},
    wire::{
        accounts::{AccountClient, LimitVerdict},
        agents::RecoveryHistoryKind,
        common::ErrorCode,
        events::SubscriptionData,
        terminals::State,
    },
};

use super::{Shared, now};
use crate::supervisor::{Service, duty, recovery_reason::RecoveryEndReason};

type Result<T> = std::result::Result<T, StoreError>;

pub(in crate::supervisor) fn end_for_close(store: &Store) -> Result<Vec<(Episode, HistoryRow)>> {
    let at = now();
    Ok(store
        .open_episodes()?
        .into_iter()
        .filter(|episode| episode.is_window_restore() && episode.state == EpisodeState::Waiting)
        .map(|mut episode| {
            let row = close(
                &mut episode,
                EpisodeState::Cancelled,
                RecoveryEndReason::Superseded,
                at,
            );
            (episode, row)
        })
        .collect())
}

/// The writer can also use room already recorded before a named reset.
pub(in crate::supervisor) fn ready(
    service: &Service,
    store: &Shared,
    episode: &Episode,
    at: i64,
) -> Result<bool> {
    if episode.deadline_at <= at || episode.due_at.is_none_or(|due| due <= at) {
        return Ok(true);
    }
    Ok(episode.wait_due_at.is_some_and(|reset| reset > at)
        && service.window_retry_has_room(
            &store.lock().expect("store poisoned"),
            episode,
            at,
            episode.checked_at,
        )?)
}

/// One wait from the existing writer. Two roles on one account share the same question.
pub(in crate::supervisor) fn step(
    service: &Arc<Service>,
    store: &Shared,
    episode: Episode,
    asked: &mut HashSet<String>,
) -> Result<()> {
    let began = now();
    let (entry, account, since, ask) = {
        let mut db = store.lock().expect("store poisoned");
        let Some(mut current) = current_wait(&db, &episode)? else {
            return Ok(());
        };
        if !eligible(service, &db, &current)? {
            end(
                service,
                &mut db,
                current,
                EpisodeState::Cancelled,
                RecoveryEndReason::Superseded,
                began,
            )?;
            return Ok(());
        }
        if began >= current.deadline_at {
            let notice = db.window_retry_notice(&current)?;
            end(
                service,
                &mut db,
                current,
                EpisodeState::Failed,
                RecoveryEndReason::Deadline,
                began,
            )?;
            drop(db);
            if let Some(notice) = notice {
                service.tell_restored(&[notice]);
            }
            return Ok(());
        }
        let before_reset = current.wait_due_at.is_some_and(|reset| reset > began);
        let changed_after = if before_reset {
            current.checked_at
        } else {
            None
        };
        let room = service.window_retry_has_room(&db, &current, began, changed_after)?;
        if before_reset && !room {
            return Ok(());
        }
        let Some(entry) = db.window_retry_entry(&current)? else {
            return Ok(());
        };
        let Some(account) = current
            .account_id
            .as_deref()
            .map(|id| db.account(id))
            .transpose()?
            .flatten()
        else {
            duty::finish_failed(
                service,
                &mut db,
                &mut current,
                &RecoveryEndReason::AccountRemoved,
                Vec::new(),
                began,
            )?;
            service.publish_window_retry(&db, &current.terminal_id);
            return Ok(());
        };
        if account.account.has_no_plan() {
            return fail_billing(service, &mut db, &mut current, began);
        }
        let Some(since) = proof_since(&db, &current, began)? else {
            return Ok(());
        };
        let ask = !before_reset && !room && gate::can_ask_limits(&account);
        (entry, account.account.id, since, ask)
    };
    if ask && now() < episode.deadline_at && asked.insert(account.clone()) {
        let _ = service.read_limits_after_stop(&account, since);
    }
    if service.pty.check_stopping().is_err() || service.window_close_pending() {
        return Ok(());
    }
    let ready_account = {
        let db = store.lock().expect("store poisoned");
        if let Some(current) = current_wait(&db, &episode)?
            && eligible(service, &db, &current)?
            && service.window_retry_has_room(&db, &current, now(), None)?
        {
            db.account(&account)?
        } else {
            None
        }
    };
    let mut billing_refused = false;
    if let Some(row) = ready_account {
        let is_antigravity = row.account.client == AccountClient::Antigravity;
        let antigravity = is_antigravity
            .then(|| billing_route::read_antigravity_for_window_retry(service, &row))
            .transpose();
        #[cfg(test)]
        {
            service.trace("window_close.retry_plan");
            service.pty.pass_window_retry_choice(&episode.role_id);
        }
        let launched = match antigravity {
            Ok(proof) => {
                service
                    .pty
                    .restore_window_retry(service, store, &entry, &episode, proof.as_ref())
            }
            Err(cause) => Err(cause.error(&account)),
        };
        billing_refused = launched.as_ref().is_err_and(|cause| {
            cause.code == ErrorCode::AccountUnusable
                && cause
                    .details
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|reason| {
                        reason == "billing_unverified"
                            || is_antigravity
                                && [
                                    AntigravityRefusal::Key,
                                    AntigravityRefusal::ExtraCharges,
                                    AntigravityRefusal::Settings,
                                    AntigravityRefusal::GoogleCloud,
                                    AntigravityRefusal::Version,
                                ]
                                .iter()
                                .any(|refusal| refusal.reason() == reason)
                    })
        });
        let mut db = store.lock().expect("store poisoned");
        let current = db
            .open_episode(&episode.role_id)?
            .filter(|current| current.id == episode.id);
        if let Some(mut current) = current.filter(|current| current.state == EpisodeState::Starting)
        {
            if launched.is_err() {
                if billing_refused || payer_has_no_plan(&db, &account)? {
                    return fail_billing(service, &mut db, &mut current, now());
                }
                duty::finish_failed(
                    service,
                    &mut db,
                    &mut current,
                    &RecoveryEndReason::Unverified,
                    Vec::new(),
                    now(),
                )?;
            } else {
                current.state = EpisodeState::Verifying;
                current.due_at = Some(now().saturating_add(service.recovery.confirm_ms));
                write(&mut db, &current, &[])?;
            }
            service.publish_window_retry(&db, &current.terminal_id);
            return Ok(());
        }
    }
    let mut db = store.lock().expect("store poisoned");
    let Some(mut current) = current_wait(&db, &episode)? else {
        return Ok(());
    };
    if service.pty.check_stopping().is_err() || service.window_close_pending() {
        return Ok(());
    }
    let at = now();
    if !eligible(service, &db, &current)? {
        return end(
            service,
            &mut db,
            current,
            EpisodeState::Cancelled,
            RecoveryEndReason::Superseded,
            at,
        );
    }
    if billing_refused || payer_has_no_plan(&db, &account)? {
        return fail_billing(service, &mut db, &mut current, at);
    }
    // A refusal before the named reset leaves the original check scheduled.
    if current.wait_due_at.is_some_and(|reset| reset > began) {
        current.checked_at = Some(at);
        return write(&mut db, &current, &[]);
    }
    let delays = duty::PROBE_DELAYS_MS;
    let probe = (current.probe as usize).min(delays.len() - 1);
    let delay = delays[probe].max(service.accounts.limits.min_interval_ms);
    current.probe = (current.probe + 1).min(delays.len() as u32);
    current.checked_at = Some(at);
    let reset = db.account(&account)?.and_then(|account| {
        let (verdict, reset) = service.start_limit_at_restore(&account, at);
        reset.filter(|reset| verdict == LimitVerdict::Full && *reset > at)
    });
    if let Some(reset) = reset {
        current.wait_due_at = Some(reset);
        current.probe = 0;
    }
    let due = reset.unwrap_or_else(|| at.saturating_add(delay));
    current.due_at = Some(due.min(current.deadline_at));
    let mut history = HistoryRow::of(&current, RecoveryHistoryKind::Waiting, at);
    history.due_at = current.due_at;
    write(&mut db, &current, &[history])?;
    service.publish_window_retry(&db, &current.terminal_id);
    Ok(())
}

fn payer_has_no_plan(store: &Store, account: &str) -> Result<bool> {
    Ok(store
        .account(account)?
        .is_some_and(|row| row.account.has_no_plan()))
}

fn fail_billing(
    service: &Service,
    store: &mut Store,
    episode: &mut Episode,
    at: i64,
) -> Result<()> {
    duty::finish_failed(
        service,
        store,
        episode,
        &RecoveryEndReason::BillingRoute,
        Vec::new(),
        at,
    )?;
    service.publish_window_retry(store, &episode.terminal_id);
    Ok(())
}

fn current_wait(store: &Store, episode: &Episode) -> Result<Option<Episode>> {
    Ok(store
        .open_episode(&episode.role_id)?
        .filter(|current| current.id == episode.id && current.state == EpisodeState::Waiting))
}

fn eligible(service: &Service, store: &Store, episode: &Episode) -> Result<bool> {
    Ok(!service.window_close_pending()
        && store.person_stop(&episode.role_id)?.is_none()
        && store.window_restore_revision(&episode.role_id)? == Some(episode.revision)
        && store
            .return_stop(&episode.terminal_id, episode.generation)?
            .is_none()
        && store.role(&episode.role_id)?.is_some_and(|role| {
            role.local.is_none()
                && role.removed_at.is_none()
                && role.terminal_id.as_deref() == Some(episode.terminal_id.as_str())
        })
        && store
            .project(&episode.project_id)?
            .is_some_and(|project| project.removed_at.is_none())
        && store
            .terminal(&episode.terminal_id)?
            .is_some_and(|terminal| {
                terminal.generation == episode.generation
                    && terminal.closed_at.is_none()
                    && matches!(terminal.state, State::Exited | State::Lost)
            }))
}

fn proof_since(store: &Store, episode: &Episode, at: i64) -> Result<Option<i64>> {
    let stopped = store
        .generation(&episode.terminal_id, episode.generation)?
        .and_then(|row| row.ended_at);
    let passed_reset = episode.wait_due_at.filter(|reset| *reset <= at);
    Ok(stopped.map(|stopped| stopped.max(passed_reset.unwrap_or(stopped))))
}

impl Service {
    fn window_retry_has_room(
        &self,
        store: &Store,
        episode: &Episode,
        at: i64,
        changed_after: Option<i64>,
    ) -> Result<bool> {
        let Some(id) = episode.account_id.as_deref() else {
            return Ok(false);
        };
        let Some(account) = store.account(id)? else {
            return Ok(false);
        };
        if account.account.has_no_plan()
            || changed_after.is_some_and(|checked| account.changed_at() <= checked)
        {
            return Ok(false);
        }
        let Some(since) = proof_since(store, episode, at)? else {
            return Ok(false);
        };
        let Some(reading) = account.account.limits.as_ref() else {
            return Ok(false);
        };
        Ok(
            self.start_limit_at_restore(&account, at).0 == LimitVerdict::Room
                && crate::agents::standing::room_after_stop(
                    reading,
                    store.limit_evidence_at(id, reading)?,
                    since,
                ),
        )
    }

    /// Revalidate the wait under the launch fence and again before spawn.
    pub(crate) fn window_retry_valid(&self, store: &Store, episode: &Episode) -> Result<bool> {
        let Some(current) = store
            .open_episode(&episode.role_id)?
            .filter(|current| current.id == episode.id)
        else {
            return Ok(false);
        };
        let at = now();
        let relevant = match current.state {
            EpisodeState::Waiting => eligible(self, store, &current)?,
            EpisodeState::Starting => {
                !self.window_close_pending()
                    && store.person_stop(&current.role_id)?.is_none()
                    && store.window_restore_revision(&current.role_id)? == Some(current.revision)
            }
            _ => false,
        };
        Ok(relevant
            && at < current.deadline_at
            && self.window_retry_has_room(store, &current, at, None)?)
    }

    pub(crate) fn publish_window_retry(&self, store: &Store, terminal: &str) {
        if let Ok(Some(row)) = store.terminal(terminal)
            && self.pty.publish_updated(self, store, row).is_err()
        {
            self.trace("window_close.retry_update_failed");
        }
        if let Ok(Some(role_id)) = store.role_id(terminal)
            && let Ok(Some(mut role)) = store.role(&role_id)
        {
            self.pty.live_role_view(store, &mut role);
            let project = Some(role.project_id.clone());
            self.hub
                .publish(SubscriptionData::RoleUpdated { role }, project);
        }
        self.hub
            .publish(SubscriptionData::CoreUpdated(self.status_data()), None);
    }
}

fn close(
    episode: &mut Episode,
    state: EpisodeState,
    reason: RecoveryEndReason,
    at: i64,
) -> HistoryRow {
    episode.state = state;
    episode.closed_at = Some(at);
    episode.due_at = None;
    episode.reason = Some(reason.code().into());
    let kind = if state == EpisodeState::Failed {
        RecoveryHistoryKind::Failed
    } else {
        RecoveryHistoryKind::Cancelled
    };
    let mut history = HistoryRow::of(episode, kind, at);
    history.reason = episode.reason.clone();
    history
}

fn end(
    service: &Service,
    store: &mut Store,
    mut episode: Episode,
    state: EpisodeState,
    reason: RecoveryEndReason,
    at: i64,
) -> Result<()> {
    let history = close(&mut episode, state, reason, at);
    write(store, &episode, &[history])?;
    service.publish_window_retry(store, &episode.terminal_id);
    Ok(())
}

fn write(store: &mut Store, episode: &Episode, history: &[HistoryRow]) -> Result<()> {
    store.apply(&[Change::PutRecovery(RecoveryWrite {
        policy: None,
        episode: Some(episode),
        history,
        mail: None,
    })])
}
