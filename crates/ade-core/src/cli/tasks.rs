mod brief;
mod show;

use std::{
    fs::File,
    io::{self, Read},
    process::ExitCode,
    time::Duration,
};

use serde_json::{Value, json};

use crate::wire::{control::ControlSet, tasks::NOT_DONE_FEATURE};

use super::{
    Args, Client, Failure,
    args::Options,
    commands::{find, is_uuid, role, role_terminal},
    output::{field, items, row},
    repeat, strictness, worktrees,
};

pub(super) const REPORT_LIMIT: u64 = 256 * 1024;

pub(super) fn render_brief(bytes: &[u8]) -> Result<String, Failure> {
    brief::render_brief(bytes)
}

pub(super) struct Command {
    pub(super) op: &'static str,
    input: Value,
    target: Option<Option<String>>,
    links: Vec<(&'static str, String)>,
    assignment: Option<Assignment>,
    from: Option<String>,
    to: Option<String>,
    keys: Vec<String>,
    worktree: Option<String>,
}

impl Command {
    pub(super) fn parse(action: &str, words: &[&str]) -> Result<Self, Failure> {
        let mut command = Self {
            op: match action {
                "list" => "task.list",
                "show" => "task.get",
                "events" => "task.events",
                "report" => "task.report",
                "create" => "task.create",
                "update" => "task.update",
                "comment" => "task.comment",
                "archive" => "task.archive",
                "dispatch" => "task.dispatch",
                "return" => "task.return",
                "recall" => "task.recall",
                "reassign" => "task.reassign",
                "close" => "task.close",
                "reopen" => "task.reopen",
                _ => return Err(Failure::usage("Unknown task command")),
            },
            input: json!({}),
            target: None,
            links: Vec::new(),
            assignment: None,
            from: None,
            to: None,
            keys: Vec::new(),
            worktree: None,
        };
        let options = match action {
            "list" => Options::parse(
                words,
                &["--board-status", "--assignee", "--label", "--sprint"],
                &["--mine", "--closed", "--active", "--archived"],
            )?,
            "create" => Options::parse(
                words,
                &[
                    "--title",
                    "--kind",
                    "--body",
                    "--words",
                    "--said-at",
                    "--source",
                    "--parent",
                    "--stacked-on",
                    "--target",
                    "--key",
                    "--board-status",
                    "--position",
                    "--assignees",
                    "--labels",
                    "--sprint",
                ],
                &[],
            )?,
            "update" => Options::parse(
                words,
                &[
                    "--title",
                    "--kind",
                    "--body",
                    "--words",
                    "--said-at",
                    "--source",
                    "--head",
                    "--stacked-on",
                    "--target",
                    "--max-rounds",
                    "--worktree",
                    "--parent",
                    "--board-status",
                    "--position",
                    "--assignees",
                    "--labels",
                    "--sprint",
                ],
                &[],
            )?,
            "comment" => Options::parse(words, &["--body"], &[])?,
            "dispatch" => Options::parse(
                words,
                &[
                    "--to",
                    "--for",
                    "--note",
                    "--continues",
                    "--cause",
                    "--same-maker",
                    "--review-part",
                    "--review-plan",
                ],
                &[],
            )?,
            "return" => Options::parse_repeating(
                words,
                &["--summary", "--head", "--report"],
                &["--ready", "--blocked", "--declined", "--all-done"],
                Some("--not-done"),
            )?,
            "recall" => Options::parse(words, &["--why", "--queued-dispatch"], &["--split-round"])?,
            "reassign" => Options::parse(words, &["--from", "--to"], &[])?,
            "close" => Options::parse_repeating(
                words,
                &[
                    "--as",
                    "--by",
                    "--note",
                    "--gate",
                    "--first-gate",
                    "--reviews",
                    "--verdict",
                    "--serious",
                    "--dropped",
                    "--rollback",
                ],
                &["--withdraw"],
                Some("--commit"),
            )?,
            "reopen" => Options::parse(words, &["--why"], &["--regression"])?,
            _ => Options::parse(words, &[], &[])?,
        };
        match action {
            "list" | "create" if !options.names.is_empty() => {
                return Err(Failure::usage("This command takes no positional arguments"));
            }
            "list" | "create" | "report" | "reassign" => {}
            _ => command.target = Some(options.at_most_one()?),
        }
        match action {
            "list" => {
                command.input["state"] = json!(if options.has("--closed") {
                    "all"
                } else {
                    "open"
                });
                if options.has("--mine") {
                    command.input["holder"] = Value::Null;
                }
                let mut filter = json!({});
                strings(
                    &mut filter,
                    &options,
                    &[("--board-status", "status"), ("--label", "label")],
                );
                if let Some(assignee) = options.value("--assignee") {
                    filter["assignee"] = board_assignee(assignee)?;
                }
                if let Some(sprint) = options.value("--sprint") {
                    filter["sprint_id"] = json!(id(sprint, "Sprint id")?);
                }
                match (options.has("--active"), options.has("--archived")) {
                    (true, true) => return Err(Failure::usage("Choose --active or --archived")),
                    (true, false) => filter["archived"] = json!(false),
                    (false, true) => filter["archived"] = json!(true),
                    (false, false) => {}
                }
                if filter != json!({}) {
                    command.input["board"] = filter;
                }
            }
            "report" => {
                command.input["report_id"] = json!(id(&options.one_name()?, "Report id")?);
            }
            "create" | "update" => {
                let create = action == "create";
                if create {
                    options.require("--title")?;
                    options.require("--kind")?;
                }
                strings(
                    &mut command.input,
                    &options,
                    &[
                        ("--title", "title"),
                        ("--kind", "kind"),
                        ("--key", "key"),
                        ("--head", "head"),
                    ],
                );
                if let Some(body) = options.value("--body") {
                    command.input["body"] = json!(read_file(body, "body", 64 * 1024)?);
                }
                if options.has("--words") || options.has("--said-at") || options.has("--source") {
                    let time = chrono::DateTime::parse_from_rfc3339(options.require("--said-at")?)
                        .map_err(|_| Failure::usage("--said-at needs an RFC 3339 timestamp"))?;
                    command.input[if create { "words" } else { "add_words" }] = json!([{
                        "text":options.require("--words")?,
                        "said_at":crate::supervisor::timestamp(time.timestamp_millis()),
                        "source":options.require("--source")?
                    }]);
                }
                if !create && options.value("--parent") == Some("none") {
                    command.input["parent_id"] = Value::Null;
                } else {
                    command.link(&options, "--parent", "parent_id");
                }
                if !create && options.value("--stacked-on") == Some("none") {
                    command.input["stacked_on"] = Value::Null;
                } else {
                    command.link(&options, "--stacked-on", "stacked_on");
                }
                if let Some(branch) = options.value("--target") {
                    command.input["target"] = if !create && branch == "none" {
                        Value::Null
                    } else {
                        json!(branch)
                    };
                }
                number(
                    &mut command.input,
                    &options,
                    "--max-rounds",
                    "max_review_rounds",
                )?;
                command.worktree = options.value("--worktree").map(str::to_owned);
                let mut patch = json!({});
                strings(&mut patch, &options, &[("--board-status", "status")]);
                number(&mut patch, &options, "--position", "position")?;
                if let Some(assignees) = options.value("--assignees") {
                    let assignees = if assignees == "none" {
                        Vec::new()
                    } else {
                        assignees
                            .split(',')
                            .map(board_assignee)
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    patch["assignees"] = json!(assignees);
                }
                if let Some(labels) = options.value("--labels") {
                    let labels: Vec<String> = serde_json::from_str(labels)
                        .map_err(|_| Failure::usage("--labels requires a JSON array of strings"))?;
                    patch["labels"] = json!(labels);
                }
                if let Some(sprint) = options.value("--sprint") {
                    patch["sprint_id"] = if sprint == "none" {
                        Value::Null
                    } else {
                        json!(id(sprint, "Sprint id")?)
                    };
                }
                if patch != json!({}) {
                    command.input["board"] = patch;
                }
            }
            "comment" => {
                command.input["body"] =
                    json!(read_file(options.require("--body")?, "comment", 16 * 1024)?);
            }
            "dispatch" => {
                command.to = Some(options.require("--to")?.into());
                command.assignment = Some(Assignment::parse(&options, true)?);
                strings(&mut command.input, &options, &[("--note", "note")]);
            }
            "return" => {
                let result = options.one_of(&["--ready", "--blocked", "--declined"])?;
                command.input =
                    json!({"result":&result[2..],"summary":options.require("--summary")?});
                strings(&mut command.input, &options, &[("--head", "head")]);
                if let Some(path) = options.value("--report") {
                    command.input["report"] = json!(read_file(path, "report", REPORT_LIMIT)?);
                }
                if let Some(items) = left_out(&options)? {
                    if result != "--ready" {
                        return Err(Failure::usage(
                            "--all-done and --not-done go with --ready only",
                        ));
                    }
                    command.input["not_done"] = json!(items);
                }
            }
            "recall" | "reopen" => {
                command.input["why"] = json!(options.require("--why")?);
                if let Some(dispatch) = options.value("--queued-dispatch") {
                    command.input["queued_dispatch_id"] =
                        id(dispatch, "Queued dispatch id")?.into();
                }
                if options.has("--split-round") {
                    if command.input.get("queued_dispatch_id").is_some() {
                        return Err(Failure::usage(
                            "--split-round cannot be combined with --queued-dispatch",
                        ));
                    }
                    command.input["split_round"] = true.into();
                }
                if options.has("--regression") {
                    command.input["regression"] = true.into();
                }
            }
            "reassign" => {
                command.from = Some(options.require("--from")?.into());
                command.to = Some(options.require("--to")?.into());
                command.keys = options.names.into_iter().map(str::to_owned).collect();
            }
            "close" => {
                command.input["outcome"] = json!(options.require("--as")?);
                command.link(&options, "--by", "superseded_by");
                strings(&mut command.input, &options, &[("--note", "note")]);
                if options.has("--withdraw") {
                    command.input["withdraw"] = true.into();
                }
                let mut typed = json!({});
                strings(
                    &mut typed,
                    &options,
                    &[
                        ("--gate", "gate"),
                        ("--first-gate", "first_gate"),
                        ("--verdict", "verdict"),
                    ],
                );
                for name in ["reviews", "serious", "dropped", "rollback"] {
                    number(&mut typed, &options, &format!("--{name}"), name)?;
                }
                if !options.repeated.is_empty() {
                    typed["commits"] = json!(options.repeated);
                }
                if typed != json!({}) {
                    command.input["typed"] = typed;
                }
            }
            _ => {}
        }
        Ok(command)
    }

    fn link(&mut self, options: &Options<'_>, flag: &str, field: &'static str) {
        if let Some(key) = options.value(flag) {
            self.links.push((field, key.into()));
        }
    }

    pub(super) fn receipt(&self) -> bool {
        !matches!(
            self.op,
            "task.list" | "task.get" | "task.events" | "task.report"
        )
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        let mut input = self.input.clone();
        if matches!(self.op, "task.list" | "task.create" | "task.reassign") {
            input["project_id"] = project.into();
        }
        if self.op == "task.list" && input.get("holder").is_some() {
            input["holder"] = caller_holder(client)
                .ok_or_else(|| Failure::usage("--mine requires a role or session"))?;
        }
        for (field, key) in &self.links {
            input[*field] = get(client, project, Some(key)).await?["id"].clone();
        }
        if let Some(key) = &self.target {
            if self.op == "task.get" {
                let input = reference(client, project, key.as_deref()).await?;
                let result = client.call(self.op, input).await?;
                if args.json {
                    return Ok(print(self.op, &result, true));
                }
                let around = show::around(client, &result["task"]).await?;
                for line in around.left_out {
                    println!("{line}");
                }
                let exit = print(self.op, &result, false);
                for entry in around.words {
                    println!("{entry}");
                }
                return Ok(exit);
            }
            let task = get(client, project, key.as_deref()).await?;
            if self.op == "task.recall" && input["split_round"] == true {
                let assignment = task["review"]["hold"]["split_assignment_id"]
                    .as_str()
                    .ok_or_else(|| {
                        Failure::not_found("The task has no outstanding split review")
                    })?;
                input["assignment_id"] = assignment.into();
            } else if self.op == "task.recall" && input.get("queued_dispatch_id").is_none() {
                let holder = caller_holder(client);
                let own = items(&task, "assignments").find(|item| {
                    item["state"] == "open" && Some(&item["holder"]) == holder.as_ref()
                });
                let child = own.and_then(|own| {
                    items(&task, "assignments")
                        .find(|item| item["state"] == "open" && item["parent_id"] == own["id"])
                });
                if let Some(child) = child {
                    input["assignment_id"] = child["id"].clone();
                } else if let Some(queued) =
                    items(&task, "queued_dispatches").find(|entry| entry["state"] == "queued")
                {
                    input["queued_dispatch_id"] = queued["op_id"].clone();
                } else {
                    input["assignment_id"] = task["holder"]["assignment_id"].clone();
                    if input["assignment_id"].is_null() {
                        return Err(Failure::not_found("The task has no open assignment"));
                    }
                }
            } else if self.op == "task.recall" {
                if !items(&task, "queued_dispatches")
                    .any(|entry| entry["op_id"] == input["queued_dispatch_id"])
                {
                    return Err(Failure::not_found(
                        "The queued dispatch does not belong to this task",
                    ));
                }
            } else {
                input["task_id"] = task["id"].clone();
            }
            if let Some(assignment) = &self.assignment {
                assignment.apply(client, project, &task, &mut input).await?;
            }
        }
        if let Some(name) = &self.from {
            input["from"] = holder(client, project, name).await?;
        }
        if let Some(name) = &self.to {
            input["to"] = holder(client, project, name).await?;
        }
        if let Some(name) = &self.worktree {
            input["worktree_id"] = worktrees::lookup(client, project, name).await?["id"].clone();
        }
        if !self.keys.is_empty() {
            let mut ids = Vec::new();
            for key in &self.keys {
                ids.push(get(client, project, Some(key)).await?["id"].clone());
            }
            input["task_ids"] = json!(ids);
        }
        if input.get("not_done").is_some()
            && !client
                .welcome
                .features
                .iter()
                .any(|name| name == NOT_DONE_FEATURE)
        {
            // `ade` is replaced with an update, and the core goes on until its restart.
            if input["not_done"] != json!([]) {
                return Err(Failure::new(
                    1,
                    "core_too_old",
                    "The running adehq does not take --not-done yet",
                    "Leave it out and begin --summary with \"Not done: <what>: <why>\".",
                ));
            }
            input.as_object_mut().expect("arguments").remove("not_done");
        }
        if input.get("target").is_some() {
            // Without it the work would go to another branch than the one named.
            strictness::known(client, "--target")?;
        }
        let mut result = if self.receipt() {
            client.write(self.op, input, args.op_id, None).await?
        } else {
            client.call(self.op, input).await?
        };
        if self.op == "task.close" {
            let detail = client
                .call("task.get", json!({"task":{"task_id":result["task"]["id"]}}))
                .await?;
            result["close"] = detail["task"]["close"].clone();
        }
        if self.op == "task.dispatch"
            && !args.json
            && let Some(target) = &self.to
        {
            say_dispatch(client, project, target, &result, args).await?;
        }
        Ok(print(self.op, &result, args.json))
    }
}

async fn say_dispatch(
    client: &mut Client<'_>,
    project: &str,
    target: &str,
    result: &Value,
    args: &Args,
) -> Result<(), Failure> {
    let key = field(&result["task"], "key");
    if let Some(op_id) = result["queued_dispatch"]["op_id"].as_str() {
        let mut queue = result["queued_dispatch"].clone();
        if queue["state"] == "queued" {
            // Read once immediately and once after each pause, including the last one.
            for look in 0..=4 {
                if look > 0 {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
                let read = client
                    .call("task.get", json!({"task":{"task_id":result["task"]["id"]}}))
                    .await;
                let Ok(read) = read else { break };
                let Some(current) = find(&read["task"]["queued_dispatches"], "op_id", op_id) else {
                    break;
                };
                queue = current.clone();
                match queue["state"].as_str() {
                    Some("queued") if queue["reason"] != "approval_pending" => {}
                    Some("admitted") => {
                        let assignment = queue["assignment_id"]
                            .as_str()
                            .and_then(|id| find(&read["task"]["assignments"], "id", id));
                        if assignment.is_some_and(|item| item["end"]["reason"] == "start_failed") {
                            return Err(Failure::new(
                                1,
                                "spawn_failed",
                                format!("{target} could not start on {key}"),
                                "Check the agent's tab and dispatch the task again.",
                            ));
                        }
                        if let Some(generation) =
                            assignment.and_then(|item| items(item, "generations").last())
                        {
                            let wait = json!({"watch":[{"terminal_id":generation["terminal_id"],
                                "generation":generation["generation"]}],"until":["brief_running"],"wait_ms":0});
                            if client.call("terminal.wait", wait).await.is_ok_and(|reply| {
                                reply["tabs"][0]["launch"]["state"] == "brief_running"
                            }) {
                                println!("Started {target} on {key}.");
                                return Ok(());
                            }
                        }
                    }
                    _ => break,
                }
            }
        }
        match queue["state"].as_str() {
            Some("admitted") => println!(
                "Launch admitted for {key} on {target}. Waiting for the task brief to start."
            ),
            Some("queued") if queue["reason"] == "approval_pending" => {
                println!("Queued {key} for {target} ({op_id}): the owner has to approve the start.")
            }
            Some("queued") => {
                println!("Queued {key} for {target} ({op_id}): its last session is still ending.")
            }
            Some("refused") => {
                let mut failure = serde_json::from_value(queue["error"].clone()).map_or_else(
                    |_| {
                        Failure::new(
                            1,
                            "dispatch_refused",
                            format!("Dispatch of {key} to {target} refused"),
                            "Check the task and the agent's tab before dispatching again.",
                        )
                    },
                    Failure::wire,
                );
                failure.exit = 1;
                failure.error.details.insert("op_id".into(), op_id.into());
                return Err(failure);
            }
            Some(state) => println!("Dispatch of {key} to {target}: {state}."),
            None => println!("Dispatch of {key} to {target} queued ({op_id})."),
        }
        return Ok(());
    }
    if let Some(unread) = result["unread_dispatch"].as_object() {
        let role = unread.get("role").and_then(Value::as_str).unwrap_or(target);
        let name = unread.get("title").and_then(Value::as_str).unwrap_or(role);
        if unread.get("kept").and_then(Value::as_str) == Some("asking") {
            println!("Task assigned to {name}.");
        } else {
            println!("Task assigned, but {name} will not read it on its own.");
        }
        if let Some(why) = super::mail::kept(&result["unread_dispatch"]) {
            println!("{why}");
            return Ok(());
        }
        if unread.get("resume_by_owner").and_then(Value::as_bool) == Some(true) {
            println!("Ask the owner to restart the agent in the same session.");
        } else {
            let resume = unread.get("resume").and_then(Value::as_bool) == Some(true);
            if !resume {
                println!("Check the agent's tab before restarting.");
            }
            for line in repeat::lines(&repeat::dispatch_followup(args, role, resume)) {
                println!("{line}");
            }
        }
        return Ok(());
    }
    if !target.starts_with("session:") {
        let scope = json!({"project_id":project});
        if let Ok(role) = role(client, &scope, target).await
            && let Ok(terminal) = role_terminal(&role)
            && let Ok(tabs) = client.call("terminal.list", scope).await
            && find(&tabs["terminals"], "id", terminal)
                .is_some_and(|tab| tab["agent"]["state"] == "running")
        {
            println!("Dispatched {key} to {target}. Waiting for its current turn to finish.");
            return Ok(());
        }
    }
    println!("Dispatched {key} to {target}.");
    Ok(())
}

fn print(op: &str, result: &Value, json_output: bool) -> ExitCode {
    if json_output {
        println!("{result}");
    } else {
        match op {
            "task.list" | "task.reassign" => {
                for task in items(result, "tasks") {
                    row(task, &["key", "state", "step", "status", "title"]);
                }
                if let Some(next) = result["next"].as_str() {
                    println!("More tasks after {next}");
                }
            }
            "task.events" => {
                for event in items(result, "events") {
                    row(event, &["n", "kind", "at"]);
                    if let Some(body) = event["data"]["comment"].as_str() {
                        println!("{body}");
                    }
                }
            }
            "task.report" => {
                println!("Report {}", field(&result["report"], "report_id"));
                if let Some(text) = result["text"].as_str() {
                    println!("{text}");
                }
            }
            "task.close" => {
                row(&result["task"], &["key", "outcome"]);
                println!("{}", result["close"]);
            }
            _ => {
                row(
                    &result["task"],
                    &["key", "state", "step", "status", "title"],
                );
                if let Some(body) = result["task"]["body"]
                    .as_str()
                    .filter(|body| !body.is_empty())
                {
                    println!("{body}");
                }
                if op != "task.dispatch" {
                    if let Some(dispatch) = result.get("queued_dispatch") {
                        row(dispatch, &["op_id", "state", "reason"]);
                    }
                    for dispatch in items(&result["task"], "queued_dispatches") {
                        row(dispatch, &["op_id", "state", "reason"]);
                    }
                }
                if let Some(receipt) = result["receipt_id"].as_str() {
                    println!("Receipt {receipt}");
                }
            }
        }
    }
    ExitCode::SUCCESS
}

/// The answer of a ready return, or none when it did not say.
fn left_out<'a>(options: &Options<'a>) -> Result<Option<Vec<&'a str>>, Failure> {
    let items: Vec<_> = options.repeated.iter().map(|item| item.trim()).collect();
    if options.has("--all-done") {
        return if items.is_empty() {
            Ok(Some(items))
        } else {
            Err(Failure::usage("Use --all-done or --not-done, not both"))
        };
    }
    if items.len() > 10 {
        return Err(Failure::usage(
            "Give at most 10 of --not-done and put the rest into the report",
        ));
    }
    if items.iter().any(|item| {
        item.is_empty() || item.chars().count() > 300 || item.contains(char::is_control)
    }) {
        return Err(Failure::usage(
            "Give each --not-done as one line of up to 300 characters: \"<what>: <why>\"",
        ));
    }
    Ok((!items.is_empty()).then_some(items))
}

fn board_assignee(value: &str) -> Result<Value, Failure> {
    let (kind, value) = value
        .split_once(':')
        .filter(|(kind, _)| matches!(*kind, "person" | "role"))
        .ok_or_else(|| Failure::usage("Give an assignee as person:UUID or role:UUID"))?;
    Ok(json!({"kind":kind, "id":id(value, "Assignee id")?}))
}

pub(super) struct Assignment {
    pub purpose: String,
    continues: Option<(String, String)>,
    same_maker: Option<String>,
    review_part: Option<String>,
    review_plan: Option<Vec<crate::wire::tasks::TaskReviewPartSpec>>,
}

impl Assignment {
    pub(super) fn parse(options: &Options<'_>, allow_lead: bool) -> Result<Self, Failure> {
        let purpose = options.require("--for")?;
        if !(matches!(purpose, "work" | "review") || allow_lead && purpose == "lead") {
            return Err(Failure::usage("Invalid assignment purpose for --for"));
        }
        let continues = match (options.value("--continues"), options.value("--cause")) {
            (None, None) => None,
            (Some(role), Some(cause @ ("limit" | "exited" | "replaced"))) if purpose == "work" => {
                Some((role.into(), cause.into()))
            }
            _ => {
                return Err(Failure::usage(
                    "--continues needs a work assignment and --cause limit, exited or replaced",
                ));
            }
        };
        let same_maker = options.value("--same-maker").map(str::to_owned);
        if same_maker.is_some() && purpose != "review" {
            return Err(Failure::usage("--same-maker requires --for review"));
        }
        let review_part = options.value("--review-part").map(str::to_owned);
        let plan_file = options.value("--review-plan");
        if (review_part.is_some() || plan_file.is_some()) && purpose != "review" {
            return Err(Failure::usage("Review part flags require --for review"));
        }
        if plan_file.is_some() && review_part.is_none() {
            return Err(Failure::usage("--review-plan requires --review-part"));
        }
        let review_plan = plan_file
            .map(|path| {
                let text = read_file(path, "review plan", 64 * 1024)?;
                serde_json::from_str(&text)
                    .map_err(|_| Failure::usage("The review plan must be a JSON array of parts"))
            })
            .transpose()?;
        Ok(Self {
            purpose: purpose.into(),
            continues,
            same_maker,
            review_part,
            review_plan,
        })
    }

