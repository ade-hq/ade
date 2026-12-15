use std::{fmt::Write as _, process::ExitCode};

use serde_json::{Value, json};

use super::{
    Args, Client, Failure,
    args::Options,
    output::{field, items, row},
    tasks::{id, strings},
};

pub(super) struct Command {
    op: &'static str,
    input: Value,
}

impl Command {
    pub(super) fn parse(action: &str, words: &[&str], limit: Option<u16>) -> Result<Self, Failure> {
        let (op, flags, switches): (_, &[_], &[_]) = match action {
            "list" => ("sprint.list", &["--before"], &[]),
            "show" => ("sprint.get", &[], &[]),
            "create" => (
                "sprint.create",
                &["--name", "--start", "--end", "--goal"],
                &[],
            ),
            "update" => (
                "sprint.update",
                &["--name", "--start", "--end", "--goal"],
                &["--clear-goal"],
            ),
            "start" => ("sprint.start", &[], &[]),
            "preview" => ("sprint.preview", &["--to"], &[]),
            "complete" => ("sprint.complete", &["--to", "--preview"], &[]),
            _ => return Err(Failure::usage("Unknown sprint command")),
        };
        let options = Options::parse(words, flags, switches)?;
        let mut input = json!({});
        match action {
            "list" | "create" if !options.names.is_empty() => {
                return Err(Failure::usage("This command takes no positional arguments"));
            }
            "list" | "create" => {}
            _ => {
                let sprint = options.one_name()?;
                input["sprint_id"] = json!(id(&sprint, "Sprint ID")?);
            }
        }
        match action {
            "list" => {
                if let Some(before) = options.value("--before") {
                    input["before"] = json!(id(before, "--before")?);
                }
                if let Some(limit) = limit {
                    input["limit"] = json!(limit);
                }
            }
            "create" => {
                input["name"] = json!(options.require("--name")?);
                input["start_date"] = json!(options.require("--start")?);
                input["end_date"] = json!(options.require("--end")?);
                input["goal"] = json!(options.value("--goal").unwrap_or_default());
            }
            "update" => {
                let mut patch = json!({});
                strings(
                    &mut patch,
                    &options,
                    &[
                        ("--name", "name"),
                        ("--start", "start_date"),
                        ("--end", "end_date"),
                        ("--goal", "goal"),
                    ],
                );
                if options.has("--clear-goal") {
                    if options.has("--goal") {
                        return Err(Failure::usage("Use --goal or --clear-goal"));
                    }
                    patch["goal"] = json!("");
                }
                if patch == json!({}) {
                    return Err(Failure::usage("Choose a sprint field to change"));
                }
                input["patch"] = patch;
            }
            "preview" | "complete" => {
                let destination = options.require("--to")?;
                if destination == "backlog" {
                    input["destination_id"] = Value::Null;
                } else {
                    input["destination_id"] = json!(id(destination, "--to")?);
                }
                if action == "complete" {
                    input["preview_token"] = json!(options.require("--preview")?);
                }
            }
            _ => {}
        }
        Ok(Self { op, input })
    }

    pub(super) fn receipt(&self) -> bool {
        matches!(
            self.op,
            "sprint.create" | "sprint.update" | "sprint.start" | "sprint.complete"
        )
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        let mut input = self.input.clone();
        input["project_id"] = json!(project);
        let result = if self.receipt() {
            client.write(self.op, input, args.op_id, None).await?
        } else {
            client.call(self.op, input).await?
        };
        if args.json {
            println!("{result}");
        } else {
            self.print(&result);
        }
        Ok(ExitCode::SUCCESS)
    }

    fn print(&self, result: &Value) {
        match self.op {
            "sprint.list" => {
                for sprint in items(result, "sprints") {
                    row(sprint, &["id", "state", "start_date", "end_date", "name"]);
                }
                if let Some(before) = result["next_before"].as_str() {
                    println!("Next page  --before {before}");
                }
            }
            "sprint.preview" => print!("{}", preview_text(result)),
            _ => {
                let sprint = &result["sprint"];
                row(sprint, &["id", "state", "start_date", "end_date", "name"]);
                let goal = field(sprint, "goal");
                if !goal.is_empty() {
                    println!("{goal}");
                }
                let outcome = &sprint["outcome"];
                if outcome.is_object() {
                    for task in items(outcome, "tasks") {
                        let disposition = &task["outcome"];
                        let detail = match disposition["kind"].as_str() {
                            Some("done") => "Done".into(),
                            Some("archived") => "Archived".into(),
                            Some("moved") => moved_to(&disposition["destination_id"]),
                            // Earlier snapshots identify Done cards by their board status.
                            _ if task["status"] == "done" => "Done".into(),
                            _ => moved_to(&outcome["destination_id"]),
                        };
                        println!("{}  {}  {detail}", field(task, "key"), field(task, "title"));
                    }
                }
                for entry in items(result, "events") {
                    row(entry, &["at", "action"]);
                }
            }
        }
    }
}

fn moved_to(destination: &Value) -> String {
    let destination = destination.as_str().unwrap_or("backlog");
    format!("Moved to {destination}")
}

pub(super) fn preview_text(preview: &Value) -> String {
    let destination = preview["destination_id"].as_str().unwrap_or("backlog");
    let mut output = format!("Move unfinished tasks to {destination}\n");
    for task in items(preview, "tasks") {
        let _ = writeln!(output, "  {}  {}", field(task, "key"), field(task, "title"));
    }
    let _ = writeln!(output, "Preview token  {}", field(preview, "preview_token"));
    output
}
