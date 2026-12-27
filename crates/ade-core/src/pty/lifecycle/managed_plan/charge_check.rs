//! A read-only explanation for a refused pick with a usable, unchecked subscription.

use super::{
    AccountClient, AccountOverage, AccountRecord, BillingCheck, Decision, Path, Result, Service,
    Store, billing_environment, charge_read_gates, json, pick, store_failure,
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
        let [blocker] = candidate.blockers.as_slice() else {
            continue;
        };
        let Some(id) = candidate
            .account_id
            .as_deref()
            .filter(|_| blocker.reason == "metered")
        else {
            continue;
        };
        // The picker has already scoped these windows to the candidate's model.
        let used = candidate
            .windows
            .iter()
            .filter(|window| window.resets_at.is_none_or(|reset| reset > at))
            .filter_map(|window| window.used_percent)
            .reduce(f64::max);
        let Some(used) = used.filter(|used| (0.0..100.0).contains(used)) else {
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
                json!({"account_id": id, "remaining_percent": 100.0 - used}),
            ));
        }
    }
    Ok(None)
}
