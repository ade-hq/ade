//! Qwen Code adapter (adapters.md 4.4, 5.2, 6.4, 7) against recordings of the installed CLI.
//! `fixtures/qwen/README.md` says what was recorded and what was not.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use ade_core::{
    claude::{
        Confirmation, Generation, LaunchAccount, LaunchPlan, LaunchRequest, QwenEffect, Transcript,
    },
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::{
            AccountClient, AdapterBoundBy, AdapterLimitKind, AdapterLimitSource, AdapterNote,
            AdapterReportSource, AdapterSession, AdapterState, AdapterTokens, AdapterVerification,
            ReportArgs,
        },
    },
};
use ade_platform::Environment;
use serde_json::{Value, json};

const TERMINAL: &str = "01a254bc-f780-7001-8001-5eed00000001";
const ROLE: &str = "01a254bc-f780-7002-8002-5eed00000002";
const OTHER: &str = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
const NOW: i64 = 1_796_855_000_000;
const HOOKS: &str = include_str!("fixtures/qwen/hooks.jsonl");
const SESSION_TOOL: &str = include_str!("fixtures/qwen/session-tool.jsonl");
const SESSION_PLAIN: &str = include_str!("fixtures/qwen/session-plain-resumed.jsonl");
const SESSION_QUOTA: &str = include_str!("fixtures/qwen/session-quota.jsonl");
/// `SUBSCRIPTION_SIGN_IN_REQUIRED_MESSAGE` of qwen-code v0.29.9.
const SIGN_IN: &str = "Your login credentials are no longer valid. Run /auth to sign in again.";

fn account(root: &Path, version: Option<&str>) -> LaunchAccount {
    LaunchAccount {
        account_id: "01a254bc-f780-7003-8003-5eed00000003".into(),
        resolved_by: ResolvedBy::ClientDefault,
        kind: AccountKind::Subscription,
        program: root.join("qwen"),
        home: None,
        client_version: version.map(str::to_owned),
    }
}

fn plan(
    root: &Path,
    version: Option<&str>,
    resume: Option<&AdapterSession>,
    prompt: Option<&str>,
) -> io::Result<LaunchPlan> {
    let account = account(root, version);
    let mut env = Environment::new();
    env.set("QWEN_HOME", "inherited");
    env.set(
        "QWEN_CODE_SYSTEM_SETTINGS_PATH",
        root.join("system-settings.json").as_os_str(),
    );
    env.set(
        "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
        root.join("system-defaults.json").as_os_str(),
    );
    LaunchPlan::build_qwen(
        LaunchRequest {
            terminal_id: TERMINAL,
            role_id: ROLE,
            generation: 1,
            cwd: root,
            owner_home: root,
            account: &account,
            resume,
            model: Some("vendor-model"),
            effort: Some("high"),
            prompt,
            title: "Agent",
            forwarder: Path::new(env!("CARGO_BIN_EXE_ade-core")),
            generation_dir: &root.join("generation"),
        },
        env,
        NOW,
    )
}

fn verified(id: &str) -> AdapterSession {
    AdapterSession {
        client: AccountClient::QwenCode,
        id: Some(id.into()),
        bound_by: Some(AdapterBoundBy::Launch),
        verification: AdapterVerification::Verified,
        resumable: true,
        bound_at: None,
    }
}

/// The recorded hook calls of one scenario, in the order the CLI made them.
fn recorded(scenario: &str) -> Vec<(String, Value)> {
    HOOKS
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["scenario"] == scenario)
        .map(|row| {
            (
                row["event"].as_str().unwrap().to_owned(),
                row["payload"].clone(),
            )
        })
        .collect()
}

fn home(root: &Path) -> PathBuf {
    root.join(".qwen")
}

fn session_file(root: &Path, id: &str) -> PathBuf {
    home(root)
        .join("projects/-project-work/chats")
        .join(format!("{id}.jsonl"))
}

/// A generation and the ids of its recording: the first id of a scenario stands for the one ADE chose.
struct Run {
    root: tempfile::TempDir,
    state: Generation,
    chosen: String,
    recorded_id: Option<String>,
    at: i64,
}

