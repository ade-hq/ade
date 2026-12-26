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
/// The same file with the subscription's `auth_type` and credits text, made from the vendor's
/// source: the subscription flow was not recorded (`fixtures/qwen/README.md`).
const SESSION_QUOTA_SUBSCRIPTION: &str =
    include_str!("fixtures/qwen/session-quota-subscription.jsonl");
/// What the vendor's handler puts in `error_details` for the subscription's quota error.
const CREDITS_TEXT: &str = "You've used up your credits. Please try again after the reset.";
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
    plan_in(root, version, resume, prompt, |_| {})
}

/// `plan`, with the owner's environment changed by `setup` before the launch.
fn plan_in(
    root: &Path,
    version: Option<&str>,
    resume: Option<&AdapterSession>,
    prompt: Option<&str>,
    setup: impl FnOnce(&mut Environment),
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
    setup(&mut env);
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
    session_path(&home(root), id)
}

/// Where Qwen Code keeps a session under its runtime directory.
fn session_path(runtime: &Path, id: &str) -> PathBuf {
    runtime
        .join("projects/-project-work/chats")
        .join(format!("{id}.jsonl"))
}

/// A generation and the ids of its recording: the first id of a scenario stands for the one ADE chose.
struct Run {
    _root: tempfile::TempDir,
    state: Generation,
    chosen: String,
    recorded_id: Option<String>,
    /// The directory the session files are in, as Qwen reports their paths.
    runtime: PathBuf,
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
        let runtime = home(root.path());
        Self {
            _root: root,
            state: plan.generation,
            chosen,
            recorded_id: None,
            runtime,
            at: NOW,
        }
    }

    /// The session files are under `runtime`, as when its settings or environment say so.
    fn in_runtime(mut self, runtime: PathBuf) -> Self {
        self.runtime = runtime;
        self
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
        payload["transcript_path"] = json!(session_path(&self.runtime, &id));
        self.at += 1000;
        self.state.report(
            &ReportArgs {
                terminal_id: TERMINAL.into(),
                generation: 1,
                source: AdapterReportSource::QwenHook,
                event: Some(event.into()),
                payload_bytes: payload.to_string().len() as u64,
                host: None,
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
        let path = session_path(&self.runtime, &self.chosen);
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
            "--auth-type",
            "qwen-subscription",
            "--prompt-interactive=-starts with a dash",
        ]
    );
    assert_eq!(plan.recorded["args"][6], "--prompt-interactive=<prompt>");
    assert_eq!(plan.recorded["session_id"], id);
    assert_eq!(plan.spec.env.get(OsStr::new("QWEN_HOME")), None);
    assert_eq!(
        plan.spec
            .env
            .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH")),
        Some(
            root.path()
                .join("generation")
                .join("qwen-defaults.json")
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
        // The owner's own path is theirs: ADE writes no replacement, so Qwen still reads it.
        assert_eq!(
            plan.spec
                .env
                .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH")),
            Some(root.path().join("system-defaults.json").as_os_str())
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

/// The play of a 402: the hook error, the record that arrives later, the prompt that clears it.
fn failed_turn(run: &mut Run, session: &str, details: Option<&str>) {
    let events = recorded("quota_402");
    run.play("quota_402", 2);
    let (failure_event, failure) = events
        .iter()
        .find(|(event, _)| event == "StopFailure")
        .unwrap();
    let mut failure = failure.clone();
    if let Some(details) = details {
        failure["error_details"] = json!(details);
    }
    run.put_session(session);
    assert!(run.send(failure_event, &failure));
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
    // The record arrives; the next report of the generation finds it. The recorded 402 is an
    // OpenAI-compatible provider's, so the role is at a limit and the account has no quota news.
    run.put_session(SESSION_QUOTA);
    let notification = events
        .iter()
        .find(|(event, _)| event == "Notification")
        .unwrap();
    assert!(run.send(&notification.0, &notification.1));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    let limit = run.state.binding.limit.clone().unwrap();
    assert_eq!(limit.kind, AdapterLimitKind::CreditsDepleted);
    assert_eq!(limit.source, AdapterLimitSource::SessionFile);
    assert!(limit.resets_at.is_none());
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
    failed_turn(&mut run, SESSION_QUOTA, None);
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
}

/// ADE-95: a move by hand needs the session idle at the limit, which for Qwen Code is a limit
/// from the subscription's 402 with nothing reaching the tab since (accounts.md 5.2).
#[test]
fn the_limit_stays_quiet_until_input_or_activity_reaches_the_session() {
    let notification = recorded("quota_402")
        .into_iter()
        .find(|(event, _)| event == "Notification")
        .unwrap();
    let mut run = Run::new();
    failed_turn(&mut run, SESSION_QUOTA_SUBSCRIPTION, None);
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert_eq!(
        run.state.binding.limit.as_ref().unwrap().kind,
        AdapterLimitKind::UsageLimit
    );
    assert!(run.state.quiet_since_limit(None));
    // A notification says nothing about a turn.
    assert!(run.send(&notification.0, &notification.1));
    assert!(run.state.quiet_since_limit(None));
    // Text typed into the tab, sent or not, ends the quiet.
    let mut typed = run.state.clone();
    typed.input(7);
    assert!(!typed.quiet_since_limit(Some(7)));
    // A write the adapter has not seen yet does as well.
    assert!(!run.state.quiet_since_limit(Some(7)));
    // A tool call after the limit means the turn went on.
    let mut tool = run;
    assert!(tool.deliver(
        "PostToolUse",
        json!({"session_id": tool.chosen, "hook_event_name": "PostToolUse"})
    ));
    assert_eq!(tool.state.binding.state, AdapterState::AtLimit);
    assert!(!tool.state.quiet_since_limit(None));

    // The input the owner typed before the failure does not count against it.
    let mut run = Run::new();
    run.play("quota_402", 2);
    run.state.input(5);
    run.put_session(SESSION_QUOTA_SUBSCRIPTION);
    let failure = recorded("quota_402")
        .into_iter()
        .find(|(event, _)| event == "StopFailure")
        .unwrap();
    assert!(run.send(&failure.0, &failure.1));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert!(run.state.quiet_since_limit(Some(5)));
    assert!(!run.state.quiet_since_limit(Some(6)));

    // The record that comes late is found at a later report, and the quiet is counted from the
    // failure: text typed in between ends it.
    let mut run = Run::new();
    run.play("quota_402", 2);
    assert!(run.send(&failure.0, &failure.1));
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
    run.state.input(9);
    run.put_session(SESSION_QUOTA_SUBSCRIPTION);
    assert!(run.send(&notification.0, &notification.1));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert!(!run.state.quiet_since_limit(Some(9)));

    // The owner's next prompt clears the limit and the quiet with it.
    let prompt = recorded("quota_402")
        .into_iter()
        .find(|(event, _)| event == "UserPromptSubmit")
        .unwrap();
    let mut run = Run::new();
    failed_turn(&mut run, SESSION_QUOTA_SUBSCRIPTION, None);
    assert!(run.send(&prompt.0, &prompt.1));
    assert_eq!(run.state.binding.state, AdapterState::Running);
    assert!(run.state.binding.limit.is_none());
}

/// ADE-95 review B3: a subscription account's launch, a resume included, names the subscription
/// auth type, so that a provider the home's settings selected is not used under its label
/// (adapters.md 4.4).
#[test]
fn a_subscription_launch_pins_the_subscription_auth_type_and_another_kind_does_not() {
    let root = tempfile::tempdir().unwrap();
    let pinned = |plan: &LaunchPlan| {
        let args: Vec<_> = plan
            .spec
            .args
            .iter()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect();
        args.windows(2)
            .any(|pair| pair[0] == "--auth-type" && pair[1] == "qwen-subscription")
    };
    let fresh = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    assert!(pinned(&fresh));
    let session = verified(OTHER);
    let resumed = plan(root.path(), Some("0.29.9"), Some(&session), None).unwrap();
    assert_eq!(resumed.spec.args[..2], ["--resume", OTHER]);
    assert!(pinned(&resumed));
    // An API-key account has no subscription sign-in to route to.
    let mut keyed = account(root.path(), Some("0.29.9"));
    keyed.kind = AccountKind::ApiKey;
    let generation_dir = root.path().join("generation");
    let plan = LaunchPlan::build_qwen(
        LaunchRequest {
            terminal_id: TERMINAL,
            role_id: ROLE,
            generation: 1,
            cwd: root.path(),
            owner_home: root.path(),
            account: &keyed,
            resume: None,
            model: None,
            effort: None,
            prompt: None,
            title: "Agent",
            forwarder: Path::new(env!("CARGO_BIN_EXE_ade-core")),
            generation_dir: &generation_dir,
        },
        Environment::new(),
        NOW,
    )
    .unwrap();
    assert!(!pinned(&plan));
}

/// ADE-95 review 2 B2: the flag also switches off Qwen's startup model fallback, so it is left
/// out when the home's settings already select the subscription (adapters.md 4.4).
#[test]
fn the_auth_type_flag_is_left_out_when_the_home_already_selects_the_subscription() {
    let pinned = |selected: Option<&str>| {
        let root = tempfile::tempdir().unwrap();
        if let Some(selected) = selected {
            let home = root.path().join(".qwen");
            fs::create_dir_all(&home).unwrap();
            fs::write(
                home.join("settings.json"),
                json!({"security": {"auth": {"selectedType": selected}}}).to_string(),
            )
            .unwrap();
        }
        let plan = plan(root.path(), Some("0.29.9"), None, None).unwrap();
        plan.spec.args.iter().any(|arg| arg == "--auth-type")
    };
    // Nothing selected, or another provider selected: the launch is routed to the subscription.
    assert!(pinned(None));
    assert!(pinned(Some("openai")));
    assert!(pinned(Some("qwen-oauth")));
    // The subscription is selected already: the launch is as it was before the flag.
    assert!(!pinned(Some("qwen-subscription")));
}

/// ADE-95 review B1: the quiet belongs to the failure that proves the 402, and any report after
/// that failure, delayed evidence included, ends it.
#[test]
fn the_quiet_is_the_verified_failures_and_any_later_report_ends_it() {
    let events = recorded("quota_402");
    let failure = events
        .iter()
        .find(|(event, _)| event == "StopFailure")
        .unwrap()
        .clone();
    let notification = events
        .iter()
        .find(|(event, _)| event == "Notification")
        .unwrap()
        .clone();

    // A later billing failure whose record is not there: the earlier 402 stays the limit, and
    // the later failure is activity after it.
    let mut run = Run::new();
    failed_turn(&mut run, SESSION_QUOTA_SUBSCRIPTION, None);
    assert!(run.state.quiet_since_limit(None));
    let mut later = failure.1.clone();
    later["prompt_id"] = json!("00000000-0000-4000-8000-000000000099########0");
    assert!(run.send(&failure.0, &later));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert!(!run.state.quiet_since_limit(None));
    // The record that never comes, or a 403 for that prompt, does not bring the quiet back.
    assert!(run.send(&notification.0, &notification.1));
    assert!(!run.state.quiet_since_limit(None));

    // A permission request before the 402 resolves: the late record finds a session that went on.
    let mut run = Run::new();
    run.play("quota_402", 2);
    assert!(run.send(&failure.0, &failure.1));
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
    run.deliver(
        "PermissionRequest",
        json!({"session_id": run.chosen, "hook_event_name": "PermissionRequest"}),
    );
    assert_eq!(run.state.binding.state, AdapterState::WaitingApproval);
    run.put_session(SESSION_QUOTA_SUBSCRIPTION);
    assert!(run.send(&notification.0, &notification.1));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert!(!run.state.quiet_since_limit(None));

    // A tool call or a stop before the 402 resolves does the same.
    for event in ["PostToolUse", "PostToolUseFailure", "Stop"] {
        let mut run = Run::new();
        run.play("quota_402", 2);
        assert!(run.send(&failure.0, &failure.1));
        run.deliver(
            event,
            json!({"session_id": run.chosen, "hook_event_name": event}),
        );
        run.put_session(SESSION_QUOTA_SUBSCRIPTION);
        assert!(run.send(&notification.0, &notification.1));
        assert!(!run.state.quiet_since_limit(None), "{event}");
    }
}

/// Adapter review B4: only the Qwen subscription's quota error is the account's quota.
#[test]
fn only_the_subscriptions_quota_error_is_the_accounts_quota() {
    // The subscription: its auth type, status 402 and the vendor's credits text.
    let mut run = Run::new();
    failed_turn(&mut run, SESSION_QUOTA_SUBSCRIPTION, Some(CREDITS_TEXT));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert_eq!(
        run.state.binding.limit.as_ref().unwrap().kind,
        AdapterLimitKind::UsageLimit
    );
    assert_eq!(run.state.take_effects(), [QwenEffect::QuotaExhausted]);

    // A provider's billing 402 sets the role's state with the provider's error and nothing else.
    let mut run = Run::new();
    failed_turn(&mut run, SESSION_QUOTA, None);
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert_eq!(
        run.state.binding.limit.as_ref().unwrap().kind,
        AdapterLimitKind::CreditsDepleted
    );
    assert_eq!(
        run.state.binding.last_error.as_deref(),
        Some("billing_error")
    );
    assert!(
        run.state.take_effects().is_empty(),
        "a provider's 402 was taken for the subscription's quota"
    );

    // The same words from another auth type are a provider's own message.
    let mut run = Run::new();
    let worded = SESSION_QUOTA.replace("402 quota exhausted", CREDITS_TEXT);
    failed_turn(&mut run, &worded, Some(CREDITS_TEXT));
    assert!(run.state.take_effects().is_empty());

    // The subscription's auth type with the gateway's own message (another code) is not quota.
    let mut run = Run::new();
    let other = SESSION_QUOTA_SUBSCRIPTION.replace(CREDITS_TEXT, "Payment required");
    failed_turn(&mut run, &other, Some("Payment required"));
    assert_eq!(run.state.binding.state, AdapterState::AtLimit);
    assert!(run.state.take_effects().is_empty());
}

/// The turn of `tool_approval` up to its `Stop` (index 8), with its session file `session` in
/// place or not.
fn tool_turn(run: &mut Run, session: Option<&str>) {
    let events = recorded("tool_approval");
    for (event, payload) in events.iter().take(8) {
        assert!(run.send(event, payload), "{event}");
    }
    if let Some(session) = session {
        run.put_session(session);
    }
    let (event, payload) = &events[8];
    assert_eq!(event, "Stop");
    assert!(run.send(event, payload));
}

/// Adapter review B6: a turn that the session file shows succeeded is reported once.
#[test]
fn a_stop_is_a_successful_turn_only_when_the_session_file_says_so() {
    // The recorded file has the OpenAI-compatible provider's responses; the subscription's
    // success is the same file with the auth type of its responses.
    let subscription = SESSION_TOOL.replace(
        "\"auth_type\":\"openai\"",
        "\"auth_type\":\"qwen-subscription\"",
    );
    assert_ne!(subscription, SESSION_TOOL);
    let mut run = Run::new();
    tool_turn(&mut run, Some(&subscription));
    assert_eq!(run.state.take_effects(), [QwenEffect::TurnSucceeded]);
    assert_eq!(run.state.binding.state, AdapterState::WaitingInput);
    let (event, payload) = recorded("tool_approval").remove(9);
    assert!(run.send(&event, &payload));
    assert!(run.state.take_effects().is_empty(), "reported twice");

    // The record may land after the hook: the next report finds it.
    let mut run = Run::new();
    tool_turn(&mut run, None);
    assert!(run.state.take_effects().is_empty());
    run.put_session(&subscription);
    assert!(run.send(&event, &payload));
    assert_eq!(run.state.take_effects(), [QwenEffect::TurnSucceeded]);

    // Adapter review 2 B3: a turn of an API-key provider (the recorded responses, auth type
    // `openai`) in the same session is no success of the subscription, now or at a later report.
    let mut run = Run::new();
    tool_turn(&mut run, Some(SESSION_TOOL));
    assert!(run.state.take_effects().is_empty());
    assert!(run.send(&event, &payload));
    assert!(run.state.take_effects().is_empty());

    // A failed request of the prompt is not a success, even with a `Stop` after it.
    let mut run = Run::new();
    run.play("quota_402", 2);
    run.put_session(SESSION_QUOTA);
    let mut stop = recorded("tool_approval").remove(8).1;
    stop["session_id"] = json!(QUOTA_ID);
    stop["prompt_id"] = json!("00000000-0000-4000-8000-000000000003########0");
    assert!(run.send("Stop", &stop));
    assert!(run.state.take_effects().is_empty());
}

/// Adapter review B5: signing in again in the running session is reported.
#[test]
fn signing_in_again_in_the_session_is_reported() {
    let mut run = Run::new();
    run.play("plain", 2);
    let mut notification = recorded("plain").remove(3).1;
    assert_eq!(notification["notification_type"], "idle_prompt");
    assert!(run.send("Notification", &notification));
    assert!(run.state.take_effects().is_empty());
    notification["notification_type"] = json!("auth_success");
    notification["message"] = json!("Successfully authenticated with qwen-subscription");
    let before = run.state.binding.state;
    assert!(run.send("Notification", &notification));
    assert_eq!(run.state.take_effects(), [QwenEffect::SignedIn]);
    assert_eq!(run.state.binding.state, before);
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
    let line = |name: &str, usage: &str| {
        let extra = if usage.is_empty() {
            String::new()
        } else {
            format!(",\"usageMetadata\":{usage}")
        };
        format!(
            "{{\"type\":\"assistant\",\"uuid\":\"{name}\",\"model\":\"m\",\"timestamp\":\"2026-12-11T00:00:00.000Z\"{extra}}}\n"
        )
    };
    let root = tempfile::tempdir().unwrap();
    let text = [
        // Reasoning added to the candidates (Gemini convention): 10 + 5 + 3.
        line(
            "added",
            "{\"promptTokenCount\":10,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":3,\"totalTokenCount\":18,\"cachedContentTokenCount\":0}",
        ),
        // Reasoning inside the candidates (OpenAI convention): 10 + 5.
        line(
            "inside",
            "{\"promptTokenCount\":10,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":3,\"totalTokenCount\":15,\"cachedContentTokenCount\":4}",
        ),
        // No usage on the record: nothing to count.
        line("none", ""),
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

/// Adapter review B7: a total that no split explains is neither output nor a guess.
#[test]
fn a_total_without_a_split_is_not_booked_and_a_total_outside_the_band_does_not_decide() {
    let line = |name: &str, usage: &str| {
        format!(
            "{{\"type\":\"assistant\",\"uuid\":\"{name}\",\"model\":\"m\",\"timestamp\":\"2026-12-11T00:00:00.000Z\",\"usageMetadata\":{usage}}}\n"
        )
    };
    let root = tempfile::tempdir().unwrap();
    let text = [
        // The converter's record for a provider that sends only a total: no counts of the split.
        line(
            "total-only",
            "{\"thoughtsTokenCount\":0,\"totalTokenCount\":100,\"cachedContentTokenCount\":0}",
        ),
        // The same with explicit nulls.
        line(
            "total-null",
            "{\"promptTokenCount\":null,\"candidatesTokenCount\":null,\"totalTokenCount\":100}",
        ),
        // A total far above prompt + candidates + thoughts: the candidates stand, not 20.
        line(
            "too-high",
            "{\"promptTokenCount\":10,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":3,\"totalTokenCount\":30,\"cachedContentTokenCount\":0}",
        ),
        // A total below the prompt cannot be a split either.
        line(
            "too-low",
            "{\"promptTokenCount\":10,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":0,\"totalTokenCount\":7,\"cachedContentTokenCount\":0}",
        ),
        // Zeros with a zero total are a real, empty response.
        line(
            "empty",
            "{\"promptTokenCount\":0,\"candidatesTokenCount\":0,\"thoughtsTokenCount\":0,\"totalTokenCount\":0}",
        ),
    ]
    .concat();
    usage_home(root.path(), &[(TOOL_ID, &text)]);
    let (records, read_bytes, unreadable) = read(root.path(), TOOL_ID);
    assert!(!unreadable);
    assert_eq!(
        read_bytes,
        text.len() as u64,
        "a skipped record stalled the cursor"
    );
    assert_eq!(
        records
            .iter()
            .map(|record| record.0.as_str())
            .collect::<Vec<_>>(),
        ["too-high", "too-low", "empty"],
        "a total-only record was booked"
    );
    assert_eq!(
        records
            .into_iter()
            .map(|record| record.1)
            .collect::<Vec<_>>(),
        [
            tokens(10, 0, 5, Some(3)),
            tokens(10, 0, 5, Some(0)),
            tokens(0, 0, 0, Some(0))
        ]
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
    let write = child
        .stdin
        .take()
        .unwrap()
        .write_all(stop.to_string().as_bytes());
    if let Err(error) = write {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}

/// Adapter review B2: the owner's defaults file is read as Qwen reads it.
#[test]
fn owner_defaults_with_a_byte_order_mark_and_comments_keep_their_hooks() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("system-defaults.json"),
        "\u{feff}{\n  // the owner's own hook\n  \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"owner-stop\"}]}]},\n  /* a block\n     comment */\n  \"model\": {\"name\": \"kept\"},\n  \"note\": \"http://example.test // not a comment\"\n}\n",
    )
    .unwrap();
    let plan = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    let settings = plan.settings.expect("hooks are on");
    assert!(
        plan.generation
            .binding
            .notes
            .contains(&AdapterNote::HooksPending),
        "the owner's file hid the hooks"
    );
    assert_eq!(settings["model"]["name"], "kept");
    assert_eq!(settings["note"], "http://example.test // not a comment");
    let stop = settings["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2);
    assert_eq!(stop[0]["hooks"][0]["command"], "owner-stop");
}

/// Adapter review B2: a path of the owner's that ADE replaces nothing under stays theirs.
#[test]
fn a_custom_defaults_path_stays_when_adehq_writes_no_replacement() {
    let root = tempfile::tempdir().unwrap();
    let custom = root.path().join("owner/defaults.json");
    fs::create_dir_all(custom.parent().unwrap()).unwrap();
    fs::write(&custom, r#"{"model": {"name": "kept"}}"#).unwrap();
    let keep = |env: &mut Environment| {
        env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", custom.as_os_str());
    };

    // An older Qwen Code: no replacement is written.
    let old = plan_in(root.path(), Some("0.29.8"), None, None, keep).unwrap();
    assert!(old.settings.is_none());
    assert_eq!(
        old.spec
            .env
            .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH")),
        Some(custom.as_os_str())
    );

    // The owner turned hooks off in their settings.
    fs::create_dir_all(home(root.path())).unwrap();
    fs::write(
        home(root.path()).join("settings.json"),
        r#"{"disableAllHooks": true}"#,
    )
    .unwrap();
    let off = plan_in(root.path(), Some("0.29.9"), None, None, keep).unwrap();
    assert!(off.settings.is_none());
    assert_eq!(
        off.spec
            .env
            .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH")),
        Some(custom.as_os_str())
    );
}

/// Adapter review 2 B1: Qwen opens the two override paths as given, so a relative one means the
/// role's working directory (the launch's `cwd`), not the core's.
#[test]
fn a_relative_override_path_is_read_from_the_roles_working_directory() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("rel")).unwrap();
    fs::write(
        root.path().join("rel/defaults.json"),
        r#"{"model": {"name": "kept"}, "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "owner-stop"}]}]}}"#,
    )
    .unwrap();
    let relative = |env: &mut Environment| {
        env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", "rel/defaults.json");
    };
    let launch = plan_in(root.path(), Some("0.29.9"), None, None, relative).unwrap();
    let settings = launch.settings.expect("hooks are on");
    assert_eq!(
        settings["model"]["name"], "kept",
        "the owner's file was not found"
    );
    assert_eq!(settings["hooks"]["Stop"].as_array().unwrap().len(), 2);

    // The defaults file next to a relative system settings override is found the same way.
    fs::create_dir_all(root.path().join("rel2")).unwrap();
    fs::write(
        root.path().join("rel2/system-defaults.json"),
        r#"{"model": {"name": "beside"}}"#,
    )
    .unwrap();
    let beside = |env: &mut Environment| {
        env.set("QWEN_CODE_SYSTEM_SETTINGS_PATH", "rel2/settings.json");
        env.remove(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH"));
    };
    let launch = plan_in(root.path(), Some("0.29.9"), None, None, beside).unwrap();
    assert_eq!(
        launch.settings.expect("hooks are on")["model"]["name"],
        "beside"
    );

    // A relative system override that turns the hooks off turns them off.
    fs::write(
        root.path().join("rel2/settings.json"),
        r#"{"disableAllHooks": true}"#,
    )
    .unwrap();
    let off = plan_in(root.path(), Some("0.29.9"), None, None, beside).unwrap();
    assert!(off.settings.is_none());
    assert!(
        off.generation
            .binding
            .notes
            .contains(&AdapterNote::HooksDisabled)
    );
}

/// Adapter review B2: a defaults file that cannot be read is never replaced by an empty one.
#[test]
fn an_unreadable_owner_defaults_file_is_left_to_qwen_and_the_launch_goes_on_without_hooks() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("system-defaults.json"),
        r#"{"hooks": {"Stop": [ this is not json"#,
    )
    .unwrap();
    let launch = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    assert!(launch.settings.is_none(), "ADE wrote a replacement");
    assert_eq!(
        launch
            .spec
            .env
            .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH")),
        Some(root.path().join("system-defaults.json").as_os_str())
    );
    assert!(
        launch
            .generation
            .binding
            .notes
            .contains(&AdapterNote::HooksDisabled)
    );
    assert_eq!(launch.generation.binding.state, AdapterState::Unknown);
    // Resume needs the hooks.
    let session = verified(OTHER);
    let refused = plan(root.path(), Some("0.29.9"), Some(&session), None).err();
    assert_eq!(refused.unwrap().kind(), io::ErrorKind::Unsupported);
}

/// Adapter review B3: Qwen's runtime directory setting moves the session files, and ADE follows.
#[test]
fn the_runtime_directory_setting_moves_the_session_file_and_the_binding_follows() {
    let root = tempfile::tempdir().unwrap();
    let runtime = root.path().join("runtime-elsewhere");
    fs::create_dir_all(home(root.path())).unwrap();
    fs::write(
        home(root.path()).join("settings.json"),
        json!({"advanced": {"runtimeOutputDir": runtime}}).to_string(),
    )
    .unwrap();
    let launch = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    let mut run = Run::from(root, launch).in_runtime(runtime.clone());
    run.play("tool_approval", 2);
    run.put_session(SESSION_TOOL);
    let transcript = run
        .state
        .transcript()
        .expect("the reported path is under the runtime directory")
        .expect("the file exists");
    assert_eq!(transcript.path, session_path(&runtime, &run.chosen));
    // The setting is what the Resume preflight reads, so the session is resumable from there.
    assert!(run.state.resumes_from(&transcript));

    // The setting's relative and home forms are resolved by the same rules (unit tests of
    // `runtime_dir` in the adapter); here a relative one lands under the working directory.
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(home(root.path())).unwrap();
    fs::write(
        home(root.path()).join("settings.json"),
        r#"{"advanced": {"runtimeOutputDir": "rel/runtime"}}"#,
    )
    .unwrap();
    let relative = root.path().join("rel/runtime");
    let launch = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    let mut run = Run::from(root, launch).in_runtime(relative.clone());
    run.play("tool_approval", 2);
    run.put_session(SESSION_TOOL);
    assert_eq!(
        run.state.transcript().unwrap().unwrap().path,
        session_path(&relative, &run.chosen)
    );
}

/// Adapter review B3: the session path Qwen reports counts when it has a session file's layout.
#[test]
fn the_session_path_qwen_reports_counts_wherever_it_is() {
    let root = tempfile::tempdir().unwrap();
    let launch = plan(root.path(), Some("0.29.9"), None, None).unwrap();
    let elsewhere = root.path().join("not-in-any-setting");
    let mut run = Run::from(root, launch).in_runtime(elsewhere.clone());
    run.play("tool_approval", 2);
    run.put_session(SESSION_TOOL);
    let transcript = run.state.transcript().unwrap().unwrap();
    assert_eq!(transcript.path, session_path(&elsewhere, &run.chosen));
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Verified
    );
    // Adapter review 2 B2: usage reads it, but the Resume preflight looks under the runtime
    // directory the settings name, which is not here, so the session is not marked resumable.
    assert!(
        !run.state.resumes_from(&transcript),
        "a session outside the preflight's root was marked resumable"
    );

    // A path that is not a session file of that layout is refused.
    type Shape = fn(&Path, &str) -> PathBuf;
    let shapes: [Shape; 3] = [
        |root, id| root.join("projects/-p/other").join(format!("{id}.jsonl")),
        |root, _| root.join("projects/-p/chats/another.jsonl"),
        |root, id| root.join("chats").join(format!("{id}.jsonl")),
    ];
    for shape in shapes {
        let root = tempfile::tempdir().unwrap();
        let launch = plan(root.path(), Some("0.29.9"), None, None).unwrap();
        let mut other = Run::from(root, launch);
        let bad = shape(&elsewhere, &other.chosen);
        let mut start = recorded("tool_approval").remove(0).1;
        start["session_id"] = json!(other.chosen);
        start["transcript_path"] = json!(bad);
        other.state.report(
            &ReportArgs {
                terminal_id: TERMINAL.into(),
                generation: 1,
                source: AdapterReportSource::QwenHook,
                event: Some("SessionStart".into()),
                payload_bytes: start.to_string().len() as u64,
                host: None,
                payload: start.as_object().unwrap().clone(),
                truncated: false,
            },
            NOW,
        );
        assert!(
            other.state.transcript().is_err(),
            "{} was taken as a session file",
            bad.display()
        );
    }
}
