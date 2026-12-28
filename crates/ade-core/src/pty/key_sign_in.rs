//! A linked key the vendor has refused for a generation.

pub(super) mod codex;

use super::{Manager, Running, brought_back::publish_letters};
use crate::{
    claude::{Generation, KeySignInRefusal},
    store::{Store, StoreError},
    supervisor::Service,
    wire::{
        accounts::{Account, AccountClient},
        agents::{AdapterReportSource, ReportArgs},
        common::{Error, ErrorCode},
        terminals::{KeySignInRefusal as Shown, State, WaitReason, Waits},
    },
};
use serde_json::json;

pub(crate) const REASON: &str = "key_sign_in";

pub(super) fn observe(
    store: &Store,
    process: &Running,
    adapter: &mut Generation,
    report: &ReportArgs,
    at: i64,
    new_prompt: bool,
) -> Result<(), StoreError> {
    if !adapter.uses_owned_key
        || report.source != AdapterReportSource::ClaudeHook
        || report.truncated
    {
        return Ok(());
    }
    let field = |name| report.payload.get(name).and_then(serde_json::Value::as_str);
    let prompt = field("prompt_id").filter(|id| !id.is_empty());
    match report.event.as_deref() {
        Some("StopFailure")
            if report
                .payload
                .get("error")
                .and_then(serde_json::Value::as_str)
                == Some("authentication_failed") =>
        {
            if let Some(account) = store.claude_account(&report.terminal_id, report.generation)? {
                adapter.key_sign_in_mail_turn =
                    failed_mail_turn(store, process, adapter, report, prompt);
                adapter.key_sign_in_refusal = Some(KeySignInRefusal {
                    account_id: account.account_id,
                    at,
                    slot: adapter.owned_key_slot,
                    retry_prompt: None,
                });
                adapter.owned_key_succeeded = false;
            }
        }
        Some("StopFailure") if field("error") == Some("billing_error") => {
            adapter.pending_balance_mail =
                failed_mail_turn(store, process, adapter, report, prompt).map(|turn| (at, turn));
        }
        Some("UserPromptSubmit") if new_prompt => {
            adapter.pending_balance_mail = None;
            if let Some(runtime) = process
                .managed
                .lock()
                .expect("managed transport poisoned")
                .as_mut()
            {
                runtime.note_key_mail_prompt(prompt, field("prompt"));
            }
            if let Some(refusal) = &mut adapter.key_sign_in_refusal {
                refusal.retry_prompt = prompt.filter(|_| at > refusal.at).map(str::to_owned);
            }
        }
        Some("StopFailure" | "Interrupt") => {
            if let Some(refusal) = &mut adapter.key_sign_in_refusal
                && prompt == refusal.retry_prompt.as_deref()
            {
                refusal.retry_prompt = None;
            }
        }
        Some("PostToolUse")
            if prompt.is_some()
                && field("agent_id").is_none()
                && adapter
                    .key_sign_in_refusal
                    .as_ref()
                    .is_some_and(|refusal| prompt == refusal.retry_prompt.as_deref()) =>
        {
            adapter.owned_key_succeeded = true;
            adapter.key_sign_in_refusal = None;
        }
        Some("Stop") => {
            adapter.owned_key_succeeded = true;
            adapter.key_sign_in_refusal = None;
        }
        _ => {}
    }
    Ok(())
}

fn failed_mail_turn(
    store: &Store,
    process: &Running,
    adapter: &Generation,
    report: &ReportArgs,
    prompt: Option<&str>,
) -> Option<uuid::Uuid> {
    prompt
        .and_then(|prompt| {
            process
                .managed
                .lock()
                .expect("managed transport poisoned")
                .as_ref()?
                .refused_key_mail(prompt)
        })
        .filter(|(_, letter)| {
            store
                .mail_waits_for_retry(
                    &letter.to_string(),
                    &adapter.binding.role_id,
                    &report.terminal_id,
                    report.generation,
                )
                .unwrap_or(false)
        })
        .map(|(turn, _)| turn)
}

