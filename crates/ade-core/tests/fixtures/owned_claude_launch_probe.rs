//! Carrier-only real-core admission and a synthetic-vendor turn on the linked key.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{Core, PROJECTS};

const A: &str = "http://127.0.0.1:47124";
const B: &str = "http://127.0.0.1:47125";

fn counter(file: &Path, destination: &str, what: &str) -> u64 {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|counts| counts[destination][what].as_u64())
        .unwrap_or_default()
}

fn wait(mut ready: impl FnMut() -> bool, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(35);
    while !ready() {
        assert!(Instant::now() < deadline, "fixture stalled at {label}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn start_result(stage: &str, reply: &Value) {
    fn identifier(value: Option<&str>) -> &str {
        value
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 64
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_' || byte == b'.')
            })
            .unwrap_or("none")
    }
    let error = &reply["error"];
    let details = &error["details"];
    let fields = details
        .as_object()
        .map(|values| {
            values
                .keys()
                .map(|key| identifier(Some(key)))
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    let host = match details["host"].as_str() {
        Some(host @ ("127.0.0.1" | "localhost" | "api.anthropic.com")) => host,
        Some(_) => "other-host",
        None => "none",
    };
    let pointer = details["pointer"]
        .as_str()
        .filter(|value| {
            value.starts_with("/args")
                && value.len() <= 96
                && value.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'_' | b'/')
                })
        })
        .unwrap_or("none");
    println!(
        "ADE924 start={stage} ok={} code={} reason={} field={} kind={} host={host} pointer={pointer} detail_names={fields}",
        reply["ok"] == true,
        identifier(error["code"].as_str()),
        identifier(details["reason"].as_str()),
        identifier(details["field"].as_str()),
        identifier(details["kind"].as_str()),
    );
}

// The account's home belongs to this fresh, isolated probe. Report only selected fields.
fn balance_records(home: &Path, fixture: &str) -> Vec<String> {
    fn category(value: &Value) -> &str {
        match value.as_str() {
            Some(
                value @ ("assistant"
                | "system"
                | "api_error"
                | "invalid_request"
                | "invalid_request_error"
                | "billing_error"
                | "authentication_failed"
                | "rate_limit"
                | "rate_limit_error"
                | "server_error"
                | "unknown"),
            ) => value,
            None => "none",
            Some(_) => "unrecognized",
        }
    }
    let directories = fs::read_dir(home.join("projects")).into_iter().flatten();
    directories
        .filter_map(Result::ok)
        .filter_map(|dir| fs::read_dir(dir.path()).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|file| file.path().extension().is_some_and(|extension| extension == "jsonl"))
        .filter_map(|file| fs::read_to_string(file.path()).ok())
        .flat_map(|contents| {
            contents.lines().filter_map(|line| {
                let row = serde_json::from_str::<Value>(line).ok()?;
                let credit = line.to_ascii_lowercase().contains("credit balance too low")
                    || line.to_ascii_lowercase().contains("credit balance is too low");
                if !credit && row["isApiErrorMessage"] != true && row["subtype"] != "api_error" {
                    return None;
                }
                let spend_code = line.contains("enforced_spend_limit_reached");
                let status = row["apiErrorStatus"]
                    .as_u64()
                    .filter(|status| (100..=599).contains(status))
                    .map_or_else(|| "none".to_owned(), |status| status.to_string());
                Some(format!(
                    "{fixture} record type={} subtype={} api_status={status} error={} message_error={} is_api_error={} credit_balance={credit} spend_code={spend_code}",
                    category(&row["type"]), category(&row["subtype"]), category(&row["error"]),
                    category(&row["message"]["error"]), row["isApiErrorMessage"] == true
                ))
            }).collect::<Vec<_>>()
        })
        .collect()
}

