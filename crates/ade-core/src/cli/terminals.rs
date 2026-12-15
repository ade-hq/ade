use std::{process::ExitCode, time::Duration};

use serde_json::{Value, json};
use tokio::time::{Instant, sleep_until, timeout_at};
use uuid::Uuid;

use crate::{
    supervisor::timestamp,
    wire::control::{ControlCondition, ControlWatch, SendArgs, WaitArgs},
};

use super::{
    Client, Failure,
    args::Options,
    commands::{closed_tab_scope, find, is_uuid, lookup_role, role_terminal},
    events, tasks,
};

const MAX_SLICE_MS: u32 = 60_000;

pub(super) struct Send {
    role: String,
    text: String,
    wait_rest: Option<Duration>,
}

impl Send {
    pub(super) fn parse(role: &str, rest: &[&str]) -> Result<Self, Failure> {
        let options = Options::parse(rest, &["--text-file", "--wait-rest"], &[])?;
        if !options.names.is_empty() {
            return Err(Failure::usage("Terminal send takes one role"));
        }
        let wait_rest = options
            .value("--wait-rest")
            .map(|value| events::seconds(value, "--wait-rest"))
            .transpose()?;
        let text = tasks::read_file(options.require("--text-file")?, "message", 16 * 1024)?;
        if text.is_empty() {
            return Err(Failure::usage("The message is empty"));
        }
        Ok(Self {
            role: role.into(),
            text,
            wait_rest,
        })
    }

    pub(super) async fn execute(
        &self,
        client: &mut Client<'_>,
        scope: Value,
        op_id: Option<Uuid>,
        json_output: bool,
    ) -> Result<ExitCode, Failure> {
        let watch = resolve(client, &scope, std::slice::from_ref(&self.role), None).await?;
        let args = SendArgs {
            terminal_id: watch[0].terminal_id.clone(),
            expect_generation: watch[0].generation,
            text: self.text.clone(),
        };
        let args = serde_json::to_value(args).expect("send arguments serialize");
        let rest = WaitArgs {
            watch,
            until: vec![ControlCondition::AtRest],
            wait_ms: 0,
        };
        let deadline = self.wait_rest.map(|wait| Instant::now() + wait);
        let mut id = op_id.unwrap_or_else(Uuid::now_v7);
        let mut result = loop {
            if let Some(deadline) = deadline
                && !has_event(&wait_for(client, rest.clone(), deadline).await?)
            {
                return Err(Failure::new(
                    4,
                    "not_idle",
                    "The role tab did not reach rest",
                    "Wait for the role tab to finish its turn.",
                ));
            }
            match client
                .write("terminal.send", args.clone(), Some(id), None)
                .await
            {
                Ok(reply) => break reply,
                Err(failure)
                    if failure.error.code == "not_idle"
                        && deadline.is_some_and(|end| Instant::now() < end) =>
                {
                    if failure.error.admitted {
                        id = Uuid::now_v7();
                    }
                }
                Err(mut failure) if failure.error.code == "interrupted" => {
                    failure.exit = 5;
                    failure.hint =
                        "Do not send again. Check the role tab and the operation receipt.";
                    return Err(failure);
                }
                Err(failure) => return Err(failure),
            }
        };
        let unconfirmed = result["submission"] == "unconfirmed";
        if unconfirmed {
            result["outcome"] = json!("unconfirmed");
            eprintln!("ade: unconfirmed: Do not send again. Check what reached the role tab.");
        }
        if json_output {
            println!("{result}");
        } else {
            println!(
                "{} at {}",
                super::output::field(&result, "submission"),
                super::output::field(&result, "sent_at")
            );
        }
        Ok(ExitCode::from(if unconfirmed { 5 } else { 0 }))
    }
}

pub(super) struct Wait {
    tabs: Vec<String>,
    until: Vec<ControlCondition>,
    after: Option<String>,
    timeout: Duration,
}

impl Wait {
    pub(super) fn parse(
        tabs: &[&str],
        until: Option<String>,
        after: Option<String>,
        timeout: Option<String>,
    ) -> Result<Self, Failure> {
        if !(1..=32).contains(&tabs.len()) {
            return Err(Failure::usage("terminal wait needs 1 to 32 tabs"));
        }
        let mut conditions = Vec::new();
        for name in until.as_deref().unwrap_or("turn_ended").split(',') {
            let condition = serde_json::from_value(Value::String(name.into()))
                .map_err(|_| Failure::usage(format!("Unknown wait condition: {name}")))?;
            if conditions.contains(&condition) {
                return Err(Failure::usage("Each wait condition can only be given once"));
            }
            conditions.push(condition);
        }
        let after = after
            .map(|time| {
                chrono::DateTime::parse_from_rfc3339(&time)
                    .map(|date| timestamp(date.timestamp_millis()))
                    .map_err(|_| Failure::usage("--after needs an RFC 3339 timestamp"))
            })
            .transpose()?;
        let timeout = super::args::timeout_duration(timeout.as_deref())?;
        Ok(Self {
            tabs: tabs.iter().map(|tab| (*tab).into()).collect(),
            until: conditions,
            after,
            timeout,
        })
    }
}

