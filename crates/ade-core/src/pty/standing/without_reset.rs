//! The account-level quota read for roles waiting at a limit with no reset date.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crate::{
    store::{StoreError, UNDATED_LIMIT_HANDOFF_MS},
    supervisor::Service,
};

use super::SharedStore;

pub(super) fn look(
    service: &Arc<Service>,
    store: &SharedStore,
    at: i64,
) -> Result<BTreeSet<String>, StoreError> {
    let (accounts, due) = {
        let store = store.lock().expect("store poisoned");
        let mut waiting = BTreeMap::<_, Vec<_>>::new();
        for wait in store.undated_limit_waits()? {
            waiting.entry(wait.account.clone()).or_default().push(wait);
        }
        for account in store.undated_limit_accounts()? {
            if !waiting.contains_key(&account) {
                store.clear_undated_limit_account(&account)?;
            }
        }
        let mut accounts = BTreeSet::new();
        let mut due = Vec::new();
        for (account, waits) in waiting {
            let first = &waits[0];
            if at.saturating_sub(first.since) < UNDATED_LIMIT_HANDOFF_MS {
                continue;
            }
            let Some(record) = store.account(&account)? else {
                continue;
            };
            accounts.insert(account.clone());
            let reader = record.reads_undated_limits();
            let next = reader.then(|| at.saturating_add(UNDATED_LIMIT_HANDOFF_MS));
            let Some(notify) = store.claim_undated_limit_read(&account, at, next)? else {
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
            due.push((account, notice, reader));
        }
        (accounts, due)
    };
    for (account, notice, reader) in due {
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
            let _ = service.read_limits_beside_session(&account);
        }
    }
    Ok(accounts)
}
