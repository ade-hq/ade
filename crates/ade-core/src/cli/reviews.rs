use std::process::ExitCode;

use serde_json::{Value, json};

use crate::wire::tasks::ReviewSubmitArgsFindingsItem;

use super::{
    Args, Client, Failure,
    args::Options,
    output::{field, row},
    tasks,
};

pub(super) struct Command {
    op: &'static str,
    key: Option<String>,
    input: Value,
}

impl Command {
    pub(super) fn parse(action: &str, words: &[&str]) -> Result<Self, Failure> {
        let (op, options) = match action {
            "submit" => (
                "review.submit",
                Options::parse(
                    words,
                    &["--head", "--of-report", "--report", "--findings"],
                    &["--approve", "--changes"],
                )?,
            ),
            "resolve" => (
                "review.resolve",
                Options::parse(
                    words,
                    &["--fixed", "--fixed-in-report", "--backlog", "--dropped"],
                    &[],
                )?,
            ),
            "verify-fix" => (
                "review.verify_fix",
                Options::parse(
                    words,
                    &[
                        "--review",
                        "--head",
                        "--of-report",
                        "--cause",
                        "--ci-receipt",
                        "--why-bounded",
                        "--report",
                    ],
                    &[],
                )?,
            ),
            "allow-same-maker" => (
                "review.allow_same_maker",
                Options::parse(words, &["--review", "--why"], &[])?,
            ),
            _ => return Err(Failure::usage("Unknown review command")),
        };
        let mut input = json!({});
        let key = if action == "resolve" {
            let (key, finding) = match options.names.as_slice() {
                [finding] => (None, *finding),
                [key, finding] => (Some((*key).to_owned()), *finding),
                _ => return Err(Failure::usage("Use review resolve [KEY] FINDING")),
            };
            let resolution =
                options.one_of(&["--fixed", "--fixed-in-report", "--backlog", "--dropped"])?;
            let value = options.require(resolution)?;
            let action = if resolution == "--fixed-in-report" {
                tasks::id(value, resolution)?;
                "fixed"
            } else {
                &resolution[2..]
            };
            input = json!({"finding":finding,"action":action,"ref":value});
            key
        } else {
            options.at_most_one()?
        };
        if matches!(action, "submit" | "verify-fix") {
            input["of"] = match options.one_of(&["--head", "--of-report"])? {
                "--head" => json!({"kind":"commit","head":options.require("--head")?}),
                _ => {
                    json!({"kind":"report","report_id":tasks::id(options.require("--of-report")?, "--of-report")?})
                }
            };
            input["report"] = json!(tasks::read_file(
                options.require("--report")?,
                "report",
                tasks::REPORT_LIMIT
            )?);
        }
        match action {
            "submit" => {
                let verdict = options.one_of(&["--approve", "--changes"])?;
                input["verdict"] = (&verdict[2..]).into();
                let findings = tasks::read_file(
                    options.require("--findings")?,
                    "findings",
                    tasks::REPORT_LIMIT,
                )?;
                let findings: Vec<ReviewSubmitArgsFindingsItem> = serde_json::from_str(&findings)
                    .map_err(|error| {
                    Failure::usage(format!(
                        "Findings must be a JSON array of findings (line {}, column {})",
                        error.line(),
                        error.column(),
                    ))
                })?;
                input["findings"] = json!(findings);
            }
            "verify-fix" | "allow-same-maker" => {
                input["review_id"] = tasks::id(options.require("--review")?, "--review")?.into();
                if action == "verify-fix" {
                    let cause = options.require("--cause")?;
                    if !matches!(cause, "findings" | "ci" | "conflict") {
                        return Err(Failure::usage("--cause needs findings, ci or conflict"));
                    }
                    input["cause"] = cause.into();
                    if let Some(id) = options.value("--ci-receipt") {
                        input["ci_receipt_id"] = tasks::id(id, "--ci-receipt")?.into();
                    }
                    tasks::strings(&mut input, &options, &[("--why-bounded", "why_bounded")]);
                } else {
                    input["why"] = options.require("--why")?.into();
                }
            }
            _ => {}
        }
        Ok(Self { op, key, input })
    }

    pub(super) fn receipt(&self) -> bool {
        self.op != "review.resolve"
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        let task = tasks::get(client, project, self.key.as_deref()).await?;
        let mut input = self.input.clone();
        input["task_id"] = task["id"].clone();
        let result = if self.receipt() {
            client.write(self.op, input, args.op_id, None).await?
        } else {
            client.call(self.op, input).await?
        };
        if args.json {
            println!("{result}");
        } else {
            row(
                &result["task"],
                &["key", "state", "step", "status", "title"],
            );
            if result["receipt_id"].is_string() {
                println!("Receipt {}", field(&result, "receipt_id"));
            }
            if self.op == "review.resolve" {
                row(&self.input, &["finding", "action", "ref"]);
            }
            if self.op == "review.submit" {
                super::roles::say_after_hand_in(client, project).await;
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}
