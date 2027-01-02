use std::{process::ExitCode, time::Duration};

use chrono::{DateTime, FixedOffset, Local, TimeZone};
use serde_json::Value;
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::{
    supervisor::timestamp,
    wire::control::{ControlCondition, ControlWatch, WaitArgs},
};

use super::{
    Client, Failure,
    commands::{closed_tab_scope, find, is_uuid, lookup_role, role_terminal},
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
                DateTime::parse_from_rfc3339(&time)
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
    let roles = if wait.tabs.iter().any(|tab| !is_uuid(tab)) {
        client.call("role.list", scope.clone()).await?
    } else {
        Value::Null
    };
    let list_scope = closed_tab_scope(&scope);
    let terminals = client.call("terminal.list", list_scope.clone()).await?;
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
    let end_is_failure = args.watch.len() == 1
        && !wait.until.contains(&ControlCondition::Ended)
        && !wait.until.contains(&ControlCondition::LaunchSettled);
    let original_tab = end_is_failure
        .then(|| find(&terminals["terminals"], "id", &args.watch[0].terminal_id))
        .flatten();
    // Preserve the unsupported answer for a live tab that cannot confirm rest.
    if end_is_failure
        && (wait.until != [ControlCondition::AtRest]
            || original_tab.is_some_and(|tab| {
                tab["agent"]["client"] == "claude_code"
                    || matches!(tab["state"].as_str(), Some("exited" | "closed" | "lost"))
            }))
    {
        args.until.push(ControlCondition::Ended);
    }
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
    let met = has_event(&result);
    let ended_early = end_is_failure
        && result["met"].as_array().is_some_and(|events| {
            !events.is_empty() && events.iter().all(|event| event["condition"] == "ended")
        });
    if ended_early {
        let event = &result["met"][0];
        let id = &args.watch[0].terminal_id;
        let status = if let Some(status) = original_tab.and_then(|tab| exit_status(tab, event)) {
            Some(status.clone())
        } else {
            client
                .call("terminal.list", list_scope)
                .await
                .ok()
                .and_then(|tabs| {
                    find(&tabs["terminals"], "id", id)
                        .and_then(|tab| exit_status(tab, event))
                        .cloned()
                })
        };
        if json {
            if let Some(status) = status {
                result["met"][0]["exit_status"] = status;
            }
            println!("{result}");
        } else {
            let requested = serde_json::to_value(&wait.until).expect("wait conditions serialize");
            let names = requested
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",");
            let exit = status
                .as_ref()
                .and_then(|status| status["code"].as_i64())
                .map_or_else(String::new, |code| format!(" (exit code {code})"));
            println!("Agent ended before this happened: {names}{exit}");
        }
        return Ok(ExitCode::FAILURE);
    }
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
                if condition == "needs_owner"
                    && let Some(tab) = find(&result["tabs"], "terminal_id", id)
                        .filter(|tab| tab["agent_state"] == "at_limit")
                {
                    println!(
                        "  {}",
                        limit_reset_line(
                            result["as_of"].as_str(),
                            tab["limit"]["resets_at"].as_str(),
                            &Local,
                        )
                    );
                }
            }
        }
    } else {
        println!("No watched condition was met before the deadline.");
    }
    Ok(ExitCode::from(if met { 0 } else { 4 }))
}

fn exit_status<'a>(tab: &'a Value, event: &Value) -> Option<&'a Value> {
    (tab["generation"] == event["generation"])
        .then(|| tab["exit"].get("status"))
        .flatten()
}

fn limit_reset_line(
    as_of: Option<&str>,
    reset: Option<&str>,
    zone: &impl TimeZone<Offset = FixedOffset>,
) -> String {
    let parse = |stamp: &str| {
        DateTime::parse_from_rfc3339(stamp)
            .ok()
            .map(|stamp| stamp.with_timezone(zone))
    };
    let (Some(as_of), Some(reset)) = (as_of.and_then(parse), reset.and_then(parse)) else {
        return "The limit reset time is unknown".into();
    };
    let at = reset.format(if reset.date_naive() == as_of.date_naive() {
        "%H:%M:%S %:z"
    } else {
        "%Y-%m-%d %H:%M:%S %:z"
    });
    if reset <= as_of {
        format!("The limit reset time has passed ({at})")
    } else {
        format!("Limit resets at {at}")
    }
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

    const AS_OF: Option<&str> = Some("2026-12-27T20:00:00Z");

    fn plus_seven() -> FixedOffset {
        FixedOffset::east_opt(7 * 60 * 60).unwrap()
    }

    #[test]
    fn limit_reset_line_past_and_equal() {
        let zone = plus_seven();
        assert_eq!(
            limit_reset_line(AS_OF, Some("2026-12-27T19:59:00Z"), &zone),
            format!("The limit reset time has passed (02:59:00 {zone})")
        );
        assert_eq!(
            limit_reset_line(AS_OF, Some("2026-12-27T20:00:00Z"), &zone),
            format!("The limit reset time has passed (03:00:00 {zone})")
        );
    }

    #[test]
    fn limit_reset_line_future_today_and_other_dates() {
        let zone = plus_seven();
        assert_eq!(
            limit_reset_line(AS_OF, Some("2026-12-27T23:00:00Z"), &zone),
            format!("Limit resets at 06:00:00 {zone}")
        );
        assert_eq!(
            limit_reset_line(AS_OF, Some("2026-12-28T17:15:00Z"), &zone),
            format!("Limit resets at 2026-12-29 00:15:00 {zone}")
        );
        assert_eq!(
            limit_reset_line(AS_OF, Some("2026-12-27T16:59:00Z"), &zone),
            format!("The limit reset time has passed (2026-12-27 23:59:00 {zone})")
        );
    }

    #[test]
    fn limit_reset_line_unknown() {
        assert_eq!(
            limit_reset_line(AS_OF, None, &plus_seven()),
            "The limit reset time is unknown"
        );
    }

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
