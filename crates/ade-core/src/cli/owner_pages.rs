use std::{
    env,
    fs::File,
    io::{self, Read},
    path::Path,
    process::ExitCode,
};

use serde_json::{Value, json};

use super::{Args, Client, Failure, args::Options};

const USAGE: &str = "Use proposal submit --file FILE, proposal list [--state open|answered], proposal get ID [--round N], decision add --file FILE, decision withdraw ID --file FILE, or decision list [--topic KEY | --history ID | --legacy-history ID]";

pub(super) struct Command {
    op: &'static str,
    input: Value,
    file: Option<String>,
}

impl Command {
    pub(super) fn parse(
        family: &str,
        action: &str,
        words: &[&str],
        limit: &mut Option<String>,
    ) -> Result<Self, Failure> {
        let flags = match (family, action) {
            ("proposal", "submit") | ("decision", "add" | "withdraw") => &["--file"][..],
            ("proposal", "get") => &["--round", "--verdict-cursor"],
            ("proposal", "list") => &["--state", "--cursor"],
            ("decision", "list") => &[
                "--topic",
                "--view",
                "--history",
                "--legacy-history",
                "--cursor",
            ],
            _ => return Err(Failure::usage(USAGE)),
        };
        let options = Options::parse(words, flags, &[])?;
        let field = |key| options.value(key);
        let mut input = json!({});
        let mut file = None;
        let op = match (family, action, options.names.as_slice()) {
            ("proposal", "submit", [])
            | ("decision", "add", [])
            | ("decision", "withdraw", [_]) => {
                file = Some(
                    field("--file")
                        .ok_or_else(|| Failure::usage(USAGE))?
                        .to_owned(),
                );
                match (family, action) {
                    ("proposal", "submit") => "proposal.submit",
                    ("decision", "add") => "decision.add",
                    _ => {
                        input["decision_id"] = json!(options.names[0]);
                        "decision.withdraw"
                    }
                }
            }
            ("proposal", "get", [id]) => {
                input["proposal_id"] = json!(id);
                if let Some(value) = field("--round") {
                    input["round"] = json!(
                        value
                            .parse::<u32>()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or_else(|| Failure::usage("--round needs a positive integer"))?
                    );
                }
                if let Some(cursor) = field("--verdict-cursor") {
                    if input["round"].is_null() {
                        return Err(Failure::usage(
                            "Name the round when continuing verdict history",
                        ));
                    }
                    input["verdict_cursor"] = json!(cursor);
                }
                "proposal.get"
            }
            ("proposal", "list", []) => {
                if let Some(state) = field("--state") {
                    if !matches!(state, "open" | "answered") {
                        return Err(Failure::usage("--state takes open or answered"));
                    }
                    input["state"] = json!(state);
                }
                if field("--cursor").is_some() && input["state"].is_null() {
                    return Err(Failure::usage("--cursor requires --state"));
                }
                "proposal.list"
            }
            ("decision", "list", []) => {
                let topic = field("--topic");
                let view = field("--view");
                if let Some(view) = view
                    && !matches!(view, "current" | "withdrawn")
                {
                    return Err(Failure::usage("--view takes current or withdrawn"));
                }
                match (field("--history"), field("--legacy-history"), topic, view) {
                    (Some(id), None, None, None) => input["history_of"] = json!({"decision_id":id}),
                    (None, Some(id), None, None) => input["history_of"] = json!({"legacy_id":id}),
                    (None, None, topic, view) => {
                        if let Some(topic) = topic {
                            input["topic"] = json!(topic);
                        }
                        if let Some(view) = view {
                            input["view"] = json!(view);
                        }
                    }
                    _ => {
                        return Err(Failure::usage(
                            "Choose one history reference or use the topic and view filters",
                        ));
                    }
                }
                "decision.list"
            }
            _ => return Err(Failure::usage(USAGE)),
        };
        if matches!(op, "proposal.list" | "decision.list") {
            if let Some(cursor) = field("--cursor") {
                input["cursor"] = json!(cursor);
            }
            if let Some(value) = limit.take() {
                input["limit"] = json!(
                    value
                        .parse::<u32>()
                        .ok()
                        .filter(|n| (1..=20).contains(n))
                        .ok_or_else(|| Failure::usage("--limit takes 1 through 20"))?
                );
            }
        }
        Ok(Self { op, input, file })
    }

    pub(super) fn receipt(&self) -> bool {
        self.file.is_some()
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        if !client
            .welcome
            .features
            .iter()
            .any(|feature| feature == "owner_pages")
        {
            return Err(Failure::usage(
                "This command requires a current ADE role with owner pages available",
            ));
        }
        let mut input = self.input.clone();
        if let Some(path) = &self.file {
            let mut from_file = read_input(path)?;
            let object = from_file
                .as_object_mut()
                .ok_or_else(|| Failure::usage("The input must be a JSON object"))?;
            if object.contains_key("project_id")
                || (self.op == "decision.withdraw" && object.contains_key("decision_id"))
            {
                return Err(Failure::usage(
                    "The input file must omit the command's project and target IDs",
                ));
            }
            if self.op == "proposal.submit"
                && let Some(Value::Array(media)) = object.get_mut("media")
            {
                let cwd = env::current_dir()
                    .map_err(|_| Failure::usage("Could not resolve the current directory"))?;
                let base = if path == "-" {
                    cwd
                } else {
                    cwd.join(Path::new(path).parent().unwrap_or(Path::new("")))
                };
                for item in media {
                    if let Some(path) = item.get("path").and_then(Value::as_str) {
                        let absolute = base.join(path);
                        item["path"] = json!(
                            absolute
                                .to_str()
                                .ok_or_else(|| Failure::usage("Attachment paths must be UTF-8"))?
                        );
                    }
                }
            }
            input
                .as_object_mut()
                .expect("object arguments")
                .append(object);
        }
        input["project_id"] = json!(project);
        let reply = if self.receipt() {
            client.write(self.op, input, args.op_id, None).await?
        } else if self.op == "proposal.list" && input["state"].is_null() {
            input["state"] = json!("open");
            let open = client.call(self.op, input.clone()).await?;
            input["state"] = json!("answered");
            let answered = client.call(self.op, input).await?;
            json!({"open":open,"answered":answered})
        } else {
            client.call(self.op, input).await?
        };
        if args.json {
            println!("{reply}");
        } else {
            println!(
                "{}",
                serde_json::to_string_pretty(&reply).expect("owner pages result JSON")
            );
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn read_input(path: &str) -> Result<Value, Failure> {
    const MAX: u64 = 2 * 1024 * 1024;
    let mut bytes = Vec::new();
    if path == "-" {
        io::stdin().lock().take(MAX + 1).read_to_end(&mut bytes)
    } else {
        File::open(path).and_then(|file| file.take(MAX + 1).read_to_end(&mut bytes))
    }
    .map_err(|_| Failure::usage("Could not read the owner page input"))?;
    if bytes.len() as u64 > MAX {
        return Err(Failure::usage("Keep the input within 2 MiB"));
    }
    crate::accounts::import::parse_any(&bytes)
        .map_err(|(pointer, reason)| Failure::usage(format!("Invalid JSON at {pointer}: {reason}")))
}
