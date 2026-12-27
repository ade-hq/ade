//! A person starts a separate client tab on an exact account. The existing terminal
//! record keeps its account and arguments for restart and does not create a role.

use std::path::PathBuf;

use ade_platform::{Environment, LaunchSpec};
use serde_json::json;

use crate::{
    accounts::{self, gate::Gates},
    agents::opencode,
    claude::{LaunchAccount, launch_home},
    wire::{
        accounts::{AccountBinding, AccountClient, ResolveArgs, ResolvedBy},
        terminals::AgentLaunchArgs,
    },
};

use super::{
    ErrorCode, Location, Result, Service, Shell, Store, TerminalRecord, error, internal, invalid,
    not_found, now, store_failure, terminal_environment,
};

pub(super) const MARK: &str = "ADE_AGENT_TAB";

pub(super) fn binding(args: &AgentLaunchArgs) -> AccountBinding {
    AccountBinding {
        client: args.client,
        account_id: args.account_id.clone(),
        resolved_by: ResolvedBy::Explicit,
    }
}

pub(super) fn previous(store: &Store, row: &TerminalRecord) -> Result<Option<AgentLaunchArgs>> {
    if !row.env_names.iter().any(|name| name == MARK) {
        return Ok(None);
    }
    let bindings = store.terminal_accounts(&row.id).map_err(store_failure)?;
    let [binding] = bindings.as_slice() else {
        return Err(internal());
    };
    Ok(Some(AgentLaunchArgs {
        client: binding.client,
        account_id: binding.account_id.clone(),
        model: if binding.client == AccountClient::OpenCode2 {
            row.shell.args.get(1).cloned()
        } else {
            None
        },
    }))
}

pub(super) struct Prepared {
    requested: AgentLaunchArgs,
    location: Location,
    account: LaunchAccount,
    environment: Environment,
}

pub(super) fn prepare(
    service: &Service,
    requested: &AgentLaunchArgs,
    location: Location,
) -> Result<Prepared> {
    match (requested.client, requested.model.as_deref()) {
        (AccountClient::OpenCode2, Some(model))
            if accounts::model_id(model).is_some()
                && opencode::choice::Model::picked(Some(model), None).is_ok() => {}
        (client, None) if client != AccountClient::OpenCode2 => {}
        _ => return Err(invalid("/args/agent/model")),
    }
    let project = location
        .project
        .clone()
        .ok_or_else(|| invalid("/args/cwd"))?;
    let resolve = ResolveArgs {
        client: requested.client,
        account_id: Some(requested.account_id.clone()),
        project_id: Some(project),
        role_id: None,
    };
    let environment = terminal_environment(service)?;
    service.refresh_role_account(&resolve);
    let account = LaunchAccount::resolve(
        service,
        &resolve,
        location.cwd.as_path(),
        &environment,
        Gates::Pressed,
        false,
    )?;
    Ok(Prepared {
        requested: requested.clone(),
        location,
        account,
        environment,
    })
}

impl Prepared {
    pub(super) fn check_location(&self, current: &Location) -> Result<()> {
        if current.project != self.location.project
            || current.worktree != self.location.worktree
            || current.cwd != self.location.cwd
        {
            return Err(error(
                ErrorCode::Conflict,
                "The terminal checkout changed while waiting",
                true,
                json!({}),
            ));
        }
        Ok(())
    }

    pub(super) fn launch_spec(&self) -> (Shell, LaunchSpec) {
        let args = self
            .requested
            .model
            .as_ref()
            .map_or_else(Vec::new, |model| {
                vec!["--model".into(), model.clone(), "--standalone".into()]
            });
        (
            Shell {
                program: self.account.program.to_string_lossy().into_owned(),
                args: args.clone(),
            },
            LaunchSpec {
                program: self.account.program.clone(),
                args: args.into_iter().map(Into::into).collect(),
                cwd: PathBuf::new(),
                env: self.environment.clone(),
                tag: String::new(),
                sandbox: None,
            },
        )
    }

    pub(super) fn admit(
        &self,
        service: &Service,
        store: &Store,
        terminal: &TerminalRecord,
        env: &mut Environment,
    ) -> Result<()> {
        let id = &self.account.account_id;
        let row = store
            .account(id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", id))?;
        service.require_account_home(&row)?;
        let reason = if row.account.client != self.requested.client
            || launch_home(&row.account)? != self.account.home
        {
            Some("account_changed")
        } else {
            accounts::unusable_reason(&row.account)
        };
        if let Some(reason) = reason {
            return Err(error(
                ErrorCode::AccountUnusable,
                "The account cannot start this terminal",
                false,
                json!({"account_id": id, "reason": reason}),
            ));
        }
        if let Some(refusal) = accounts::gate::asked_refusal(
            service,
            store,
            &row,
            terminal.project_id.as_deref(),
            now(),
            Gates::Pressed,
        )
        .map_err(store_failure)?
        {
            return Err(refusal);
        }
        service.apply_account_environment(env, &row)?;
        if let Some(model) = self.requested.model.as_deref() {
            let home = self.account.home.as_deref().ok_or_else(internal)?;
            *env = opencode::terminal_environment(env.clone(), home, model)
                .map_err(|_| invalid("/args/agent/model"))?;
        }
        Ok(())
    }
}
