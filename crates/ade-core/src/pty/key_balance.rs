//! A typed vendor balance refusal belongs to the linked key used by this generation.

use uuid::Uuid;

use crate::{
    claude::{Generation, KeyBalanceRefusal},
    store::{Store, StoreError},
    supervisor::timestamp,
    wire::{
        accounts::{Account, AccountClient, AccountKind},
        terminals::{KeyBalanceKind, KeyBalanceRefusal as Shown, State, WaitReason, Waits},
    },
};

pub(crate) const REASON: &str = "key_balance";

pub(super) fn observe_claude(
    store: &Store,
    terminal: &str,
    adapter: &mut Generation,
) -> Result<(), StoreError> {
    if adapter.binding.client != AccountClient::ClaudeCode
        || !adapter.uses_owned_key
        || adapter.binding.session.verification
            != crate::wire::agents::AdapterVerification::Verified
    {
        return Ok(());
    }
    let Some(at) = adapter
        .turn
        .end
        .as_ref()
        .filter(|end| {
            end.code.as_deref() == Some("billing_error")
                && adapter
                    .key_balance_refusal
                    .as_ref()
                    .is_none_or(|last| last.at < end.at)
        })
        .map(|end| end.at)
    else {
        return Ok(());
    };
    if adapter.claude_billing_failure() {
        record(store, terminal, adapter, at, KeyBalanceKind::Balance)?;
    }
    Ok(())
}

pub(super) fn record(
    store: &Store,
    terminal: &str,
    adapter: &mut Generation,
    at: i64,
    kind: KeyBalanceKind,
) -> Result<(), StoreError> {
    if !adapter.uses_owned_key
        || adapter.stopped_by_person
        || adapter
            .key_balance_refusal
            .as_ref()
            .is_some_and(|refusal| at <= refusal.at)
    {
        return Ok(());
    }
    let Some(binding) = store.claude_account(terminal, adapter.generation)? else {
        return Ok(());
    };
    let Some(account) = store.account(&binding.account_id)? else {
        return Ok(());
    };
    if account.account.kind != AccountKind::ApiKey {
        return Ok(());
    }
    let Some(slot) = account.account.key.as_ref().and_then(|key| key.slot) else {
        return Ok(());
    };
    // A late report cannot put a refusal on a replacement key.
    if adapter.owned_key_slot == Some(slot)
        && adapter
            .owned_key_handed_at
            .is_some_and(|handed| handed <= at)
    {
        store.note_key_balance_refusal(&binding.account_id, slot, at)?;
        adapter.key_balance_refusal = Some(KeyBalanceRefusal {
            account_id: binding.account_id,
            slot,
            kind,
            at,
            continued: false,
            mail_turn: adapter
                .pending_balance_mail
                .take()
                .filter(|(failed, _)| *failed == at)
                .map(|(_, turn)| turn),
        });
        adapter.settle_key_balance_limit(at);
    }
    Ok(())
}

/// A completed turn proves this account can pay again. Use the start of the turn
/// so an answer already in flight when the refusal arrived cannot clear it.
pub(super) fn succeeded(
    store: &Store,
    terminal: &str,
    adapter: &mut Generation,
    started: i64,
    ended: i64,
) -> Result<(), StoreError> {
    if !adapter.uses_owned_key
        || adapter.stopped_by_person
        || adapter
            .owned_key_handed_at
            .is_none_or(|handed| handed > ended)
    {
        return Ok(());
    }
    let Some(slot) = adapter.owned_key_slot else {
        return Ok(());
    };
    let Some(binding) = store.claude_account(terminal, adapter.generation)? else {
        return Ok(());
    };
    if current_slot(store, &binding.account_id)? != Some(slot) {
        return Ok(());
    }
    store.clear_key_balance_notice(&binding.account_id, slot, started)?;
    if let Some(refusal) = &mut adapter.key_balance_refusal
        && refusal.account_id == binding.account_id
        && refusal.slot == slot
        && refusal.at < started
    {
        refusal.continued = true;
    }
    Ok(())
}

fn current_slot(store: &Store, account: &str) -> Result<Option<Uuid>, StoreError> {
    Ok(store
        .account(account)?
        .and_then(|row| row.account.key)
        .and_then(|key| key.slot))
}

pub(crate) fn active<'a>(store: &Store, adapter: &'a Generation) -> Option<&'a KeyBalanceRefusal> {
    adapter.key_balance_refusal.as_ref().filter(|refusal| {
        !refusal.continued
            && current_slot(store, &refusal.account_id)
                .map(|slot| slot.is_none_or(|slot| slot == refusal.slot))
                .unwrap_or(true)
    })
}

pub(super) fn unattended_refused(
    store: &Store,
    terminal: &str,
    generation: u64,
    account: &str,
) -> Result<bool, StoreError> {
    Ok(store
        .claude_generation(terminal, generation)?
        .as_ref()
        .and_then(|adapter| active(store, adapter))
        .is_some_and(|refusal| refusal.account_id == account))
}

pub(super) fn refusal(account: &str) -> super::Failure {
    super::error(
        super::ErrorCode::AccountUnusable,
        "The API key balance or spending limit is used up",
        false,
        serde_json::json!({"account_id": account, "reason": REASON}),
    )
}

pub(super) fn shown(store: &Store, adapter: &Generation, state: State) -> Option<Shown> {
    if state == State::Closed {
        return None;
    }
    active(store, adapter).map(|refusal| Shown {
        account_id: refusal.account_id.clone(),
        kind: refusal.kind,
    })
}

pub(super) fn wait_id(generation: u64, refusal: &KeyBalanceRefusal) -> String {
    format!("{REASON}:{generation}:{}", refusal.at)
}

pub(crate) fn wait(store: &Store, adapter: &Generation) -> Option<Waits> {
    let refusal = active(store, adapter)?;
    Some(Waits {
        id: wait_id(adapter.generation, refusal),
        reason: WaitReason::KeyBalance,
        since: timestamp(refusal.at),
        obstacle: None,
        paid_elsewhere: None,
        by_room: false,
    })
}

pub(crate) fn claim_notice(
    store: &Store,
    terminal: &str,
    generation: u64,
    id: &str,
) -> Result<Option<(Account, KeyBalanceKind)>, StoreError> {
    let Some(tab) = store.terminal(terminal)? else {
        return Ok(None);
    };
    if tab.generation != generation || tab.state != State::Running {
        return Ok(None);
    }
    let Some(adapter) = store.claude_generation(terminal, generation)? else {
        return Ok(None);
    };
    let Some(refusal) =
        active(store, &adapter).filter(|refusal| wait_id(adapter.generation, refusal) == id)
    else {
        return Ok(None);
    };
    if store.running_move(&adapter.binding.role_id)?.is_some()
        || store
            .unfinished_handover(&adapter.binding.role_id)?
            .is_some()
    {
        return Ok(None);
    }
    let Some(row) = store.account(&refusal.account_id)? else {
        return Ok(None);
    };
    Ok(store
        .claim_key_balance_notice(&refusal.account_id, refusal.slot, refusal.at)?
        .then_some((row.account, refusal.kind)))
}
