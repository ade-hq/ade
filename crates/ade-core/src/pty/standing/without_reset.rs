//! The account-level quota read for roles waiting at a limit with no reset date.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crate::{
    store::{StoreError, UNDATED_LIMIT_HANDOFF_MS},
    supervisor::{Service, now},
};

use super::{super::lifecycle::undated_move, SharedStore};

pub(super) fn look(
    service: &Arc<Service>,
    store: &SharedStore,
    at: i64,
) -> Result<BTreeSet<String>, StoreError> {
    #[cfg(test)]
    let trace = std::env::var_os("ADE_1061_TRACE").is_some();
    let (accounts, due, moves) = {
        let store = store.lock().expect("store poisoned");
        let mut waiting = BTreeMap::<_, Vec<_>>::new();
        let mut held_accounts = BTreeSet::new();
        let mut accounts = BTreeSet::new();
        for wait in store.undated_limit_waits()? {
            held_accounts.insert(wait.account.clone());
            if let Some(tab) = store.terminal(&wait.terminal)?
                && undated_move::waits_with_reset_off(&store, &tab, &wait)?
            {
                // Keep the account's saved slot and suppress ordinary quota reads too.
                accounts.insert(wait.account);
                continue;
            }
            waiting.entry(wait.account.clone()).or_default().push(wait);
        }
        #[cfg(test)]
        if trace {
            eprintln!(
                "undated scheduler at={at} waiting_accounts={} held_accounts={}",
                waiting.len(),
                held_accounts.len()
            );
        }
        for account in store.undated_limit_accounts()? {
            if !held_accounts.contains(&account) {
                store.clear_undated_limit_account(&account)?;
            }
        }
        let mut due = Vec::new();
        let mut moves = Vec::new();
        for (account, waits) in waiting {
            let first = &waits[0];
            let Some(record) = store.account(&account)? else {
                continue;
            };
            let reader = record.reads_undated_limits();
            let claude = record.account.client == crate::wire::accounts::AccountClient::ClaudeCode;
            let since = claude.then(|| waits.last().expect("account has a waiter").since);
            if claude {
                accounts.insert(account.clone());
            }
            let cooling = if let Some(since) = since.filter(|_| reader) {
                service
                    .accounts
                    .limits
                    .undated_read_cooling(&store, &account, since, now())?
            } else {
                false
            };
            #[cfg(test)]
            if trace {
                eprintln!(
                    "undated scheduler account={account} at={at} now={} since={} latest={since:?} reader={reader} cooling={cooling} last_asked={:?} next_read={:?}",
                    now(),
                    first.since,
                    store.limits_asked_at(&account),
                    store.undated_limit_due(&account)
                );
            }
            if at.saturating_sub(first.since) < UNDATED_LIMIT_HANDOFF_MS {
                if let Some(since) = since.filter(|_| reader) {
                    // A due slot survives the reader's cooldown, even if the preceding question
                    // began a little after its own slot.
                    if !cooling && store.claim_early_undated_read(&account, first.since, at)? {
                        due.push((account, None, true, Some(since)));
                    }
                }
                continue;
            }
            accounts.insert(account.clone());
            let mut at_target_reset = false;
            if claude {
                for stop in &waits {
                    if at.saturating_sub(stop.since) >= UNDATED_LIMIT_HANDOFF_MS
                        && undated_move::may_check(&store, stop)?
                        && let Some((claim, by_target_reset)) =
                            store.claim_undated_move(stop, at, cooling)?
                    {
                        at_target_reset |= by_target_reset;
                        moves.push((stop.clone(), claim));
                    }
                }
            }
            let next = reader.then(|| at.saturating_add(UNDATED_LIMIT_HANDOFF_MS));
            let Some(notify) = store.claim_undated_limit_read(&account, at, next)? else {
                // A named target reset can fall between the ordinary account reads. The role
                // claims above share this one source check before any successor is considered.
                if reader && at_target_reset {
                    due.push((account, None, true, since));
                }
                continue;
            };
            let notice = if notify {
                let untold = store.undated_handoff_recipients(&account, &waits)?;
                for wait in &waits {
                    if let Some(row) = store.terminal(&wait.terminal)? {
                        let _ = service.pty.publish_updated(service, &store, row);
                    }
                }
                if let Some(first) = untold.first() {
                    let single = if untold.len() == 1 {
                        store
                            .role_record(&first.role, false)?
                            .zip(store.project(&first.project)?)
                            .map(|(role, project)| (role.shown_title().to_owned(), project.name))
                    } else {
                        None
                    };
                    Some((
                        record.account.client,
                        untold.len(),
                        single,
                        first.terminal.clone(),
                        first.project.clone(),
                    ))
                } else {
                    None
                }
            } else {
                None
            };
            due.push((account, notice, reader, since));
        }
        (accounts, due, moves)
    };
    for (account, notice, reader, since) in due {
        if let Some((client, count, single, terminal, project)) = notice {
            service.notifications.recovery_waiting_for_reset(
                service,
                client,
                reader,
                count,
                single
                    .as_ref()
                    .map(|(agent, project)| (agent.as_str(), project.as_str())),
                (&terminal, &project),
            );
        }
        // This asks for quota only. Any continuation still goes through the usual gates.
        if reader {
            let reply = if let Some(since) = since {
                service.read_limits_after_stop(&account, since)
            } else {
                service.read_limits_beside_session(&account)
            };
            #[cfg(test)]
            if trace {
                let verdict = reply
                    .as_ref()
                    .map(|answer| answer.reading.as_ref().map(|reading| reading.verdict));
                eprintln!(
                    "undated scheduler read account={account} since={since:?} at={at} now={} verdict={:?}",
                    now(),
                    verdict.map_err(|error| error.code)
                );
            }
            drop(reply);
        }
    }
    for (stop, claim) in moves {
        if undated_move::attempt(service, store, &stop, claim, at).is_err() {
            service.trace("account.undated_move_check_failed");
        }
    }
    Ok(accounts)
}
