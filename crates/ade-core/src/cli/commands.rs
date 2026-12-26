use std::process::ExitCode;

use serde_json::{Value, json};
use uuid::Uuid;

use super::{Args, Client, Command, Failure, output, roles, terminals, worktrees};

pub(super) async fn execute(client: &mut Client<'_>, args: Args) -> Result<ExitCode, Failure> {
    if args.command.reads_for_a_write() {
        let receipt = args.command.receipt();
        client.expect_write(receipt.then(|| args.op_id.unwrap_or_else(Uuid::now_v7)));
    }
    let project = project(client, args.project.as_deref()).await?;
    match args.command {
        Command::OwnerPages(ref command) => {
            return command
                .execute(
                    client,
                    project
                        .as_deref()
                        .ok_or_else(|| Failure::usage("This command requires a project"))?,
                    &args,
                )
                .await;
        }
        Command::Pick(ref command) => {
            return command.execute(client, project.as_deref(), &args).await;
        }
        Command::Settings(ref command) => {
            return command.execute(client, project.as_deref(), args.json).await;
        }
        Command::Strictness(ref command) => {
            return command
                .execute(
                    client,
                    project.as_deref().expect("strictness project"),
                    &args,
                )
                .await;
        }
        Command::RoleWrite(ref command) => {
            return roles::execute(
                client,
                project.as_deref().expect("role project"),
                command,
                &args,
            )
            .await;
        }
        Command::WorktreeWrite(ref command) => {
            return worktrees::execute(
                client,
                project.as_deref().expect("worktree project"),
                command,
                &args,
            )
            .await;
        }
        Command::Tasks(ref command) => {
            return command
                .execute(client, project.as_deref().expect("task project"), &args)
                .await;
        }
        Command::Sprints(ref command) => {
            return command
                .execute(client, project.as_deref().expect("sprint project"), &args)
                .await;
        }
        Command::Mail(ref command) => {
            return command
                .execute(client, project.as_deref().expect("mail project"), &args)
                .await;
        }
        Command::Events(ref command) => {
            return command
                .execute(
                    client,
                    project.as_deref().expect("event project"),
                    args.json,
                )
                .await;
        }
        Command::Reviews(ref command) => {
            return command
                .execute(client, project.as_deref().expect("review project"), &args)
                .await;
        }
        Command::Merge(ref command) => {
            return command
                .execute(client, project.as_deref().expect("merge project"), &args)
                .await;
        }
        _ => {}
    }
    let scope = project
        .as_ref()
        .map_or_else(|| json!({}), |id| json!({"project_id":id}));
    let mut tab_label = None;
    let result = match &args.command {
        Command::Context => client.call("control.context", json!({})).await?,
        Command::ProjectList => client.call("project.list", json!({})).await?,
        Command::ProjectCi => client.call("project.ci", scope).await?,
        Command::ProjectRunShow => client.call("project.run.show", scope).await?,
        Command::ProjectRunClear => {
            client
                .write("project.run.clear", scope, args.op_id, None)
                .await?
        }
        Command::ProjectRunSet {
            label,
            command,
            worktree,
        } => {
            client
                .write(
                    "project.run.set",
                    json!({
                        "project_id": project,
                        "command": command,
                        "label": label,
                        "checkout": {"kind": if *worktree { "caller_worktree" } else { "main" }}
                    }),
                    args.op_id,
                    None,
                )
                .await?
        }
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
                let terminals = client
                    .call("terminal.list", closed_tab_scope(&scope))
                    .await?;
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
        Command::SessionOpen(name, set) => {
            let project =
                project.ok_or_else(|| Failure::usage("Session open requires --project"))?;
            let opened = client
                .call(
                    "control.session.open",
                    json!({"name":name,"project_id":project,"set":set}),
                )
                .await?;
            let opened: crate::wire::control::SessionOpenResult =
                serde_json::from_value(opened).map_err(|_| Failure::unknown(None))?;
            client.save_session(&opened)?;
            json!({"session": opened.session})
        }
        Command::Operation(id) => client
            .call("operation.get", json!({"op_id":id}))
            .await
            .map_err(|mut failure| {
                if failure.error.code == "not_found" {
                    failure.hint = "Run the same command with --op-id OP_ID.";
                }
                failure
            })?,
        Command::Help
        | Command::Version
        | Command::RoleWrite(_)
        | Command::WorktreeWrite(_)
        | Command::Tasks(_)
        | Command::Sprints(_)
        | Command::Mail(_)
        | Command::Events(_)
        | Command::Reviews(_)
        | Command::Pick(_)
        | Command::OwnerPages(_)
        | Command::Settings(_)
        | Command::Strictness(_)
        | Command::Merge(_) => {
            unreachable!("handled before the read commands")
        }
    };
    if args.json {
        println!("{result}");
    } else {
        output::text(&args.command, &result, tab_label.as_deref());
        if let Command::RoleList = args.command {
            roles::say_who_still_runs(&result);
        }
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

pub(super) async fn role(
    client: &mut Client<'_>,
    scope: &Value,
    name: &str,
) -> Result<Value, Failure> {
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

/// `terminal.list` scope that keeps closed tabs, as `terminal read` and
/// `terminal wait` do. `role show` needs it so a role whose tab is closed
/// prints that tab instead of `terminal: null` (ADE-162).
pub(super) fn closed_tab_scope(scope: &Value) -> Value {
    let mut terminal_scope = scope.clone();
    terminal_scope["include_closed"] = true.into();
    terminal_scope
}

pub(super) fn is_uuid(value: &str) -> bool {
    Uuid::try_parse(value)
        .is_ok_and(|uuid| uuid.get_version_num() == 7 && uuid.to_string() == value)
}

pub(super) fn find<'a>(values: &'a Value, field: &str, name: &str) -> Option<&'a Value> {
    values.as_array()?.iter().find(|value| value[field] == name)
}

#[cfg(test)]
mod role_title_tests {
    use super::*;

    #[test]
    fn role_lookup_prefers_key_then_saved_title_and_names_ambiguous_matches() {
        let roles = json!({"roles": [
            {"id":"01a254bc-f780-7003-8003-5eed00000001","key":"old-dev","title":"Разработка"},
            {"id":"01a254bc-f780-7003-8003-5eed00000002","key":"old-worker","title":"Исполнитель"},
            {"id":"01a254bc-f780-7003-8003-5eed00000003","key":"other-worker","title":"Воркер"},
            {"id":"01a254bc-f780-7003-8003-5eed00000004","key":"reviewer","title":"Client review"},
        ]});
        for name in [
            "old-dev",
            "Разработка",
            "Development",
            "01a254bc-f780-7003-8003-5eed00000001",
        ] {
            assert_eq!(
                lookup_role(&roles, name)
                    .map(|role| &role["key"])
                    .map_err(|failure| failure.error.message),
                Ok(&json!("old-dev")),
                "{name}"
            );
        }
        let failure = lookup_role(&roles, "Worker")
            .err()
            .expect("ambiguous displayed name");
        assert_eq!(failure.error.code, "ambiguous_role");
        assert!(failure.error.message.contains("Исполнитель (old-worker)"));
        assert!(failure.error.message.contains("Воркер (other-worker)"));
        assert!(failure.error.message.contains("ade role show old-worker"));

        let mut exact = roles.clone();
        exact["roles"][3]["title"] = json!("Worker");
        assert_eq!(
            lookup_role(&exact, "Worker").ok().unwrap()["key"],
            "reviewer"
        );
        exact["roles"][3]["title"] = json!("old-dev");
        assert_eq!(
            lookup_role(&exact, "old-dev").ok().unwrap()["key"],
            "old-dev"
        );
    }
}

#[cfg(test)]
#[test]
fn role_lookup_accepts_every_old_title_and_its_shared_display() {
    let aliases: std::collections::HashMap<String, String> =
        serde_json::from_str(include_str!("../../../../ui/src/team/role-titles.json")).unwrap();
    assert_eq!(
        aliases.get("Разработка").map(String::as_str),
        Some("Development")
    );
    for (old, shown) in aliases {
        let roles = json!({"roles": [{"key": "original-key", "title": old}]});
        for name in [&old, &shown] {
            assert_eq!(
                lookup_role(&roles, name).ok().map(|role| &role["key"]),
                Some(&json!("original-key")),
                "{old} -> {shown}",
            );
        }
    }
}
