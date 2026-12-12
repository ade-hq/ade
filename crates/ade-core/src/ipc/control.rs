//! Owner consent operations in CT-1.

use serde_json::json;

use super::{Fault, error, internal, not_found};
use crate::{
    store::Store,
    supervisor::{Service, now},
    wire::{
        accounts::AccountKind,
        common::{Error, ErrorCode, Principal},
        control::{ControlOverage, OverageListArgs, OverageResult, OverageSetArgs},
    },
};
use std::sync::Mutex;

fn require_project(store: &Store, project: &str) -> Result<(), Error<ErrorCode>> {
    if !store
        .project(project)
        .map_err(|_| internal())?
        .is_some_and(|row| row.removed_at.is_none())
    {
        return Err(not_found("project", project));
    }
    Ok(())
}

pub(super) fn list(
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

pub(super) fn set(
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
    if account.account.kind != AccountKind::Subscription {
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

pub(crate) mod callers;
pub(crate) mod grants;

#[cfg(test)]
mod tests;
