use std::{process::ExitCode, time::Duration};

use serde_json::{Value, json};

use crate::tasks::mail::{COMMAND_GUIDANCE, PHONE_GUIDANCE};

use super::{
    Args, Client, Failure,
    args::Options,
    commands::is_uuid,
    events,
    output::{field, items},
    tasks,
};

pub(super) enum Command {
    Send {
        input: Value,
        task: Option<String>,
        wait: Option<Duration>,
    },
    Inbox,
    Ack(Vec<String>),
}

impl Command {
    pub(super) fn parse(action: &str, words: &[&str]) -> Result<Self, Failure> {
        match action {
            "inbox" if words.is_empty() => Ok(Self::Inbox),
            "ack" if !words.is_empty() => Ok(Self::Ack(
                words
                    .iter()
                    .map(|id| tasks::id(id, "Message id").map(str::to_owned))
                    .collect::<Result<_, _>>()?,
            )),
            "send" => {
                let options = Options::parse(
                    words,
                    &["--to", "--task", "--reply", "--wait", "--text-file"],
                    &["--question"],
                )?;
                if !options.names.is_empty() {
                    return Err(Failure::usage("Mail send takes no positional arguments"));
                }
                let to = match options.value("--to") {
                    None => json!({"kind":"dispatcher"}),
                    Some("owner") => json!({"kind":"owner"}),
                    Some(name) => {
                        if let Some(session) = name.strip_prefix("session:") {
                            tasks::validate_session(session)?;
                            json!({"kind":"cli","session":session})
                        } else if is_uuid(name) {
                            json!({"kind":"role","role_id":name})
                        } else {
                            json!({"kind":"role_key","key":name})
                        }
                    }
                };
                let reply = options
                    .value("--reply")
                    .map(|id| tasks::id(id, "--reply"))
                    .transpose()?;
                let mut input = json!({"to":to,"text":tasks::read_file(options.require("--text-file")?, "message", 16 * 1024)?});
                if let Some(reply) = reply {
                    input["reply_to"] = reply.into();
                    input["kind"] = "answer".into();
                }
                if options.has("--question") {
                    input["kind"] = "question".into();
                }
                Ok(Self::Send {
                    input,
                    task: options.value("--task").map(str::to_owned),
                    wait: options
                        .value("--wait")
                        .map(|value| events::seconds(value, "--wait"))
                        .transpose()?,
                })
            }
            _ => Err(Failure::usage("Use mail send, inbox or ack ID...")),
        }
    }

    pub(super) fn receipt(&self) -> bool {
        matches!(self, Self::Send { .. })
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        let result = match self {
            Self::Inbox => client.call("mail.inbox", json!({})).await?,
            Self::Ack(ids) => client.call("mail.ack", json!({"message_ids":ids})).await?,
            Self::Send { input, task, wait } => {
                let mut input = input.clone();
                input["project_id"] = project.into();
                if let Some(key) = task {
                    input["task_id"] = tasks::get(client, project, Some(key)).await?["id"].clone();
                }
                let mut result = client.write("mail.send", input, args.op_id, None).await?;
                if let Some(timeout) = wait {
                    let id = result["message"]["id"].clone();
                    let reply = events::wait(
                        client,
                        vec![json!({"kind":"delivered","message_id":id})],
                        Some(*timeout),
                    )
                    .await?;
                    if let Some(message) = items(&reply, "met").find_map(|item| item.get("message"))
                    {
                        result["message"] = message.clone();
                    }
                    let state = field(&result["message"]["delivery"], "state");
                    let case = match state {
                        "failed" => Some((
                            1,
                            "delivery_failed",
                            "The message delivery failed",
                            "Check the recipient before sending again.",
                        )),
                        "queued" => Some((
                            5,
                            "unconfirmed",
                            "The message is still queued",
                            "Check delivery in ADE before sending again.",
                        )),
                        _ => None,
                    };
                    if let Some((exit, code, message, hint)) = case {
                        let mut failure = Failure::new(exit, code, message, hint);
                        failure.error.details.insert("message_id".into(), id);
                        print(&result, args.json, false);
                        return Err(failure);
                    }
                }
                result
            }
        };
        print(&result, args.json, matches!(self, Self::Inbox));
        Ok(ExitCode::SUCCESS)
    }
}

fn print(result: &Value, json_output: bool, inbox: bool) {
    if json_output {
        println!("{result}");
        return;
    }
    for message in result
        .get("message")
        .into_iter()
        .chain(items(result, "messages"))
    {
        println!(
            "{} {} {}",
            field(message, "id"),
            field(message, "kind"),
            field(&message["delivery"], "state")
        );
        if inbox {
            print_owner_context(message);
            println!("{}", field(message, "text"));
        }
    }
    if inbox && result["more"].as_u64().is_some_and(|more| more > 0) {
        println!("{} more messages", result["more"]);
    }
}

pub(super) fn print_owner_context(message: &Value) {
    match message["owner_source"].as_str() {
        Some("computer") => println!("From computer"),
        Some("phone") => {
            println!("From phone");
            println!("{COMMAND_GUIDANCE}");
            println!("{PHONE_GUIDANCE}");
        }
        _ => {}
    }
}
