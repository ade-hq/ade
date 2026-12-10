//! Resolve bindings before spawning, then revalidate them at terminal admission.

use std::{ffi::OsStr, sync::Mutex};

use super::{Result, detection, get, home_state, invalid, select, store_error, unusable};
use crate::{
    store::{AccountRecord, Store},
    supervisor::Service,
    wire::{
        accounts::{
            AccountBinding, AccountClient, AccountKind, HomeLocation, HomeState, ResolveArgs,
            ResolvedBy, SignInState,
        },
        common::{ErrorCode, Principal},
    },
};
use ade_platform::{Environment, Stage};

const CLAUDE_OVERRIDES: &[&str] = &[
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_PROFILE",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

pub(crate) fn is_account_variable(name: &str) -> bool {
    detection::CLIENTS
        .into_iter()
        .filter_map(AccountClient::home_variable)
        .chain(CLAUDE_OVERRIDES.iter().copied())
        .any(|variable| variable.eq_ignore_ascii_case(name))
}

pub(super) fn apply_environment(env: &mut Environment, row: &AccountRecord) {
    if let Some(variable) = row.account.client.home_variable() {
        if row.account.home.location == HomeLocation::ClientDefault {
            env.remove(OsStr::new(variable));
        } else {
            env.set(variable, row.canonical.as_path().as_os_str());
        }
    }
    if row.account.client == AccountClient::ClaudeCode
        && row.account.kind == AccountKind::Subscription
    {
        for variable in CLAUDE_OVERRIDES {
            env.remove(OsStr::new(variable));
        }
    }
}

pub(super) fn validate_home_and_sign_in(row: &AccountRecord) -> Result<()> {
    let reason = match (
        home_state(row.canonical.as_path()),
        row.account.sign_in.state,
    ) {
        (HomeState::Missing | HomeState::NotADirectory, _) => Some("home_missing"),
        (_, SignInState::SignedOut) => Some("signed_out"),
        (_, SignInState::Expired) => Some("expired"),
        _ => None,
    };
    if let Some(reason) = reason {
        return Err(unusable(&row.account.id, reason));
    }
    Ok(())
}

impl Service {
    /// A caller's binding is always explicit. An omitted respawn field keeps the
    /// previous generation's bindings, including their original provenance.
    pub(crate) fn shell_bindings(
        &self,
        store: &Store,
        project: Option<&str>,
        explicit: Option<&[AccountBinding]>,
        previous: Option<Vec<AccountBinding>>,
    ) -> Result<Vec<AccountBinding>> {
        let live = store.accounts().map_err(store_error)?;
        let mut bindings = Vec::new();
        for choice in explicit.unwrap_or_default() {
            if bindings
                .iter()
                .any(|binding: &AccountBinding| binding.client == choice.client)
            {
                return Err(invalid("/args/accounts", "duplicate_client"));
            }
            bindings.push(AccountBinding {
                resolved_by: ResolvedBy::Explicit,
                ..choice.clone()
            });
        }
        if let Some(previous) = previous {
            if explicit.is_none() {
                return Ok(previous);
            }
            return Ok(bindings);
        }
        for client in detection::CLIENTS {
            if bindings.iter().any(|binding| binding.client == client)
                || !live.iter().any(|row| row.account.client == client)
            {
                continue;
            }
            let selected = select(
                store,
                &ResolveArgs {
                    client,
                    account_id: None,
                    role_id: None,
                    project_id: project.map(str::to_owned),
                },
            );
            let (account_id, resolved_by) = match selected {
                Err(error) if explicit.is_none() && error.code == ErrorCode::NoAccount => continue,
                result => result?,
            };
            bindings.push(AccountBinding {
                client,
                account_id,
                resolved_by,
            });
        }
        Ok(bindings)
    }

    pub(crate) fn refresh_shell_bindings(
        &self,
        store: &Mutex<Store>,
        env: &Environment,
        bindings: &[AccountBinding],
        principal: &Principal,
        skip_unusable: bool,
    ) -> Result<()> {
        let rows = {
            let store = store.lock().expect("store poisoned");
            bindings
                .iter()
                .map(|binding| self.bound_account(&store, env, binding))
                .filter(|result| {
                    !skip_unusable
                        || !result
                            .as_ref()
                            .is_err_and(|error| error.code == ErrorCode::AccountUnusable)
                })
                .collect::<Result<Vec<_>>>()?
        };
        for row in rows {
            if home_state(row.canonical.as_path()) != HomeState::Ok {
                if !skip_unusable {
                    return Err(unusable(&row.account.id, "home_missing"));
                }
                continue;
            }
            self.refresh_before_launch(row, principal)?;
        }
        Ok(())
    }

    pub(crate) fn apply_bindings(
        &self,
        store: &Store,
        env: &mut Environment,
        bindings: Vec<AccountBinding>,
        signing_in: bool,
        skip_unusable: bool,
    ) -> Result<Vec<AccountBinding>> {
        let mut applied = Vec::with_capacity(bindings.len());
        for binding in bindings {
            let result = if signing_in {
                self.sign_in_account(store, &binding.account_id)
            } else {
                self.bound_account(store, env, &binding).and_then(|row| {
                    validate_home_and_sign_in(&row)?;
                    Ok(row)
                })
            };
            let row = match result {
                Err(error) if skip_unusable && error.code == ErrorCode::AccountUnusable => {
                    let tag = serde_json::json!({
                        "account_id": binding.account_id, "reason": error.details["reason"],
                    });
                    self.platform.trace.emit(
                        &tag.to_string(),
                        None,
                        Stage::Core("account.binding_skipped"),
                    );
                    continue;
                }
                result => result?,
            };
            apply_environment(env, &row);
            if row.account.kind == AccountKind::ApiKey {
                env.remove(OsStr::new("ANTHROPIC_API_KEY"));
            }
            applied.push(binding);
        }
        Ok(applied)
    }

    fn bound_account(
        &self,
        store: &Store,
        env: &Environment,
        binding: &AccountBinding,
    ) -> Result<AccountRecord> {
        let row = get(store, &binding.account_id)?;
        if row.account.client != binding.client {
            return Err(invalid("/args/accounts", "client_mismatch"));
        }
        if detection::program(&self.platform, binding.client, env).is_none() {
            return Err(unusable(&binding.account_id, "client_not_installed"));
        }
        Ok(row)
    }
}