    pub(super) async fn apply(
        &self,
        client: &mut Client<'_>,
        project: &str,
        task: &Value,
        input: &mut Value,
    ) -> Result<(), Failure> {
        input["purpose"] = json!(self.purpose);
        if let Some(part) = &self.review_part {
            input["review_part"] = json!(part);
        }
        if let Some(plan) = &self.review_plan {
            input["review_plan"] = json!(plan);
        }
        if let Some((name, cause)) = &self.continues {
            let role = role(client, &json!({"project_id":project}), name).await?;
            let from = items(task, "assignments")
                .find(|item| {
                    item["state"] == "open"
                        && item["purpose"] == "work"
                        && item["holder"]["role_id"] == role["id"]
                })
                .ok_or_else(|| {
                    Failure::not_found("The role has no open work assignment for this task")
                })?;
            input["continues"] = json!({"assignment_id":from["id"],"cause":cause});
        }
        if let Some(why) = &self.same_maker {
            input["same_maker"] = json!({"why":why});
        }
        Ok(())
    }
}

async fn reference(
    client: &mut Client<'_>,
    project: &str,
    key: Option<&str>,
) -> Result<Value, Failure> {
    if let Some(key) = key {
        return Ok(json!({"task":{"project_id":project,"key":key}}));
    }
    let usage =
        || Failure::usage("Give a task key unless this role holds exactly one work or review task");
    if !matches!(
        client.welcome.principal.set,
        Some(ControlSet::Worker | ControlSet::Reviewer)
    ) {
        return Err(usage());
    }
    let holder = caller_holder(client).ok_or_else(usage)?;
    let result = client
        .call(
            "task.list",
            json!({"project_id":project,"holder":holder,"limit":2}),
        )
        .await?;
    let mut held = items(&result, "tasks");
    let task = held.next().ok_or_else(usage)?;
    if held.next().is_some()
        || !matches!(task["holder"]["purpose"].as_str(), Some("work" | "review"))
    {
        return Err(usage());
    }
    Ok(json!({"task":{"task_id":task["id"]}}))
}

pub(super) async fn get(
    client: &mut Client<'_>,
    project: &str,
    key: Option<&str>,
) -> Result<Value, Failure> {
    let input = reference(client, project, key).await?;
    let mut result = client.call("task.get", input).await?;
    Ok(result["task"].take())
}

pub(super) fn caller_holder(client: &Client<'_>) -> Option<Value> {
    let principal = &client.welcome.principal;
    if let Some(role) = &principal.role_id {
        Some(json!({"kind":"role","role_id":role}))
    } else {
        principal
            .session
            .as_ref()
            .map(|session| json!({"kind":"cli","session":session}))
    }
}

async fn holder(client: &mut Client<'_>, project: &str, name: &str) -> Result<Value, Failure> {
    if let Some(session) = name.strip_prefix("session:") {
        validate_session(session)?;
        Ok(json!({"kind":"cli","session":session}))
    } else {
        let role = role(client, &json!({"project_id":project}), name).await?;
        Ok(json!({"kind":"role","role_id":role["id"]}))
    }
}

pub(super) fn validate_session(name: &str) -> Result<(), Failure> {
    ade_platform::portable::names::check_slug(name)
        .map_err(|_| Failure::usage("Session name must be a valid slug"))
}

pub(super) fn id<'a>(value: &'a str, label: &str) -> Result<&'a str, Failure> {
    is_uuid(value)
        .then_some(value)
        .ok_or_else(|| Failure::usage(format!("{label} must be a UUIDv7")))
}

pub(super) fn strings(input: &mut Value, options: &Options<'_>, fields: &[(&str, &str)]) {
    for (flag, key) in fields {
        if let Some(value) = options.value(flag) {
            input[*key] = json!(value);
        }
    }
}

fn number(input: &mut Value, options: &Options<'_>, flag: &str, key: &str) -> Result<(), Failure> {
    if let Some(value) = options.value(flag) {
        input[key] = json!(
            value
                .parse::<u64>()
                .map_err(|_| Failure::usage(format!("{flag} needs a whole number")))?
        );
    }
    Ok(())
}

pub(super) fn read_file(path: &str, label: &str, limit: u64) -> Result<String, Failure> {
    let mut bytes = Vec::new();
    if path == "-" {
        io::stdin().lock().take(limit + 1).read_to_end(&mut bytes)
    } else {
        File::open(path).and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
    }
    .map_err(|_| Failure::usage(format!("Could not read {label}")))?;
    if bytes.len() as u64 > limit {
        return Err(Failure::usage(format!(
            "The {label} exceeds {} KiB",
            limit / 1024
        )));
    }
    String::from_utf8(bytes).map_err(|_| Failure::usage(format!("The {label} must be UTF-8")))
}
