//! Antigravity CLI adapter (adapters.md 4.5, 5.2, 6.5, 7) against recordings of the installed CLI.
//! `fixtures/antigravity/README.md` says what was recorded and what was not.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

use ade_core::{
    claude::{
        Confirmation, Generation, LaunchAccount, LaunchPlan, LaunchRequest, StartSource, Transcript,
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
use ade_platform::{Environment, hook_shell_command};
use serde_json::{Value, json};

const TERMINAL: &str = "01a254bc-f780-7001-8001-5eed00000001";
const ROLE: &str = "01a254bc-f780-7002-8002-5eed00000002";
const OTHER: &str = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
const NOW: i64 = 1_796_855_000_000;
/// Where the recordings say the CLI keeps its files; the tests move it under a temporary home.
const RECORDED_HOME: &str = "/home/user/.gemini/antigravity-cli";
const EVENTS: &str = include_str!("fixtures/antigravity/events.jsonl");
const TRANSCRIPT_PLAIN: &str = include_str!("fixtures/antigravity/transcripts/plain.jsonl");
const TRANSCRIPT_TOOL: &str = include_str!("fixtures/antigravity/transcripts/tool_approval.jsonl");
const TRANSCRIPT_THINKING: &str = include_str!("fixtures/antigravity/transcripts/thinking.jsonl");

/// The variables a subscription launch removes: the key and Google Cloud routes of
/// adapters.md 4.5 "Credential variables".
const ROUTES: [&str; 8] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GEMINI_BASE_URL",
    "AGY_ADC_AUTH",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GOOGLE_GENAI_USE_ENTERPRISE",
];
/// Variables that only qualify a route another variable switches on.
const KEPT: [&str; 2] = ["GOOGLE_CLOUD_PROJECT", "GOOGLE_CLOUD_LOCATION"];

use AdapterState::{AtLimit, Running, Starting, Unknown, WaitingApproval, WaitingInput};

fn account(root: &Path, version: Option<&str>, kind: AccountKind) -> LaunchAccount {
    LaunchAccount {
        account_id: "01a254bc-f780-7003-8003-5eed00000003".into(),
        resolved_by: ResolvedBy::ClientDefault,
        kind,
        program: root.join("agy"),
        home: None,
        client_version: version.map(str::to_owned),
    }
}

fn plan(
    root: &Path,
    version: Option<&str>,
    kind: AccountKind,
    resume: Option<&AdapterSession>,
    prompt: Option<&str>,
) -> io::Result<LaunchPlan> {
    let account = account(root, version, kind);
    let mut env = Environment::new();
    env.set("HOME", root.as_os_str());
    for name in ROUTES.iter().chain(&KEPT) {
        env.set(name, "owner-value");
    }
    LaunchPlan::build_antigravity(
        LaunchRequest {
            terminal_id: TERMINAL,
            role_id: ROLE,
            generation: 1,
            cwd: root,
            owner_home: root,
            account: &account,
            resume,
            model: Some("Gemini 3.1 Pro (Low)"),
            effort: Some("low"),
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
        client: AccountClient::Antigravity,
        id: Some(id.into()),
        bound_by: Some(AdapterBoundBy::Launch),
        verification: AdapterVerification::Verified,
        resumable: true,
        bound_at: None,
    }
}

/// The recorded reports of one scenario in the order they arrived: hook events by name, and
/// the status line as `statusline`.
fn recorded(scenario: &str) -> Vec<(String, Value)> {
    EVENTS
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

/// The conversation a scenario ran in: the first hook's `conversationId`.
fn conversation(scenario: &str) -> String {
    recorded(scenario)
        .iter()
        .find_map(|(event, payload)| {
            (event != "statusline").then(|| payload["conversationId"].as_str().unwrap().to_owned())
        })
        .unwrap()
}

fn event<'a>(events: &'a [(String, Value)], name: &str) -> &'a Value {
    &events.iter().find(|(event, _)| event == name).unwrap().1
}

fn home(root: &Path) -> PathBuf {
    root.join(".gemini/antigravity-cli")
}

fn report(event: &str, payload: &Value, truncated: bool) -> ReportArgs {
    ReportArgs {
        terminal_id: TERMINAL.into(),
        generation: 1,
        source: AdapterReportSource::AntigravityHook,
        event: Some(event.into()),
        payload_bytes: payload.to_string().len() as u64,
        host: None,
        payload: payload.as_object().unwrap().clone(),
        truncated,
    }
}

struct Run {
    root: tempfile::TempDir,
    state: Generation,
    at: i64,
}

impl Run {
    fn new_session() -> Self {
        let root = tempfile::tempdir().unwrap();
        let plan = plan(
            root.path(),
            Some("1.5.32"),
            AccountKind::Subscription,
            None,
            None,
        )
        .unwrap();
        Self {
            root,
            state: plan.generation,
            at: NOW,
        }
    }

    fn resumed(id: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let session = verified(id);
        let plan = plan(
            root.path(),
            Some("1.5.32"),
            AccountKind::Subscription,
            Some(&session),
            Some("continue"),
        )
        .unwrap();
        Self {
            root,
            state: plan.generation,
            at: NOW,
        }
    }

    /// A report as the forwarder sends it; the CLI's folder is the temporary home.
    fn send(&mut self, event: &str, payload: &Value) -> bool {
        let mut payload = payload.clone();
        let moved = home(self.root.path());
        for key in ["transcriptPath", "artifactDirectoryPath"] {
            if let Some(text) = payload[key].as_str() {
                payload[key] = json!(text.replace(RECORDED_HOME, &moved.to_string_lossy()));
            }
        }
        self.at += 1000;
        self.state.report(&report(event, &payload, false), self.at)
    }

    /// Plays reports and returns the display state after each.
    fn play(&mut self, events: &[(String, Value)]) -> Vec<AdapterState> {
        events
            .iter()
            .map(|(event, payload)| {
                self.send(event, payload);
                self.state.binding.state
            })
            .collect()
    }

    fn put_transcript(&self, id: &str, text: &str) {
        let path = ade_path(self.root.path(), id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn ade_path(root: &Path, id: &str) -> PathBuf {
    home(root)
        .join("brain")
        .join(id)
        .join(".system_generated/logs/transcript.jsonl")
}

fn arguments(plan: &LaunchPlan) -> Vec<&str> {
    plan.spec
        .args
        .iter()
        .map(|arg| arg.to_str().unwrap())
        .collect()
}

#[test]
fn launch_adds_the_settings_file_and_the_plugin_folder_and_no_session_id() {
    let root = tempfile::tempdir().unwrap();
    let plan = plan(
        root.path(),
        Some("1.5.32"),
        AccountKind::Subscription,
        None,
        Some("--starts with dashes"),
    )
    .unwrap();
    let generation = root.path().join("generation");
    assert_eq!(
        arguments(&plan),
        [
            "--settings",
            generation.join("agy-settings.json").to_str().unwrap(),
            "--add-dir",
            generation.join("agy-workspace").to_str().unwrap(),
            "--model",
            "Gemini 3.1 Pro (Low)",
            "--effort",
            "low",
            "--prompt-interactive=--starts with dashes",
        ]
    );
    assert_eq!(plan.recorded["args"][8], "--prompt-interactive=<prompt>");
    assert_eq!(plan.recorded["session_id"], Value::Null);
    // The plain home is kept (adapters.md 4.5); the key and Cloud routes are not.
    let env = &plan.spec.env;
    assert_eq!(env.get(OsStr::new("HOME")), Some(root.path().as_os_str()));
    assert_routes(env, false);
    assert_eq!(
        env.get(OsStr::new("ADE_TERMINAL_ID"))
            .and_then(OsStr::to_str),
        Some(TERMINAL)
    );
    assert_eq!(env.get(OsStr::new("ADE_CHAIN_STATUSLINE")), None);

    let binding = &plan.generation.binding;
    assert_eq!(binding.state, Starting);
    assert_eq!(binding.session.id, None);
    assert_eq!(binding.session.verification, AdapterVerification::Pending);
    assert_eq!(binding.effort.as_deref(), Some("low"));
    assert!(binding.notes.contains(&AdapterNote::HooksPending));
    assert!(binding.notes.contains(&AdapterNote::SessionPending));

    let settings = plan.settings.as_ref().unwrap();
    let command = settings["statusLine"]["command"].as_str().unwrap();
    assert!(command.contains(env!("CARGO_BIN_EXE_ade-core")));
    assert!(command.ends_with(" --ade-hook antigravity_hook statusline"));
    assert_eq!(settings["statusLine"]["type"], "command");
    // A subscription is attributed to the sign-in, whatever the owner's settings file says.
    assert_eq!(settings["modelProvider"], "");

    let files: Vec<_> = plan
        .files
        .iter()
        .map(|(path, _)| path.to_str().unwrap().replace('\\', "/"))
        .collect();
    assert_eq!(
        files,
        [
            "agy-workspace/.agents/plugins/ade/plugin.json",
            "agy-workspace/.agents/plugins/ade/hooks.json",
        ]
    );
    assert_eq!(plan.files[0].1["name"], "ade");
    let group = &plan.files[1].1["ade"];
    for event in [
        "SessionStart",
        "PreInvocation",
        "PostInvocation",
        "PreToolUse",
        "PostToolUse",
        "Stop",
    ] {
        let tool = event.ends_with("ToolUse");
        let entry = &group[event][0];
        let handler = if tool {
            assert_eq!(entry["matcher"], "");
            &entry["hooks"][0]
        } else {
            assert!(entry.get("matcher").is_none());
            entry
        };
        assert_eq!(handler["type"], "command");
        let line = handler["command"].as_str().unwrap();
        assert!(line.contains(env!("CARGO_BIN_EXE_ade-core")));
        assert!(line.ends_with(&format!(" --ade-hook antigravity_hook {event}")));
        assert_eq!(group[event].as_array().unwrap().len(), 1);
    }
}

/// Whether the key and Cloud routes are in the child's environment, and the qualifiers always are.
fn assert_routes(env: &Environment, present: bool) {
    for name in ROUTES {
        assert_eq!(
            env.get(OsStr::new(name)).is_some(),
            present,
            "{name} on this launch"
        );
    }
    for name in KEPT {
        assert_eq!(env.get(OsStr::new(name)), Some(OsStr::new("owner-value")));
    }
}

#[test]
fn an_api_key_account_keeps_the_owners_provider_and_environment() {
    let root = tempfile::tempdir().unwrap();
    for kind in [AccountKind::ApiKey, AccountKind::Prepaid] {
        let plan = plan(root.path(), Some("1.5.32"), kind, None, None).unwrap();
        assert_routes(&plan.spec.env, true);
        let settings = plan.settings.unwrap();
        assert!(settings.get("modelProvider").is_none(), "{kind:?}");
        assert!(settings["statusLine"]["command"].is_string());
    }
}

/// ADE-91 review B2 and B3: a Gemini key, its endpoint and the ADC switch (`AGY_ADC_AUTH=true`
/// among them) never reach a subscription role, on any version and with or without a detected one.
#[test]
fn a_subscription_launch_removes_the_key_and_adc_routes_on_every_version() {
    let root = tempfile::tempdir().unwrap();
    for version in [Some("1.5.32"), Some("1.6.0"), Some("1.5.27"), None] {
        let plan = plan(root.path(), version, AccountKind::Subscription, None, None).unwrap();
        assert_routes(&plan.spec.env, false);
        let names = plan.recorded["env_names"].as_array().unwrap();
        assert!(
            names
                .iter()
                .all(|name| !ROUTES.contains(&name.as_str().unwrap())),
            "{version:?}: {names:?}"
        );
    }
}

fn owner_files(root: &Path, provider: Option<&str>, adc: bool) {
    fs::create_dir_all(home(root)).unwrap();
    let settings = provider.map_or_else(|| json!({}), |value| json!({"modelProvider": value}));
    fs::write(home(root).join("settings.json"), settings.to_string()).unwrap();
    fs::create_dir_all(root.join(".gemini/config")).unwrap();
    fs::write(
        root.join(".gemini/config/config.json"),
        json!({"userSettings": {"enableAdc": adc}}).to_string(),
    )
    .unwrap();
}

/// ADE-91 review B2 and B3: where `--settings` cannot override the owner's files, a subscription
/// launch is refused rather than left to a key or to Cloud credentials.
#[test]
fn an_old_or_unknown_version_refuses_a_subscription_the_owners_files_could_route() {
    let subscription = AccountKind::Subscription;
    for (provider, adc) in [
        (Some("gemini"), false),
        (None, true),
        (Some("gemini"), true),
    ] {
        let root = tempfile::tempdir().unwrap();
        owner_files(root.path(), provider, adc);
        for version in [Some("1.5.27"), None] {
            let error = plan(root.path(), version, subscription, None, None)
                .err()
                .unwrap_or_else(|| panic!("{provider:?} {adc} {version:?} launched"));
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            assert!(error.to_string().contains("refused"), "{error}");
            // Another kind of account keeps the owner's setup and is not refused.
            for kind in [AccountKind::ApiKey, AccountKind::Prepaid] {
                let plan = plan(root.path(), version, kind, None, None).unwrap();
                assert_routes(&plan.spec.env, true);
            }
        }
        // 1.5.32 passes its own settings, which outrank the file's provider: no refusal.
        let plan = plan(root.path(), Some("1.5.32"), subscription, None, None).unwrap();
        assert_eq!(plan.settings.unwrap()["modelProvider"], "");
        assert_routes(&plan.spec.env, false);
    }

    // Nothing routes in the files: an old version is a plain launch, and an empty provider or a
    // disabled switch is no route.
    for (provider, adc) in [(None, false), (Some(""), false)] {
        let root = tempfile::tempdir().unwrap();
        owner_files(root.path(), provider, adc);
        for version in [Some("1.5.27"), None] {
            let plan = plan(root.path(), version, subscription, None, None).unwrap();
            assert!(plan.settings.is_none());
            assert_routes(&plan.spec.env, false);
        }
    }
}

#[test]
fn the_owners_status_line_is_chained_and_keeps_its_layout() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(home(root.path())).unwrap();
    let owner = home(root.path()).join("settings.json");
    fs::write(
        &owner,
        json!({
            "colorScheme": "light",
            "statusLine": {
                "type": "command", "command": "~/.gemini/antigravity-cli/line.sh",
                "padding": 2, "stack_with_default": true,
            },
        })
        .to_string(),
    )
    .unwrap();
    let plan = plan(
        root.path(),
        Some("1.5.32"),
        AccountKind::Subscription,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        plan.spec.env.get(OsStr::new("ADE_CHAIN_STATUSLINE")),
        Some(OsStr::new("~/.gemini/antigravity-cli/line.sh"))
    );
    let line = &plan.settings.unwrap()["statusLine"];
    assert_eq!(line["padding"], 2);
    assert_eq!(line["stack_with_default"], true);

    // A status line the owner switched off is not chained.
    fs::write(
        &owner,
        json!({"statusLine": {"command": "line.sh", "enabled": false}}).to_string(),
    )
    .unwrap();
    let plan = self::plan(
        root.path(),
        Some("1.5.32"),
        AccountKind::Subscription,
        None,
        None,
    )
    .unwrap();
    assert_eq!(plan.spec.env.get(OsStr::new("ADE_CHAIN_STATUSLINE")), None);
}

#[test]
fn resume_needs_a_verified_conversation_of_this_client_and_passes_its_id() {
    let root = tempfile::tempdir().unwrap();
    let subscription = AccountKind::Subscription;
    let mut other = verified(OTHER);
    other.client = AccountClient::QwenCode;
    let mut unverified = verified(OTHER);
    unverified.verification = AdapterVerification::Unverified;
    let mut text = verified("not a uuid");
    text.id = Some("not a uuid".into());
    for refused in [&other, &unverified, &text] {
        let error = plan(
            root.path(),
            Some("1.5.32"),
            subscription,
            Some(refused),
            None,
        )
        .err();
        assert_eq!(error.unwrap().kind(), io::ErrorKind::InvalidInput);
    }
    let session = verified(OTHER);
    let plan = plan(
        root.path(),
        Some("1.5.32"),
        subscription,
        Some(&session),
        None,
    )
    .unwrap();
    let args = arguments(&plan);
    let at = args
        .iter()
        .position(|arg| *arg == "--conversation")
        .unwrap();
    assert_eq!(args[at + 1], OTHER);
    assert!(
        !args
            .iter()
            .any(|arg| ["--continue", "-c", "-r"].contains(arg))
    );
    let binding = &plan.generation.binding;
    assert_eq!(binding.session.id.as_deref(), Some(OTHER));
    assert_eq!(binding.session.verification, AdapterVerification::Pending);

    // A resume needs the hooks, so an old version refuses it.
    let error = self::plan(
        root.path(),
        Some("1.5.27"),
        subscription,
        Some(&session),
        None,
    )
    .err();
    assert_eq!(error.unwrap().kind(), io::ErrorKind::Unsupported);
}

#[test]
fn an_old_version_runs_a_plain_launch_with_no_reports() {
    let root = tempfile::tempdir().unwrap();
    for version in [Some("1.5.27"), None] {
        let plan = plan(root.path(), version, AccountKind::Subscription, None, None).unwrap();
        assert!(plan.settings.is_none() && plan.files.is_empty());
        let args = arguments(&plan);
        assert!(!args.contains(&"--settings") && !args.contains(&"--add-dir"));
        let binding = &plan.generation.binding;
        assert_eq!(binding.state, Unknown);
        assert!(binding.notes.contains(&AdapterNote::UnsupportedVersion));
        let mut state = plan.generation;
        let (event, payload) = &recorded("plain")[1];
        assert!(!state.report(&report(event, payload, false), NOW));
        assert_eq!(
            state.binding.session.verification,
            AdapterVerification::Pending
        );
    }
}

#[test]
fn a_new_session_is_bound_by_its_first_session_start_only() {
    let mut run = Run::new_session();
    let events = recorded("plain");
    let names: Vec<_> = events.iter().map(|(event, _)| event.as_str()).collect();
    assert_eq!(names[..2], ["statusline", "SessionStart"]);

    // A status line that already names a conversation binds nothing for a new session.
    let named = events
        .iter()
        .find(|(event, payload)| {
            event == "statusline"
                && payload["conversation_id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
        })
        .unwrap();
    assert!(run.send(&named.0, &named.1));
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Pending
    );
    assert_eq!(run.state.binding.session.id, None);
    assert!(run.state.confirmation.is_none());

    let mut run = Run::new_session();
    let states = run.play(&events);
    let id = conversation("plain");
    assert_eq!(
        states[..5],
        [Starting, Running, Running, Running, WaitingInput]
    );
    assert!(states[5..].iter().all(|state| *state == WaitingInput));
    let session = &run.state.binding.session;
    assert_eq!(session.verification, AdapterVerification::Verified);
    assert_eq!(session.bound_by, Some(AdapterBoundBy::Launch));
    assert_eq!(session.id.as_deref(), Some(id.as_str()));
    let binding = &run.state.binding;
    assert!(!binding.notes.contains(&AdapterNote::HooksPending));
    assert!(!binding.notes.contains(&AdapterNote::SessionPending));
    assert_eq!(binding.effort.as_deref(), Some("low"));
    assert_eq!(binding.idle_confirmed_at, None);
    assert!(!run.state.confirmed_idle(None));
    let Some(Confirmation::Confirmed(evidence)) = &run.state.confirmation else {
        panic!("not confirmed: {:?}", run.state.confirmation);
    };
    assert_eq!(evidence.source, StartSource::Startup);
    assert_eq!(evidence.session_id, id);
    assert!(evidence.transcript_path.is_some());
    run.state.end(NOW + 60_000);
    assert_eq!(run.state.binding.state, AdapterState::Ended);
}

#[test]
fn a_resume_is_confirmed_by_the_first_report_that_names_the_conversation() {
    let id = conversation("plain");
    assert_eq!(
        conversation("resume"),
        id,
        "the recording resumed that conversation"
    );
    let mut run = Run::resumed(&id);
    let events = recorded("resume");
    // No `SessionStart` came on the resume (recorded), so the first report with an id decides.
    assert!(events.iter().all(|(event, _)| event != "SessionStart"));
    let states = run.play(&events[..1]);
    assert_eq!(states, [Starting]);
    assert!(run.state.confirmation.is_none());
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Pending
    );

    let states = run.play(&events[1..]);
    assert_eq!(states[0], Running);
    assert_eq!(states.last(), Some(&WaitingInput));
    let session = &run.state.binding.session;
    assert_eq!(session.verification, AdapterVerification::Verified);
    assert_eq!(session.id.as_deref(), Some(id.as_str()));
    assert_eq!(session.bound_by, Some(AdapterBoundBy::Launch));
    let Some(Confirmation::Confirmed(evidence)) = &run.state.confirmation else {
        panic!("not confirmed: {:?}", run.state.confirmation);
    };
    assert_eq!(evidence.source, StartSource::Resume);
    assert!(evidence.transcript_path.is_some());
}

#[test]
fn a_status_line_names_the_conversation_for_a_resume_and_gives_no_path() {
    let id = conversation("plain");
    let mut run = Run::resumed(&id);
    let named = recorded("plain")
        .into_iter()
        .find(|(event, payload)| event == "statusline" && payload["conversation_id"] == id)
        .unwrap();
    assert!(run.send(&named.0, &named.1));
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Verified
    );
    let Some(Confirmation::Confirmed(evidence)) = &run.state.confirmation else {
        panic!("not confirmed");
    };
    // The status line's `transcript_path` is wrong in 1.5.28 (adapters.md 5.1), so it is not kept.
    assert_eq!(evidence.source, StartSource::Resume);
    assert_eq!(evidence.transcript_path, None);
    // The first hook that carries the real path supplies it.
    let (event, hook) = recorded("resume")
        .into_iter()
        .find(|(event, _)| event == "PreInvocation")
        .unwrap();
    assert!(run.send(&event, &hook));
    let Some(Confirmation::Confirmed(evidence)) = &run.state.confirmation else {
        panic!("not confirmed");
    };
    assert!(evidence.transcript_path.is_some());
}

#[test]
fn the_recorded_tool_turn_walks_the_states_and_the_dialog_is_the_status_line() {
    let mut run = Run::new_session();
    let events = recorded("tool_approval");
    let names: Vec<_> = events
        .iter()
        .map(|(event, payload)| {
            if event == "statusline" {
                format!(
                    "{}{}",
                    payload["agent_state"].as_str().unwrap(),
                    if payload["tool_confirmation_pending"] == true {
                        "!"
                    } else {
                        ""
                    }
                )
            } else {
                event.clone()
            }
        })
        .collect();
    assert_eq!(
        names,
        [
            "authenticating",
            "SessionStart",
            "PreInvocation",
            "PreToolUse",
            "tool_use!",
            "tool_use!",
            "working",
            "PostToolUse",
            "PostInvocation",
            "PreInvocation",
            "PostInvocation",
            "Stop",
            "idle",
        ]
    );
    let states = run.play(&events);
    assert_eq!(
        states,
        [
            Starting,
            Running,
            Running,
            Running,
            WaitingApproval,
            WaitingApproval,
            Running,
            Running,
            Running,
            Running,
            Running,
            WaitingInput,
            WaitingInput,
        ]
    );
    assert_eq!(run.state.binding.idle_confirmed_at, None);
    // A hook after the approval also returns to running, when the status line was late.
    let mut late = Run::new_session();
    late.play(&events[..6]);
    assert_eq!(late.state.binding.state, WaitingApproval);
    late.send(&events[7].0, &events[7].1);
    assert_eq!(late.state.binding.state, Running);
}

#[test]
fn esc_during_a_turn_is_seen_in_the_status_line_alone() {
    let mut run = Run::new_session();
    let events = recorded("cancel");
    assert!(events.iter().all(|(event, _)| event != "Stop"));
    let states = run.play(&events);
    assert_eq!(*states.last().unwrap(), WaitingInput);
    assert!(states.contains(&Running));
    assert_eq!(run.state.binding.last_error, None);
}

#[test]
fn another_conversation_after_the_binding_unverifies_it() {
    // `/clear` gave no `SessionEnd` and a new id, which the status line showed at once.
    let mut run = Run::new_session();
    let events = recorded("clear");
    let first = conversation("clear");
    let mut changed = None;
    for (index, (event, payload)) in events.iter().enumerate() {
        let id = if event == "statusline" {
            payload["conversation_id"].as_str()
        } else {
            payload["conversationId"].as_str()
        };
        let counted = run.send(event, payload);
        if id.is_some_and(|id| !id.is_empty() && id != first) && changed.is_none() {
            changed = Some(index);
            assert!(!counted, "the first report of the other conversation");
        }
        if changed.is_some() {
            assert!(!counted, "{event} after the change");
        }
    }
    assert!(changed.is_some(), "the recording has a second conversation");
    let binding = &run.state.binding;
    assert_eq!(
        binding.session.verification,
        AdapterVerification::Unverified
    );
    assert_eq!(binding.state, Unknown);
    assert!(binding.notes.contains(&AdapterNote::SessionUnverified));
    assert!(!binding.session.resumable);
}

#[test]
fn a_resume_of_an_unknown_id_runs_a_new_conversation_and_is_a_mismatch() {
    let unknown = "11111111-2222-4333-8444-555555555555";
    let mut run = Run::resumed(unknown);
    let events = recorded("unknown_resume");
    // The CLI warned and went on with an empty conversation: no id until the first message.
    let start = events.iter().position(|(event, _)| event == "SessionStart");
    let start = start.unwrap();
    assert!(start >= 3);
    assert!(events[..start].iter().all(|(event, payload)| {
        event == "statusline"
            && payload["conversation_id"]
                .as_str()
                .is_none_or(str::is_empty)
    }));
    run.play(&events[..start]);
    assert_eq!(
        run.state.binding.session.verification,
        AdapterVerification::Pending
    );
    let (event, payload) = &events[start];
    assert!(!run.send(event, payload));
    let binding = &run.state.binding;
    assert_eq!(
        binding.session.verification,
        AdapterVerification::Unverified
    );
    assert_eq!(binding.state, Unknown);
    assert!(binding.notes.contains(&AdapterNote::ResumeUnconfirmed));
    assert!(binding.notes.contains(&AdapterNote::SessionUnverified));
    assert!(matches!(
        run.state.confirmation,
        Some(Confirmation::Mismatch(_))
    ));
    for (event, payload) in &events[start + 1..] {
        assert!(!run.send(event, payload), "{event}");
    }
    assert_eq!(run.state.binding.state, Unknown);
}

#[test]
fn a_resume_that_ends_before_any_report_keeps_its_binding_and_says_it_failed() {
    let id = conversation("plain");
    let mut run = Run::resumed(&id);
    run.state.end(NOW + 5_000);
    assert!(matches!(
        run.state.confirmation,
        Some(Confirmation::Ended {
            input_seen: false,
            ..
        })
    ));
    let binding = &run.state.binding;
    assert_eq!(binding.state, AdapterState::Ended);
    assert_eq!(binding.session.verification, AdapterVerification::Verified);
    assert_eq!(binding.session.id.as_deref(), Some(id.as_str()));
    assert!(binding.notes.contains(&AdapterNote::ResumeFailed));

    // With input in the tab the session may have changed, so it is not trusted.
    let mut run = Run::resumed(&id);
    run.state.input(NOW + 1_000);
    run.state.end(NOW + 5_000);
    let binding = &run.state.binding;
    assert_eq!(
        binding.session.verification,
        AdapterVerification::Unverified
    );
    assert!(!binding.notes.contains(&AdapterNote::ResumeFailed));
}

#[test]
fn an_unauthenticated_error_is_kept_on_the_role_and_is_no_limit() {
    let mut run = Run::new_session();
    let events = recorded("auth_401");
    let stop = event(&events, "Stop");
    assert_eq!(stop["terminationReason"], "ERROR");
    assert!(stop["error"].as_str().unwrap().contains("UNAUTHENTICATED"));
    let states = run.play(&events);
    assert_eq!(*states.last().unwrap(), WaitingInput);
    let binding = &run.state.binding;
    assert_eq!(binding.last_error.as_deref(), Some("authentication_failed"));
    assert_eq!(binding.limit, None);
    // The next turn clears it.
    run.send("PreInvocation", event(&events, "PreInvocation"));
    assert_eq!(run.state.binding.state, Running);
    assert_eq!(run.state.binding.last_error, None);
}

#[test]
fn a_429_after_the_retries_is_a_limit_until_the_next_turn() {
    let mut run = Run::new_session();
    let events = recorded("quota_429");
    let stop = event(&events, "Stop");
    assert!(
        stop["error"]
            .as_str()
            .unwrap()
            .contains("RESOURCE_EXHAUSTED")
    );
    let states = run.play(&events);
    // The status line stayed `working` through the retries, and `idle` after the failure
    // does not lift the limit.
    assert_eq!(*states.last().unwrap(), AtLimit);
    let binding = &run.state.binding;
    assert_eq!(binding.last_error.as_deref(), Some("rate_limit"));
    let limit = binding.limit.as_ref().unwrap();
    assert_eq!(limit.kind, AdapterLimitKind::RateLimit);
    assert_eq!(limit.resets_at, None);
    assert_eq!(limit.source, AdapterLimitSource::Forwarder);
    run.send("PreInvocation", event(&events, "PreInvocation"));
    assert_eq!(run.state.binding.state, Running);
    assert_eq!(run.state.binding.limit, None);
}

/// Not a recording: the loopback mode has no quota map, so the field names are the docs' example
/// (`fixtures/antigravity/README.md`).
#[test]
fn an_exhausted_quota_bucket_gives_the_limit_its_reset_time() {
    let events = recorded("quota_429");
    let mut status = events
        .iter()
        .find(|(event, payload)| event == "statusline" && payload["agent_state"] == "working")
        .unwrap()
        .1
        .clone();
    let stop = event(&events, "Stop");
    for (reset, expected) in [
        ("2026-12-12T00:00:00Z", true),
        // A reset that has passed gives no reset time.
        ("2026-12-01T00:00:00Z", false),
    ] {
        let mut run = Run::new_session();
        let start = event(&events, "SessionStart");
        run.send("SessionStart", start);
        status["quota"] = json!({
            "gemini-weekly": {"remaining_fraction": 0.0, "reset_time": reset, "reset_in_seconds": 1},
            "other": {"remaining_fraction": 0.5, "reset_time": "2026-12-20T00:00:00Z"},
        });
        run.send("statusline", &status);
        run.send("Stop", stop);
        let limit = run.state.binding.limit.clone().unwrap();
        assert_eq!(run.state.binding.state, AtLimit);
        assert_eq!(limit.resets_at.is_some(), expected);
        assert_eq!(
            limit.kind,
            if expected {
                AdapterLimitKind::UsageLimit
            } else {
                AdapterLimitKind::RateLimit
            }
        );
    }
}

#[test]
fn a_subagents_hooks_and_a_truncated_report_count_for_nothing() {
    let mut run = Run::new_session();
    let events = recorded("plain");
    run.play(&events[..3]);
    let before = run.state.clone();
    // Not a recording: the recorded subagent spawn produced no hook under another id.
    let mut sub = event(&events, "Stop").clone();
    sub["conversationId"] = json!(OTHER);
    assert!(!run.send("Stop", &sub));
    assert_eq!(run.state, before);
    let stop = event(&events, "Stop");
    assert!(!run.state.report(&report("Stop", stop, true), NOW + 90_000));
    assert_eq!(run.state, before);
}

fn tokens(input: u64, cache_read: u64, output: u64) -> AdapterTokens {
    AdapterTokens {
        input_tokens: input,
        cache_read_tokens: cache_read,
        cache_write_tokens: 0,
        output_tokens: output,
        reasoning_tokens: None,
    }
}

fn read(root: &Path, id: &str) -> (Vec<(String, AdapterTokens)>, u64, bool) {
    let transcript = Transcript::find_for(AccountClient::Antigravity, &home(root), id)
        .unwrap()
        .unwrap();
    let batch = transcript
        .batch_for(
            AccountClient::Antigravity,
            0,
            None,
            Some("launch-model"),
            NOW,
        )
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
fn usage_is_one_record_per_model_response_with_the_cache_already_out_of_the_input() {
    let run = Run::new_session();
    let (plain, tool, thinking) = (
        conversation("plain"),
        conversation("tool_approval"),
        conversation("thinking"),
    );
    run.put_transcript(&plain, TRANSCRIPT_PLAIN);
    run.put_transcript(&tool, TRANSCRIPT_TOOL);
    run.put_transcript(&thinking, TRANSCRIPT_THINKING);
    let root = run.root.path();
    // The loopback model said 100 prompt tokens and 5 output tokens.
    let (records, read_bytes, unreadable) = read(root, &plain);
    assert_eq!(records, [("1".to_owned(), tokens(100, 0, 5))]);
    assert_eq!(read_bytes, TRANSCRIPT_PLAIN.len() as u64);
    assert!(!unreadable);
    // A tool call and the answer are two responses; the second said 150 prompt tokens of which
    // 20 came from the cache, and the file already has 130 and 20.
    let (records, _, _) = read(root, &tool);
    assert_eq!(
        records,
        [
            ("1".to_owned(), tokens(100, 0, 5)),
            ("3".to_owned(), tokens(130, 20, 5)),
        ]
    );
    // Reasoning is inside the output: 5 candidates and 7 thought tokens are 12.
    let (records, _, _) = read(root, &thinking);
    assert_eq!(records, [("1".to_owned(), tokens(100, 0, 12))]);
}

#[test]
fn a_partial_last_line_waits_and_a_broken_line_is_unreadable() {
    let run = Run::new_session();
    let id = conversation("plain");
    let full = TRANSCRIPT_PLAIN;
    let lines: Vec<_> = full.split_inclusive('\n').collect();
    let cut = lines.len() - 1;
    let partial = format!("{}{}", lines[..cut].concat(), lines[cut].trim_end());
    run.put_transcript(&id, &partial);
    let (records, read_bytes, unreadable) = read(run.root.path(), &id);
    assert!(records.is_empty(), "the unfinished line is not counted");
    assert_eq!(read_bytes, lines[..cut].concat().len() as u64);
    assert!(!unreadable);

    run.put_transcript(&id, "{\"step_index\": 1,\n");
    let (records, _, unreadable) = read(run.root.path(), &id);
    assert!(records.is_empty() && unreadable);
    run.put_transcript(&id, "[1]\n");
    assert!(read(run.root.path(), &id).2);
    // A response step with no counts is skipped, not booked as zero.
    run.put_transcript(&id, "{\"step_index\": 4, \"type\": \"PLANNER_RESPONSE\"}\n");
    let (records, read_bytes, unreadable) = read(run.root.path(), &id);
    assert!(records.is_empty() && !unreadable && read_bytes > 0);
}

#[test]
fn a_conversation_file_is_found_by_its_own_layout_only() {
    let run = Run::new_session();
    let id = conversation("plain");
    let home = home(run.root.path());
    let find = |id: &str| Transcript::find_for(AccountClient::Antigravity, &home, id).unwrap();
    assert!(find(&id).is_none());
    run.put_transcript(&id, TRANSCRIPT_PLAIN);
    assert_eq!(find(&id).unwrap().path, ade_path(run.root.path(), &id));
    assert!(find("not-a-uuid").is_none());
    // A Claude Code layout does not count for this client.
    let claude = home.join("projects/p");
    fs::create_dir_all(&claude).unwrap();
    fs::write(claude.join(format!("{OTHER}.jsonl")), "").unwrap();
    assert!(find(OTHER).is_none());
}

#[test]
fn the_transcript_of_a_bound_conversation_is_the_one_the_hook_path_has_the_layout_of() {
    let mut run = Run::new_session();
    let events = recorded("plain");
    let id = conversation("plain");
    // Bound, but the file is not there yet.
    run.play(&events[..2]);
    assert!(run.state.transcript().unwrap().is_none());
    run.put_transcript(&id, TRANSCRIPT_PLAIN);
    let transcript = run.state.transcript().unwrap().unwrap();
    assert_eq!(transcript.path, ade_path(run.root.path(), &id));
    assert_eq!(transcript.session_id, id);
    assert!(run.state.resumes_from(&transcript));

    // A path with another layout is refused, and never read.
    let mut elsewhere = Run::new_session();
    let mut start = event(&events, "SessionStart").clone();
    start["transcriptPath"] = json!(elsewhere.root.path().join("brain/transcript.jsonl"));
    elsewhere
        .state
        .report(&report("SessionStart", &start, false), NOW);
    assert_eq!(
        elsewhere.state.binding.session.verification,
        AdapterVerification::Verified
    );
    assert!(elsewhere.state.transcript().is_err());
}

#[test]
fn the_registered_commands_run_as_the_cli_runs_them_and_the_status_line_prints_the_owners() {
    use std::{io::Write, process::Stdio};

    let root = tempfile::tempdir().unwrap();
    let plan = plan(
        root.path(),
        Some("1.5.32"),
        AccountKind::Subscription,
        None,
        None,
    )
    .unwrap();
    let run = |command: &str, chain: Option<&str>, stdin: &Value| {
        let mut shell = hook_shell_command(command.into());
        shell
            .env_remove("ADE_TERMINAL_ID")
            .env_remove("ADE_GENERATION")
            .env_remove("ADE_CHAIN_STATUSLINE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(chain) = chain {
            shell.env("ADE_CHAIN_STATUSLINE", chain);
        }
        let mut child = shell.spawn().unwrap();
        let write = child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.to_string().as_bytes());
        if let Err(error) = write {
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
        child.wait_with_output().unwrap()
    };
    let events = recorded("plain");
    // A hook prints nothing, which the CLI reads as no decision.
    let stop = plan.files[1].1["ade"]["Stop"][0]["command"]
        .as_str()
        .unwrap();
    let output = run(stop, None, event(&events, "Stop"));
    assert!(output.status.success());
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    let pre = plan.files[1].1["ade"]["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    let output = run(pre, None, event(&events, "Stop"));
    assert!(output.status.success() && output.stdout.is_empty());

    // The status line prints what the owner's own command prints, and nothing without one.
    let line = plan.settings.as_ref().unwrap()["statusLine"]["command"]
        .as_str()
        .unwrap();
    let status = event(&events, "statusline");
    let output = run(line, Some("echo owner line"), status);
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "owner line");
    let output = run(line, None, status);
    assert!(output.status.success() && output.stdout.is_empty());
}