fn still_refused(store: &Store, refusal: &KeySignInRefusal) -> Result<bool, StoreError> {
    let Some(key) = store
        .account(&refusal.account_id)?
        .and_then(|row| row.account.key)
        .filter(|key| key.slot.is_some())
    else {
        return Ok(true);
    };
    let old_cached_key = refusal.slot.is_some_and(|slot| Some(slot) != key.slot)
        && key.replaced_at.is_some_and(|at| at < refusal.at);
    let repaired = old_cached_key
        || key.replaced_at.is_some_and(|at| at > refusal.at)
        || key.check_accepted_at.is_some()
            && key.check_requested_at.is_some_and(|at| at > refusal.at);
    Ok(!repaired)
}

pub(super) fn held(store: &Store, adapter: &Generation) -> bool {
    adapter
        .key_sign_in_refusal
        .as_ref()
        .is_some_and(|refusal| still_refused(store, refusal).unwrap_or(true))
}

pub(crate) fn wait(store: &Store, adapter: &Generation) -> Option<Waits> {
    let refusal = adapter
        .key_sign_in_refusal
        .as_ref()
        .filter(|_| held(store, adapter))?;
    Some(Waits {
        id: format!("key_sign_in:{}:{}", adapter.generation, refusal.at),
        reason: WaitReason::KeySignIn,
        since: crate::supervisor::timestamp(refusal.at),
        obstacle: None,
        paid_elsewhere: None,
        by_room: false,
    })
}

pub(crate) fn claim_notice(
    store: &Store,
    terminal: &str,
    generation: u64,
    wait_id: &str,
) -> Result<Option<Account>, StoreError> {
    let Some(tab) = store.terminal(terminal)? else {
        return Ok(None);
    };
    if tab.state != State::Running || tab.generation != generation {
        return Ok(None);
    }
    let Some(adapter) = store.claude_generation(terminal, generation)? else {
        return Ok(None);
    };
    if !wait(store, &adapter).is_some_and(|current| current.id == wait_id) {
        return Ok(None);
    }
    let Some(refusal) = adapter.key_sign_in_refusal else {
        return Ok(None);
    };
    let Some(row) = store.account(&refusal.account_id)? else {
        return Ok(None);
    };
    let Some(slot) = row.account.key.as_ref().and_then(|key| key.slot) else {
        return Ok(None);
    };
    if refusal
        .slot
        .is_some_and(|refused_slot| refused_slot != slot)
    {
        return Ok(None);
    }
    Ok(store
        .claim_key_sign_in_notice(&refusal.account_id, slot)?
        .then_some(row.account))
}

/// The last unresolved refusal in the same account's continuation. An unproven manual retry
/// can end without another hook. A successful turn or a different account ends that history.
fn previous_refusal(
    store: &Store,
    terminal: &str,
    generation: u64,
    account_id: &str,
) -> Result<Option<KeySignInRefusal>, StoreError> {
    for n in (1..=generation).rev() {
        let Some(binding) = store.claude_account(terminal, n)? else {
            break;
        };
        if binding.account_id != account_id
            || !matches!(
                binding.client,
                AccountClient::ClaudeCode | AccountClient::Codex
            )
        {
            break;
        }
        let Some(adapter) = store.claude_generation(terminal, n)? else {
            break;
        };
        if let Some(refusal) = adapter.key_sign_in_refusal {
            return Ok(Some(refusal));
        }
        if adapter.owned_key_succeeded || !adapter.uses_owned_key {
            break;
        }
    }
    Ok(None)
}

pub(in crate::pty) fn unattended_refused(
    store: &Store,
    terminal: &str,
    generation: u64,
    account_id: &str,
) -> Result<bool, StoreError> {
    match previous_refusal(store, terminal, generation, account_id)? {
        Some(refusal) => still_refused(store, &refusal),
        None => Ok(false),
    }
}