impl Run {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let plan = plan(root.path(), Some("0.29.9"), None, None).unwrap();
        Self::from(root, plan)
    }

    fn from(root: tempfile::TempDir, plan: LaunchPlan) -> Self {
        let chosen = plan.generation.binding.session.id.clone().unwrap();
        Self {
            root,
            state: plan.generation,
            chosen,
            recorded_id: None,
            at: NOW,
        }
    }

    fn send(&mut self, event: &str, payload: &Value) -> bool {
        let mut payload = payload.clone();
        let seen = payload["session_id"].as_str().unwrap().to_owned();
        let recorded = self.recorded_id.get_or_insert_with(|| seen.clone());
        if seen == *recorded {
            payload["session_id"] = json!(self.chosen);
        }
        self.deliver(event, payload)
    }

    /// A report as it stands: its id is not mapped to the launch's.
    fn deliver(&mut self, event: &str, mut payload: Value) -> bool {
        let id = payload["session_id"].as_str().unwrap().to_owned();
        payload["transcript_path"] = json!(session_file(self.root.path(), &id));
        self.at += 1000;
        self.state.report(
            &ReportArgs {
                terminal_id: TERMINAL.into(),
                generation: 1,
                source: AdapterReportSource::QwenHook,
                event: Some(event.into()),
                payload_bytes: payload.to_string().len() as u64,
                payload: payload.as_object().unwrap().clone(),
                truncated: false,
            },
            self.at,
        )
    }

    fn play(&mut self, scenario: &str, count: usize) {
        for (event, payload) in recorded(scenario).iter().take(count) {
            assert!(self.send(event, payload), "{scenario} {event}");
        }
    }

    fn put_session(&self, text: &str) {
        let path = session_file(self.root.path(), &self.chosen);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

#[test]
fn launch_passes_the_session_id_and_adds_hooks_after_the_owners() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("system-defaults.json"),
        json!({
            "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "owner-stop"}]}]},
            "model": {"name": "kept"},
        })
        .to_string(),
    )
    .unwrap();
    let plan = plan(
        root.path(),
        Some("0.29.9"),
        None,
        Some("-starts with a dash"),
    )
    .unwrap();
    let id = plan.generation.binding.session.id.clone().unwrap();
    let args: Vec<_> = plan
        .spec
        .args
        .iter()
        .map(|arg| arg.to_str().unwrap())
        .collect();
    assert_eq!(
        args,
        [
            "--session-id",
            id.as_str(),
            "--model",
            "vendor-model",
            "--prompt-interactive=-starts with a dash",
        ]
    );
    assert_eq!(plan.recorded["args"][4], "--prompt-interactive=<prompt>");
    assert_eq!(plan.recorded["session_id"], id);
    assert_eq!(plan.spec.env.get(OsStr::new("QWEN_HOME")), None);
    assert_eq!(
        plan.spec
            .env
            .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH")),
        Some(
            root.path()
                .join("generation/qwen-defaults.json")
                .as_os_str()
        ),
    );
    assert_eq!(
        plan.spec
            .env
            .get(OsStr::new("ADE_TERMINAL_ID"))
            .and_then(OsStr::to_str),
        Some(TERMINAL)
    );
    let binding = &plan.generation.binding;
    assert_eq!(binding.state, AdapterState::Starting);
    assert_eq!(binding.session.verification, AdapterVerification::Pending);
    assert_eq!(binding.effort.as_deref(), Some("high"));
    assert!(binding.notes.contains(&AdapterNote::HooksPending));

    let settings = plan.settings.unwrap();
    assert_eq!(settings["model"]["name"], "kept");
    assert_eq!(settings["model"]["reasoningEffort"], "high");
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PermissionRequest",
        "PostToolUse",
        "PostToolUseFailure",
        "Stop",
        "StopFailure",
        "Notification",
        "SessionEnd",
    ] {
        let entries = settings["hooks"][event].as_array().unwrap();
        let ours = entries.last().unwrap()["hooks"][0].clone();
        assert_eq!(ours["type"], "command");
        assert_eq!(ours["command"], env!("CARGO_BIN_EXE_ade-core"));
        assert_eq!(ours["args"], json!(["--ade-hook", "qwen_hook", event]));
        assert!(entries.last().unwrap().get("matcher").is_none());
        assert_eq!(entries.len(), if event == "Stop" { 2 } else { 1 });
    }
    assert_eq!(
        settings["hooks"]["Stop"][0]["hooks"][0]["command"],
        "owner-stop"
    );
}

