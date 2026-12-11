//! The wire of homes.md 1.9 (card S11-b): the projection state on the account record and the
//! `account.projection.*` calls, read from the state the engine of `homes::projector` keeps under
//! `<data>/projection/<account>/`.

use std::sync::Arc;

use serde_json::json;

use super::{Result, Service, get, needs_confirm};
use crate::{
    homes::projector::{ProjectionState, StateName, StateStore},
    ipc::error,
    store::Store,
    wire::{
        accounts::{
            Account, AccountPausedTarget, AccountProjectionPause, AccountProjectionState,
            Projection, ProjectionResult, ProjectionStateName,
        },
        common::{Error, ErrorCode},
    },
};

/// The engine's state as the wire shows it: paths without key paths, each once.
pub(crate) fn wire_state(state: &ProjectionState) -> AccountProjectionState {
    let mut paths: Vec<String> = Vec::new();
    let mut add = |path: &str| {
        if !paths.iter().any(|known| known == path) {
            paths.push(path.to_owned());
        }
    };
    match &state.pause {
        Some(pause) => pause
            .targets
            .iter()
            .for_each(|target| add(&target.target.path)),
        None => state
            .paths
            .iter()
            .for_each(|path| add(path.split(" [").next().unwrap_or(path))),
    }
    AccountProjectionState {
        state: match state.state {
            StateName::Ok => ProjectionStateName::Ok,
            StateName::Waiting => ProjectionStateName::Waiting,
            StateName::Paused => ProjectionStateName::Paused,
            StateName::Failed => ProjectionStateName::Failed,
        },
        reason: state.reason.clone(),
        paths,
        pause: state.pause.as_ref().map(|pause| AccountProjectionPause {
            pause_id: pause.id.clone(),
            targets: pause
                .targets
                .iter()
                .map(|target| AccountPausedTarget {
                    path: target.target.path.clone(),
                    key_path: target.target.key_path.clone(),
                    hash: target
                        .found
                        .as_ref()
                        .and_then(|found| found.hash())
                        .map(str::to_owned),
                    refused: target.refused.clone(),
                })
                .collect(),
        }),
    }
}

impl Service {
    fn projection_states(&self) -> StateStore {
        let paths = Arc::clone(&self.platform.paths);
        StateStore::new(paths.dirs().data.join("projection"), paths)
    }

    /// The state of an account whose home ADE projects into; a state that cannot be read shows as
    /// failed with its reason.
    fn projection_state(&self, account_id: &str) -> AccountProjectionState {
        match self.projection_states().read(account_id) {
            Ok(state) => wire_state(&state),
            Err(failure) => AccountProjectionState {
                state: ProjectionStateName::Failed,
                reason: Some(failure.reason.name().to_owned()),
                paths: Vec::new(),
                pause: None,
            },
        }
    }

    /// Fills the record's projection state (homes.md 1.9) for a home ADE projects into.
    pub(crate) fn with_projection_state(&self, account: &mut Account) {
        account.projection_state =
            (account.projection == Projection::Ade).then(|| self.projection_state(&account.id));
    }

    pub(crate) fn projection_get(
        &self,
        store: &Store,
        account_id: &str,
    ) -> Result<ProjectionResult> {
        projected(store, account_id)?;
        Ok(ProjectionResult {
            account_id: account_id.to_owned(),
            projection: self.projection_state(account_id),
        })
    }

    /// `apply`, `rollback` and `resolve` run the engine of `homes::projector`, which generates
    /// through the pinned Rulesync with the Node runtime of S10's installer card (homes.md 1.11).
    /// The core does not hold that runtime yet, so they answer `projection_failed` with the reason
    /// `rulesync` and change nothing.
    pub(crate) fn projection_change(
        &self,
        store: &Store,
        account_id: &str,
    ) -> Result<ProjectionResult> {
        projected(store, account_id)?;
        Err(projection_failed(account_id, "rulesync"))
    }
}

/// A home ADE projects into: any other answers as an account that needs the owner's confirmation
/// that ADE is its sole writer.
fn projected(store: &Store, account_id: &str) -> Result<()> {
    let record = get(store, account_id)?;
    if record.account.projection != Projection::Ade {
        return Err(needs_confirm(json!({ "account_id": account_id })));
    }
    Ok(())
}

fn projection_failed(account_id: &str, reason: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::ProjectionFailed,
        "The projection into the account's home did not run",
        false,
        json!({ "account_id": account_id, "reason": reason }),
    )
}
