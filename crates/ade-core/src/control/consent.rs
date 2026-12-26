//! Project consent for subscription overage.

use serde_json::json;

use crate::ipc::{Fault, error, internal, not_found};
use crate::{
    accounts::gate,
    pty::lifecycle::managed_plan::start_folder,
    store::Store,
    supervisor::{Service, now},
    wire::{
        accounts::{AccountKind, Payer, ResolveArgs},
        agents::{AccountClient, AdapterCwd},
        common::{Error, ErrorCode, Principal, PrincipalKind},
        control::{ControlOverage, OverageListArgs, OverageResult, OverageSetArgs},
    },
};
use std::sync::Mutex;

pub(super) fn require_project(store: &Store, project: &str) -> Result<(), Error<ErrorCode>> {
    if !store
        .project(project)
        .map_err(|_| internal())?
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

/// Before an agent's own press, outside the store lock: the client says who pays for the account
/// (`Service::ask_before_start`). Where it never said so and gives no answer, the press is asked of
/// the person (`launch_reasons`).
pub(crate) fn ask_who_pays(
    service: &Service,
    store: &Mutex<Store>,
    principal: &Principal,
    selection: &ResolveArgs,
    cwd: Option<&AdapterCwd>,
) -> Result<(), Error<ErrorCode>> {
    if matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
        return Ok(());
    }
    let found = {
        let store = store.lock().expect("store poisoned");
        let selected = crate::accounts::select(&store, selection);
        let folder = (selection.project_id.as_deref()).map(|project| {
            start_folder(service, &store, project, selection.role_id.as_deref(), cwd)
        });
        selected.ok().zip(folder.and_then(Result::ok))
    };
    // A selection or a folder that fails is the launch's to refuse.
    found.map_or(Ok(()), |((id, _), cwd)| service.ask_before_start(&id, &cwd))
}

/// The same for the account of a role that exists.
pub(crate) fn ask_who_pays_for(
    service: &Service,
    store: &Mutex<Store>,
    principal: &Principal,
    role: &str,
    (client, account): (Option<AccountClient>, Option<&str>),
) -> Result<(), Error<ErrorCode>> {
    let found = store.lock().expect("store poisoned").role(role);
    if let Ok(Some(role)) = found {
        let selection = ResolveArgs {
            client: client.unwrap_or(role.client),
            account_id: account.map(str::to_owned),
            role_id: Some(role.id),
            project_id: Some(role.project_id),
        };
        return ask_who_pays(service, store, principal, &selection, None);
    }
    Ok(())
}

/// The current account kind, its client's last answer and policy decide whether the owner must be
/// asked. ADE does not know the cost of a client that the plan may not choose by itself or what is
/// left, whatever kind its account was stored with. An account whose client never said who pays
/// counts as unknown and not as free.
pub(crate) fn launch_reasons(
    store: &Store,
    project: &str,
    account: &crate::store::AccountRecord,
) -> Result<Vec<crate::wire::control::ControlApprovalReason>, Error<ErrorCode>> {
    use crate::wire::{accounts::AccountOverage, control::ControlApprovalReason};
    let client = account.account.client.definition();
    if account.account.kind != AccountKind::Subscription
        || matches!(account.account.payer(), Payer::Key | Payer::Untold)
        || !client.capabilities.plan_may_choose
    {
        return Ok(vec![ControlApprovalReason::ApiAccount]);
    }
    let mut reasons = Vec::new();
    if account.account.overage != AccountOverage::None {
        let allowed = store
            .control_consents(project)
            .map_err(|_| internal())?
            .iter()
            .any(|consent| consent.account_id == account.account.id && consent.in_force);
        if !allowed {
            reasons.push(ControlApprovalReason::OverageAccount);
        }
    }
    // A limit of the project does not hold a start on an account whose use cannot be measured, so
    // the person is asked before an agent's start (accounts.md 4.4). Both reasons stand on one
    // card: the consent to overage takes one away and leaves the other as the person saw it.
    if gate::unmeasured(&account.account)
        && gate::project_limit(store, account, project)
            .map_err(|_| internal())?
            .is_some()
    {
        reasons.push(ControlApprovalReason::UnmeasuredLimit);
    }
    Ok(reasons)
}