#[test]
fn an_old_version_or_disabled_hooks_run_a_plain_launch_and_refuse_resume() {
    let root = tempfile::tempdir().unwrap();
    for version in [Some("0.29.8"), None] {
        let plan = plan(root.path(), version, None, None).unwrap();
        assert!(plan.settings.is_none());
        assert_eq!(plan.generation.binding.state, AdapterState::Unknown);
        assert!(
            plan.generation
                .binding
                .notes
                .contains(&AdapterNote::UnsupportedVersion)
        );
        assert_eq!(
            plan.spec
                .env
                .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH")),
            None
        );
    }
    let session = verified(OTHER);
    let refused = plan(root.path(), Some("0.29.8"), Some(&session), None).err();
    assert_eq!(refused.unwrap().kind(), io::ErrorKind::Unsupported);

    fs::create_dir_all(home(root.path())).unwrap();
    fs::write(
        home(root.path()).join("settings.json"),
        r#"{"disableAllHooks": true}"#,
    )
    .unwrap();
    let plan_off = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    assert!(plan_off.settings.is_none());
    assert!(
        plan_off
            .generation
            .binding
            .notes
            .contains(&AdapterNote::HooksDisabled)
    );
    let refused = plan(root.path(), Some("0.29.9"), Some(&session), None).err();
    assert_eq!(refused.unwrap().kind(), io::ErrorKind::Unsupported);
}

#[test]
fn resume_needs_a_verified_qwen_session_and_passes_its_id() {
    let root = tempfile::tempdir().unwrap();
    let mut other = verified(OTHER);
    other.client = AccountClient::ClaudeCode;
    let refused = plan(root.path(), Some("0.29.9"), Some(&other), None).err();
    assert_eq!(refused.unwrap().kind(), io::ErrorKind::InvalidInput);
    let mut pending = verified(OTHER);
    pending.verification = AdapterVerification::Unverified;
    let refused = plan(root.path(), Some("0.29.9"), Some(&pending), None).err();
    assert_eq!(refused.unwrap().kind(), io::ErrorKind::InvalidInput);

    let session = verified(OTHER);
    let plan = plan(root.path(), Some("0.29.9"), Some(&session), None).unwrap();
    assert_eq!(plan.spec.args[..2], ["--resume", OTHER]);
    assert!(
        !plan
            .spec
            .args
            .iter()
            .any(|arg| arg == "--continue" || arg == "--fork-session")
    );
}

#[test]
fn the_recorded_tool_turn_walks_the_states_and_never_confirms_idle() {
    let mut run = Run::new();
    let events = recorded("tool_approval");
    let names: Vec<_> = events.iter().map(|(event, _)| event.as_str()).collect();
    assert_eq!(
        names,
        [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "Notification",
            "PermissionRequest",
            "Notification",
            "PostToolUse",
            "PostToolBatch",
            "Stop",
            "Notification",
            "SessionEnd",
        ]
    );
    // The first Notification is the idle_prompt that came while a tool started, the second
    // the permission_prompt that follows the dialog.
    assert_eq!(events[3].1["notification_type"], "idle_prompt");
    assert_eq!(events[5].1["notification_type"], "permission_prompt");
    use AdapterState::{Running, WaitingApproval, WaitingInput};
    let expected = [
        WaitingInput,
        Running,
        Running,
        Running,
        WaitingApproval,
        WaitingApproval,
        Running,
        Running,
        WaitingInput,
        WaitingInput,
        WaitingInput,
    ];
    for ((event, payload), state) in events.iter().zip(expected) {
        assert!(run.send(event, payload), "{event}");
        assert_eq!(run.state.binding.state, state, "after {event}");
        assert_eq!(run.state.binding.idle_confirmed_at, None, "after {event}");
        assert!(!run.state.confirmed_idle(None), "after {event}");
    }
    let session = &run.state.binding.session;
    assert_eq!(session.verification, AdapterVerification::Verified);
    assert_eq!(session.bound_by, Some(AdapterBoundBy::Launch));
    assert_eq!(session.id.as_deref(), Some(run.chosen.as_str()));
    assert!(matches!(
        run.state.confirmation,
        Some(Confirmation::Confirmed(_))
    ));
    assert!(run.state.take_effects().is_empty());
    run.state.end(NOW + 60_000);
    assert_eq!(run.state.binding.state, AdapterState::Ended);
}

