//! `agent.client_prompts` (adapters.md 2.1.3): whether the client of a start would ask the person,
//! said before the start. It reads the store and the client's own settings. It holds no account,
//! records no choice and starts no agent.

use super::{
    managed_plan,
    roles::{live_role, project_cwd, role_cwd, role_location, role_project_record, role_terminal},
    *,
};
use crate::{
    agents::client_prompts::{Start, answer},
    claude::{launch_home, managed_package},
    wire::{
        accounts::{
            AccountPlanLaunchPreview, AccountPlanPreviewArgs, AccountPlanPreviewTarget, ResolveArgs,
        },
        agents::{
            AccountClient, AdapterCwd, AdapterRole, AdapterSessionMode, ClientPrompts,
            ClientPromptsArgs, ClientPromptsResult,
        },
        projects::ProjectOrigin,
    },
};

pub(crate) fn client_prompts(
    service: &Service,
    db: &SharedStore,
    args: &ClientPromptsArgs,
) -> Result<ClientPromptsResult> {
    let told = |prompts| Ok(ClientPromptsResult { prompts });
    let (role, cwd, managed, planned) = {
        let store = db.lock().expect("store poisoned");
        let project = role_project_record(&store, &args.project_id)?;
        let role = args
            .role_id
            .as_deref()
            .map(|id| live_role(&store, id))
            .transpose()?;
        if let Some(role) = &role
            && role.project_id != args.project_id
        {
            return Err(not_found("role", &role.id));
        }
        let terminal = role
            .as_ref()
            .filter(|role| role.terminal_id.is_some())
            .map(|role| role_terminal(&store, role))
            .transpose()?;
        let cwd = match (&args.cwd, &terminal) {
            (Some(AdapterCwd::Worktree { worktree_id }), _) => Cwd::Worktree {
                worktree_id: worktree_id.clone(),
            },
            (None, Some(row)) => role_cwd(row),
            (Some(AdapterCwd::Project), _) | (None, None) => project_cwd(&args.project_id),
        };
        let cwd = role_location(service, &store, &args.project_id, &cwd)?.cwd;
        // A replay asks nobody, and its client has no settings.
        if project.origin == ProjectOrigin::Sandbox {
            return told(ClientPrompts::Unknown);
        }
        let managed = match (args.managed, &terminal) {
            (None, Some(row)) => {
                super::super::managed::inherited_mode(&store, &row.id, row.generation)?
            }
            (managed, _) => managed == Some(true),
        };
        let planned = managed_plan::read(&store, &args.project_id)?.is_some();
        (role, cwd, managed, planned)
    };
    // Codex goes on with the permission saved in the session, whatever its settings say.
    let resumed = role.as_ref().and_then(|role| role.session.as_ref());
    if resumed.is_some_and(|session| session.client == AccountClient::Codex)
        && args.client == AccountClient::Codex
    {
        return told(ClientPrompts::Unknown);
    }
    let (client, account_id) = if args.account_id.is_some() || !planned {
        (args.client, args.account_id.clone())
    } else {
        match by_plan(service, db, args, role.as_ref()) {
            Some((client, account_id)) => (client, Some(account_id)),
            None => return told(ClientPrompts::Unknown),
        }
    };
    // The rules of a start without its gates: an account at its limit has the same settings. A
    // start that finds no account has no answer either.
    let resolve = ResolveArgs {
        client,
        account_id,
        role_id: role.map(|role| role.id),
        project_id: Some(args.project_id.clone()),
    };
    let Ok(found) = service.resolve_account_gated(&resolve, false, true) else {
        return told(ClientPrompts::Unknown);
    };
    let home = launch_home(&found.account)?
        .unwrap_or_else(|| service.platform.paths.home().join(client.plain_home()));
    let managed = managed && client == AccountClient::ClaudeCode;
    told(answer(
        client,
        &Start {
            home: &home,
            cwd: cwd.as_path(),
            env: &terminal_environment(service)?,
            version: &|| {
                if managed {
                    Some(managed_package::version().into())
                } else {
                    service.installed_client_version(client)
                }
            },
            managed,
        },
    ))
}

/// The client and account a start by the project's plan would take, from the preview that the form
/// and the role's menu name the account with. `None`: it would take none.
fn by_plan(
    service: &Service,
    db: &SharedStore,
    args: &ClientPromptsArgs,
    role: Option<&AdapterRole>,
) -> Option<(AccountClient, String)> {
    let project_id = args.project_id.clone();
    let asked = match role {
        Some(role) => {
            let resumes = role
                .session
                .as_ref()
                .is_some_and(|session| session.resumable && session.client == args.client);
            AccountPlanPreviewArgs::Launch(AccountPlanLaunchPreview {
                project_id,
                role_id: role.id.clone(),
                session: if resumes {
                    AdapterSessionMode::Resume
                } else {
                    AdapterSessionMode::New
                },
                client: (!resumes).then_some(args.client),
                model: None,
                effort: None,
            })
        }
        None => AccountPlanPreviewArgs::Start {
            project_id,
            target: AccountPlanPreviewTarget::NewAgent,
            client: None,
        },
    };
    let preview = managed_plan::preview(service, db, &asked).ok()?;
    // The account the person chose for the role goes before the plan. When it cannot start, the
    // start is refused.
    let chosen = preview
        .get("choice")
        .filter(|choice| choice["applies"] == true);
    let taken = match chosen {
        Some(choice) if choice["reason"].is_null() => choice,
        Some(_) => return None,
        None => preview.get("next")?,
    };
    Some((
        serde_json::from_value(taken["client"].clone()).ok()?,
        taken["account_id"].as_str()?.to_owned(),
    ))
}
