//! The warnings `silent` and `repeating` for each client (tasks.md 2.4). The tabs here run no
//! client; those with one are in `stop_reasons/warnings.rs`.

use super::*;
use crate::{
    dialogue::calls::{self, Place},
    tasks::warnings::{REPEATED, SILENT},
    wire::{
        agents::{AccountClient, AdapterReportSource, AdapterVerification, ReportArgs},
        tasks::{TaskEventKind, TaskNoticeEvent, TaskWorkerWarningKind},
    },
};

/// What each client gives as its sign of life. OpenCode's comes from its server's events.
const CLIENTS: [(AccountClient, Option<(AdapterReportSource, &str)>); 5] = [
    (
        AccountClient::ClaudeCode,
        Some((AdapterReportSource::ClaudeHook, "PostToolUse")),
    ),
    (
        AccountClient::Codex,
        Some((AdapterReportSource::CodexHook, "PostToolUse")),
    ),
    (
        AccountClient::QwenCode,
        Some((AdapterReportSource::QwenHook, "PostToolUse")),
    ),
    (
        AccountClient::Antigravity,
        Some((AdapterReportSource::AntigravityHook, "PostToolUse")),
    ),
    (AccountClient::OpenCode2, None),
];

/// A test hangs on a lock, and the clock on the client's screen runs until the morning.
#[test]
fn every_client_is_silent_after_its_own_last_sign_whatever_its_screen_draws() {
    run(async {
        let mut missing = Vec::new();
        for (client, report) in CLIENTS {
            let core = Core::start();
            core.owner(&FEATURES).await.ready().await;
            let mut case = WorkerRelaunch::with_open_wait(&core);
            let sign = case.started + 5_000;
            let warnings = &core.service.warnings;
            match report {
                Some((source, event)) => warnings.report(
                    &ReportArgs {
                        terminal_id: case.terminal.clone(),
                        generation: case.adapter.generation,
                        source,
                        event: Some(event.into()),
                        payload: Default::default(),
                        truncated: false,
                        payload_bytes: 2,
                        host: None,
                    },
                    sign,
                ),
                None => warnings.alive(&case.terminal, case.adapter.generation, sign),
            }
            case.adapter.binding.client = client;
            case.adapter.binding.session.client = client;
            case.adapter.binding.session.verification = AdapterVerification::Verified;
            let due = sign + SILENT;
            assert!(case.observe(&core, due, due - 1).is_none(), "{client:?}");
            assert_eq!(case.warned(&core), None, "{client:?}");
            assert!(case.observe(&core, due, due).is_none(), "{client:?}");
            let Some(warning) = case.warned(&core) else {
                missing.push(client);
                continue;
            };
            assert_eq!(
                warning.since,
                crate::supervisor::timestamp(sign),
                "{client:?}"
            );
            case.assert_one_warning(&core);

            // Without a verified session the terminal is the only sign there is.
            case.adapter.binding.session.verification = AdapterVerification::Pending;
            case.observe(&core, due, due + SILENT - 1);
            assert_eq!(case.warned(&core), None, "{client:?}");
        }
        assert!(missing.is_empty(), "not told: {missing:?}");
    });
}

/// The line that a client's record gets when the agent looks for the same missing file, with the
/// caption of this one time. `None`: ADE cannot read that client's calls there.
fn look_for_the_file(client: AccountClient, n: u64, at: &str) -> Option<Value> {
    let (id, words) = (format!("call_{n}"), format!("Try number {n}"));
    let mut line = match client {
        AccountClient::ClaudeCode => json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": id, "name": "Bash",
                "input": {"command": "cat plan.md", "description": words}}]}}),
        AccountClient::Codex => {
            let arguments = json!({"cmd": "cat plan.md", "justification": words}).to_string();
            json!({"type": "response_item", "payload": {"type": "function_call",
                "call_id": id, "name": "exec_command", "arguments": arguments}})
        }
        AccountClient::QwenCode => json!({"type": "assistant", "message": {"parts": [
            {"functionCall": {"id": id, "name": "run_shell_command",
                "args": {"command": "cat plan.md", "description": words}}}]}}),
        AccountClient::Antigravity | AccountClient::OpenCode2 => return None,
    };
    line["timestamp"] = json!(at);
    Some(line)
}

/// An agent asks for the same missing file for an hour. OpenCode's calls cannot be read.
#[test]
fn every_client_whose_calls_can_be_read_is_told_to_repeat_them() {
    run(async {
        let mut missing = Vec::new();
        for (client, _) in CLIENTS {
            let core = Core::start();
            core.owner(&FEATURES).await.ready().await;
            let mut case = WorkerRelaunch::with_open_wait(&core);
            case.adapter.binding.client = client;
            case.adapter.binding.session.client = client;
            let (started, begins) = (case.started, crate::supervisor::timestamp(case.started));
            let warnings = &core.service.warnings;
            let uses = |n: u64| {
                if client == AccountClient::Antigravity {
                    let args = json!({"CommandLine": "cat plan.md", "toolSummary": n.to_string()});
                    let call = json!({"id": n.to_string(), "name": "run_command", "args": args});
                    let report = ReportArgs {
                        terminal_id: case.terminal.clone(),
                        generation: case.adapter.generation,
                        source: AdapterReportSource::AntigravityHook,
                        event: Some("PreToolUse".into()),
                        payload: json!({"toolCall": call}).as_object().unwrap().clone(),
                        truncated: false,
                        payload_bytes: 2,
                        host: None,
                    };
                    return warnings.report(&report, started);
                }
                let Some(line) = look_for_the_file(client, n, &begins) else {
                    return;
                };
                let path = core.root.path().join(format!("{n}.jsonl"));
                std::fs::write(&path, format!("{line}\n")).unwrap();
                let place = Place {
                    client,
                    path,
                    from: 0,
                };
                let (steps, ..) = calls::read(&place).unwrap();
                warnings.recorded((&case.terminal, case.adapter.generation), steps);
            };
            let looks = || case.observe(&core, started, now());
            (1..REPEATED).for_each(uses);
            assert!(looks().is_none(), "{client:?}");
            assert_eq!(case.warned(&core), None, "{client:?}: one is missing");
            uses(REPEATED);
            assert!(looks().is_none(), "{client:?}");
            let told = case.warned(&core);
            if client == AccountClient::OpenCode2 {
                assert_eq!(told, None);
                continue;
            }
            let Some(told) = told else {
                missing.push(client);
                continue;
            };
            assert_eq!(told.kind, TaskWorkerWarningKind::Repeating, "{client:?}");
            assert_eq!((told.count, told.since), (Some(REPEATED), begins.clone()));
            uses(REPEATED + 1);
            looks();
            let once = (TaskEventKind::WorkerWarned, TaskNoticeEvent::WorkerWarning);
            case.assert_notice(&core, once, "repeating");
        }
        assert!(missing.is_empty(), "not told: {missing:?}");
    });
}