#[test]
fn a_first_session_start_with_another_id_or_source_is_unverified() {
    let start = recorded("plain").remove(0).1;

    let mut run = Run::new();
    let mut payload = start.clone();
    payload["session_id"] = json!(OTHER);
    run.deliver("SessionStart", payload);
    assert!(matches!(
        run.state.confirmation,
        Some(Confirmation::Mismatch(_))
    ));
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Unverified
    );
    assert_eq!(run.state.binding.state, AdapterState::Unknown);
    assert!(
        run.state
            .binding
            .notes
            .contains(&AdapterNote::SessionUnverified)
    );

    let mut run = Run::new();
    let mut payload = start.clone();
    payload["source"] = json!("resume");
    run.send("SessionStart", &payload);
    assert!(matches!(
        run.state.confirmation,
        Some(Confirmation::Mismatch(_))
    ));

    // A resume expects `resume` and the id it passed.
    let root = tempfile::tempdir().unwrap();
    let session = verified(OTHER);
    let resumed = plan(root.path(), Some("0.29.9"), Some(&session), None).unwrap();
    let mut run = Run::from(root, resumed);
    let resume_start = recorded("resume").remove(0).1;
    assert_eq!(resume_start["source"], "resume");
    assert!(run.send("SessionStart", &resume_start));
    assert!(matches!(
        run.state.confirmation,
        Some(Confirmation::Confirmed(_))
    ));
    assert_eq!(run.state.binding.session.id.as_deref(), Some(OTHER));
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Verified
    );

    let root = tempfile::tempdir().unwrap();
    let resumed = plan(root.path(), Some("0.29.9"), Some(&session), None).unwrap();
    let mut run = Run::from(root, resumed);
    run.send("SessionStart", &start);
    assert!(matches!(
        run.state.confirmation,
        Some(Confirmation::Mismatch(_))
    ));
    assert!(
        run.state
            .binding
            .notes
            .contains(&AdapterNote::ResumeUnconfirmed)
    );
}

#[test]
fn clear_rebinds_by_transition_and_any_other_id_unverifies() {
    let mut run = Run::new();
    let events = recorded("clear");
    let old = run.chosen.clone();
    let mut new_id = String::new();
    for (event, payload) in &events {
        assert!(run.send(event, payload), "{event}");
        if event == "SessionStart" && payload["source"] == "clear" {
            new_id = payload["session_id"].as_str().unwrap().to_owned();
            let session = &run.state.binding.session;
            assert_eq!(session.id.as_deref(), Some(new_id.as_str()));
            assert_eq!(session.bound_by, Some(AdapterBoundBy::Transition));
            assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
        }
    }
    assert_ne!(new_id, old);
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Verified
    );
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);

    // A report of a third id after the transition is not the binding's.
    let mut stop = recorded("plain")[2].1.clone();
    stop["session_id"] = json!(OTHER);
    assert!(!run.deliver("Stop", stop));
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Unverified
    );
    assert_eq!(run.state.binding.state, AdapterState::Unknown);
}

#[test]
fn a_402_is_a_limit_only_with_the_status_in_the_session_file() {
    let mut run = Run::new();
    let events = recorded("quota_402");
    run.play("quota_402", 2);
    let (failure_event, failure) = events
        .iter()
        .find(|(event, _)| event == "StopFailure")
        .unwrap();
    assert_eq!(failure["error"], "billing_error");
    assert!(
        failure["error_details"]
            .as_str()
            .unwrap()
            .starts_with("402 ")
    );
    // No record yet: the failure is kept as the last error and nothing is claimed.
    assert!(run.send(failure_event, failure));
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
    assert_eq!(
        run.state.binding.last_error.as_deref(),
        Some("billing_error")
    );
    assert!(run.state.binding.limit.is_none());
    assert!(run.state.take_effects().is_empty());
    // The record arrives; the next report of the generation finds it.
    run.put_session(SESSION_QUOTA);
    let notification = events
        .iter()
        .find(|(event, _)| event == "Notification")
        .unwrap();
    assert!(run.send(&notification.0, &notification.1));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    let limit = run.state.binding.limit.clone().unwrap();
    assert_eq!(limit.kind, AdapterLimitKind::UsageLimit);
    assert_eq!(limit.source, AdapterLimitSource::SessionFile);
    assert!(limit.resets_at.is_none());
    assert_eq!(run.state.take_effects(), [QwenEffect::QuotaExhausted]);
    assert!(run.state.take_effects().is_empty());
    // Found once, counted once.
    assert!(run.send(&notification.0, &notification.1));
    assert!(run.state.take_effects().is_empty());
    // The owner's next prompt clears the limit.
    let prompt = events
        .iter()
        .find(|(event, _)| event == "UserPromptSubmit")
        .unwrap();
    assert!(run.send(&prompt.0, &prompt.1));
    assert_eq!(run.state.binding.state, AdapterState::Running);
    assert!(run.state.binding.limit.is_none());

    // The same hook error for another status (a 403) is not a limit.
    let mut run = Run::new();
    run.play("quota_402", 2);
    run.put_session(&SESSION_QUOTA.replace("\"status_code\":402", "\"status_code\":403"));
    assert!(run.send(failure_event, failure));
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
    assert!(run.send(&notification.0, &notification.1));
    assert!(run.state.binding.limit.is_none());
    assert!(run.state.take_effects().is_empty());

    // With the record already written, the failure itself decides.
    let mut run = Run::new();
    run.play("quota_402", 2);
    run.put_session(SESSION_QUOTA);
    assert!(run.send(failure_event, failure));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert_eq!(run.state.take_effects(), [QwenEffect::QuotaExhausted]);
}

