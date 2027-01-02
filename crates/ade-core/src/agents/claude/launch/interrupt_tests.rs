//! Which Claude Code gets the `Interrupt` hook, and the state that its report leads to.

use std::path::Path;

use ade_platform::{Environment, HostOs};
use serde_json::{Value, json};

use super::{LaunchAccount, LaunchPlan, LaunchRequest, add_interrupt_hook, settings};
use crate::{
    ipc::object,
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::{AdapterReportSource, AdapterState, ReportArgs},
    },
};

mod limit_over;

const AT: i64 = 1_797_000_000_000;

fn plan(root: &Path, version: Option<&str>, scenario: Option<&Path>) -> LaunchPlan {
    let account = LaunchAccount {
        account_id: "fixture-account".into(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::Subscription,
        program: root.join("claude"),
        home: Some(root.join("home")),
        client_version: version.map(str::to_owned),
    };
    let request = LaunchRequest {
        terminal_id: "01a254bc-f780-7006-8006-5eed00000006",
        role_id: "01a254bc-f780-7009-8009-5eed00000009",
        generation: 1,
        cwd: root,
        owner_home: root,
        account: &account,
        resume: None,
        model: None,
        effort: None,
        prompt: None,
        title: "Agent",
        forwarder: &root.join("ade-core"),
        generation_dir: &root.join("generation"),
    };
    LaunchPlan::build_for(request, Environment::new(), AT, scenario).unwrap()
}

fn report(plan: &mut LaunchPlan, event: &str, mut payload: Value) -> AdapterState {
    payload["hook_event_name"] = json!(event);
    payload["session_id"] = json!(plan.generation.binding.session.id);
    let report = ReportArgs {
        terminal_id: "01a254bc-f780-7006-8006-5eed00000006".into(),
        generation: 1,
        source: AdapterReportSource::ClaudeHook,
        event: Some(event.into()),
        payload_bytes: payload.to_string().len() as u64,
        payload: object(payload),
        truncated: false,
        host: None,
    };
    assert!(plan.generation.report(&report, AT));
    plan.generation.binding.state
}

fn interrupt(plan: &mut LaunchPlan, reason: &str) -> AdapterState {
    let payload = json!({"source": "user", "reason": reason, "via": "terminal"});
    report(plan, "Interrupt", payload)
}

#[test]
fn only_a_version_known_to_have_the_hook_gets_it() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let scenario = root.join("scenario.json");
    for (version, scenario, expected) in [
        (Some("2.1.234 (Claude Code)"), None, Some(false)),
        (Some("2.1.334 (Claude Code)"), None, Some(false)),
        (Some("2.1.335 (Claude Code)"), None, Some(true)),
        (Some("2.2.0"), None, Some(true)),
        // No known version means no settings file at all, except in a replay.
        (None, None, None),
        (Some("unknown"), None, None),
        (None, Some(scenario.as_path()), Some(false)),
    ] {
        let settings = plan(root, version, scenario).settings;
        let has = settings.map(|settings| settings["hooks"].get("Interrupt").is_some());
        assert_eq!(has, expected, "{version:?}");
    }
}

#[test]
fn the_entry_has_the_shape_of_the_other_hooks() {
    for os in [HostOs::Linux, HostOs::Macos, HostOs::Windows] {
        let mut launch = settings(os, "/opt/ade/ade-core", None);
        add_interrupt_hook(&mut launch, os, "/opt/ade/ade-core");
        let stop = launch["hooks"]["Stop"].to_string();
        let expected = stop.replace("Stop", "Interrupt");
        assert_eq!(launch["hooks"]["Interrupt"].to_string(), expected, "{os:?}");
    }
}

#[test]
fn an_interrupt_ends_the_turn_and_the_request() {
    use AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput};
    let scratch = tempfile::tempdir().unwrap();
    let mut plan = plan(scratch.path(), Some("2.1.335"), None);
    report(&mut plan, "SessionStart", json!({"source": "startup"}));

    let prompt = json!({"prompt": "Go on"});
    assert_eq!(
        report(&mut plan, "UserPromptSubmit", prompt.clone()),
        Running
    );
    assert_eq!(interrupt(&mut plan, "stop"), WaitingInput);

    report(&mut plan, "UserPromptSubmit", prompt.clone());
    let request = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
    let asked = report(&mut plan, "PermissionRequest", request.clone());
    assert_eq!(asked, WaitingApproval);
    assert_eq!(interrupt(&mut plan, "permission_denied"), WaitingInput);

    report(&mut plan, "StopFailure", json!({"error": "rate_limit"}));
    assert_eq!(interrupt(&mut plan, "stop"), AtLimit);

    plan.use_managed_dialogue(None).unwrap();
    report(&mut plan, "UserPromptSubmit", prompt);
    assert_eq!(interrupt(&mut plan, "stop"), Running);
    report(&mut plan, "PermissionRequest", request);
    assert_eq!(interrupt(&mut plan, "permission_denied"), WaitingApproval);
}
