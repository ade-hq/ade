use std::process::ExitCode;

use serde_json::{Value, json};

use super::{Client, Failure};

pub(super) enum Command {
    List,
    Get(String),
    Explain(String),
    Set(String, Value),
    Reset(String),
}

impl Command {
    pub(super) fn parse(words: &[&str]) -> Result<Self, Failure> {
        match words {
            ["list"] => Ok(Self::List),
            ["get", id] => Ok(Self::Get((*id).into())),
            ["explain", id] => Ok(Self::Explain((*id).into())),
            ["set", id, value] => {
                let value = serde_json::from_str(value).unwrap_or_else(|_| json!(value));
                Ok(Self::Set((*id).into(), value))
            }
            ["reset", id] => Ok(Self::Reset((*id).into())),
            _ => Err(Failure::usage(
                "Use settings list, get ID, explain ID, set ID VALUE, or reset ID",
            )),
        }
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: Option<&str>,
        json: bool,
    ) -> Result<ExitCode, Failure> {
        if matches!(self, Self::List | Self::Explain(_)) {
            let list = client.call("settings.list", json!({})).await?;
            let entries = list["settings"]
                .as_array()
                .ok_or_else(|| Failure::usage("The core returned an invalid settings list"))?;
            if let Self::Explain(id) = self {
                let setting = super::commands::find(&list["settings"], "id", id)
                    .ok_or_else(|| Failure::not_found(format!("Unknown setting {id}")))?;
                if json {
                    println!("{setting}");
                } else {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(setting).expect("setting JSON")
                    );
                }
            } else if json {
                println!("{list}");
            } else {
                for setting in entries {
                    println!(
                        "{}\t{}\t{}",
                        setting["id"].as_str().unwrap_or_default(),
                        setting["scope"].as_str().unwrap_or_default(),
                        setting["description"]["en"].as_str().unwrap_or_default(),
                    );
                }
            }
            return Ok(ExitCode::SUCCESS);
        }
        let (op, id) = match self {
            Self::Get(id) => ("settings.get", id),
            Self::Set(id, _) => ("settings.set", id),
            Self::Reset(id) => ("settings.reset", id),
            Self::List | Self::Explain(_) => unreachable!("handled above"),
        };
        let mut args = json!({"id":id});
        if let Some(project) = project {
            args["project_id"] = json!(project);
        }
        if let Self::Set(_, value) = self {
            args["value"] = value.clone();
        }
        let result = client.call(op, args).await?;
        if json {
            println!("{result}");
        } else {
            println!("{id} = {}", result["value"]);
        }
        Ok(ExitCode::SUCCESS)
    }
}