#[test]
fn the_sign_in_message_expires_a_subscription_and_other_errors_do_not() {
    let mut run = Run::new();
    run.play("auth_401", 2);
    let events = recorded("auth_401");
    let (_, recorded_failure) = events
        .iter()
        .find(|(event, _)| event == "StopFailure")
        .unwrap();
    assert_eq!(recorded_failure["error"], "authentication_failed");
    // A 401 from an API-key provider changes no sign-in state.
    assert!(run.send("StopFailure", recorded_failure));
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
    assert_eq!(
        run.state.binding.last_error.as_deref(),
        Some("authentication_failed")
    );
    assert!(run.state.take_effects().is_empty());

    // The vendor's constant arrives as `unknown` with the message in `error_details`.
    let mut failure = recorded_failure.clone();
    failure["error"] = json!("unknown");
    failure["error_details"] = json!(SIGN_IN);
    assert!(run.send("StopFailure", &failure));
    assert_eq!(run.state.take_effects(), [QwenEffect::SignInExpired]);
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);

    // Text that merely resembles it is not a match.
    failure["error_details"] = json!(format!("{SIGN_IN} "));
    assert!(run.send("StopFailure", &failure));
    assert!(run.state.take_effects().is_empty());

    // A rate limit is an error to display, not a stop (adapters.md 6.4).
    failure["error"] = json!("rate_limit");
    failure["error_details"] = json!("429 Rate limit reached");
    assert!(run.send("StopFailure", &failure));
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
    assert_eq!(run.state.binding.last_error.as_deref(), Some("rate_limit"));
}

