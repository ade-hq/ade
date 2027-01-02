use std::process::ExitCode;

use serde_json::{Value, json};

use super::{
    Args, Client, Failure,
    args::Options,
    output::{field, items},
    tasks,
};

enum Action {
    Check,
    Approve(String),
    Record(String),
}

pub(super) struct Command {
    action: Action,
    keys: Vec<String>,
}

impl Command {
    pub(super) fn parse(action: &str, words: &[&str]) -> Result<Self, Failure> {
        let (action, options) = match action {
            "check" => (Action::Check, Options::parse(words, &[], &[])?),
            "approve" => {
                let options = Options::parse(words, &["--head"], &[])?;
                (Action::Approve(options.require("--head")?.into()), options)
            }
            "record" => {
                let options = Options::parse(words, &["--commit"], &[])?;
                (Action::Record(options.require("--commit")?.into()), options)
            }
            _ => return Err(Failure::usage("Unknown merge command")),
        };
        if options.names.len() > 10 {
            return Err(Failure::usage("A merge accepts up to ten tasks"));
        }
        Ok(Self {
            action,
            keys: options.names.into_iter().map(str::to_owned).collect(),
        })
    }

    pub(super) fn receipt(&self) -> bool {
        !matches!(self.action, Action::Check)
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        let mut tasks = Vec::new();
        for key in &self.keys {
            tasks.push(tasks::get(client, project, Some(key)).await?);
        }
        if tasks.is_empty() {
            tasks.push(tasks::get(client, project, None).await?);
        }
        let ids: Vec<_> = tasks.iter().map(|task| &task["id"]).collect();
        let result = match &self.action {
            Action::Check => {
                let result = client
                    .call("merge.check", json!({"project_id":project,"task_ids":ids}))
                    .await
                    .map_err(late_check)?;
                print(&result, args.json);
                if result["check"]["ready"] == false {
                    let check = &result["check"];
                    let failing: Vec<_> = items(check, "items")
                        .chain(items(check, "members").flat_map(|member| items(member, "items")))
                        .filter(|item| matches!(item["state"].as_str(), Some("fail" | "pending")))
                        .collect();
                    let mut failure = Failure::new(
                        1,
                        "merge_refused",
                        "The merge check does not pass",
                        "Check the failing merge items.",
                    );
                    failure.error.details.insert("items".into(), json!(failing));
                    return Err(failure);
                }
                return Ok(ExitCode::SUCCESS);
            }
            Action::Approve(head) => {
                let members = members(&tasks)?;
                client
                    .write(
                        "merge.approve",
                        json!({"project_id":project,"integration_head":head,"members":members}),
                        args.op_id,
                        None,
                    )
                    .await?
            }
            Action::Record(commit) => {
                let mut input = json!({"project_id":project,"commit":commit});
                let approval = tasks.iter().map(|task| &task["merge"]).find(|receipt| {
                    // The same CLI invocation may be retried after record committed.
                    (receipt["state"] == "approved"
                        || (args.op_id.is_some()
                            && receipt["state"] == "merged"
                            && receipt["commit"] == commit.as_str()
                            && receipt["approved_by"].is_object()))
                        && same_tasks(receipt, &ids)
                });
                if let Some(approval) = approval {
                    input["receipt_id"] = approval["id"].clone();
                } else {
                    input["members"] = json!(members(&tasks)?);
                }
                client
                    .write("merge.record", input, args.op_id, None)
                    .await?
            }
        };
        print(&result, args.json);
        Ok(ExitCode::SUCCESS)
    }
}

/// A check merges nothing and approves nothing, so its late answer leaves nothing to look up
/// before the same command is run again (tasks.md 9.1).
fn late_check(mut failure: Failure) -> Failure {
    if failure.late {
        failure.error.message =
            "The check took too long and its answer did not arrive. Nothing was merged.".into();
        failure.hint = "Run the same command again.";
    }
    failure
}

fn same_tasks(receipt: &Value, ids: &[&Value]) -> bool {
    let approved: Vec<_> = items(receipt, "members")
        .map(|member| &member["task_id"])
        .collect();
    approved.len() == ids.len() && approved.iter().all(|id| ids.contains(id))
}

fn members(tasks: &[Value]) -> Result<Vec<Value>, Failure> {
    tasks
        .iter()
        .map(|task| {
            let head = task["head"].as_str().ok_or_else(|| {
                Failure::new(
                    1,
                    "merge_refused",
                    format!("{} offers no commit", field(task, "key")),
                    "Use a task that offers a commit.",
                )
            })?;
            Ok(json!({"task_id":task["id"],"head":head}))
        })
        .collect()
}

fn print(result: &Value, json_output: bool) {
    if json_output {
        println!("{result}");
        return;
    }
    for line in lines(result) {
        println!("{line}");
    }
}

fn lines(result: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let check = &result["check"];
    let receipt = &result["receipt"];
    let details = if check.is_object() {
        let ready = check["ready"] == true;
        lines.push(String::from(if ready { "ready" } else { "refused" }));
        check
    } else {
        lines.push(format!(
            "{} {}",
            field(receipt, "state"),
            field(receipt, "id")
        ));
        receipt
    };
    if items(details, "items").any(|item| item["reason"] == "no_checks") {
        lines.push("This repository has no checks".into());
    }
    for member in items(details, "members") {
        let id = field(member, "task_id");
        let key = items(result, "tasks")
            .find(|task| task["id"] == id)
            .map_or(id, |task| field(task, "key"));
        lines.push(format!("{key} {}", field(&member["subject"], "head")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_matches_exact_tasks_in_any_order() {
        let first = json!("first");
        let second = json!("second");
        let third = json!("third");
        let receipt = json!({"members":[{"task_id":first},{"task_id":second}]});

        assert!(same_tasks(&receipt, &[&first, &second]));
        assert!(same_tasks(&receipt, &[&second, &first]));
        assert!(!same_tasks(&receipt, &[&first, &first]));
        assert!(!same_tasks(&receipt, &[&first, &third]));
        assert!(!same_tasks(&receipt, &[&first]));
        assert!(!same_tasks(&receipt, &[&first, &second, &third]));
    }

    /// Event: an agent asks whether it may merge in a repository without checks.
    #[test]
    fn a_merge_that_waited_for_no_checks_says_why() {
        let answer = |reason: Value| {
            json!({"check":{"ready":true,"items":[
                {"name":"base_contained","state":"pass","reason":null},
                {"name":"ci_passed","state":"not_required","reason":reason}
            ],"members":[]}})
        };
        let said = ["ready", "This repository has no checks"];
        assert_eq!(lines(&answer(json!("no_checks"))), said);
        assert_eq!(lines(&answer(Value::Null)), ["ready"]);
    }
}