pub(super) fn shown(
    store: &Store,
    terminal: &str,
    adapter: &Generation,
    state: State,
) -> Result<Option<Shown>, StoreError> {
    let account_id = match state {
        State::Running if held(store, adapter) => adapter
            .key_sign_in_refusal
            .as_ref()
            .map(|reason| reason.account_id.clone()),
        State::Exited | State::Lost => {
            if let Some(binding) = store.claude_account(terminal, adapter.generation)?
                && matches!(
                    binding.client,
                    AccountClient::ClaudeCode | AccountClient::Codex
                )
                && unattended_refused(store, terminal, adapter.generation, &binding.account_id)?
            {
                Some(binding.account_id)
            } else {
                None
            }
        }
        _ => None,
    };
    Ok(account_id.map(|account_id| Shown { account_id }))
}

pub(in crate::pty) fn refusal(account_id: &str, client: AccountClient) -> Error<ErrorCode> {
    super::error(
        ErrorCode::AccountUnusable,
        if client == AccountClient::Codex {
            "Codex could not sign in with the API key"
        } else {
            "Claude Code could not sign in with the API key"
        },
        false,
        json!({"account_id": account_id, "reason": REASON}),
    )
}

pub(super) fn changed(service: &Service, store: &Store, process: &Running, adapter: &Generation) {
    process.adapter_dirty.store(true, super::Ordering::Release);
    publish_letters(service, store, &adapter.binding.role_id);
    service.mail.waits.changed.notify_waiters();
}

impl Manager {
    pub(crate) fn linked_key_holds(&self, store: &Store, tab: (&str, u64)) -> bool {
        match store.claude_generation(tab.0, tab.1) {
            Ok(Some(adapter)) => super::brought_back::linked_key_kept(store, &adapter).is_some(),
            Ok(None) => false,
            Err(_) => true,
        }
    }

    /// Publish the tab and mail changes and reconsider unattended recovery after commit.
    pub(crate) fn owned_key_repaired(&self, service: &Service, store: &mut Store, id: &str) {
        if crate::supervisor::duty::look_again_waiting(store, |_, episode| {
            matches!(
                episode.wait_reason.as_deref(),
                Some(REASON | super::key_balance::REASON)
            ) && episode.account_id.as_deref() == Some(id)
        })
        .is_err()
        {
            service.trace("key_sign_in.recovery_update_failed");
        }
        let rows = store.terminals(None, false).unwrap_or_else(|_| {
            service.trace("key_sign_in.terminals_read_failed");
            Vec::new()
        });
        for row in rows {
            let binding = store.claude_account(&row.id, row.generation);
            if !binding.is_ok_and(|binding| binding.is_some_and(|binding| binding.account_id == id))
            {
                continue;
            }
            match row.state {
                State::Running => {
                    if let Ok(Some(adapter)) = store.claude_generation(&row.id, row.generation)
                        && (adapter.key_sign_in_refusal.is_some()
                            || adapter.key_balance_refusal.is_some())
                        && super::brought_back::linked_key_kept(store, &adapter).is_none()
                    {
                        let _ = self.publish_updated(service, store, row);
                        publish_letters(service, store, &adapter.binding.role_id);
                    }
                }
                State::Exited | State::Lost => {
                    let repaired_sign_in = previous_refusal(store, &row.id, row.generation, id)
                        .is_ok_and(|refusal| {
                            refusal.is_some_and(|refusal| {
                                still_refused(store, &refusal).is_ok_and(|held| !held)
                            })
                        });
                    let repaired_balance = store
                        .claude_generation(&row.id, row.generation)
                        .is_ok_and(|adapter| {
                            adapter.is_some_and(|adapter| {
                                adapter.key_balance_refusal.is_some()
                                    && super::key_balance::active(store, &adapter).is_none()
                            })
                        });
                    if repaired_sign_in || repaired_balance {
                        let _ = self.publish_updated(service, store, row);
                    }
                }
                _ => {}
            }
        }
        self.wait_changed.notify_waiters();
        service.mail.waits.changed.notify_waiters();
    }
}
