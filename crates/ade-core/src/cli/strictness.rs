//! `ade strictness`: the steps of a project, its branches and its tasks (strictness.md 4).

use std::process::ExitCode;

use serde_json::{Value, json};

use super::{
    Args, Client, Failure,
    args::Options,
    output::{field, items},
};
use crate::wire::strictness::{FEATURE, GET_OP, SET_OP, StrictnessStep};

const USAGE: &str = "Use strictness get, or strictness set STEP (--branch BRANCH | --task KEY) --why \"WORDS\". STEP is draft, fast, usual, careful, maximum, or none to take the step of the branch or the task away";

pub(super) enum Command {
    Get,
    /// A PM's proposal. The person sets a step in the app.
    Set(Value),
}

impl Command {
    pub(super) fn parse(words: &[&str]) -> Result<Self, Failure> {
        let ["set", step, options @ ..] = words else {
            return match words {
                ["get"] => Ok(Self::Get),
                _ => Err(Failure::usage(USAGE)),
            };
        };
        let step = match *step {
            "none" => Value::Null,
            // Its five values have no form here.
            "own" => return Err(Failure::usage(USAGE)),
            name => json!(name),
        };
        if serde_json::from_value::<Option<StrictnessStep>>(step.clone()).is_err() {
            return Err(Failure::usage(USAGE));
        }
        let options = Options::parse(options, &["--branch", "--task", "--why"], &[])?;
        if !options.names.is_empty() {
            return Err(Failure::usage(USAGE));
        }
        let why = options.require("--why")?;
        // The key of the task stands here until the call, which sends its id.
        Ok(Self::Set(
            match options.one_of(&["--branch", "--task"])? {
                "--task" => json!({"step":step, "task":options.require("--task")?, "why":why}),
                _ => json!({"step":step, "branch":options.require("--branch")?, "why":why}),
            },
        ))
    }

    pub(super) fn receipt(&self) -> bool {
        matches!(self, Self::Set(_))
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        project: &str,
        args: &Args,
    ) -> Result<ExitCode, Failure> {
        known(client, "ade strictness")?;
        let result = match self {
            Self::Get => client.call(GET_OP, json!({"project_id":project})).await?,
            Self::Set(input) => {
                let mut input = input.clone();
                input["project_id"] = json!(project);
                if let Some(key) = input.as_object_mut().and_then(|input| input.remove("task")) {
                    let task = json!({"task":{"project_id":project, "key":key}});
                    let found = client.call("task.get", task).await?;
                    input["task_id"] = found["task"]["id"].clone();
                }
                client.write(SET_OP, input, args.op_id, None).await?
            }
        };
        if args.json {
            println!("{result}");
            return Ok(ExitCode::SUCCESS);
        }
        match self {
            Self::Get => {
                for place in items(&result, "places") {
                    let name = place["branch"].as_str().unwrap_or("(project)");
                    let missing = if place["one_maker"] == true {
                        "\tneeds a model of a second maker"
                    } else {
                        ""
                    };
                    println!("{name}\t{}{missing}", field(&place["strictness"], "step"));
                }
            }
            Self::Set(input) => {
                let step = result["strictness"]["step"].as_str().unwrap_or("none");
                let place = if input["task"].is_null() {
                    "branch"
                } else {
                    "task"
                };
                println!("{}\t{step}", field(input, place));
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// `ade` is replaced with an update, and the core goes on until its restart.
pub(super) fn known(client: &Client<'_>, what: &str) -> Result<(), Failure> {
    if client.welcome.features.iter().any(|name| name == FEATURE) {
        return Ok(());
    }
    Err(Failure::new(
        1,
        "core_too_old",
        format!("The running adehq does not take {what} yet"),
        "It does after adehq has been restarted. Ask the owner.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proposal_names_a_step_a_branch_and_what_the_person_said() {
        let said = ["--branch", "try", "--why", "It may break"];
        let parsed = |step: &str, more: &[&str]| {
            let words = [&["set", step][..], more].concat();
            match Command::parse(&words) {
                Ok(Command::Set(input)) => Some(input),
                Ok(Command::Get) => panic!("read as get"),
                Err(failure) => {
                    assert_eq!(failure.exit, 2, "{step} {more:?}");
                    None
                }
            }
        };
        assert_eq!(
            parsed("draft", &said),
            Some(json!({"step":"draft","branch":"try","why":"It may break"}))
        );
        assert_eq!(parsed("none", &said).unwrap()["step"], Value::Null);
        for wrong in ["own", "strict", "null"] {
            assert_eq!(parsed(wrong, &said), None, "{wrong}");
        }
        assert_eq!(parsed("draft", &said[..2]), None);
        assert_eq!(parsed("draft", &said[2..]), None);
        assert_eq!(
            parsed("draft", &[&said[..], &["main"]].concat()),
            None,
            "a word too many"
        );
    }
}
