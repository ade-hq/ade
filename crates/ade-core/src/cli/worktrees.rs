use std::{collections::BTreeMap, process::ExitCode, time::Duration};

use ade_platform::{
    NameProblem,
    portable::names::{SLUG_MAX, check_slug},
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::wire::worktrees::CLEANUP_FEATURE;

use super::{
    Args, Client, Failure,
    args::Options,
    commands::{find, is_uuid},
    output::{field, items},
    wire::old_core,
};

/// A page of the plan ends after 10 s, but its first folder can wait for the project's queue.
const PLAN_MS: u32 = 90_000;
/// The queue, the measuring and the 120 s that Git has for a folder with a large build.
const REMOVAL_BOUND: Duration = Duration::from_secs(200);
/// How many names a sentence holds before it counts the rest.
const NAMED: usize = 20;

pub(super) enum Write {
    Create {
        task: String,
        branch: Option<String>,
        existing: bool,
        base: Option<String>,
    },
    Remove {
        name: String,
        delete_branch: bool,
        external: bool,
        digest: Option<String>,
    },
    /// Without names it lists the folders and removes nothing.
    Cleanup {
        remove: Vec<String>,
    },
    Log {
        limit: Option<u16>,
    },
}

impl Write {
    /// Whether one `--op-id` names what the command does.
    pub fn receipt(&self) -> bool {
        match self {
            Self::Create { .. } | Self::Remove { .. } => true,
            Self::Cleanup { remove } => remove.len() == 1,
            Self::Log { .. } => false,
        }
    }

    pub fn parse(action: &str, words: &[&str]) -> Result<Self, Failure> {
        match action {
            "create" => {
                let options =
                    Options::parse(words, &["--branch", "--existing-branch", "--base"], &[])?;
                let task = options.one_name()?.to_ascii_lowercase();
                let existing = options.value("--existing-branch");
                let branch = options.value("--branch");
                let base = options.value("--base");
                if existing.is_some() && (branch.is_some() || base.is_some()) {
                    return Err(Failure::usage(
                        "--existing-branch cannot be used with --branch or --base",
                    ));
                }
                check_slug(&task).map_err(|problem| match problem {
                    NameProblem::ReservedName => Failure::usage(format!(
                        "{} is a reserved Windows device name.",
                        task.to_ascii_uppercase()
                    )),
                    _ => Failure::usage(
                        "A folder name has 1 to 64 letters A-Z, digits or hyphens, and no hyphen at either end. Example: DEMO-2.",
                    ),
                })?;
                Ok(Self::Create {
                    branch: existing.or(branch).map(str::to_owned),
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
            "cleanup" => match words {
                [] => Ok(Self::Cleanup { remove: Vec::new() }),
                ["--remove", names @ ..]
                    if !names.is_empty() && !names.iter().any(|name| name.starts_with('-')) =>
                {
                    Ok(Self::Cleanup {
                        remove: names.iter().map(|name| (*name).to_owned()).collect(),
                    })
                }
                _ => Err(Failure::usage(
                    "Use worktree cleanup [--remove WORKTREE...]",
                )),
            },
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
            let base = if *existing {
                None
            } else if base.is_some() {
                base.clone()
            } else {
                Some(default_base(client, project).await?)
            };
            let mut name = task.clone();
            let mut next = 2_u64;
            let mut result = loop {
                let branch_name = branch.as_deref().unwrap_or(&name);
                let mut input = json!({"project_id":project,"task":name,
                    "branch":{"name":branch_name,"mode":mode}});
                if let Some(base) = &base {
                    input["base"] = json!({"ref":base});
                }
                let mut failure = match client
                    .write("worktree.create", input, args.op_id, None)
                    .await
                {
                    Ok(result) => break result,
                    Err(failure) => failure,
                };
                let path_taken = failure.error.code == "worktree_path_taken";
                let branch_taken = failure.error.code == "branch_exists";
                if path_taken && failure.awaited_approval {
                    failure.error.message = format!(
                        "Folder {name} was taken while the approval waited. Run the command again."
                    );
                    return Err(failure);
                }
                let numbered_branch_taken = branch_taken && branch.is_none() && name != *task;
                // An explicit receipt or an approval belongs to one exact request.
                if (path_taken || numbered_branch_taken)
                    && !failure.error.admitted
                    && !failure.awaited_approval
                    && args.op_id.is_none()
                {
                    name = numbered_name(task, next);
                    next += 1;
                    continue;
                }
                if path_taken && !failure.error.admitted && args.op_id.is_some() {
                    failure.error.message =
                        format!("{name} was taken. Choose another task key or folder name.");
                } else if branch_taken {
                    failure.error.message = if branch_name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-._/".contains(&byte))
                    {
                        format!(
                            "Branch {branch_name} already exists. Use --existing-branch {branch_name} to continue that work, or --branch NAME for a new branch."
                        )
                    } else {
                        format!(
                            "Branch {branch_name:?} already exists. Pass its name to --existing-branch to continue that work, or use --branch NAME for a new branch."
                        )
                    };
                }
                return Err(failure);
            };
            if let Some(base) = base {
                if !args.json {
                    println!(
                        "Base {base} at {}",
                        field(&result["worktree"], "base_commit")
                    );
                }
                result["base_ref"] = json!(base);
            }
            if name != *task {
                result["name_taken"] = json!(task);
            }
            if !args.json {
                let worktree = &result["worktree"];
                let actual = field(worktree, "task");
                if name == *task {
                    println!("Folder {actual}");
                } else {
                    println!("Folder {actual} ({task} was taken)");
                }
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
        Write::Cleanup { remove } if remove.is_empty() => list(client, project, args).await?,
        Write::Cleanup { remove } => return clean(client, project, remove, args).await,
        Write::Log { limit } => log(client, project, *limit, args).await?,
    };
    if args.json {
        println!("{result}");
    }
    Ok(ExitCode::SUCCESS)
}

fn numbered_name(task: &str, number: u64) -> String {
    let suffix = format!("-{number}");
    let end = task.len().min(SLUG_MAX - suffix.len());
    format!("{}{suffix}", task[..end].trim_end_matches('-'))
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
    named(&listed(client, project).await?, name).cloned()
}

/// The project's folders, compared with Git just now.
async fn listed(client: &mut Client<'_>, project: &str) -> Result<Value, Failure> {
    client
        .call("worktree.list", json!({"project_id":project}))
        .await
}

fn named<'a>(rows: &'a Value, name: &str) -> Result<&'a Value, Failure> {
    let row = if is_uuid(name) {
        find(&rows["worktrees"], "id", name)
    } else {
        items(rows, "worktrees").find(|row| row["task"] == name && row["location"] == "sibling")
    };
    row.ok_or_else(|| Failure::not_found(format!("Worktree {name} was not found in this project")))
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
    client
        .write("worktree.remove", input, op_id, None)
        .await
        .map_err(|mut failure| {
            if failure.error.code == "worktree_kept"
                && failure.error.details.get("reason") == Some(&json!("pinned"))
            {
                failure.error.message = PINNED.into();
            }
            failure
        })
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
    let next = as_caller(next, args);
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
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The command with the project and the session of this one, so that it works as it is printed.
fn as_caller(mut command: String, args: &Args) -> String {
    if let Some(project) = &args.project {
        command.push_str(&format!(" --project {}", shell_word(project)));
    }
    if let Some(session) = &args.session {
        command.push_str(&format!(" --session {}", shell_word(session)));
    }
    command
}

const PINNED: &str =
    "The owner pinned it. Only the owner can take the pin off, in the \"Worktree\" tab.";
const CUT_OFF: &str = "The removal was cut off half way, and some files are already deleted. The branch is intact, and the removal can be finished.";

fn knows_cleanup(client: &Client<'_>) -> Result<(), Failure> {
    let features = &client.welcome.features;
    if features.iter().any(|feature| feature == CLEANUP_FEATURE) {
        Ok(())
    } else {
        Err(old_core())
    }
}

/// The core's judgement of every folder of the project, or of one.
async fn plan(
    client: &mut Client<'_>,
    project: &str,
    only: Option<&str>,
) -> Result<Value, Failure> {
    let mut input = json!({"project_id":project});
    if let Some(id) = only {
        input["worktree_ids"] = json!([id]);
    }
    let mut plan = client
        .wait_call("worktree.cleanup.plan", input.clone(), PLAN_MS)
        .await?;
    while !plan["next"].is_null() {
        input["after"] = plan["next"].take();
        let mut page = client
            .wait_call("worktree.cleanup.plan", input.clone(), PLAN_MS)
            .await?;
        plan["next"] = page["next"].take();
        if let (Some(folders), Some(more)) = (
            plan["folders"].as_array_mut(),
            page["folders"].as_array_mut(),
        ) {
            folders.append(more);
        }
    }
    Ok(plan)
}

/// `ade worktree cleanup`: what can go and why the rest stays. The plan compares each folder with
/// the core's row, so the rows are read from Git first.
async fn list(client: &mut Client<'_>, project: &str, args: &Args) -> Result<Value, Failure> {
    knows_cleanup(client)?;
    let rows = listed(client, project).await?;
    let plan = plan(client, project, None).await?;
    if args.json {
        return Ok(plan);
    }
    let folders: Vec<_> = items(&plan, "folders")
        .filter(|folder| folder["reason"] != "main_folder")
        .collect();
    let names = Names::read(client, project, &folders).await;
    let held = |holds: Value| {
        folders
            .iter()
            .copied()
            .filter(move |folder| folder["holds"] == holds)
            .collect::<Vec<_>>()
    };
    let groups = [
        ("Can be removed", held(Value::Null)),
        ("Can be removed by hand", held(json!("automatic"))),
        ("Will stay", held(json!("all"))),
    ];
    let stay = groups[2].1.len();
    if plan["mode"] == "off" {
        println!("Cleanup is off in Settings");
    }
    if folders.len() == stay {
        println!("Nothing to remove yet");
    } else {
        println!(
            "Can be removed: {}. Will stay: {stay}.",
            folders.len() - stay
        );
    }
    for (title, folders) in &groups {
        if folders.is_empty() {
            continue;
        }
        println!("\n{title}");
        for folder in folders {
            let id = field(folder, "worktree_id");
            println!(
                "{id}\t{}\t{}",
                find(&rows["worktrees"], "id", id).map_or("-", name),
                field(folder, "branch")
            );
            for line in why(folder, &plan, &names, args) {
                println!("  {line}");
            }
        }
    }
    if let Some(folder) = groups[0].1.first().or(groups[1].1.first()) {
        let command = format!(
            "ade worktree cleanup --remove {}",
            field(folder, "worktree_id")
        );
        println!("\nRemove by name: {}", as_caller(command, args));
    }
    Ok(plan)
}

/// The slug that the commands take, or the path of a folder that has none.
fn name(row: &Value) -> &str {
    row["task"].as_str().unwrap_or_else(|| field(row, "path"))
}

/// `ade worktree cleanup --remove`: one removal for each named folder, in the order given. A
/// folder that is kept does not stop the others. A lost answer does: that folder may be gone
/// already, and the ones after it were never asked for.
async fn clean(
    client: &mut Client<'_>,
    project: &str,
    wanted: &[String],
    args: &Args,
) -> Result<ExitCode, Failure> {
    knows_cleanup(client)?;
    let rows = listed(client, project).await?;
    // A wrong name ends the command before anything is removed.
    let mut folders: Vec<(&str, &str)> = Vec::new();
    for word in wanted {
        let row = named(&rows, word)?;
        let id = field(row, "id");
        if !folders.iter().any(|(known, _)| *known == id) {
            folders.push((id, name(row)));
        }
    }
    let mut removals = Vec::new();
    let mut exit = 0;
    let mut rest = &folders[folders.len()..];
    for (at, (id, name)) in folders.iter().enumerate() {
        let judged = plan(client, project, Some(id)).await.and_then(|judged| {
            // It went after the names were read.
            if judged["folders"][0].is_null() {
                return Err(Failure::not_found(format!(
                    "Worktree {name} was not found in this project"
                )));
            }
            Ok(judged)
        });
        let mut judged = match judged {
            Ok(judged) => judged,
            Err(failure) => {
                exit = if exit == 0 { failure.exit } else { exit };
                if matches!(failure.exit, 5 | 7) {
                    failure.print(args.json);
                    rest = &folders[at..];
                    break;
                }
                if !args.json {
                    eprintln!("Worktree {name}");
                    failure.print(false);
                }
                removals.push(json!({"worktree_id":id,"error":failure.error}));
                continue;
            }
        };
        let shown =
            json!({"branch":judged["folders"][0]["branch"],"head":judged["folders"][0]["head"]});
        let removed = client
            .write(
                "worktree.remove",
                json!({"worktree_id":id,"cleanup":shown}),
                args.op_id,
                Some(REMOVAL_BOUND),
            )
            .await;
        let failure = match removed {
            Ok(result) => {
                if !args.json {
                    println!(
                        "Removed {} ({})",
                        field(&result, "removed_path"),
                        field(&result["evidence"], "kind")
                    );
                }
                removals.push(json!({"worktree_id":id,"result":result}));
                continue;
            }
            Err(failure) => failure,
        };
        exit = if exit == 0 { failure.exit } else { exit };
        let lost = failure.exit == 5;
        if args.json {
            // The answer has it.
        } else if lost {
            println!(
                "No answer about {name}: it may be removed already. Check with: {}",
                as_caller("ade worktree log".into(), args)
            );
        } else if failure.error.code == "worktree_kept" {
            let details = Value::Object(failure.error.details.clone());
            let mut folder = judged["folders"][0].take();
            folder["reason"] = details["reason"].clone();
            folder["holds"] = json!("all");
            folder["details"] = details;
            // The files came after that reading, and the refusal has no digest for the command.
            if folder["reason"] == "ignored_files"
                && let Ok(mut now) = plan(client, project, Some(id)).await
                && now["folders"][0]["reason"] == "ignored_files"
            {
                folder = now["folders"][0].take();
            }
            let names = Names::read(client, project, &[&folder]).await;
            println!(
                "Kept {name}: {}",
                why(&folder, &judged, &names, args).join(" ")
            );
        } else {
            eprintln!("Worktree {name}");
            failure.print(false);
        }
        removals.push(json!({"worktree_id":id,"error":failure.error}));
        if lost {
            rest = &folders[at + 1..];
            break;
        }
    }
    if args.json {
        let rest: Vec<_> = rest.iter().map(|(id, _)| id).collect();
        println!("{}", json!({"removals":removals,"not_tried":rest}));
    } else if !rest.is_empty() {
        let rest: Vec<_> = rest.iter().map(|(_, name)| *name).collect();
        println!("Not tried: {}", rest.join(", "));
    }
    Ok(ExitCode::from(exit))
}

/// What the answers name only by an id. A name that cannot be read is left out of its sentence.
struct Names {
    terminals: Value,
    roles: Value,
    tasks: BTreeMap<String, String>,
}

impl Names {
    async fn read(client: &mut Client<'_>, project: &str, folders: &[&Value]) -> Self {
        let kept = |reason: &str| folders.iter().any(|folder| folder["reason"] == reason);
        let scope = json!({"project_id":project});
        let mut names = Self {
            terminals: Value::Null,
            roles: Value::Null,
            tasks: BTreeMap::new(),
        };
        if kept("in_use") {
            let read = client.call("terminal.list", scope.clone()).await;
            names.terminals = read.unwrap_or_default();
        }
        if kept("will_resume") {
            names.roles = client.call("role.list", scope).await.unwrap_or_default();
        }
        let tasks = folders
            .iter()
            .filter(|folder| folder["reason"] == "task_open")
            .flat_map(|folder| items(&folder["details"], "task_ids"));
        names.tasks = task_keys(client, tasks).await;
        names
    }
}

async fn task_keys<'a>(
    client: &mut Client<'_>,
    ids: impl Iterator<Item = &'a Value>,
) -> BTreeMap<String, String> {
    let mut keys = BTreeMap::new();
    for id in ids.filter_map(Value::as_str) {
        if !keys.contains_key(id)
            && let Ok(found) = client
                .call("task.get", json!({"task":{"task_id":id}}))
                .await
            && let Some(key) = found["task"]["key"].as_str()
        {
            keys.insert(id.to_owned(), key.to_owned());
        }
    }
    keys
}

/// The reason of a folder and what to do about it, in the words of the "Worktree" tab. Where those
/// point at the screen, the sentence has the command.
fn why(folder: &Value, plan: &Value, names: &Names, args: &Args) -> Vec<String> {
    let details = &folder["details"];
    let id = field(folder, "worktree_id");
    let cut_off = folder["partly_removed"] == true;
    let Some(reason) = folder["reason"].as_str() else {
        return cut_off.then(|| CUT_OFF.to_owned()).into_iter().collect();
    };
    let of = |key: &str, name: &dyn Fn(&str) -> Option<String>| -> Vec<String> {
        items(details, key)
            .filter_map(Value::as_str)
            .filter_map(name)
            .collect()
    };
    let line: String = match reason {
        "pinned" => PINNED.into(),
        "external" => format!(
            "It is outside the projects folder. Remove it with: {}",
            as_caller(format!("ade worktree remove {id} --external"), args)
        ),
        "busy" => "The folder is being created or removed right now.".into(),
        "missing" => {
            "The folder is not in its place. Connect the disk or put the folder back.".into()
        }
        "in_use" => {
            let found = of("terminal_ids", &|id| {
                let terminal = find(&names.terminals["terminals"], "id", id)?;
                let title = terminal["title_user"].as_str();
                title.or(terminal["title"].as_str()).map(str::to_owned)
            });
            match found.as_slice() {
                [] => "A terminal is open here. Finish the work in it.".into(),
                [one] => format!("A terminal is open here: {one}. Finish the work in it."),
                many => format!(
                    "Terminals are open here: {}. Finish the work in them.",
                    many.join(", ")
                ),
            }
        }
        "may_be_in_use" => "Some programs may still be running here. adehq checks again after the computer restarts.".into(),
        "outside_program" => match of("programs", &|name| Some(name.to_owned())).as_slice() {
            [one] => format!("A program is running in the folder: {one}. Close it."),
            many => format!(
                "Programs are running in the folder: {}. Close them.",
                many.join(", ")
            ),
        },
        "will_resume" => {
            let mut roles = items(&names.roles, "roles").filter(|role| role["worktree_id"] == id);
            match (roles.next(), roles.next()) {
                (Some(role), None) => format!(
                    "Agent {} is due to continue here. Let it continue or stop it.",
                    field(role, "key")
                ),
                _ => "An agent is due to continue here. Let it continue or stop it.".into(),
            }
        }
        "task_open" => match of("task_ids", &|id| names.tasks.get(id).cloned()).as_slice() {
            [] => "The task is still open.".into(),
            [one] => format!("Task {one} is still open."),
            many => format!("Tasks {} are still open.", many.join(", ")),
        },
        "run_folder" => {
            "The project's Run uses this folder. Choose another folder for it.".into()
        }
        "locked" => match details["lock_reason"].as_str().filter(|why| !why.is_empty()) {
            Some(why) => format!(
                "The folder is locked in Git: {why}. Unlock it with git worktree unlock."
            ),
            None => "The folder is locked in Git. Unlock it with git worktree unlock.".into(),
        },
        "submodules" => "The folder has Git submodules, and adehq does not remove such folders. Remove it in a terminal.".into(),
        "uncommitted" => {
            let files = details["modified"].as_u64().unwrap_or_default()
                + details["untracked"].as_u64().unwrap_or_default();
            if cut_off {
                return vec![format!(
                    "The removal was cut off half way, and the folder has new files: {files}. Move them elsewhere, then finish the removal."
                )];
            }
            format!("Files not saved in Git: {files}. Commit or delete them.")
        }
        "not_in_main" | "pushed_only" if details["merge_recorded"] == true => {
            "The merge is not visible on this computer yet. Update the project's main branch.".into()
        }
        "not_in_main" | "pushed_only" => "These changes are not in the main branch on this computer yet. If they are already merged, update it.".into(),
        "ignored_files" => {
            let (next, command) = match folder["ignored_digest"].as_str() {
                Some(digest) => (
                    "Then",
                    format!("ade worktree remove {id} --accept-ignored {digest}"),
                ),
                // The core gives no digest before the finish. It refuses this one and prints the whole.
                None if cut_off => (
                    "While such files are there, the next command deletes nothing: it lists them and prints the command that confirms them",
                    format!("ade worktree remove {id}"),
                ),
                // They may be gone again, and a plain removal would then delete the folder at once.
                None => ("Then", format!("ade worktree cleanup --remove {id}")),
            };
            format!(
                "It has files that are not in Git: {}. They are deleted with the folder, so check them first. {next}: {}",
                ignored_names(details),
                as_caller(command, args)
            )
        }
        "not_by_ade" => "adehq did not make this folder and will not remove it by itself.".into(),
        "no_closed_task" => "The folder has no task.".into(),
        "changed_since_close" => "The branch or commit in the folder changed after the task closed. Check what was added.".into(),
        "changed_since_plan" => "The folder changed while the list was open. It stays.".into(),
        "removal_failed" => format!(
            "The last removal failed: {}. adehq will try again.",
            field(details, "code")
        ),
        "waiting" if plan["mode"] == "automatic" => {
            format!("Can be removed automatically {}.", field(details, "until"))
        }
        "waiting" => format!("The task closed {}.", closed_at(details, plan)),
        "not_checked" if folder["holds"] == "automatic" => {
            "On this system adehq cannot see which programs are open in a folder, so it only suggests.".into()
        }
        "not_checked" => "The folder could not be checked, so it stays. Run the command again or check the folder in a terminal.".into(),
        other => other.to_owned(),
    };
    cut_off
        .then(|| CUT_OFF.to_owned())
        .into_iter()
        .chain([line])
        .collect()
}

/// The files that keep a folder by their top names. Whoever accepts them learns the number of all.
fn ignored_names(details: &Value) -> String {
    let named: Vec<_> = items(details, "groups")
        .take(NAMED)
        .map(|group| match group["files"].as_u64() {
            Some(files) if files > 1 => format!("{} ({files})", field(group, "path")),
            _ => field(group, "path").to_owned(),
        })
        .collect();
    let groups = details["groups"].as_array().map_or(0, Vec::len);
    let counted: u64 = items(details, "groups")
        .filter_map(|group| group["files"].as_u64())
        .sum();
    let all = details["count"].as_u64().unwrap_or(counted);
    let names = named.join(", ");
    match groups - named.len() {
        0 if all <= counted => names,
        more if more > 0 && all <= counted => {
            format!("{names} and {more} more, {all} files in all")
        }
        // The core cut the names too, so how many are missing here is not known.
        _ => format!("{names}, {all} files in all"),
    }
}

/// The core names the close. Where it cannot, the waiting time ends `days` after it.
fn closed_at(details: &Value, plan: &Value) -> String {
    if let Some(closed) = details["closed_at"].as_str() {
        return closed.to_owned();
    }
    let until = field(details, "until");
    chrono::DateTime::parse_from_rfc3339(until)
        .ok()
        .and_then(|until| {
            until.checked_sub_days(chrono::Days::new(plan["days"].as_u64().unwrap_or_default()))
        })
        .map_or_else(
            || until.to_owned(),
            |closed| closed.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        )
}

/// `ade worktree log`: what was removed in the last 30 days, when, by whom and its size.
async fn log(
    client: &mut Client<'_>,
    project: &str,
    limit: Option<u16>,
    args: &Args,
) -> Result<Value, Failure> {
    knows_cleanup(client)?;
    let mut input = json!({"project_id":project});
    if let Some(limit) = limit {
        input["limit"] = limit.into();
    }
    let result = client.call("worktree.cleanup.log", input).await?;
    if args.json {
        return Ok(result);
    }
    let ids = items(&result, "entries").flat_map(|entry| items(entry, "task_ids"));
    let keys = task_keys(client, ids).await;
    for entry in items(&result, "entries") {
        let tasks: Vec<_> = items(entry, "task_ids")
            .filter_map(|id| keys.get(id.as_str()?).map(String::as_str))
            .collect();
        let size = match (entry["freed_bytes"].as_u64(), field(entry, "outcome")) {
            (Some(bytes), _) => size(bytes),
            (None, "removed") => "size unknown".into(),
            _ => "-".into(),
        };
        println!(
            "{}\t{}\t{}\t{}\t{size}",
            field(entry, "at"),
            field(entry, "path"),
            if tasks.is_empty() {
                "-".to_owned()
            } else {
                tasks.join(", ")
            },
            remover(&entry["by"]),
        );
        match field(entry, "outcome") {
            "leftover" => println!(
                "  The folder was not deleted completely. What is left: {}",
                field(entry, "leftover_path")
            ),
            "failed" => println!("  Could not be removed: {}", field(entry, "code")),
            _ => {}
        }
    }
    if items(&result, "entries").next().is_none() {
        println!("Nothing was removed in 30 days");
    }
    if !result["next"].is_null() {
        println!("Older removals: --limit N, up to 100.");
    }
    Ok(result)
}

fn remover(by: &Value) -> &str {
    match field(by, "kind") {
        "automatic" => "automatically",
        "owner" => "by the owner",
        "phone" => "from the phone",
        "role" => by["key"].as_str().unwrap_or("by an agent"),
        "cli" => "from the command line",
        other => other,
    }
}

/// Decimal units and one digit after the point, as the screen writes a size.
fn size(bytes: u64) -> String {
    let (unit, name) = match bytes {
        0..1_000 => (1.0, "B"),
        1_000..1_000_000 => (1e3, "KB"),
        1_000_000..1_000_000_000 => (1e6, "MB"),
        _ => (1e9, "GB"),
    };
    let value = (bytes as f64 / unit * 10.0).round() / 10.0;
    format!("{value} {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_uses_the_same_folder_for_all_ascii_case_variants() {
        for key in ["DEMO-2", "Demo-2", "demo-2"] {
            let parsed = Write::parse("create", &[key])
                .unwrap_or_else(|failure| panic!("{}", failure.error.message));
            let Write::Create { task, branch, .. } = parsed else {
                panic!("expected worktree create");
            };
            assert_eq!(task, "demo-2");
            assert!(branch.is_none());
        }
    }

    #[test]
    fn numbered_folders_use_the_lowercase_key_and_fit_the_portable_limit() {
        assert_eq!(numbered_name("demo-2", 2), "demo-2-2");
        assert_eq!(numbered_name("demo-2", 3), "demo-2-3");

        let stem = "a".repeat(SLUG_MAX - 3);
        let key = format!("{stem}-xy");
        let second = numbered_name(&key, 2);
        let tenth = numbered_name(&key, 10);
        assert_eq!(second, format!("{stem}-2"));
        assert_eq!(tenth, format!("{stem}-10"));
        assert!(check_slug(&second).is_ok());
        assert!(check_slug(&tenth).is_ok());
    }

    #[test]
    fn create_rejects_windows_device_names_on_every_platform() {
        for key in ["con", "NUL", "Com1"] {
            let Err(failure) = Write::parse("create", &[key]) else {
                panic!("accepted device name {key}");
            };
            assert_eq!(
                failure.error.message,
                format!(
                    "{} is a reserved Windows device name.",
                    key.to_ascii_uppercase()
                )
            );
        }
    }

    #[test]
    fn a_size_reads_as_on_the_screen() {
        let sizes = [0, 999, 1_000, 12_345_678, 100_000_000, 1_460_000_000];
        assert_eq!(
            sizes.map(super::size),
            ["0 B", "999 B", "1 KB", "12.3 MB", "100 MB", "1.5 GB"]
        );
    }
}
