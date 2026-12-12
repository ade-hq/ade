use std::process::ExitCode;

use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Args, Client, Failure,
    args::Options,
    commands::{find, is_uuid},
    output::{field, items},
};

pub(super) enum Write {
    Create {
        task: String,
        branch: String,
        existing: bool,
        base: Option<String>,
    },
    Remove {
        name: String,
        delete_branch: bool,
        external: bool,
        digest: Option<String>,
    },
}

impl Write {
    pub fn parse(action: &str, words: &[&str]) -> Result<Self, Failure> {
        match action {
            "create" => {
                let options =
                    Options::parse(words, &["--branch", "--existing-branch", "--base"], &[])?;
                let task = options.one_name()?;
                let existing = options.value("--existing-branch");
                let branch = options.value("--branch");
                let base = options.value("--base");
                if existing.is_some() && (branch.is_some() || base.is_some()) {
                    return Err(Failure::usage(
                        "--existing-branch cannot be used with --branch or --base",
                    ));
                }
                Ok(Self::Create {
                    branch: existing.or(branch).unwrap_or(&task).to_owned(),
                    task,
                    existing: existing.is_some(),
                    base: base.map(str::to_owned),
                })
            }
            "remove" => {
                let options = Options::parse(
                    words,
                    &["--accept-ignored"],
                    &["--delete-branch", "--external"],
                )?;
                Ok(Self::Remove {
                    name: options.one_name()?,
                    delete_branch: options.has("--delete-branch"),
                    external: options.has("--external"),
                    digest: options.value("--accept-ignored").map(str::to_owned),
                })
            }
            _ => unreachable!("known worktree subcommand"),
        }
    }
}

pub(super) async fn execute(
    client: &mut Client<'_>,
    project: &str,
    command: &Write,
    args: &Args,
) -> Result<ExitCode, Failure> {
    let result = match command {
        Write::Create {
            task,
            branch,
            existing,
            base,
        } => {
            let mode = if *existing { "existing" } else { "new" };
            let mut input =
                json!({"project_id":project,"task":task,"branch":{"name":branch,"mode":mode}});
            let base = if *existing {
                None
            } else if base.is_some() {
                base.clone()
            } else {
                Some(default_base(client, project).await?)
            };
            if let Some(base) = &base {
                input["base"] = json!({"ref":base});
            }
            let mut result = client
                .write("worktree.create", input, args.op_id, None)
                .await?;
            if let Some(base) = base {
                if !args.json {
                    println!(
                        "Base {base} at {}",
                        field(&result["worktree"], "base_commit")
                    );
                }
                result["base_ref"] = json!(base);
            }
            if !args.json {
                let worktree = &result["worktree"];
                println!("{}\t{}", field(worktree, "id"), field(worktree, "path"));
            }
            result
        }
        Write::Remove {
            name,
            delete_branch,
            external,
            digest,
        } => {
            let worktree = lookup(client, project, name).await?;
            let id = worktree["id"]
                .as_str()
                .ok_or_else(|| Failure::unknown(None))?;
            let result = remove(
                client,
                id,
                *delete_branch,
                *external,
                digest.as_deref(),
                args.op_id,
            )
            .await
            .map_err(|failure| ignored(failure, id, *delete_branch, *external, args))?;
            if !args.json {
                println!(
                    "Removed {} ({})",
                    field(&result, "removed_path"),
                    field(&result["evidence"], "kind")
                );
            }
            result
        }
    };
    if args.json {
        println!("{result}");
    }
    Ok(ExitCode::SUCCESS)
}

async fn default_base(client: &mut Client<'_>, project: &str) -> Result<String, Failure> {
    let row = if client.welcome.principal.project_id.is_some() {
        client.call("control.context", json!({})).await?["project"].clone()
    } else {
        let projects = client.call("project.list", json!({})).await?;
        find(&projects["projects"], "id", project)
            .cloned()
            .ok_or_else(|| Failure::not_found("Project was not found"))?
    };
    row["default_branch"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Failure::usage("This project has no default branch. Specify --base REF."))
}

pub(super) async fn lookup(
    client: &mut Client<'_>,
    project: &str,
    name: &str,
) -> Result<Value, Failure> {
    let rows = client
        .call("worktree.list", json!({"project_id":project}))
        .await?;
    let row = if is_uuid(name) {
        find(&rows["worktrees"], "id", name)
    } else {
        items(&rows, "worktrees").find(|row| row["task"] == name && row["location"] == "sibling")
    };
    row.cloned()
        .ok_or_else(|| Failure::not_found("Worktree was not found in this project"))
}

pub(super) async fn remove(
    client: &mut Client<'_>,
    id: &str,
    delete_branch: bool,
    external: bool,
    digest: Option<&str>,
    op_id: Option<Uuid>,
) -> Result<Value, Failure> {
    let mut input =
        json!({"worktree_id":id,"delete_branch":delete_branch,"confirm_external":external});
    if let Some(digest) = digest {
        input["ignored_digest"] = json!(digest);
    }
    client.write("worktree.remove", input, op_id, None).await
}

fn ignored(
    mut failure: Failure,
    id: &str,
    delete_branch: bool,
    external: bool,
    args: &Args,
) -> Failure {
    if failure.error.code != "worktree_has_ignored" {
        return failure;
    }
    let Some(digest) = failure.error.details.get("digest").and_then(Value::as_str) else {
        return failure;
    };
    let mut next = format!("ade worktree remove {id} --accept-ignored {digest}");
    if delete_branch {
        next.push_str(" --delete-branch");
    }
    if external {
        next.push_str(" --external");
    }
    if let Some(project) = &args.project {
        next.push_str(&format!(" --project {}", shell_word(project)));
    }
    if let Some(session) = &args.session {
        next.push_str(&format!(" --session {}", shell_word(session)));
    }
    if args.json {
        failure.error.details.insert("command".into(), json!(next));
    } else {
        let count = failure
            .error
            .details
            .get("count")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        eprintln!("Ignored files ({count}), digest {digest}");
        if let Some(groups) = failure
            .error
            .details
            .get("groups")
            .and_then(Value::as_array)
        {
            for group in groups {
                eprintln!("  {}\t{}", shell_word(field(group, "path")), group["files"]);
            }
        }
        if failure.error.details.get("truncated") == Some(&json!(true)) {
            eprintln!("  Additional groups omitted");
        }
        eprintln!("{next}");
    }
    failure
}

fn shell_word(text: &str) -> String {
    format!(
        "'{}'",
        text.replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace(['\r', '\n'], " ")
    )
}
