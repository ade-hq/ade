//! Read-only move notices for subscriptions blocked by extra charges.

use super::super::moves::can_resume_on;
use super::{
    AccountKind, AccountOverage, AccountRecord, BTreeSet, ExtraChargeSource, Path, Payer, Result,
    Service, SignInState, charge_check_value, charge_route_verified, json, pick, route,
};

/// A measured candidate which all the other checks would allow.
pub(super) fn remaining_if_only_metered(candidate: &pick::Candidate, at: i64) -> Option<f64> {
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

/// A preview promises only the charge check left to do, without asking the client.
pub(super) fn read_only_check(
    service: &Service,
    row: AccountRecord,
    candidate: &pick::Candidate,
    (cwd, at): (&Path, i64),
    needs_quota: bool,
    unread: bool,
) -> Result<Option<serde_json::Value>> {
    if unread
        || candidate.blockers.is_empty()
        || !(service.extra_charges_need_reading(&row)
            || row
                .account
                .extra_charges
                .as_ref()
                .is_some_and(|charges| charges.ask_codex_top_up))
    {
        return Ok(None);
    }
    let mut check = charge_check_value(&row.account.id);
    if let Some(remaining) = remaining_if_only_metered(candidate, at)
        && charge_route_verified(service, row, cwd)?
    {
        check["remaining_percent"] = json!(remaining);
    } else if needs_quota {
        return Ok(None);
    }
    Ok(Some(check))
}

/// The trust and carry checks used by the unattended path before it can move a session.
pub(super) fn can_move(
    service: &Service,
    candidate: &pick::Candidate,
    target: &AccountRecord,
    source: Option<(&AccountRecord, &crate::claude::Generation)>,
    needs_person: &BTreeSet<String>,
) -> bool {
    if needs_person.contains(&target.account.id) {
        return false;
    }
    #[cfg(test)]
    eprintln!(
        "charge preview candidate.session={:?} session.resumable={:?}",
        candidate.session,
        source.map(|(_, adapter)| adapter.binding.session.resumable),
    );
    // A same-client move tries the live session before considering a fresh
    // start, even if the picker's candidate does not say Move.
    let Some((from, adapter)) = source else {
        return candidate.session != pick::SessionUse::Move;
    };
    if !can_resume_on(&adapter.binding.session, candidate.tuple.client) {
        return true;
    }
    adapter
        .binding
        .session
        .id
        .as_deref()
        .is_some_and(|id| route::carries_between(service, adapter, id, from, target))
}

/// Certify the amount on a skipped subscription only when its known charge alone bars the move.
pub(super) fn known_charge_remaining(
    service: &Service,
    cwd: &Path,
    candidate: &pick::Candidate,
    row: AccountRecord,
    at: i64,
) -> Result<Option<f64>> {
    let Some(remaining) = remaining_if_only_metered(candidate, at) else {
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
        || service.accounts.proofs.names_a_key(&row)
        || service.signed_in_by_token(&row)
        || !charge_route_verified(service, row, cwd)?
    {
        return Ok(None);
    }
    Ok(Some(remaining))
}
