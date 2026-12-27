//! A session that was only brought back with its window (docs/contracts/accounts.md 5.3). Where a key
//! pays for its next turn, or nobody can say who does, no letter and no brief of another agent begins
//! one there until a person writes to the agent or starts it.

use std::sync::{Mutex, atomic::Ordering};

use super::{Running, lifecycle::paid_elsewhere};
use crate::{
    claude::Generation,
    store::{Store, StoreError},
    supervisor::{Service, now},
    wire::accounts::PaidElsewhere,
};

/// Until the settings are read again.
pub(super) const LOOK_AGAIN_MS: i64 = 5_000;

/// Who pays for the next turn there, as last read.
#[derive(Default)]
pub(super) struct Payer(Mutex<Read>);

#[derive(Default)]
struct Read {
    again_at: i64,
    elsewhere: Option<PaidElsewhere>,
}

/// What pays in place of the plan for the session of this generation. Nothing without an account.
fn elsewhere(
    service: &Service,
    store: &Store,
    terminal: &str,
    adapter: &Generation,
) -> Result<Option<PaidElsewhere>, StoreError> {
    let Some(account) = store.claude_account(terminal, adapter.generation)? else {
        return Ok(None);
    };
    let (Some(account), Some(tab)) = (
        store.account(&account.account_id)?,
        store.terminal(terminal)?,
    ) else {
        return Ok(None);
    };
    let session = adapter.binding.session.id.as_deref();
    let cwd = tab.cwd_canonical.as_path();
    Ok(paid_elsewhere(service, &account, session, cwd))
}

/// The same, only for a session that no person has put to work since it was brought back.
pub(super) fn waits_for_a_person(
    service: &Service,
    store: &Store,
    terminal: &str,
    adapter: &Generation,
) -> Option<PaidElsewhere> {
    if !adapter.brought_back {
        return None;
    }
    elsewhere(service, store, terminal, adapter).unwrap_or_else(|_| {
        service.trace("brought_back.read_failed");
        Some(PaidElsewhere::unnamed())
    })
}

/// The same as last read, for a session that is looked at several times a second.
pub(super) fn keeps_letters(
    service: &Service,
    store: &Store,
    terminal: &str,
    process: &Running,
    adapter: &Generation,
) -> Option<PaidElsewhere> {
    if !adapter.brought_back || process.person_wrote() {
        return None;
    }
    let mut read = process.payer.0.lock().expect("payer poisoned");
    let at = now();
    if at >= read.again_at {
        let found = waits_for_a_person(service, store, terminal, adapter);
        if read.elsewhere != found {
            // The row says why.
            process.adapter_dirty.store(true, Ordering::Release);
        }
        read.elsewhere = found;
        read.again_at = at.saturating_add(LOOK_AGAIN_MS);
    }
    read.elsewhere.clone()
}

impl Running {
    /// What kept the letters from this session at the last look.
    pub(super) fn letters_kept(&self) -> Option<PaidElsewhere> {
        if self.person_wrote() {
            return None;
        }
        let read = self.payer.0.lock().expect("payer poisoned");
        read.elsewhere.clone()
    }

    /// Whether a person has written to the agent since this generation began: a line sent in the
    /// tab, or a message in the dialogue.
    pub(super) fn person_wrote(&self) -> bool {
        let runtime = self.managed.lock().expect("managed transport poisoned");
        match runtime.as_ref() {
            Some(runtime) => runtime.person_wrote(),
            None => self.writer.owner_input().submissions > 0,
        }
    }
}
