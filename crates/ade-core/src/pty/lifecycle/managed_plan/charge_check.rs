//! Read-only move notices for subscriptions blocked by extra charges.

use super::{
    AccountClient, AccountKind, AccountOverage, AccountRecord, BillingCheck, Decision,
    ExtraChargeSource, Path, Payer, Result, Service, SignInState, Store, billing_environment,
    charge_read_gates, json, pick, store_failure,
};

pub(super) const FIELD: &str = "move_charge_check";

/// Check whether the account could pay by subscription if extra charges were ruled out.
pub(super) fn could_pay_by_plan(
    service: &Service,
    mut row: AccountRecord,
    cwd: &Path,
) -> Result<bool> {
    let client = row.account.client;
    row.account.overage = AccountOverage::None;
    let env = billing_environment(service, client)?;
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: client == AccountClient::Codex,
    };
    Ok(service.move_billing_verified(&row, cwd, billing))
}

pub(super) fn offer(
    service: &Service,
    store: &Store,
    (project, cwd): (&str, &Path),
    decision: &Decision,
    at: i64,
) -> Result<Option<serde_json::Value>> {
    if !matches!(decision.outcome, pick::Outcome::Refused { code, .. } if code != super::PAUSED) {
        return Ok(None);
    }
    for candidate in &decision.candidates {
        let Some(id) = candidate.account_id.as_deref() else {
            continue;
        };
        let Some(remaining) = remaining_if_only_metered(candidate, at) else {
            continue;
        };
        let Some(row) = store.account(id).map_err(store_failure)? else {
            continue;
        };
        if row.account.overage == AccountOverage::Unknown
            && charge_read_gates(service, store, &row, project)? == Some(false)
            && could_pay_by_plan(service, row, cwd)?
        {
            return Ok(Some(
                json!({"account_id": id, "remaining_percent": remaining}),
            ));
        }
    }
    Ok(None)
}

/// A measured candidate which all the other checks would allow.
fn remaining_if_only_metered(candidate: &pick::Candidate, at: i64) -> Option<f64> {
    let [blocker] = candidate.blockers.as_slice() else {
        return None;
    };
    if blocker.reason != "metered" {
        return None;
    }
    // The picker has already scoped these windows to the candidate's model.
    candidate
        .windows
        .iter()
        .filter(|window| window.resets_at.is_none_or(|reset| reset > at))
        .filter_map(|window| window.used_percent)
        .reduce(f64::max)
        .filter(|used| (0.0..100.0).contains(used))
        .map(|used| 100.0 - used)
}

/// Certify the amount on a skipped subscription only when its known charge alone bars the move.
pub(super) fn known_charge_remaining(
    service: &Service,
    store: &Store,
    cwd: &Path,
    candidate: &pick::Candidate,
    id: &str,
    at: i64,
) -> Result<Option<f64>> {
    let Some(remaining) = remaining_if_only_metered(candidate, at) else {
        return Ok(None);
    };
    let Some(row) = store.account(id).map_err(store_failure)? else {
        return Ok(None);
    };
    let account = &row.account;
    let known = account.extra_charges.as_ref().is_some_and(|charges| {
        charges.source == Some(ExtraChargeSource::Person) || charges.checked_at.is_some()
    });
    if !known
        || account.kind != AccountKind::Subscription
        || account.overage != AccountOverage::Possible
        || account.payer() != Payer::Plan
        || account.sign_in.state != SignInState::SignedIn
        || !could_pay_by_plan(service, row, cwd)?
    {
        return Ok(None);
    }
    Ok(Some(remaining))
}
