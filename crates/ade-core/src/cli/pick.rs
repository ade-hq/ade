use std::{fs::File, io::Read, process::ExitCode};

use serde_json::{Value, json};

use super::{Args, Client, Failure};

const USAGE: &str = "Use pick policy get or replace FILE DIGEST ENGINE, pick hold list, set ACCOUNT UNTIL WHY [CONFIRM_IMPACT] or lift ACCOUNT HOLD, pick exception record START_OP CLIENT MODEL EFFORT|- SAID_AT OWNER_WORDS, or pick history [--task ID] [--role ID] [--after SEQ] [--limit N]";

pub(super) struct Command {
    op: &'static str,
    args: Value,
    write: bool,
    policy_file: Option<String>,
}

impl Command {
    pub(super) fn parse(
        words: &[&str],
        after: &mut Option<String>,
        limit: &mut Option<String>,
    ) -> Result<Self, Failure> {
        let mut policy_file = None;
        let (op, args, write) = match words {
            ["policy", "get"] => ("pick.policy.get", json!({}), false),
            ["policy", "replace", path, digest, engine] => {
                policy_file = Some((*path).to_owned());
                let engine = engine
                    .parse::<u32>()
                    .map_err(|_| Failure::usage("ENGINE must be an integer"))?;
                (
                    "pick.policy.replace",
                    json!({"expected_revision":{"policy":digest,"engine":engine}}),
                    true,
                )
            }
            ["hold", "list"] => ("pick.hold.list", json!({}), false),
            ["hold", "set", account, until, why, confirmation @ ..] if confirmation.len() <= 1 => {
                let mut args = json!({"account_id":account,"until":until,"why":why});
                if let Some(token) = confirmation.first() {
                    args["confirm_impact"] = json!(token);
                }
                ("pick.hold.set", args, true)
            }
            ["hold", "lift", account, hold] => (
                "pick.hold.lift",
                json!({"account_id":account,"hold_id":hold}),
                true,
            ),
            [
                "exception",
                "record",
                start,
                client,
                model,
                effort,
                at,
                words,
            ] => (
                "pick.exception.record",
                json!({
                    "start_op_id":start,"tuple":{"client":client,"model":model,"effort":(*effort != "-").then_some(*effort)},
                    "said_at":at,"owner_words":words,
                }),
                true,
            ),
            ["history", filters @ ..] => {
                let flags = super::args::Options::parse(filters, &["--task", "--role"], &[])?;
                if !flags.names.is_empty() {
                    return Err(Failure::usage(USAGE));
                }
                let mut args = json!({});
                for (flag, field) in [("--task", "task_id"), ("--role", "role_id")] {
                    if let Some(value) = flags.value(flag) {
                        args[field] = json!(value);
                    }
                }
                for (value, field) in [(after.take(), "after"), (limit.take(), "limit")] {
                    if let Some(value) = value {
                        args[field] = json!(
                            value
                                .parse::<u64>()
                                .map_err(|_| Failure::usage("Expected a nonnegative number"))?
                        );
                    }
                }
                ("pick.history", args, false)
            }
            _ => return Err(Failure::usage(USAGE)),
        };
        Ok(Self {
            op,
            args,
            write,
            policy_file,
        })
    }

    pub(super) fn receipt(&self) -> bool {
        self.write
    }

    pub(super) fn needs_project(&self) -> bool {
        !matches!(
            self.op,
            "pick.policy.get" | "pick.policy.replace" | "pick.hold.list"
        )
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: Option<&str>,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        let mut input = self.args.clone();
        if self.needs_project() || self.op == "pick.hold.list" {
            if let Some(id) = project {
                input["project_id"] = json!(id);
            } else if self.needs_project() {
                return Err(Failure::usage("This pick operation needs a project"));
            }
        }
        if let Some(path) = &self.policy_file {
            let mut bytes = Vec::new();
            File::open(path)
                .and_then(|file| {
                    file.take(crate::pick::MAX_POLICY_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)
                })
                .map_err(|_| Failure::usage("Could not read the policy file"))?;
            if bytes.len() > crate::pick::MAX_POLICY_BYTES {
                return Err(Failure::usage("Keep the policy within 256 KiB"));
            }
            input["policy"] =
                crate::accounts::import::parse_any(&bytes).map_err(|(pointer, reason)| {
                    Failure::usage(format!("Invalid policy at {pointer}: {reason}"))
                })?;
        }
        let reply = if self.write {
            client.write(self.op, input, args.op_id, None).await?
        } else {
            client.call(self.op, input).await?
        };
        if args.json {
            println!("{reply}");
        } else {
            println!(
                "{}",
                serde_json::to_string_pretty(&reply).expect("pick result JSON")
            );
        }
        Ok(ExitCode::SUCCESS)
    }
}
