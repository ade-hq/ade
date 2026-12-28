use std::{process::ExitCode, time::Duration};

use serde_json::{Value, json};

use crate::tasks::mail::{COMMAND_GUIDANCE, PHONE_GUIDANCE};

use super::{
    Args, Client, Failure,
    args::Options,
    commands::{is_uuid, match_role, role_not_found},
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
                    &["--question", "--no-answer"],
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
                let no_answer = options.has("--no-answer");
                if no_answer && reply.is_none() {
                    return Err(Failure::usage("--no-answer needs --reply"));
                }
                if let Some(reply) = reply {
                    input["reply_to"] = reply.into();
                    if !no_answer {
                        input["kind"] = "answer".into();
                    }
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
                if let Some(name) = input["to"]["key"].as_str() {
                    let roles = client
                        .call("role.list", json!({"project_id":project}))
                        .await?;
                    let target = match_role(&roles, name, |key| {
                        format!("ade mail send --to {key} --text-file FILE")
                    })?
                    .ok_or_else(role_not_found)?;
                    input["to"] = json!({"kind":"role","role_id":target["id"]});
                }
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
        if let Some(why) = kept(&message["delivery"]) {
            println!("{why}");
        }
        if inbox {
            print_owner_context(message);
            println!("{}", field(message, "text"));
        }
    }
    if inbox && result["more"].as_u64().is_some_and(|more| more > 0) {
        println!("{} more messages", result["more"]);
    }
}

/// Why a letter or a task waits for its agent, where its payer keeps it.
pub(super) fn kept(said: &Value) -> Option<&'static str> {
    match said["kept"].as_str()? {
        "key_sign_in" | "key_balance" => Some("It waits in the queue. Do not send it again."),
        "asking" => {
            Some("It waits: adehq is asking who pays for the agent's work. Do not send it again.")
        }
        "key" => Some(
            "It waits: the agent's work may be billed to an API key, not to the subscription. It comes once the subscription pays again or a person lets the agent go on in its tab. Do not send it again.",
        ),
        _ => Some(
            "It waits: adehq does not know who pays for the agent's work. It comes once the subscription pays again or a person lets the agent go on in its tab. Do not send it again.",
        ),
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

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    const ID: &str = "01a254bc-f780-7001-8001-5eed00000001";

    #[test]
    fn a_linked_key_balance_hold_tells_the_sender_to_leave_the_letter_in_the_queue() {
        assert_eq!(
            kept(&json!({"state":"queued","kept":"key_balance"})),
            Some("It waits in the queue. Do not send it again.")
        );
    }

    #[test]
    fn a_kept_letter_says_why_and_not_to_send_it_again() {
        for (reason, why) in [
            ("key", "may be billed to an API key"),
            ("unknown", "does not know who pays"),
            ("asking", "is asking who pays"),
        ] {
            let said = kept(&json!({"state": "queued", "kept": reason})).unwrap();
            assert!(said.contains(why), "{reason}: {said}");
            assert!(said.ends_with("Do not send it again."), "{reason}: {said}");
        }
        assert_eq!(kept(&json!({"state": "queued"})), None);
    }

    #[test]
    fn a_reply_answers_unless_it_says_that_it_does_not() {
        let mut file = tempfile::NamedTempFile::new().expect("a file for the text");
        file.write_all(b"The second one").expect("its content");
        let file = file.path().to_str().expect("a UTF-8 path");
        let sent = |words: &[&str]| {
            let words = [words, &["--text-file", file]].concat();
            match Command::parse("send", &words) {
                Ok(Command::Send { input, .. }) => Ok(input),
                Ok(_) => panic!("not a message"),
                Err(failure) => Err(failure.error.message),
            }
        };
        let answer = sent(&["--to", "builder", "--reply", ID]).unwrap();
        assert_eq!(answer["kind"], "answer");
        assert_eq!(answer["reply_to"], ID);
        let note = sent(&["--to", "builder", "--reply", ID, "--no-answer"]).unwrap();
        assert!(note.get("kind").is_none(), "{note}");
        assert_eq!(note["reply_to"], ID);
        assert_eq!(
            sent(&["--no-answer"]).unwrap_err(),
            "--no-answer needs --reply"
        );
    }
}
