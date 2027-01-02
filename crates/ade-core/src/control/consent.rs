//! Project consent for subscription overage.

use serde_json::json;

use crate::ipc::{Fault, error, internal, not_found};
use crate::{
    accounts::gate,
    store::Store,
    supervisor::{Service, now},
    wire::{
        accounts::{AccountKind, Payer},
        common::{Error, ErrorCode, Principal},
        control::{ControlOverage, OverageListArgs, OverageResult, OverageSetArgs},
    },
};
use std::sync::Mutex;

pub(super) fn require_project(store: &Store, project: &str) -> Result<(), Error<ErrorCode>> {
    if !store
        .project(project)
        .map_err(crate::store::dispatch_journal::at!())?
        .is_some_and(|row| row.removed_at.is_none())
    {
        return Err(not_found("project", project));
    }
    Ok(())
}

pub(crate) fn list(
    store: &Mutex<Store>,
    args: &OverageListArgs,
) -> Result<OverageResult, Error<ErrorCode>> {
    let store = store.lock().expect("store poisoned");
    require_project(&store, &args.project_id)?;
    Ok(OverageResult {
        consents: store
            .control_consents(&args.project_id)
            .map_err(|_| internal())?,
    })
}

pub(crate) fn set(
    service: &Service,
    store: &Mutex<Store>,
    principal: &Principal,
    args: &OverageSetArgs,
) -> Result<OverageResult, Error<ErrorCode>> {
    let store = store.lock().expect("store poisoned");
    let _pass = service
        .lan
        .fence
        .pass(principal)
        .map_err(|_| Fault::CapabilityRevoked.into_error())?;
    require_project(&store, &args.project_id)?;
    let account = store
        .account(&args.account_id)
        .map_err(|_| internal())?
        .ok_or_else(|| not_found("account", &args.account_id))?;
    if account.account.kind != AccountKind::Subscription || account.account.payer() == Payer::Key {
        return Err(invalid_account("not_a_subscription"));
    }
    let overage = args
        .allowed
        .then(|| {
            ControlOverage::try_from(account.account.overage)
                .map_err(|()| invalid_account("no_overage"))
        })
        .transpose()?;
    store
        .set_control_consent(&args.project_id, &args.account_id, overage, now())
        .map_err(|_| internal())?;
    Ok(OverageResult {
        consents: store
            .control_consents(&args.project_id)
            .map_err(|_| internal())?,
    })
}

fn invalid_account(reason: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "The account cannot take overage consent",
        false,
        json!({"pointer": "/args/account_id", "reason": reason}),
    )
}

/// Whether the project's consent to work past the plan of this account counts now.
pub(crate) fn in_force(
    store: &Store,
    project: &str,
    account: &str,
) -> Result<bool, crate::store::StoreError> {
    let consents = store.control_consents(project)?;
    Ok((consents.iter()).any(|consent| consent.account_id == account && consent.in_force))
}

/// The current account kind, its client's last answer and policy decide whether the owner must be
/// asked. ADE does not know the cost of a client that the plan may not choose by itself or what is
/// left, whatever kind its account was stored with.
pub(crate) fn launch_reasons(
    store: &Store,
    project: &str,
    account: &crate::store::AccountRecord,
) -> Result<Vec<crate::wire::control::ControlApprovalReason>, Error<ErrorCode>> {
    use crate::wire::control::ControlApprovalReason;
    let client = account.account.client.definition();
    if account.account.kind != AccountKind::Subscription
        || account.account.payer() == Payer::Key
        || !client.capabilities.plan_may_choose
    {
        return Ok(vec![ControlApprovalReason::ApiAccount]);
    }
    let mut reasons = Vec::new();
    if account.may_charge(now())
        && !in_force(store, project, &account.account.id)
            .map_err(crate::store::dispatch_journal::at!())?
    {
        reasons.push(ControlApprovalReason::OverageAccount);
    }
    // A limit of the project does not hold a start on an account whose use cannot be measured, so
    // the person is asked before an agent's start (accounts.md 4.4). Both reasons stand on one
    // card: the consent to overage takes one away and leaves the other as the person saw it.
    if gate::unmeasured(&account.account)
        && gate::project_limit(store, account, project)
            .map_err(crate::store::dispatch_journal::at!())?
            .is_some()
    {
        reasons.push(ControlApprovalReason::UnmeasuredLimit);
    }
    Ok(reasons)
}
