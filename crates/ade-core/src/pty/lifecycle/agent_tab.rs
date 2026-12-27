//! A person starts a separate client tab on an exact account. The existing terminal
//! record keeps its account and arguments for restart and does not create a role.

use std::path::PathBuf;

use ade_platform::{Environment, LaunchSpec};
use serde_json::json;

use crate::{
    accounts,
    agents::{antigravity, opencode, refused::Refused},
    claude::{LaunchAccount, launch_home},
    clients::{LaunchBilling, LaunchMode},
    wire::{
        accounts::{AccountBinding, AccountClient, ResolveArgs, ResolvedBy},
        projects::ProjectOrigin,
        terminals::{AgentLaunchArgs, AgentLaunchTerms, Cwd},
    },
};

use super::{
    ErrorCode, Location, Result, Service, Shell, Store, TerminalRecord, error,
    generation_directory, internal, invalid, not_found, resolve_location, store_failure,
    terminal_environment,
};

pub(super) fn binding(args: &AgentLaunchArgs) -> AccountBinding {
    AccountBinding {
        client: args.client,
        account_id: args.account_id.clone(),
        resolved_by: ResolvedBy::Explicit,
    }
}

pub(super) fn previous(store: &Store, row: &TerminalRecord) -> Result<Option<AgentLaunchArgs>> {
    if !row.is_agent_tab() {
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
        terms: None,
    }))
}

/// The terms for the account that a separate tab will use in this checkout.
pub(crate) fn preview_terms(
    service: &Service,
    project: Option<&str>,
    binding: &AccountBinding,
    cwd: &Cwd,
) -> Result<AgentLaunchTerms> {
    let client = binding.client;
    let version = (client == AccountClient::Antigravity)
        .then(|| {
            service
                .observed_client_version(client)
                .or_else(|| service.installed_client_version(client))
        })
        .flatten();
    let mut env = terminal_environment(service)?;
    let store = service.store_handle().ok_or_else(internal)?;
    let store = store.lock().expect("store poisoned");
    let location = resolve_location(service, &store, cwd)?;
    if project.is_none() || location.project.as_deref() != project {
        return Err(invalid("/args/terminal_cwd"));
    }
    let row = store
        .account(&binding.account_id)
        .map_err(store_failure)?
        .ok_or_else(|| not_found("account", &binding.account_id))?;
    let account = LaunchAccount {
        account_id: binding.account_id.clone(),
        resolved_by: binding.resolved_by,
        kind: row.account.kind,
        // This read prepares the account settings and never uses the executable.
        program: PathBuf::from(client.program()),
        home: launch_home(&row.account)?,
        client_version: version,
    };
    if row.account.client != client {
        return Err(invalid("/args/account_id"));
    }
    client
        .definition()
        .adapter
        .prepare_launch(
            &account,
            service.platform.paths.home(),
            &mut env,
            LaunchMode::Tab {
                model: None,
                billing: LaunchBilling {
                    service,
                    account: &row,
                    cwd: location.cwd.as_path(),
                },
            },
        )
        .map_err(|cause| preparation_refusal(client, &cause))?
        .terms
        .ok_or_else(internal)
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
    {
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let row = store
            .project(&project)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("project", &project))?;
        if row.origin == ProjectOrigin::Sandbox {
            return Err(invalid("/args/agent/account_id"));
        }
        accounts::gate::refuse_held(&store, &requested.account_id)?;
    }
    let resolve = ResolveArgs {
        client: requested.client,
        account_id: Some(requested.account_id.clone()),
        project_id: Some(project),
        role_id: None,
    };
    let environment = terminal_environment(service)?;
    service.refresh_role_account(&resolve);
    let account =
        LaunchAccount::resolve_tab(service, &resolve, location.cwd.as_path(), &environment)?;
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
        spec: &mut LaunchSpec,
    ) -> Result<()> {
        let id = &self.account.account_id;
        let row = store
            .account(id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", id))?;
        super::account_start::check_person_start(
            service,
            store,
            &row,
            terminal.project_id.as_deref(),
            self.requested.client,
        )?;
        if launch_home(&row.account)? != self.account.home {
            return Err(error(
                ErrorCode::AccountUnusable,
                "The account cannot start this client",
                false,
                json!({"account_id": id, "reason": "account_changed"}),
            ));
        }
        service.set_qwen_runtime(&mut spec.env, &row.account)?;
        service.set_codex_store(&mut spec.env, &row)?;
        let account = LaunchAccount {
            kind: row.account.kind,
            ..self.account.clone()
        };
        let launch = self
            .requested
            .client
            .definition()
            .adapter
            .prepare_launch(
                &account,
                service.platform.paths.home(),
                &mut spec.env,
                LaunchMode::Tab {
                    model: self.requested.model.as_deref(),
                    billing: LaunchBilling {
                        service,
                        account: &row,
                        cwd: terminal.cwd_canonical.as_path(),
                    },
                },
            )
            .map_err(|cause| preparation_refusal(self.requested.client, &cause))?;
        let terms = launch.terms.ok_or_else(internal)?;
        if self.requested.terms.as_ref() != Some(&terms) {
            return Err(error(
                ErrorCode::Conflict,
                "The terms of starting this account changed",
                false,
                json!({"reason":"agent_launch_terms_changed", "account_id":id, "terms":terms}),
            ));
        }
        spec.program = launch.program;
        spec.args = launch.args.into_iter().map(Into::into).collect();
        if let Some(settings) = launch.settings {
            let file = generation_directory(service, terminal).join(antigravity::SETTINGS_FILE);
            crate::lan::records::save_json(service.platform.paths.as_ref(), &file, &settings)
                .map_err(|_| internal())?;
            spec.args
                .extend(["--settings".into(), file.into_os_string()]);
        }
        Ok(())
    }
}

fn preparation_refusal(client: AccountClient, cause: &std::io::Error) -> super::Failure {
    if let Some(refused @ Refused::BillingRoute(routes)) = Refused::of(cause) {
        return error(
            ErrorCode::Unsupported,
            &refused.to_string(),
            false,
            json!({"what":"billing_route", "reason":"billing_route", "client":client,
                "routes":routes, "min_version":antigravity::min_version()}),
        );
    }
    if client == AccountClient::OpenCode2 && cause.kind() == std::io::ErrorKind::InvalidData {
        return error(
            ErrorCode::AccountUnusable,
            "OpenCode's environment settings cannot be read",
            false,
            json!({"reason":"opencode_config_unreadable", "variable":"OPENCODE_CONFIG_CONTENT"}),
        );
    }
    internal()
}
