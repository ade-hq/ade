//! Human-confirmed Codex reset attempts. IPC exposure belongs to the contract join.

use serde_json::json;
use uuid::Uuid;

use super::{
    Result, codex,
    codex::reset::{Grant, Outcome},
    detection, get,
    limits::used,
    store_error, versions,
};
use crate::{
    ipc::{Fault, error, internal},
    pty::{GateScope, lifecycle::managed_plan::is_person},
    store::{AccountRecord, Store, StoreError, reset_attempts::Attempt},
    supervisor::{Service, now},
    wire::{
        accounts::{AccountClient, AccountKind, AccountLimitWindow, LimitSource, ReadLimitsResult},
        common::{Error, ErrorCode, Principal},
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Coverage {
    Monthly,
    Weekly,
    FiveHourAndWeekly,
}

pub(super) struct Preview {
    account_id: String,
    usage_account_id: String,
    pub(super) grant: Grant,
    pub(super) coverage: Coverage,
    pub(super) windows: Vec<AccountLimitWindow>,
}

pub(super) enum Offer {
    Available(Preview),
    Pending(Uuid),
    Unavailable(UnavailableReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UnavailableReason {
    NoReset,
    NoAnswer,
    NotOffered,
}

pub(super) struct ResetResult {
    pub(super) operation_id: Uuid,
    pub(super) outcome: Outcome,
    pub(super) reading: Option<ReadLimitsResult>,
}

impl Service {
    pub(super) fn codex_reset_offer(&self, principal: &Principal, id: &str) -> Result<Offer> {
        require_person(principal)?;
        require_storage()?;
        let lock = self.accounts.limits.probe_lock(id);
        let _probe = lock.lock().expect("account probe poisoned");
        let row = match self.codex_reset_account(id)? {
            Ok(row) => row,
            Err(reason) => return Ok(Offer::Unavailable(reason)),
        };
        let Some(answer) = self.read_codex_reset_account(&row) else {
            return Ok(Offer::Unavailable(UnavailableReason::NoAnswer));
        };
        let store = self.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        self.require_same_codex_account(&store, &row)?;
        reconcile(&store, &answer).map_err(store_error)?;
        if personal_coverage(&answer).is_none() {
            let reason = match answer.plan_type.as_deref() {
                None | Some("unknown") => UnavailableReason::NoAnswer,
                Some(plan) if plan.trim().is_empty() => UnavailableReason::NoAnswer,
                Some(_) => UnavailableReason::NotOffered,
            };
            return Ok(Offer::Unavailable(reason));
        }
        if let Some(usage_id) = answer.usage_account_id.as_deref()
            && let Some(pending) = store.pending_codex_reset(usage_id).map_err(store_error)?
        {
            return Ok(Offer::Pending(pending.operation_id));
        }
        if let Some(preview) = preview(&row, &answer) {
            return Ok(Offer::Available(preview));
        }
        let reason = if answer
            .reset_grants
            .is_some_and(|summary| summary.available_count == 0)
        {
            UnavailableReason::NoReset
        } else {
            UnavailableReason::NoAnswer
        };
        Ok(Offer::Unavailable(reason))
    }

    pub(super) fn confirm_codex_reset(
        &self,
        principal: &Principal,
        operation_id: Uuid,
        reviewed: &Preview,
    ) -> Result<ResetResult> {
        require_person(principal)?;
        require_storage()?;
        let lock = self.accounts.limits.probe_lock(&reviewed.account_id);
        let probe = lock.lock().expect("account probe poisoned");
        let handle = self.store_handle().ok_or_else(internal)?;
        {
            let store = handle.lock().expect("store poisoned");
            if let Some(existing) = store
                .codex_reset_attempt(operation_id)
                .map_err(store_error)?
            {
                if existing.account_id != reviewed.account_id
                    || existing.grant != reviewed.grant
                    || existing.usage_account_id != reviewed.usage_account_id
                {
                    return Err(changed());
                }
                return Ok(attempt_result(&existing, None));
            }
        }
        let row = self
            .codex_reset_account(&reviewed.account_id)?
            .map_err(|_| unavailable())?;
        let answer = self
            .read_codex_reset_account(&row)
            .ok_or_else(unavailable)?;
        let usage_id = answer
            .usage_account_id
            .as_deref()
            .filter(|usage_id| *usage_id == reviewed.usage_account_id.as_str())
            .ok_or_else(changed)?;
        let attempt = {
            let store = handle.lock().expect("store poisoned");
            self.require_same_codex_account(&store, &row)?;
            if let Some(pending) = store.pending_codex_reset(usage_id).map_err(store_error)? {
                reconcile(&store, &answer).map_err(store_error)?;
                let saved = store
                    .codex_reset_attempt(pending.operation_id)
                    .map_err(store_error)?;
                return Ok(attempt_result(saved.as_ref().unwrap_or(&pending), None));
            }
            if !preview(&row, &answer).is_some_and(|fresh| confirmation_matches(reviewed, &fresh)) {
                return Err(changed());
            }
            let attempt = Attempt {
                operation_id,
                account_id: row.account.id.clone(),
                usage_account_id: reviewed.usage_account_id.clone(),
                grant: reviewed.grant.clone(),
                key: Uuid::now_v7(),
                outcome: None,
            };
            let _phone = self.lan.fence.pass(principal).map_err(|_| revoked())?;
            if !store.admit_codex_reset(&attempt).map_err(store_error)? {
                return Err(changed());
            }
            attempt
        };
        let result = self.send_codex_reset(&row, &attempt, false);
        drop(probe);
        self.check_after_codex_reset(&row, &result);
        result
    }

    pub(super) fn retry_codex_reset(
        &self,
        principal: &Principal,
        id: &str,
        operation_id: Uuid,
    ) -> Result<ResetResult> {
        require_person(principal)?;
        require_storage()?;
        let lock = self.accounts.limits.probe_lock(id);
        let probe = lock.lock().expect("account probe poisoned");
        let handle = self.store_handle().ok_or_else(internal)?;
        let attempt = handle
            .lock()
            .expect("store poisoned")
            .codex_reset_attempt(operation_id)
            .map_err(store_error)?
            .ok_or_else(unavailable)?;
        let from_origin = attempt.account_id == id;
        if from_origin && attempt.outcome.is_some() {
            return Ok(attempt_result(&attempt, None));
        }
        let unread = || {
            if from_origin {
                Ok(attempt_result(&attempt, None))
            } else {
                Err(unavailable())
            }
        };
        let Ok(Ok(row)) = self.codex_reset_account(id) else {
            return unread();
        };
        let quota_scope = reset_quota_scope(&handle.lock().expect("store poisoned"), &row);
        let asked_at = now();
        let Some(answer) = self.read_codex_reset_account(&row) else {
            return unread();
        };
        let attempt = {
            let mut store = handle.lock().expect("store poisoned");
            let current = self.require_same_codex_account(&store, &row)?;
            let attempt = store
                .codex_reset_attempt(operation_id)
                .map_err(store_error)?
                .ok_or_else(unavailable)?;
            if !same_usage_account(&answer, &attempt) {
                return Err(changed());
            }
            if attempt.outcome.is_some() {
                return Ok(attempt_result(&attempt, None));
            }
            let Some(inventory) = &answer.reset_inventory else {
                return Ok(attempt_result(&attempt, None));
            };
            if let Some(outcome) = inventory.absent_outcome(&attempt.grant) {
                store
                    .settle_codex_reset(operation_id, outcome)
                    .map_err(store_error)?;
                let mut settled = attempt;
                settled.outcome = Some(outcome);
                let reading = self
                    .record_after_codex_reset(&mut store, current, answer, asked_at, quota_scope)
                    .ok()
                    .flatten();
                let result = Ok(attempt_result(&settled, reading));
                drop(store);
                drop(probe);
                self.check_after_codex_reset(&row, &result);
                return result;
            }
            if personal_coverage(&answer).is_none()
                || !inventory.contains(&attempt.grant, now().div_euclid(1000))
            {
                return Ok(attempt_result(&attempt, None));
            }
            // First confirmation durably admitted this grant and key under the phone fence.
            let _phone = self.lan.fence.pass(principal).map_err(|_| revoked())?;
            attempt
        };
        let result = self.send_codex_reset(&row, &attempt, true);
        drop(probe);
        self.check_after_codex_reset(&row, &result);
        result
    }

    fn codex_reset_account(
        &self,
        id: &str,
    ) -> Result<std::result::Result<AccountRecord, UnavailableReason>> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        let row = get(&store, id)?;
        drop(store);
        if row.account.client != AccountClient::Codex
            || row.account.kind != AccountKind::Subscription
            || row.account.has_no_plan()
        {
            return Ok(Err(UnavailableReason::NotOffered));
        }
        self.require_account_home(&row)?;
        let Ok(environment) = self.platform.shells.base_environment(false) else {
            return Ok(Err(UnavailableReason::NoAnswer));
        };
        let Some(program) =
            detection::program(&self.platform, AccountClient::Codex, &environment.env)
        else {
            return Ok(Err(UnavailableReason::NoAnswer));
        };
        let Some(version) = versions::verified_program(
            self,
            AccountClient::Codex,
            program,
            &environment.env,
            self.accounts.vendor_timeout,
        ) else {
            return Ok(Err(UnavailableReason::NoAnswer));
        };
        let mut parts = version.split('.').map(str::parse::<u32>);
        let (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Ok(Err(UnavailableReason::NoAnswer));
        };
        if (major, minor, patch) < (0, 180, 0) {
            return Ok(Err(UnavailableReason::NotOffered));
        }
        Ok(Ok(row))
    }

    fn read_codex_reset_account(&self, row: &AccountRecord) -> Option<codex::Reading> {
        let _read = self.begin_codex_quota_read().ok()?;
        codex::read_report(self, row, None).ok()?.0
    }

    fn require_same_codex_account(
        &self,
        store: &Store,
        row: &AccountRecord,
    ) -> Result<AccountRecord> {
        let current = get(store, &row.account.id)?;
        self.require_account_home(&current)?;
        if !same_account(row, &current) {
            return Err(changed());
        }
        Ok(current)
    }

    fn send_codex_reset(
        &self,
        row: &AccountRecord,
        attempt: &Attempt,
        is_retry: bool,
    ) -> Result<ResetResult> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut outcome = codex::reset::consume(
            &self.platform,
            row,
            self.accounts.vendor_timeout,
            &attempt.grant.id,
            attempt.key,
        );
        let possibly_sent = outcome != Outcome::NotSent;
        if is_retry && outcome == Outcome::NotSent {
            outcome = Outcome::Unconfirmed;
        }
        if outcome != Outcome::Unconfirmed
            && handle
                .lock()
                .expect("store poisoned")
                .settle_codex_reset(attempt.operation_id, outcome)
                .is_err()
        {
            outcome = Outcome::Unconfirmed;
        }
        let quota_scope = reset_quota_scope(&handle.lock().expect("store poisoned"), row);
        let asked_at = now();
        let answer = possibly_sent
            .then(|| self.read_codex_reset_account(row))
            .flatten();
        let mut store = handle.lock().expect("store poisoned");
        let reading = if let Some(answer) = answer
            && same_usage_account(&answer, attempt)
            && let Ok(current) = self.require_same_codex_account(&store, row)
        {
            self.record_after_codex_reset(&mut store, current, answer, asked_at, quota_scope)
                .ok()
                .flatten()
        } else {
            None
        };
        let settled = store
            .codex_reset_attempt(attempt.operation_id)
            .ok()
            .flatten();
        Ok(ResetResult {
            operation_id: attempt.operation_id,
            outcome: settled.and_then(|saved| saved.outcome).unwrap_or(outcome),
            reading,
        })
    }

    fn record_after_codex_reset(
        &self,
        store: &mut Store,
        row: AccountRecord,
        answer: codex::Reading,
        asked_at: i64,
        quota_scope: Option<u64>,
    ) -> Result<Option<ReadLimitsResult>> {
        if !store.codex_quota_scope_matches(&row, quota_scope) {
            reconcile(store, &answer).map_err(store_error)?;
            return Ok(None);
        }
        let answer = self.record_codex_limit_answer(
            store,
            row,
            LimitSource::CodexAppServer,
            (Some(answer), false),
            asked_at,
            true,
        )?;
        Ok(answer.observed.then_some(answer.result))
    }

    fn check_after_codex_reset(&self, row: &AccountRecord, result: &Result<ResetResult>) {
        if result.as_ref().is_ok_and(|result| {
            result
                .reading
                .as_ref()
                .and_then(|answer| answer.reading.as_ref())
                .is_some_and(|reading| !reading.incomplete && !reading.windows.is_empty())
        }) && let Some(service) = self.self_weak.get().and_then(std::sync::Weak::upgrade)
        {
            self.pty
                .check_gates(&service, GateScope::Account(row.account.id.clone()));
        }
    }
}

pub(super) fn same_account(before: &AccountRecord, after: &AccountRecord) -> bool {
    before.file_id == after.file_id
        && before.canonical == after.canonical
        && before.account.client == after.account.client
        && before.account.kind == after.account.kind
        && before.account.sign_in == after.account.sign_in
}

fn reset_quota_scope(store: &Store, row: &AccountRecord) -> Option<u64> {
    let current = store.account(&row.account.id).ok().flatten()?;
    if !same_account(row, &current) {
        return None;
    }
    store.codex_quota_scope(&current)
}

pub(super) fn reconcile(
    store: &Store,
    answer: &codex::Reading,
) -> std::result::Result<(), StoreError> {
    if Store::has_codex_reset_attempts()
        && let Some(usage_id) = answer.usage_account_id.as_deref()
        && let Some(inventory) = &answer.reset_inventory
        && let Some(attempt) = store.pending_codex_reset(usage_id)?
        && let Some(outcome) = inventory.absent_outcome(&attempt.grant)
    {
        store.settle_codex_reset(attempt.operation_id, outcome)?;
    }
    Ok(())
}

fn same_usage_account(answer: &codex::Reading, attempt: &Attempt) -> bool {
    answer.usage_account_id.as_deref() == Some(attempt.usage_account_id.as_str())
}

fn personal_coverage(answer: &codex::Reading) -> Option<(Coverage, &'static [u64])> {
    Some(match answer.plan_type.as_deref()? {
        "go" => (Coverage::Monthly, &[43_200]),
        "plus" => (Coverage::FiveHourAndWeekly, &[300, 10_080]),
        "pro" | "prolite" | "promax" => (Coverage::Weekly, &[10_080]),
        _ => return None,
    })
}

fn preview(row: &AccountRecord, answer: &codex::Reading) -> Option<Preview> {
    let (coverage, durations) = personal_coverage(answer)?;
    let grant = answer
        .reset_inventory
        .as_ref()?
        .candidate(now().div_euclid(1000))?;
    let windows = answer
        .windows
        .iter()
        .filter(|window| {
            window.name.starts_with("codex.")
                && window
                    .window_minutes
                    .is_some_and(|minutes| durations.contains(&minutes))
        })
        .cloned()
        .collect();
    Some(Preview {
        account_id: row.account.id.clone(),
        usage_account_id: answer.usage_account_id.clone()?,
        grant: grant.clone(),
        coverage,
        windows,
    })
}

fn confirmation_matches(reviewed: &Preview, fresh: &Preview) -> bool {
    reviewed.account_id == fresh.account_id
        && reviewed.usage_account_id == fresh.usage_account_id
        && reviewed.grant == fresh.grant
        && reviewed.coverage == fresh.coverage
        && !reviewed.windows.iter().any(|before| {
            fresh.windows.iter().any(|after| {
                before.window_minutes == after.window_minutes
                    && used(before)
                        .zip(used(after))
                        .is_some_and(|(before, after)| after < before)
            })
        })
}

fn attempt_result(attempt: &Attempt, reading: Option<ReadLimitsResult>) -> ResetResult {
    ResetResult {
        operation_id: attempt.operation_id,
        outcome: attempt.outcome.unwrap_or(Outcome::Unconfirmed),
        reading,
    }
}

fn require_person(principal: &Principal) -> Result<()> {
    if is_person(principal) {
        Ok(())
    } else {
        Err(error(
            ErrorCode::PermissionDenied,
            "Only the owner can confirm a reset",
            false,
            json!({}),
        ))
    }
}

fn require_storage() -> Result<()> {
    if Store::has_codex_reset_attempts() {
        Ok(())
    } else {
        Err(unavailable())
    }
}

fn unavailable() -> Error<ErrorCode> {
    error(
        ErrorCode::Unsupported,
        "Codex reset unavailable",
        false,
        json!({}),
    )
}

fn changed() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The Codex reset changed. Review it again.",
        false,
        json!({}),
    )
}

fn revoked() -> Error<ErrorCode> {
    Fault::CapabilityRevoked.into_error()
}

#[cfg(test)]
mod tests;