fn usage_home(root: &Path, files: &[(&str, &str)]) {
    for (id, text) in files {
        let path = session_file(root, id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

const TOOL_ID: &str = "00000000-0000-4000-8000-000000000002";
const PLAIN_ID: &str = "00000000-0000-4000-8000-000000000001";
const QUOTA_ID: &str = "00000000-0000-4000-8000-000000000003";

fn tokens(input: u64, cache_read: u64, output: u64, reasoning: Option<u64>) -> AdapterTokens {
    AdapterTokens {
        input_tokens: input,
        cache_read_tokens: cache_read,
        cache_write_tokens: 0,
        output_tokens: output,
        reasoning_tokens: reasoning,
    }
}

fn read(root: &Path, id: &str) -> (Vec<(String, AdapterTokens)>, u64, bool) {
    let transcript = Transcript::find_for(AccountClient::QwenCode, &home(root), id)
        .unwrap()
        .unwrap();
    let batch = transcript
        .batch_for(AccountClient::QwenCode, 0, None, Some("launch-model"), NOW)
        .unwrap();
    (
        batch
            .records
            .into_iter()
            .map(|record| (record.id, record.tokens))
            .collect(),
        batch.read_bytes,
        batch.unreadable,
    )
}

#[test]
fn usage_is_one_record_per_response_with_the_cache_taken_out_of_the_input() {
    let root = tempfile::tempdir().unwrap();
    usage_home(
        root.path(),
        &[
            (TOOL_ID, SESSION_TOOL),
            (PLAIN_ID, SESSION_PLAIN),
            (QUOTA_ID, SESSION_QUOTA),
        ],
    );
    let (records, read_bytes, unreadable) = read(root.path(), TOOL_ID);
    assert!(!unreadable);
    assert_eq!(read_bytes, SESSION_TOOL.len() as u64);
    // A tool-call response, then the final answer: 190 prompt tokens hold 20 cached ones.
    assert_eq!(
        records
            .iter()
            .map(|record| record.1.clone())
            .collect::<Vec<_>>(),
        [tokens(120, 0, 15, Some(0)), tokens(170, 20, 8, Some(0))]
    );
    assert_ne!(records[0].0, records[1].0);

    // A resume appended to the same file; both responses count, once each.
    let (records, _, _) = read(root.path(), PLAIN_ID);
    assert_eq!(
        records
            .iter()
            .map(|record| record.1.clone())
            .collect::<Vec<_>>(),
        [tokens(80, 20, 8, Some(0)), tokens(80, 20, 8, Some(0))]
    );
    assert_ne!(records[0].0, records[1].0);

    // A session whose only turn failed has no response to count.
    let (records, read_bytes, unreadable) = read(root.path(), QUOTA_ID);
    assert!(records.is_empty() && !unreadable);
    assert_eq!(read_bytes, SESSION_QUOTA.len() as u64);
}

#[test]
fn a_partial_last_line_waits_and_a_broken_line_is_unreadable() {
    let root = tempfile::tempdir().unwrap();
    let partial = &SESSION_TOOL[..SESSION_TOOL.len() - 1];
    usage_home(root.path(), &[(TOOL_ID, partial)]);
    let (records, read_bytes, unreadable) = read(root.path(), TOOL_ID);
    assert_eq!(records.len(), 2);
    assert!(!unreadable);
    assert!(read_bytes < partial.len() as u64);

    usage_home(
        root.path(),
        &[(TOOL_ID, &format!("{SESSION_TOOL}this is not json\n"))],
    );
    assert!(read(root.path(), TOOL_ID).2);
}

#[test]
fn the_total_decides_whether_reasoning_is_inside_the_output() {
    let line = |total: u64, usage: &str| {
        let extra = if usage.is_empty() {
            String::new()
        } else {
            format!(",\"usageMetadata\":{usage}")
        };
        format!(
            "{{\"type\":\"assistant\",\"uuid\":\"u-{total}\",\"model\":\"m\",\"timestamp\":\"2026-12-11T00:00:00.000Z\"{extra}}}\n"
        )
    };
    let root = tempfile::tempdir().unwrap();
    let text = [
        // Reasoning added to the candidates (Gemini convention): 10 + 5 + 3.
        line(
            18,
            "{\"promptTokenCount\":10,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":3,\"totalTokenCount\":18,\"cachedContentTokenCount\":0}",
        ),
        // Reasoning inside the candidates (OpenAI convention): 10 + 5.
        line(
            15,
            "{\"promptTokenCount\":10,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":3,\"totalTokenCount\":15,\"cachedContentTokenCount\":4}",
        ),
        // No usage on the record: nothing to count.
        line(0, ""),
    ]
    .concat();
    usage_home(root.path(), &[(TOOL_ID, &text)]);
    let (records, _, unreadable) = read(root.path(), TOOL_ID);
    assert!(!unreadable);
    assert_eq!(
        records
            .into_iter()
            .map(|record| record.1)
            .collect::<Vec<_>>(),
        [tokens(10, 0, 8, Some(3)), tokens(6, 4, 5, Some(3))]
    );
}

#[test]
fn a_session_file_is_found_by_its_own_layout_only() {
    let root = tempfile::tempdir().unwrap();
    usage_home(root.path(), &[(TOOL_ID, SESSION_TOOL)]);
    let home = home(root.path());
    assert!(
        Transcript::find_for(AccountClient::QwenCode, &home, TOOL_ID)
            .unwrap()
            .is_some()
    );
    // Claude Code's layout has no `chats` folder; the same file is not its transcript.
    assert!(Transcript::find(&home, TOOL_ID).unwrap().is_none());
    assert!(
        Transcript::find_for(AccountClient::QwenCode, &home, "not-a-uuid")
            .unwrap()
            .is_none()
    );
    // The same id in two projects is ambiguous.
    let second = home.join("projects/-elsewhere/chats");
    fs::create_dir_all(&second).unwrap();
    fs::write(second.join(format!("{TOOL_ID}.jsonl")), SESSION_TOOL).unwrap();
    assert!(Transcript::find_for(AccountClient::QwenCode, &home, TOOL_ID).is_err());
}

#[test]
fn the_registered_hook_command_runs_as_the_cli_runs_it_and_stays_silent_without_a_core() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let plan = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    let settings = plan.settings.unwrap();
    let hook = &settings["hooks"]["Stop"][0]["hooks"][0];
    let args: Vec<_> = hook["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    let mut child = Command::new(hook["command"].as_str().unwrap())
        .args(args)
        .env_remove("ADE_TERMINAL_ID")
        .env_remove("ADE_GENERATION")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (_, stop) = recorded("plain")
        .into_iter()
        .find(|(event, _)| event == "Stop")
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stop.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}
