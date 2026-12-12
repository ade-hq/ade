use std::{process::ExitCode, time::Duration};

use serde_json::{Value, json};
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::{
    supervisor::timestamp,
    wire::control::{ControlCondition, ControlWatch, WaitArgs},
};

use super::{
    Client, Failure,
    commands::{find, is_uuid, lookup_role, role_terminal},
};

const MAX_SLICE_MS: u32 = 60_000;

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
        let seconds = timeout
            .as_deref()
            .unwrap_or("540")
            .parse::<u64>()
            .map_err(|_| Failure::usage("--timeout needs a whole number of seconds"))?;
        let timeout = Duration::from_secs(seconds);
        if Instant::now().checked_add(timeout).is_none() {
            return Err(Failure::usage("--timeout is too large"));
        }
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
    let roles = if wait.tabs.iter().any(|tab| !is_uuid(tab)) {
        client.call("role.list", scope.clone()).await?
    } else {
        Value::Null
    };
    let mut terminal_scope = scope;
    terminal_scope["include_closed"] = true.into();
    let terminals = client.call("terminal.list", terminal_scope).await?;
    let watch = wait
        .tabs
        .iter()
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
                after: wait.after.clone(),
            })
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    let deadline = Instant::now() + wait.timeout;
    let mut args = WaitArgs {
        watch,
        until: wait.until.clone(),
        wait_ms: 0,
    };
    // Keep a snapshot for the deadline even when the final connection goes away.
    let mut result = wait_slice(client, &args, deadline).await?;
    while !has_event(&result) && Instant::now() < deadline {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        args.wait_ms = remaining.clamp(1, u128::from(MAX_SLICE_MS)) as u32;
        match wait_slice(client, &args, deadline).await {
            Ok(reply) => result = reply,
            Err(error) if Instant::now() >= deadline && reconnectable(&error) => break,
            Err(error) => return Err(error),
        }
    }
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

fn has_event(result: &Value) -> bool {
    result["met"]
        .as_array()
        .is_some_and(|events| !events.is_empty())
}

async fn wait_slice(
    client: &mut Client<'_>,
    args: &WaitArgs,
    deadline: Instant,
) -> Result<Value, Failure> {
    let mut args = args.clone();
    loop {
        let value = serde_json::to_value(&args).expect("wait arguments serialize");
        let failure = match client.wait_call(value, args.wait_ms).await {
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
                Ok(Ok(())) => break,
                Ok(Err(error)) if error.exit == 3 || error.error.code == "core_too_old" => {
                    return Err(error);
                }
                Ok(Err(_)) => {}
                Err(_) => return Err(failure),
            }
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        args.wait_ms = u128::from(args.wait_ms).min(remaining) as u32;
    }
}

fn reconnectable(error: &Failure) -> bool {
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
