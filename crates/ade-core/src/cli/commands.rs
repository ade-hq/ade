use std::process::ExitCode;

use serde_json::{Value, json};

use super::{Args, Client, Command, Failure, output, terminals};

pub(super) async fn execute(client: &mut Client<'_>, args: Args) -> Result<ExitCode, Failure> {
    let project = project(client, args.project.as_deref()).await?;
    let scope = project
        .as_ref()
        .map_or_else(|| json!({}), |id| json!({"project_id":id}));
    let mut tab_label = None;
    let result = match &args.command {
        Command::Context => client.call("control.context", json!({})).await?,
        Command::ProjectList => client.call("project.list", json!({})).await?,
        Command::ProjectCi => client.call("project.ci", scope).await?,
        Command::RoleList => client.call("role.list", scope).await?,
        Command::RoleShow(key) => {
            let role = role(client, &scope, key).await?;
            let terminal = if let Some(id) = role["terminal_id"].as_str() {
                let terminals = client
                    .call("terminal.list", closed_tab_scope(&scope))
                    .await?;
                find(&terminals["terminals"], "id", id).cloned()
            } else {
                None
            };
            json!({"role":role, "terminal":terminal})
        }
        Command::TerminalList => client.call("terminal.list", scope).await?,
        Command::TerminalRead(key, lines) => {
            let roles = client.call("role.list", scope.clone()).await?;
            let (id, label) = if is_uuid(key) {
                let mut terminal_scope = scope;
                terminal_scope["include_closed"] = true.into();
                let terminals = client.call("terminal.list", terminal_scope).await?;
                if find(&terminals["terminals"], "id", key).is_none() {
                    return Err(Failure::not_found(
                        "Terminal id was not found in this project",
                    ));
                }
                let label = find(&roles["roles"], "terminal_id", key)
                    .and_then(|role| role["key"].as_str())
                    .unwrap_or(key);
                (key.to_owned(), label.to_owned())
            } else {
                let role = lookup_role(&roles, key)?;
                (role_terminal(role)?.to_owned(), key.to_owned())
            };
            tab_label = Some(label);
            let mut input = json!({"terminal_id":id});
            if let Some(lines) = lines {
                input["lines"] = (*lines).into();
            }
            client.call("terminal.read", input).await?
        }
        Command::TerminalWait(wait) => {
            return terminals::wait(client, scope, wait, args.json).await;
        }
        Command::Dialogue(key, limit) => {
            let role = role(client, &scope, key).await?;
            tab_label = role["key"].as_str().map(str::to_owned);
            let mut input = json!({"terminal_id":role_terminal(&role)?});
            if let Some(limit) = limit {
                input["limit"] = (*limit).into();
            }
            client.call("dialogue.read", input).await?
        }
        Command::WorktreeList => client.call("worktree.list", scope).await?,
        Command::Limits => client.call("usage.limits", scope).await?,
        Command::Spend | Command::Models => {
            let spend = matches!(args.command, Command::Spend);
            let mut input = json!({"period":"30d"});
            if spend {
                input["by"] = if project.is_some() {
                    "account"
                } else {
                    "project"
                }
                .into();
            }
            if project.is_some() {
                input["filter"] = scope;
            }
            client
                .call(if spend { "usage.spend" } else { "usage.models" }, input)
                .await?
        }
        Command::Operation(id) => client.call("operation.get", json!({"op_id":id})).await?,
        Command::Help | Command::Version => unreachable!("handled before connecting"),
    };
    if args.json {
        println!("{result}");
    } else {
        output::text(&args.command, &result, tab_label.as_deref());
    }
    Ok(ExitCode::SUCCESS)
}

async fn project(client: &mut Client<'_>, key: Option<&str>) -> Result<Option<String>, Failure> {
    if let Some(id) = client.welcome.principal.project_id.clone() {
        if let Some(key) = key {
            let context = client.call("control.context", json!({})).await?;
            if context["project"]["key"] != key {
                return Err(Failure::usage("--project must name the caller's project"));
            }
        }
        return Ok(Some(id));
    }
    let Some(key) = key else { return Ok(None) };
    let projects = client.call("project.list", json!({})).await?;
    find(&projects["projects"], "key", key)
        .and_then(|project| project["id"].as_str())
        .map(|id| Some(id.to_owned()))
        .ok_or_else(|| Failure::not_found("Project key was not found"))
}

async fn role(client: &mut Client<'_>, scope: &Value, name: &str) -> Result<Value, Failure> {
    let roles = client.call("role.list", scope.clone()).await?;
    lookup_role(&roles, name).cloned()
}

pub(super) fn lookup_role<'a>(roles: &'a Value, name: &str) -> Result<&'a Value, Failure> {
    find(
        &roles["roles"],
        if is_uuid(name) { "id" } else { "key" },
        name,
    )
    .ok_or_else(|| Failure::not_found("Role was not found in this project"))
}

pub(super) fn role_terminal(role: &Value) -> Result<&str, Failure> {
    role["terminal_id"]
        .as_str()
        .ok_or_else(|| Failure::not_found("Role has no terminal"))
}

/// `terminal.list` scope for `role show`: a role's tab can be closed, and the
/// listing drops closed tabs unless `include_closed` is set, which would leave
/// the role showing `terminal: null` (control.md 2.6, ADE-162).
fn closed_tab_scope(scope: &Value) -> Value {
    let mut terminal_scope = scope.clone();
    terminal_scope["include_closed"] = true.into();
    terminal_scope
}

pub(super) fn is_uuid(value: &str) -> bool {
    uuid::Uuid::try_parse(value)
        .is_ok_and(|uuid| uuid.get_version_num() == 7 && uuid.to_string() == value)
}

pub(super) fn find<'a>(values: &'a Value, field: &str, name: &str) -> Option<&'a Value> {
    values.as_array()?.iter().find(|value| value[field] == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_show_lists_and_shows_a_closed_tab() {
        let scope = json!({"project_id": "project-1"});
        let listed = closed_tab_scope(&scope);
        assert_eq!(listed["include_closed"], true);
        assert_eq!(listed["project_id"], "project-1");
        // The caller's scope is left untouched for the other operations.
        assert!(scope.get("include_closed").is_none());
        // An empty scope (no project) still asks for closed tabs.
        assert_eq!(closed_tab_scope(&json!({}))["include_closed"], true);

        // With closed tabs listed, the role's closed tab is the one shown,
        // not `terminal: null`.
        let role = json!({"key": "worker", "terminal_id": "tab-1"});
        let terminals = json!({"terminals": [
            {"id": "tab-1", "state": "closed", "generation": 2},
        ]});
        let id = role["terminal_id"].as_str().unwrap();
        let shown = find(&terminals["terminals"], "id", id).cloned();
        assert_eq!(shown.unwrap()["state"], "closed");
    }
}
