use serde_json::json;

use crate::{
    accounts::{
        self,
        gate::{self, Gates},
    },
    claude::{LaunchAccount, launch_home},
    store::AccountRecord,
    wire::accounts::AccountClient,
};

use super::{ErrorCode, Result, Service, Store, error, now, store_failure};

/// The last account check for a person's start, with the store held.
pub(super) fn check_person_start(
    service: &Service,
    store: &Store,
    record: &AccountRecord,
    project: Option<&str>,
    client: AccountClient,
    launch: &LaunchAccount,
) -> Result<()> {
    service.require_account_home(record)?;
    let reason = if record.account.client != client || launch_home(&record.account)? != launch.home
    {
        Some("account_changed")
    } else {
        accounts::unusable_reason(&record.account)
    };
    if let Some(reason) = reason {
        return Err(error(
            ErrorCode::AccountUnusable,
            "The account cannot start this client",
            false,
            json!({"account_id": launch.account_id, "reason": reason}),
        ));
    }
    gate::refuse_held(store, &launch.account_id)?;
    match gate::asked_refusal(service, store, record, project, now(), Gates::Pressed)
        .map_err(store_failure)?
    {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    }
}
