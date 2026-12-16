use std::{process::ExitCode, time::Duration};

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    Client, Failure,
    args::Options,
    output::{field, items},
    tasks, terminals,
};

pub(super) struct Wait {
    keys: Vec<String>,
    mail: bool,
    ci: Option<Value>,
    timeout: Duration,
}

impl Wait {
    pub(super) fn parse(words: &[&str], timeout: Option<String>) -> Result<Self, Failure> {
        let options = Options::parse_repeating(
            words,
            &["--ci", "--newer-than", "--attempt"],
            &["--handin", "--no-mail"],
            Some("--task"),
        )?;
        if !options.names.is_empty() {
            return Err(Failure::usage("Use --task KEY to watch a task"));
        }
        let timeout = seconds(timeout.as_deref().unwrap_or("3300"), "--timeout")?;
        let mail = !options.has("--no-mail") && options.repeated.is_empty();
        let ci = if let Some(head) = options.value("--ci") {
            let mut ci = json!({"kind":"ci","head":head});
            if options.has("--handin") {
                ci["checks"] = "handin".into();
            }
            if let Some(receipt) = options.value("--newer-than") {
                ci["newer_than"] = tasks::id(receipt, "--newer-than")?.into();
            }
            if let Some(attempt) = options.value("--attempt") {
                let parse = |value: &str| value.parse::<u64>().ok().filter(|value| *value > 0);
                let (run, number) = attempt
                    .split_once('/')
                    .and_then(|(run, number)| parse(run).zip(parse(number)))
                    .ok_or_else(|| {
                        Failure::usage("--attempt needs a run id and attempt number as RUN/N")
                    })?;
                ci["attempt"] = json!({"run_id":run,"attempt":number});
            }
            Some(ci)
        } else {
            if ["--handin", "--newer-than", "--attempt"]
                .iter()
                .any(|flag| options.has(flag))
            {
                return Err(Failure::usage("CI filters require --ci"));
            }
            None
        };
        if !mail && ci.is_none() && options.repeated.is_empty() {
            return Err(Failure::usage(
                "Specify a task or CI commit when using --no-mail",
            ));
        }
        Ok(Self {
            keys: options.repeated.into_iter().map(str::to_owned).collect(),
            mail,
            ci,
            timeout,
        })
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        json_output: bool,
    ) -> Result<ExitCode, Failure> {
        let mut conditions = Vec::new();
        if self.mail {
            conditions.push(json!({"kind":"mail"}));
        }
        for key in &self.keys {
            let task = tasks::get(client, project, Some(key)).await?;
            conditions.push(json!({"kind":"task","task_id":task["id"]}));
        }
        if let Some(mut ci) = self.ci.clone() {
            ci["project_id"] = project.into();
            conditions.push(ci);
        }
        let result = wait(client, conditions, self.timeout).await?;
        if json_output {
            println!("{result}");
        } else {
            match result["state"].as_str() {
                Some("timeout") => println!("deadline"),
                Some("replaced") => println!("replaced"),
                _ => print_events(client, &result).await,
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

pub(super) fn seconds(value: &str, flag: &str) -> Result<Duration, Failure> {
    value
        .parse::<u64>()
        .ok()
        .filter(|seconds| *seconds <= 86_400)
        .map(Duration::from_secs)
        .ok_or_else(|| Failure::usage(format!("{flag} needs 0 to 86400 whole seconds")))
}

pub(super) async fn wait(
    client: &mut Client<'_>,
    conditions: Vec<Value>,
    timeout: Duration,
) -> Result<Value, Failure> {
    let deadline = Instant::now() + timeout;
    let input = json!({"for": conditions});
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait_ms = remaining.as_millis().min(60_000) as u32;
        match terminals::wait_slice(client, "event.wait", input.clone(), wait_ms, deadline).await {
            Ok(result) if result["state"] == "timeout" && Instant::now() < deadline => {}
            Ok(result) => return Ok(result),
            Err(error) if terminals::reconnectable(&error) && Instant::now() >= deadline => {
                return Ok(json!({"state":"timeout","met":[],"messages":[],
                    "now":crate::supervisor::timestamp(crate::supervisor::now())}));
            }
            Err(error) => return Err(error),
        }
    }
}

async fn print_events(client: &mut Client<'_>, result: &Value) {
    for met in items(result, "met").filter(|met| met["ci"].is_object()) {
        let ci = &met["ci"];
        for receipt in items(ci, "receipts") {
            println!(
                "ci {} {} {} run {} attempt {} receipt {}",
                field(ci, "head"),
                field(ci, "state"),
                field(receipt, "check"),
                receipt["run"]["id"],
                receipt["run"]["attempt"],
                field(receipt, "id")
            );
        }
    }
    for message in items(result, "messages") {
        let text = field(message, "text").replace(['\n', '\r'], " ");
        let notice = &message["notice"];
        if notice.is_null() {
            super::mail::print_owner_context(message);
            println!("mail {} {text}", field(message, "id"));
            continue;
        }
        let mut context = String::new();
        let mut returned_subject = None;
        if let Some(id) = message["task_id"].as_str()
            && let Ok(result) = client
                .call("task.get", json!({"task":{"task_id":id}}))
                .await
        {
            let task = &result["task"];
            context = field(task, "key").to_owned();
            if let Some(assignment) =
                items(task, "assignments").find(|item| item["id"] == notice["assignment_id"])
            {
                context.push_str(&format!(
                    " {} attempt {}",
                    field(assignment, "purpose"),
                    assignment["attempt"]
                ));
                let end = &assignment["end"];
                returned_subject = end["head"]
                    .as_str()
                    .or_else(|| end["report"]["report_id"].as_str())
                    .map(str::to_owned);
            }
        }
        let outcome = [
            notice["result"].as_str(),
            notice["subject"]["head"].as_str(),
            notice["subject"]["report_id"].as_str(),
            returned_subject.as_deref(),
            notice["receipt_id"].as_str(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        println!("{} {context} {outcome} {text}", field(notice, "event"));
    }
}