pub(super) async fn wait(
    client: &mut Client<'_>,
    scope: Value,
    wait: &Wait,
    json: bool,
) -> Result<ExitCode, Failure> {
    let watch = resolve(client, &scope, &wait.tabs, wait.after.as_deref()).await?;
    let deadline = Instant::now() + wait.timeout;
    let result = wait_for(
        client,
        WaitArgs {
            watch,
            until: wait.until.clone(),
            wait_ms: 0,
        },
        deadline,
    )
    .await?;
    let met = has_event(&result);
    if json {
        println!("{result}");
    } else if met {
        if let Some(events) = result["met"].as_array() {
            for event in events {
                let id = event["terminal_id"].as_str().unwrap_or_default();
                let condition = event["condition"].as_str().unwrap_or_default();
                let launch = if matches!(condition, "launch_settled" | "brief_running") {
                    find(&result["tabs"], "terminal_id", id)
                        .and_then(|tab| tab["launch"]["state"].as_str())
                        .map_or_else(String::new, |state| format!(" ({state})"))
                } else {
                    String::new()
                };
                println!(
                    "{id} generation {}: {condition}{launch} at {}",
                    event["generation"],
                    event["at"].as_str().unwrap_or_default(),
                );
            }
        }
    } else {
        println!("No watched condition was met before the deadline.");
    }
    Ok(ExitCode::from(if met { 0 } else { 4 }))
}

async fn resolve(
    client: &mut Client<'_>,
    scope: &Value,
    tabs: &[String],
    after: Option<&str>,
) -> Result<Vec<ControlWatch>, Failure> {
    let roles = if tabs.iter().any(|tab| !is_uuid(tab)) {
        client.call("role.list", scope.clone()).await?
    } else {
        Value::Null
    };
    let terminals = client
        .call("terminal.list", closed_tab_scope(scope))
        .await?;
    tabs.iter()
        .map(|tab| {
            let id = if is_uuid(tab) {
                tab
            } else {
                role_terminal(lookup_role(&roles, tab)?)?
            };
            let generation = find(&terminals["terminals"], "id", id)
                .and_then(|terminal| terminal["generation"].as_u64())
                .ok_or_else(|| Failure::not_found("Terminal id was not found in this project"))?;
            Ok(ControlWatch {
                terminal_id: id.into(),
                generation: Some(generation),
                after: after.map(str::to_owned),
            })
        })
        .collect()
}

async fn wait_for(
    client: &mut Client<'_>,
    mut args: WaitArgs,
    deadline: Instant,
) -> Result<Value, Failure> {
    // Keep a snapshot for the deadline even when the final connection goes away.
    let mut result = wait_slice(
        client,
        "terminal.wait",
        serde_json::to_value(&args).expect("wait arguments serialize"),
        0,
        deadline,
    )
    .await?;
    while !has_event(&result) && Instant::now() < deadline {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        args.wait_ms = remaining.clamp(1, u128::from(MAX_SLICE_MS)) as u32;
        match wait_slice(
            client,
            "terminal.wait",
            serde_json::to_value(&args).expect("wait arguments serialize"),
            args.wait_ms,
            deadline,
        )
        .await
        {
            Ok(reply) => result = reply,
            Err(error) if Instant::now() >= deadline && reconnectable(&error) => break,
            Err(error) => return Err(error),
        }
    }
    Ok(result)
}

fn has_event(result: &Value) -> bool {
    result["met"]
        .as_array()
        .is_some_and(|events| !events.is_empty())
}

pub(super) async fn wait_slice(
    client: &mut Client<'_>,
    op: &str,
    mut args: Value,
    mut wait_ms: u32,
    deadline: Instant,
) -> Result<Value, Failure> {
    loop {
        args["wait_ms"] = wait_ms.into();
        let failure = match client.wait_call(op, args.clone(), wait_ms).await {
            Err(error) if reconnectable(&error) => error,
            result => return result,
        };
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(failure);
            }
            sleep_until((now + Duration::from_millis(250)).min(deadline)).await;
            match timeout_at(deadline, client.reconnect()).await {
                Ok(Ok(true)) => break,
                Ok(Err(error))
                    if error.exit == 3
                        || matches!(
                            error.error.code.as_str(),
                            "core_too_old" | "store_unavailable"
                        ) =>
                {
                    return Err(error);
                }
                Ok(Ok(false) | Err(_)) => {}
                Err(_) => return Err(failure),
            }
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        wait_ms = u128::from(wait_ms).min(remaining) as u32;
    }
}

pub(super) fn reconnectable(error: &Failure) -> bool {
    matches!(
        error.error.code.as_str(),
        "unknown" | "shutting_down" | "not_ready"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_parses_conditions_and_normalizes_after() {
        let parsed = Wait::parse(
            &["worker", "reviewer"],
            Some("brief_running,ended".into()),
            Some("2026-12-12T16:00:00+05:30".into()),
            Some("0".into()),
        )
        .unwrap_or_else(|error| panic!("{}", error.error.message));
        assert_eq!(parsed.tabs, ["worker", "reviewer"]);
        assert_eq!(
            parsed.until,
            [ControlCondition::BriefRunning, ControlCondition::Ended]
        );
        assert_eq!(parsed.after.as_deref(), Some("2026-12-12T10:30:00.000Z"));
        assert!(parsed.timeout.is_zero());
    }

    #[test]
    fn wait_rejects_invalid_targets_and_options_before_connecting() {
        assert!(Wait::parse(&[], None, None, None).is_err());
        assert!(Wait::parse(&["tab"; 33], None, None, None).is_err());
        for until in ["", "ended,ended", "turn-ended"] {
            assert!(Wait::parse(&["tab"], Some(until.into()), None, None).is_err());
        }
        assert!(Wait::parse(&["tab"], None, Some("now".into()), None).is_err());
        assert!(Wait::parse(&["tab"], None, None, Some("1.5".into())).is_err());
    }
}