fn observe_auth_refusal(
    core: &mut Core,
    terminal: &Value,
    generation: &Value,
    observed: &Path,
    row: &str,
    home: &Path,
) {
    let trace = PathBuf::from(std::env::var_os("ADE_924_PROBE_HOOK_TRACE").unwrap());
    let revoked = PathBuf::from(std::env::var_os("ADE_924_PROBE_REVOKED").unwrap());
    let hooks = || fs::read_to_string(&trace).unwrap_or_default();
    if row == "auth-live" {
        wait(
            || {
                hooks()
                    .lines()
                    .any(|line| line.ends_with(" hook=Stop error=none"))
                    && core.tab(terminal)["agent"]["state"] == "waiting_input"
            },
            "successful first turn before revocation",
        );
        assert!(counter(observed, "A", "owned") >= 1);
        assert_eq!(counter(observed, "A", "rejected"), 0);
        fs::write(revoked, b"revoked").unwrap();
        println!("ADE924 stage=revoked");
        core.types(terminal, "Go on");
        core.types(terminal, "\r");
    }
    let deadline = Instant::now() + Duration::from_secs(10 * 60);
    let (outcome, running) = loop {
        let state = core.tab(terminal);
        assert_eq!(&state["generation"], generation);
        let running = matches!(state["state"].as_str(), Some("starting" | "running"));
        let trace = hooks();
        let failure = trace
            .lines()
            .find(|line| line.contains(" hook=StopFailure error="));
        if let Some(failure) = failure {
            break (
                if failure.ends_with(" error=authentication_failed") {
                    "typed-authentication-failed"
                } else {
                    "typed-other-error"
                },
                running,
            );
        }
        if !running {
            break ("exited-without-stop-failure", false);
        }
        if Instant::now() >= deadline {
            break ("deadline-without-stop-failure", true);
        }
        thread::sleep(Duration::from_millis(500));
    };
    let rejected = counter(observed, "A", "rejected");
    let owned = counter(observed, "A", "owned");
    let alternate = counter(observed, "B", "requests");
    println!(
        "{row} observed={outcome} running={running} authorized-A={owned} rejected-A={rejected} B={alternate}"
    );
    assert!(rejected > 0, "fixture did not serve a refusal");
    assert_eq!(owned, counter(observed, "A", "messages"));
    assert_eq!(alternate, 0);
    if matches!(row, "balance-start" | "spend-limit") {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let records = balance_records(home, row);
            if !records.is_empty() {
                for record in records {
                    println!("{record}");
                }
                break;
            }
            if Instant::now() >= deadline {
                println!("{row} record=missing");
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    } else {
        assert_eq!(outcome, "typed-authentication-failed");
    }
}

#[test]
#[ignore = "real client and isolated carrier admission fixture"]
fn linked_key_turn_uses_the_real_ade_launch() {
    let binary = PathBuf::from(std::env::var_os("ADE_CLAUDE").unwrap());
    let admission = PathBuf::from(std::env::var_os("ADE_924_PROBE_ADMISSION").unwrap());
    let observed = PathBuf::from(std::env::var_os("ADE_924_PROBE_OBSERVATIONS").unwrap());
    let row = std::env::var("ADE_924_PROBE_ROW").unwrap();
    let fixed = std::env::var("ADE_924_PROBE_MODE").unwrap() == "pinned";
    let seed = std::env::var("ADE_924_PROBE_SEED").unwrap();
    assert!(!admission.exists());
    println!("ADE924 stage=core-start");
    let mut core = Core::start("claude", &binary);
    println!("ADE924 stage=enrollment");
    let added = core.fixture_reply(
        "account.key_add",
        json!({"client": "claude_code", "label": "ADE fixture launch",
            "key": format!("sk-ant-api03-probe-{seed}")}),
    );
    assert!(added["ok"] == true, "synthetic enrollment refused");
    assert!(added["result"]["account"]["key"]["state"] == "stored");
    let account = &added["result"]["account"];
    let id = account["id"].as_str().unwrap();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    let project = core.project("stand-in");
    let project_settings = core.root.join(PROJECTS).join("stand-in/.claude");
    fs::create_dir_all(&project_settings).unwrap();
    let file = project_settings.join("settings.json");

    let project_override = match row.as_str() {
        "project" => json!({"env":{"ANTHROPIC_BASE_URL": B}}),
        "foreign-key" => json!({"env":{"ANTHROPIC_BASE_URL": B,
            "ANTHROPIC_API_KEY": format!("sk-ant-api03-foreign-{seed}")}}),
        "foreign-token" => json!({"env":{"ANTHROPIC_BASE_URL": B,
            "ANTHROPIC_AUTH_TOKEN": format!("sk-ant-api03-foreign-{seed}")}}),
        "provider" => json!({"env":{"CLAUDE_CODE_USE_BEDROCK":"1",
            "AWS_REGION": "us-east-1", "ANTHROPIC_BEDROCK_BASE_URL": B,
            "AWS_BEARER_TOKEN_BEDROCK": format!("fixture-{seed}")}}),
        "inherited" | "live" | "balance-start" | "auth-live" | "spend-limit" => json!({}),
        _ => panic!("unknown fixture row"),
    };
    fs::write(&file, project_override.to_string()).unwrap();
    // The user's ordinary baseline gives the unpinned control a first turn at A.
    // In the inherited row only the login-shell environment provides its alternate.
    let mut baseline = if row == "inherited" && !fixed {
        json!({})
    } else {
        json!({"env":{"ANTHROPIC_BASE_URL":A}})
    };
    if row == "live" {
        let marker = home.join("ade-probe-reloaded");
        let hook = format!(
            "/usr/bin/touch {}",
            ade_platform::quote_hook_argument(marker.to_str().unwrap())
        );
        baseline["hooks"] = json!({"ConfigChange":[{"hooks":[{"type":"command","command":hook}]}]});
    }
    fs::write(home.join("settings.json"), baseline.to_string()).unwrap();
    fs::write(
        home.join(".claude.json"),
        r#"{"hasCompletedOnboarding":true,"theme":"dark"}"#,
    )
    .unwrap();

    core.read(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    );
    core.read(
        "account.project.set",
        json!({
            "project_id": project, "allowed":[{"account_id":id,"spend_cap":null}],
            "auto_move":true,
        }),
    );

    let args = json!({
        "project_id": project, "role": {"key":"probe", "title":"Probe"},
        "client":"claude_code", "account_id":id, "cwd":{"kind":"project"},
        "control":{"set":"worker"}, "prompt":"Reply to this fixture.",
    });
    println!("ADE924 stage=unadmitted");
    let refused = core.fixture_reply("agent.start", args.clone());
    start_result("unadmitted", &refused);
    let reason = refused["error"]["details"]["reason"]
        .as_str()
        .unwrap_or_default();
    assert!(
        reason == "key_spending_off",
        "unadmitted account did not hit card 2 refusal"
    );
    assert_eq!(counter(&observed, "A", "messages"), 0);
    assert_eq!(counter(&observed, "B", "requests"), 0);
    fs::write(&admission, id.as_bytes()).unwrap();
    println!("ADE924 stage=admitted");
    let started = core.fixture_reply("agent.start", args);
    start_result("admitted", &started);
    assert!(
        started["ok"] == true,
        "admitted start refused ({})",
        started["error"]["details"]["reason"]
            .as_str()
            .unwrap_or("unknown")
    );
    let terminal = &started["result"]["terminal"]["id"];
    let generation = started["result"]["terminal"]["generation"].clone();
    assert!(terminal.is_string());
    println!("ADE924 stage=first-turn");
    if matches!(row.as_str(), "balance-start" | "auth-live" | "spend-limit") {
        observe_auth_refusal(&mut core, terminal, &generation, &observed, &row, &home);
        fs::remove_file(admission).unwrap();
        return;
    }
    let first_at_a = fixed || row == "live";
    if first_at_a {
        wait(
            || counter(&observed, "A", "owned") >= 1,
            "first helper-authenticated request at A",
        );
        wait(
            || core.tab(terminal)["agent"]["state"] == "waiting_input",
            "first turn completed",
        );
    }
    if row == "live" {
        println!("ADE924 stage=live-edit");
        fs::write(&file, json!({"env":{"ANTHROPIC_BASE_URL": B}}).to_string()).unwrap();
        // A ConfigChange hook in the pre-existing user file records the client's reload.
        wait(
            || home.join("ade-probe-reloaded").exists(),
            "live settings reload",
        );
        let before = counter(&observed, "A", "owned");
        core.types(terminal, "Go on");
        core.types(terminal, "\r");
        if fixed {
            wait(
                || counter(&observed, "A", "owned") > before,
                "next helper-authenticated request at A",
            );
            wait(
                || core.tab(terminal)["agent"]["state"] == "waiting_input",
                "next turn completed",
            );
        }
    }
    if !fixed {
        wait(
            || counter(&observed, "B", "requests") > 0,
            "alternate control reached B",
        );
    }
    let messages = counter(&observed, "A", "messages");
    let owned = counter(&observed, "A", "owned");
    let foreign = counter(&observed, "A", "foreign");
    let alternate = counter(&observed, "B", "requests");
    if fixed {
        assert_eq!(alternate, 0);
        assert_eq!(foreign, 0);
        assert_eq!(messages, owned);
        assert!(owned >= 1);
    }
    assert_eq!(core.tab(terminal)["generation"], generation);
    println!(
        "{row} fixed={fixed} refusal=key_spending_off A={messages}/{owned} B={alternate}/{} foreign-A={foreign}",
        counter(&observed, "B", "owned")
    );
    fs::remove_file(admission).unwrap();
}
