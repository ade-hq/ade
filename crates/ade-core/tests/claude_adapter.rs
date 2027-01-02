use std::process::{Command, Stdio};
use std::{ffi::OsStr, fs, path::Path};

use ade_core::{
    claude::{Confirmation, Generation, LaunchAccount, LaunchPlan, LaunchRequest, MoveConfig},
    wire::agents::{
        AdapterBoundBy, AdapterLimitKind, AdapterNote, AdapterReportSource, AdapterSession,
        AdapterState, AdapterVerification, ReportArgs,
    },
};
use ade_platform::Environment;
use serde_json::{Value, json};

const TERMINAL: &str = "01a254bc-f780-7001-8001-5eed00000001";
const ROLE: &str = "01a254bc-f780-7002-8002-5eed00000002";
const OTHER: &str = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
const NOW: i64 = 1_796_855_000_000;

fn account(root: &Path, version: Option<&str>) -> LaunchAccount {
    LaunchAccount {
        account_id: "01a254bc-f780-7003-8003-5eed00000003".into(),
        resolved_by: ade_core::wire::accounts::ResolvedBy::ClientDefault,
        kind: ade_core::wire::accounts::AccountKind::Subscription,
        program: root.join("claude"),
        home: None,
        client_version: version.map(str::to_owned),
    }
}

fn seed_external_registration(
    db: &rusqlite::Connection,
    paths: &dyn ade_platform::Paths,
    id: &str,
    client: ade_core::wire::agents::AccountClient,
    home: &Path,
) {
    let canonical = paths.canonicalize(home).unwrap();
    let file_id = paths.file_id(canonical.as_path()).unwrap();
    let sign_in =
        serde_json::to_string(&ade_core::wire::accounts::AccountSignIn::default()).unwrap();
    db.execute(
        "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical, home_file_id,
          home_location, home_origin, is_default, projection, sign_in, created_at, updated_at, adapter_version)
         VALUES (?1, ?2, 'Fixture', 'subscription', ?3, ?4, ?5,
                 'elsewhere', 'adopted', 1, 'none', ?6, 0, 0, ?7)",
        rusqlite::params![
            id,
            client.slug(),
            home.to_str().unwrap(),
            canonical.as_str(),
            file_id.as_str(),
            sign_in,
            client.definition().adapter.version(),
        ],
    )
    .unwrap();
}

fn plan(
    root: &Path,
    account: &LaunchAccount,
    previous: Option<&AdapterSession>,
    prompt: Option<&str>,
) -> LaunchPlan {
    let mut env = Environment::new();
    env.set("CLAUDE_CONFIG_DIR", "inherited");
    env.set("CLAUDE_CODE_EFFORT_LEVEL", "inherited");
    LaunchPlan::build(
        LaunchRequest {
            terminal_id: TERMINAL,
            role_id: ROLE,
            generation: 1,
            cwd: root,
            owner_home: root,
            account,
            resume: previous,
            model: Some("vendor-alias"),
            effort: Some("vendor-effort"),
            prompt,
            title: "Agent",
            forwarder: Path::new(env!("CARGO_BIN_EXE_ade-core")),
            generation_dir: &root.join("generation"),
        },
        env,
        NOW,
    )
    .unwrap()
}

fn recorded(event: &str) -> Value {
    let fixtures: Value =
        serde_json::from_str(include_str!("fixtures/claude/recorded.json")).unwrap();
    fixtures[event].clone()
}

fn report(state: &mut Generation, event: &str, mut payload: Value, at: i64) -> bool {
    if payload["session_id"].is_null() || payload["session_id"] == "SESSION" {
        payload["session_id"] = json!(state.binding.session.id);
    }
    if payload["transcript_path"] == "TRANSCRIPT" {
        payload["transcript_path"] = json!(std::env::temp_dir().join("fixture.jsonl"));
    }
    let source = if event == "statusline" {
        AdapterReportSource::ClaudeStatusline
    } else {
        AdapterReportSource::ClaudeHook
    };
    state.report(
        &ReportArgs {
            terminal_id: TERMINAL.into(),
            generation: 1,
            source,
            event: (event != "statusline").then(|| event.into()),
            payload_bytes: payload.to_string().len() as u64,
            host: None,
            payload: payload.as_object().unwrap().clone(),
            truncated: false,
        },
        at,
    )
}

fn started(root: &Path) -> Generation {
    let mut state = plan(
        root,
        &account(root, Some("2.1.341 (Claude Code)")),
        None,
        None,
    )
    .generation;
    assert!(report(
        &mut state,
        "SessionStart",
        recorded("SessionStart"),
        NOW
    ));
    state
}

#[test]
fn launch_pins_the_version_and_chains_the_highest_precedence_status_line() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fs::create_dir(root.join(".claude")).unwrap();
    fs::write(
        root.join(".claude/settings.json"),
        r#"{"statusLine":{"command":"printf base","padding":9}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".claude/settings.local.json"),
        r#"{"statusLine":{"command":"printf local","padding":0,"refreshInterval":1}}"#,
    )
    .unwrap();
    let supported = &account(root, Some("2.1.234 (Claude Code)"));
    let supported = plan(root, supported, None, Some("throwaway prompt"));
    let settings = supported.settings.unwrap();
    assert_eq!(settings["hooks"].as_object().unwrap().len(), 8);
    assert_eq!(settings["statusLine"]["padding"], 0);
    assert_eq!(settings["statusLine"]["refreshInterval"], 1);
    assert_eq!(
        supported.spec.env.get(OsStr::new("ADE_CHAIN_STATUSLINE")),
        Some(OsStr::new("printf local"))
    );
    assert!(
        supported
            .spec
            .env
            .get(OsStr::new("CLAUDE_CONFIG_DIR"))
            .is_none()
    );
    assert!(
        supported
            .spec
            .env
            .get(OsStr::new("CLAUDE_CODE_EFFORT_LEVEL"))
            .is_none()
    );
    assert_eq!(supported.spec.args.last().unwrap(), "throwaway prompt");
    assert!(!supported.recorded.to_string().contains("throwaway prompt"));
    assert!(supported.recorded.to_string().contains("<prompt>"));
    assert!(!supported.recorded.to_string().contains("printf local"));
    for version in [None, Some("2.1.233")] {
        let unsupported = plan(root, &account(root, version), None, None);
        assert!(unsupported.settings.is_none());
        assert_eq!(
            unsupported.generation.binding.notes,
            [AdapterNote::UnsupportedVersion]
        );
    }
    fs::write(
        root.join(".claude/settings.local.json"),
        r#"{"disableAllHooks":true}"#,
    )
    .unwrap();
    let disabled = plan(root, &account(root, Some("2.1.341")), None, None);
    assert_eq!(
        disabled.generation.binding.notes,
        [AdapterNote::HooksDisabled]
    );
}

#[test]
fn first_start_is_the_only_launch_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    for change in [
        json!({"session_id":OTHER}),
        json!({"source":"resume"}),
        json!({}),
    ] {
        let mut state = plan(root, &account(root, Some("2.1.341")), None, Some("test")).generation;
        let id = state.binding.session.id.clone();
        let mut start = recorded("SessionStart");
        start
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(report(&mut state, "Stop", recorded("Stop"), NOW));
        assert_eq!(
            state.binding.session.verification,
            AdapterVerification::Pending
        );
        let matched = change == json!({});
        assert_eq!(report(&mut state, "SessionStart", start, NOW), matched);
        if matched {
            assert!(
                matches!(state.confirmation, Some(Confirmation::Confirmed(ref evidence)) if Some(&evidence.session_id) == id.as_ref())
            );
            assert_eq!(state.binding.state, AdapterState::Running);
        } else {
            assert!(matches!(
                state.confirmation,
                Some(Confirmation::Mismatch(_))
            ));
            assert_eq!(
                state.binding.session.verification,
                AdapterVerification::Unverified
            );
            assert_eq!(state.binding.state, AdapterState::Unknown);
            assert!(!report(
                &mut state,
                "SessionStart",
                recorded("SessionStart"),
                NOW
            ));
        }
    }
}

#[test]
fn clear_can_rebind_but_background_resume_and_branch_invalidate() {
    let root = tempfile::tempdir().unwrap();
    let mut state = started(root.path());
    let compact = recorded("start_compact");
    let binding = state.binding.clone();
    assert!(report(&mut state, "SessionStart", compact, NOW));
    assert_eq!(state.binding, binding);
    let end = recorded("end_clear");
    assert!(report(&mut state, "SessionEnd", end, NOW));
    let mut clear = recorded("start_clear");
    clear["session_id"] = json!(OTHER);
    assert!(report(&mut state, "SessionStart", clear.clone(), NOW));
    assert_eq!(state.binding.session.id.as_deref(), Some(OTHER));
    assert_eq!(
        state.binding.session.bound_by,
        Some(AdapterBoundBy::Transition)
    );
    assert_eq!(state.binding.state, AdapterState::WaitingInput);
    assert!(!report(
        &mut state,
        "Stop",
        json!({"session_id":"wrong"}),
        NOW
    ));
    assert_eq!(
        state.binding.session.verification,
        AdapterVerification::Unverified
    );
    for source in ["resume", "fork", "clear"] {
        let mut state = started(root.path());
        if source == "resume" {
            assert!(!report(
                &mut state,
                "SessionEnd",
                recorded("end_resume"),
                NOW
            ));
        }
        let mut switched = recorded(&format!("start_{source}"));
        switched["session_id"] = json!(OTHER);
        assert!(
            !report(&mut state, "SessionStart", switched, NOW),
            "{source}"
        );
        assert_eq!(
            state.binding.session.verification,
            AdapterVerification::Unverified
        );
    }
}

#[test]
fn refused_background_resume_keeps_the_verified_session_for_retry() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let previous = started(root).binding.session;
    let mut retry = plan(root, &account(root, Some("2.1.341")), Some(&previous), None);
    assert!(retry.spec.args.iter().any(|arg| arg == "--resume"));
    assert!(retry.spec.args.iter().any(|arg| arg == "--settings"));
    retry.generation.end(NOW + 1);
    assert_eq!(retry.generation.binding.state, AdapterState::Ended);
    assert_eq!(retry.generation.binding.session, previous);
    assert_eq!(retry.generation.binding.notes, [AdapterNote::ResumeFailed]);
    assert_eq!(
        retry.generation.confirmation,
        Some(Confirmation::Ended {
            generation: 1,
            input_seen: false
        })
    );
    let mut entered = plan(root, &account(root, Some("2.1.341")), Some(&previous), None).generation;
    entered.input(NOW);
    entered.end(NOW + 1);
    assert_eq!(
        entered.binding.session.verification,
        AdapterVerification::Unverified
    );
    assert_eq!(MoveConfig::default().move_confirm_ms, 120_000);
}

#[test]
fn display_tracks_approval_failures_and_quota() {
    let root = tempfile::tempdir().unwrap();
    let mut state = started(root.path());
    for (event, payload, expected) in [
        (
            "UserPromptSubmit",
            recorded("UserPromptSubmit"),
            AdapterState::Running,
        ),
        (
            "PermissionRequest",
            recorded("PermissionRequest"),
            AdapterState::WaitingApproval,
        ),
        (
            "PostToolUse",
            recorded("PostToolUse"),
            AdapterState::Running,
        ),
        (
            "Notification",
            recorded("elicitation_dialog"),
            AdapterState::WaitingApproval,
        ),
        (
            "Notification",
            recorded("elicitation_url_dialog"),
            AdapterState::WaitingApproval,
        ),
        ("Stop", recorded("Stop"), AdapterState::WaitingInput),
        (
            "StopFailure",
            recorded("StopFailure"),
            AdapterState::WaitingInput,
        ),
    ] {
        report(&mut state, event, payload, NOW);
        assert_eq!(state.binding.state, expected, "{event}");
    }
    assert_eq!(
        state.binding.last_error.as_deref(),
        recorded("StopFailure")["error"].as_str()
    );
    // Not recorded, fixture from the docs: real limits and their notifications.
    report(
        &mut state,
        "StopFailure",
        json!({"error":"rate_limit"}),
        NOW,
    );
    assert_eq!(state.binding.state, AdapterState::AtLimit);
    assert_eq!(
        state.binding.limit.as_ref().unwrap().kind,
        AdapterLimitKind::RateLimit
    );
    let mut usage = recorded("statusline");
    usage["rate_limits"] =
        json!({"five_hour":{"used_percentage":100,"resets_at":(NOW / 1000) + 60}});
    report(&mut state, "statusline", usage, NOW);
    assert_eq!(
        state.binding.limit.as_ref().unwrap().kind,
        AdapterLimitKind::UsageLimit
    );
    assert!(state.binding.limit.as_ref().unwrap().resets_at.is_some());
    for kind in ["quota_auto_resume_stale", "quota_auto_resume_disabled"] {
        report(
            &mut state,
            "Notification",
            json!({"notification_type":kind}),
            NOW,
        );
        assert_eq!(state.binding.state, AdapterState::AtLimit);
        assert!(state.binding.idle_confirmed_at.is_none());
    }
    // Not recorded, fixture from the docs: idle at the limit prompt.
    report(&mut state, "Notification", recorded("idle_prompt"), NOW);
    assert_eq!(state.binding.state, AdapterState::AtLimit);
    assert!(state.binding.idle_confirmed_at.is_some());
    report(
        &mut state,
        "Notification",
        json!({"notification_type":"quota_auto_resume_fired"}),
        NOW,
    );
    assert_eq!(state.binding.state, AdapterState::Running);
    assert!(state.binding.limit.is_none());
    assert!(state.binding.idle_confirmed_at.is_none());
}

#[test]
fn confirmed_idle_uses_activity_and_ignores_timer_refreshes() {
    let root = tempfile::tempdir().unwrap();
    let mut state = started(root.path());
    let idle = recorded("idle_prompt");
    let mut status = recorded("statusline");
    report(&mut state, "Stop", recorded("Stop"), NOW);
    assert!(
        state.binding.idle_confirmed_at.is_none(),
        "Stop confirmed idle before the turn continued"
    );
    report(&mut state, "PostToolUse", recorded("PostToolUse"), NOW + 1);
    assert!(state.binding.idle_confirmed_at.is_none());
    report(&mut state, "statusline", status.clone(), NOW);
    report(&mut state, "Notification", idle.clone(), NOW);
    let confirmed = state.binding.idle_confirmed_at.clone();
    assert!(confirmed.is_some());
    status["cost"]["total_duration_ms"] = json!(2000);
    report(&mut state, "statusline", status.clone(), NOW + 1000);
    assert_eq!(state.binding.idle_confirmed_at, confirmed);
    status["prompt_id"] = json!("new-prompt");
    report(&mut state, "statusline", status, NOW + 2000);
    assert!(state.binding.idle_confirmed_at.is_none());
    state.input(NOW + 3000);
    report(&mut state, "Notification", idle.clone(), NOW + 3001);
    assert!(state.binding.idle_confirmed_at.is_none());
    report(&mut state, "Notification", idle, NOW + 8001);
    assert!(state.binding.idle_confirmed_at.is_some());
    report(
        &mut state,
        "UserPromptSubmit",
        recorded("UserPromptSubmit"),
        NOW + 9000,
    );
    assert!(state.binding.idle_confirmed_at.is_none());
}

#[test]
fn statusline_fallback_keeps_its_exact_stdin_without_a_core() {
    use std::io::Write;
    if std::env::consts::OS == "windows" {
        ade_platform::fixture_fs::left_out(
            "the test needs POSIX fixture semantics, a launcher, or file permissions",
        );
        return;
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_ade-core"))
        .args(["--ade-hook", "claude_statusline"])
        .env_remove("ADE_TERMINAL_ID")
        .env("ADE_CHAIN_STATUSLINE", "wc -c")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = vec![b' '; 270_000];
    child.stdin.take().unwrap().write_all(&payload).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        payload.len().to_string()
    );
}

mod local_forwarder {
    use std::{
        io::Write,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    use ade_core::store::Store;
    use ade_platform::{
        PlatformConfig, Stage, TraceEvent, TraceSink,
        fake::{self, FakeConfig},
        portable::names::PRODUCT_DIR_LOWER,
    };
    use rusqlite::{Connection, params};
    use uuid::Uuid;

    use super::*;
    use crate::service_helpers::{Core, hello};

    #[derive(Default)]
    struct ConsumedReports(AtomicUsize);

    impl TraceSink for ConsumedReports {
        fn event(&self, event: &TraceEvent) {
            if matches!(event.stage, Stage::Core("notifications.report_consumed")) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    #[test]
    fn fake_cli_reports_reach_the_live_role_and_the_statusline_chain() {
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the hook fixture needs a qualified native IPC endpoint",
            );
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let reports = Arc::new(ConsumedReports::default());
        let mut config = FakeConfig::new(&root);
        config.trace_sinks.push(reports.clone());
        let (mut platform, machine) = fake::platform(config).unwrap();
        let mut client = machine.another_instance();
        let suffix = Uuid::now_v7().simple().to_string();
        let native = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix[16..].into()),
            paths_override: Some(platform.paths.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        machine.set_user(native.processes.current_user());
        platform.ipc = native.ipc.clone();
        client.ipc = native.ipc;
        let xdg = root.join("xdg");
        platform.paths.ensure_private_dir(&xdg).unwrap();
        assert!(
            Command::new("ln")
                .arg("-s")
                .arg(&platform.paths.dirs().runtime)
                .arg(xdg.join(PRODUCT_DIR_LOWER))
                .status()
                .unwrap()
                .success()
        );
        let home = platform.paths.home().to_owned();
        let claude = home.join("bin/claude");
        fs::create_dir_all(claude.parent().unwrap()).unwrap();
        fs::write(&claude, "").unwrap();
        machine.register_program(
            &claude,
            Arc::new(|context, _| {
                let _ = context.sleep(Duration::from_secs(20));
            }),
        );
        let path = platform.paths.dirs().state.join("ade.sqlite3");
        let project = Uuid::now_v7().to_string();
        let cwd = home.join("project/demo");
        let git = cwd.join(".git");
        fs::create_dir_all(&git).unwrap();
        let db = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            let db = Connection::open(path).unwrap();
            db.busy_timeout(Duration::from_secs(2)).unwrap();
            db.execute("INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,default_branch,state,added_at,updated_at)
                VALUES (?1,'demo','Demo',?2,?2,'1:2',?3,'1:3','main','ok',1,1)", params![project, cwd.to_str(), git.to_str()]).unwrap();
            db.execute(
                "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
                VALUES (?1,?2,'agent','Agent','claude_code','never_started',1,1)",
                params![ROLE, project],
            )
            .unwrap();
            let profile = root.join(".claude");
            fs::create_dir_all(&profile).unwrap();
            seed_external_registration(
                &db,
                platform.paths.as_ref(),
                &account(&root, Some("2.1.341")).account_id,
                ade_core::wire::agents::AccountClient::ClaudeCode,
                &profile,
            );
            db
        };
        let mut core = Core::start(platform, client);
        let mut legacy = core.connect();
        assert_eq!(core.greet(&mut *legacy)["features"], json!([]));
        let mut stream = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents"]);
        core.write(&mut *stream, &greeting);
        assert_eq!(core.read(&mut *stream)["features"], json!(["agents"]));
        assert_eq!(
            core.wait_initialized(&mut *stream)["result"]["core"]["state"],
            "ready"
        );
        core.write(
            &mut *stream,
            &json!({"t":"req","id":3,"op":"terminal.create","op_id":Uuid::now_v7(),"args":{
                "cwd":{"kind":"project","project_id":project},"shell":{"program":claude,"args":["--settings","fixture.json"]}
            }}),
        );
        let created = core.read(&mut *stream);
        assert_eq!(created["ok"], true, "{created}");
        let terminal = created["result"]["terminal"]["id"].as_str().unwrap();
        // S2-3 owns role creation. Seed its generation plan on the running fixture PTY.
        let launch = plan(&root, &account(&root, Some("2.1.341")), None, None);
        let mut recorded_plan = launch.recorded;
        recorded_plan["adapter"] = serde_json::to_value(&launch.generation).unwrap();
        db.execute(
            "UPDATE terminals SET role_id = ?1 WHERE id = ?2",
            params![ROLE, terminal],
        )
        .unwrap();
        db.execute(
            "UPDATE generations SET launch = ?2 WHERE terminal_id = ?1 AND n = 1",
            params![terminal, recorded_plan.to_string()],
        )
        .unwrap();

        let fake_script = root.join("fake-claude.sh");
        fs::write(
            &fake_script,
            include_bytes!("fixtures/claude/fake-claude.sh"),
        )
        .unwrap();
        let emit = |source: &str, event: Option<&str>, mut payload: Value| {
            if payload["session_id"].is_null() || payload["session_id"] == "SESSION" {
                payload["session_id"] = json!(launch.generation.binding.session.id);
            }
            let mut command = Command::new("sh");
            command
                .arg(&fake_script)
                .args([env!("CARGO_BIN_EXE_ade-core"), source])
                .args(event)
                .env("XDG_RUNTIME_DIR", &xdg)
                .env("ADE_TERMINAL_ID", terminal)
                .env("ADE_GENERATION", "1")
                .env("ADE_CHAIN_STATUSLINE", "cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            let mut child = command.spawn().unwrap();
            let payload = serde_json::to_vec(&payload).unwrap();
            if let Err(error) = child.stdin.take().unwrap().write_all(&payload) {
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            }
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            assert_eq!(
                output.stdout,
                if event.is_some() { Vec::new() } else { payload }
            );
        };
        let snapshot = |stream: &mut dyn ade_platform::IpcStream,
                        predicate: &dyn Fn(&Value) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let reply = core.request(stream, 4, "terminal.list", json!({"project_id":project}));
                let agent = &reply["result"]["terminals"][0]["agent"];
                if predicate(agent) {
                    return agent.clone();
                }
                assert!(
                    Instant::now() < deadline,
                    "incoming report not observed: {reply}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        emit(
            "claude_hook",
            Some("SessionStart"),
            recorded("SessionStart"),
        );
        snapshot(&mut *stream, &|agent| {
            agent["session"]["verification"] == "verified"
        });
        emit(
            "claude_hook",
            Some("UserPromptSubmit"),
            recorded("UserPromptSubmit"),
        );
        snapshot(&mut *stream, &|agent| agent["state"] == "running");
        emit("claude_statusline", None, recorded("statusline"));
        snapshot(&mut *stream, &|agent| {
            agent["effort"] == recorded("statusline")["effort"]["level"]
        });
        let mut foreign = recorded("SessionStart");
        foreign["session_id"] = json!(OTHER);
        emit("claude_hook", Some("SessionStart"), foreign);
        let unverified = snapshot(&mut *stream, &|agent| {
            agent["session"]["verification"] == "unverified"
        });
        let consumed = reports.0.load(Ordering::Relaxed);
        let mut approval = recorded("PermissionRequest");
        approval["session_id"] = json!(OTHER);
        emit("claude_hook", Some("PermissionRequest"), approval);
        let deadline = Instant::now() + Duration::from_secs(5);
        while reports.0.load(Ordering::Relaxed) == consumed {
            assert!(
                Instant::now() < deadline,
                "unverified role report did not reach notifications"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let reply = core.request(
            &mut *stream,
            5,
            "terminal.list",
            json!({"project_id":project}),
        );
        assert_eq!(reply["result"]["terminals"][0]["agent"], unverified);
        drop(legacy);
        core.stop(&mut *stream);
    }
}

#[path = "fixtures/claude/question.rs"]
mod claude_answers;
mod service_helpers;

#[path = "fixtures/codex/usage.rs"]
mod codex_usage;

#[path = "fixtures/claude/role_tabs.rs"]
mod role_tabs;

#[path = "fixtures/claude/usage.rs"]
mod usage;

#[test]
fn credential_environment_is_filtered_only_for_a_subscription() {
    use ade_core::wire::accounts::AccountKind;
    let root = tempfile::tempdir().unwrap();
    let mut account = account(root.path(), Some("2.1.341"));
    const NAMES: [&str; 7] = [
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_PROFILE",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ];
    let mut env = Environment::new();
    for name in NAMES {
        env.set(name, "fixture");
    }
    env.set("UNRELATED_SETTING", "fixture");
    let build = |account: &LaunchAccount| {
        LaunchPlan::build(
            LaunchRequest {
                terminal_id: TERMINAL,
                role_id: ROLE,
                generation: 1,
                cwd: root.path(),
                owner_home: root.path(),
                account,
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "Agent",
                forwarder: Path::new(env!("CARGO_BIN_EXE_ade-core")),
                generation_dir: &root.path().join("generation"),
            },
            env.clone(),
            NOW,
        )
        .unwrap()
    };
    let subscription = build(&account);
    assert_eq!(
        subscription.spec.env.get(OsStr::new("UNRELATED_SETTING")),
        Some(OsStr::new("fixture"))
    );

    account.kind = AccountKind::ApiKey;
    let api_key = build(&account);
    assert_eq!(
        (
            NAMES.map(|name| subscription.spec.env.get(OsStr::new(name)).is_none()),
            NAMES.map(|name| api_key.spec.env.get(OsStr::new(name)) == Some(OsStr::new("fixture"))),
        ),
        ([true; NAMES.len()], [true; NAMES.len()]),
    );
}

#[test]
fn a_write_after_confirmed_idle_blocks_the_idle_stop() {
    let root = tempfile::tempdir().unwrap();
    let mut state = started(root.path());
    state.input(NOW);
    report(
        &mut state,
        "Notification",
        recorded("idle_prompt"),
        NOW + 6000,
    );
    assert!(state.confirmed_idle(Some(NOW)));
    assert!(!state.confirmed_idle(Some(NOW + 6001)));
}

/// When the recorded scenes at a limit begin. Their resets lie more than an hour later.
const SCENE: i64 = 1_798_144_000_000;

/// The session after what Claude Code reported in a recorded scene (fixtures/claude/README.md)
/// until this many milliseconds of it.
fn limit_scene(name: &str, until: i64) -> (tempfile::TempDir, Generation) {
    let root = tempfile::tempdir().unwrap();
    let mut state = started(root.path());
    let mut sent = 0;
    for row in include_str!("fixtures/claude/recorded-limit.jsonl").lines() {
        let row: Value = serde_json::from_str(row).unwrap();
        let (at, event) = (
            row["at_ms"].as_i64().unwrap(),
            row["event"].as_str().unwrap(),
        );
        if row["scene"] != name || event == "SessionStart" || at > until {
            continue;
        }
        let event = if event == "status_line" {
            "statusline"
        } else {
            event
        };
        assert!(report(&mut state, event, row["input"].clone(), SCENE + at));
        sent += 1;
    }
    assert!(sent > 0, "{name} is recorded");
    (root, state)
}

#[test]
fn a_recorded_stop_at_a_limit_proves_itself_once_the_tab_has_been_quiet() {
    for scene in ["menu_open", "waits"] {
        let (_root, stopped) = limit_scene(scene, 11_600);
        assert_eq!(stopped.binding.state, AdapterState::AtLimit);
        assert_eq!(
            stopped.stood_at_limit(None, SCENE + 60_000),
            None,
            "{scene}"
        );

        let (_root, state) = limit_scene(scene, 160_000);
        assert!(state.binding.idle_confirmed_at.is_none(), "{scene}");
        let input = Some(SCENE + 30_000);
        for (last_write, at, stood) in [
            (None, 21_000, false),
            (None, 22_000, true),
            (input, 39_000, false),
            (input, 40_000, true),
        ] {
            let found = state.stood_at_limit(last_write, SCENE + at);
            assert_eq!(found, Some(stood), "{scene}: {last_write:?} at {at}");
        }
        // The Enter that began the turn chose nothing.
        assert!(
            !state.person_chose_at_limit(Some(SCENE + 11_000)),
            "{scene}"
        );
    }
}

#[test]
fn what_a_person_did_at_a_limit_is_their_choice_until_the_next_stop() {
    for scene in ["menu_closed_esc", "menu_closed_row"] {
        let (_root, open) = limit_scene(scene, 17_000);
        assert!(!open.person_chose_at_limit(None), "{scene}");
        let (_root, closed) = limit_scene(scene, 160_000);
        assert!(closed.person_chose_at_limit(None), "{scene}");
        // They can still ask for the move themselves.
        assert_eq!(closed.stood_at_limit(None, SCENE + 60_000), Some(true));
    }
    // Claude Code reports nothing when the person cancels its wait: only the key tells it.
    let (_root, cancelled) = limit_scene("wait_cancelled", 160_000);
    assert!(!cancelled.person_chose_at_limit(None));
    assert!(cancelled.person_chose_at_limit(Some(SCENE + 14_000)));

    let key = Some(SCENE + 60_000);
    let (_root, first) = limit_scene("letter_in_the_wait", 100_000);
    assert!(first.person_chose_at_limit(key));
    let (_root, turn) = limit_scene("letter_in_the_wait", 113_920);
    assert_eq!(turn.stood_at_limit(None, SCENE + 200_000), None);
    let (_root, second) = limit_scene("letter_in_the_wait", 160_000);
    assert!(!second.person_chose_at_limit(key));
    for (at, stood) in [(124_000, false), (125_000, true)] {
        assert_eq!(second.stood_at_limit(None, SCENE + at), Some(stood), "{at}");
    }
}

#[test]
fn a_stop_at_a_limit_without_its_own_full_status_line_proves_nothing() {
    type Reports = Vec<(&'static str, Value)>;
    let stop = |prompt: Option<&str>| {
        let body = json!({"error": "rate_limit", "prompt_id": prompt});
        ("StopFailure", body)
    };
    let line = |prompt: &str, used: u8, reset: i64| {
        let window = json!({"used_percentage": used, "resets_at": NOW / 1000 + reset});
        let body = json!({"prompt_id": prompt, "rate_limits": {"five_hour": window}});
        ("statusline", body)
    };
    let notice = |kind: &str| ("Notification", json!({"notification_type": kind}));
    let sent = |reports: Reports| {
        let root = tempfile::tempdir().unwrap();
        let mut state = started(root.path());
        for (event, body) in reports {
            assert!(report(&mut state, event, body, NOW));
        }
        state
    };
    let proof = |reports: Reports| sent(reports).stood_at_limit(None, NOW + 60_000);
    let proved = || vec![stop(Some("turn")), line("turn", 100, 3600)];
    let then = |event, body| {
        let mut reports = proved();
        reports.push((event, body));
        reports
    };

    assert_eq!(proof(proved()), Some(true));
    for (what, reports) in [
        (
            "only before the stop",
            vec![line("turn", 100, 3600), stop(Some("turn"))],
        ),
        ("no turn named", vec![stop(None), line("turn", 100, 3600)]),
        (
            "another turn's line",
            vec![stop(Some("turn")), line("other", 100, 3600)],
        ),
        (
            "room left",
            vec![stop(Some("turn")), line("turn", 99, 3600)],
        ),
        (
            "a reset that has passed",
            vec![stop(Some("turn")), line("turn", 100, -1)],
        ),
        ("room later", {
            let (event, body) = line("turn", 40, 3600);
            then(event, body)
        }),
        (
            "a new turn",
            then("UserPromptSubmit", json!({"prompt": "Go on"})),
        ),
        (
            "a tool that ended",
            then("PostToolUse", json!({"tool_name": "Bash"})),
        ),
        (
            "a request",
            then("PermissionRequest", json!({"tool_name": "Bash"})),
        ),
        ("a turn that ended", then("Stop", json!({}))),
        ("the client goes on", {
            let (event, body) = notice("quota_auto_resume_fired");
            then(event, body)
        }),
    ] {
        assert_eq!(proof(reports), None, "{what}");
    }
    for kind in [
        "idle_prompt",
        "quota_auto_resume_stale",
        "quota_auto_resume_disabled",
    ] {
        let (event, body) = notice(kind);
        assert_eq!(proof(then(event, body)), Some(true), "{kind}");
    }

    // The core keeps the proof with the generation, and one stored before it had none.
    let state = sent(proved());
    let mut stored = serde_json::to_value(&state).unwrap();
    let read = |stored: &Value| serde_json::from_value::<Generation>(stored.clone()).unwrap();
    let later = NOW + 60_000;
    assert_eq!(read(&stored).stood_at_limit(None, later), Some(true));
    stored
        .as_object_mut()
        .unwrap()
        .remove("limit_stop")
        .unwrap();
    assert_eq!(read(&stored).stood_at_limit(None, later), None);
}

#[cfg(feature = "sandbox")]
mod compaction {
    use std::{
        io::Write,
        sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
            mpsc::channel,
        },
        time::Duration,
    };

    use ade_core::store::Store;
    use ade_platform::{
        BaseEnvironment, BoxFuture, EndpointAddress, InstanceGuard, IpcConnection, IpcListener,
        IpcStream, LocalIpc, Platform, PlatformConfig, PlatformError, ShellInfo, Shells,
        fake::{self, Event, FakeConfig, FakeContainment, FakeHandle, FakeProgram},
        portable::names::PRODUCT_DIR_LOWER,
    };
    use rusqlite::{Connection, params};
    use uuid::Uuid;

    use super::*;
    use crate::service_helpers::{Core, hello};

    // The fake endpoint connects as the fixture process by default. Substitute the
    // actual fake Claude child's pid for the next connection, then use the real
    // dispatcher and containment lookup.
    struct PeerEndpoint {
        delegate: Arc<dyn LocalIpc>,
        next_pid: Arc<AtomicU32>,
    }

    struct PeerListener {
        delegate: Box<dyn IpcListener>,
        next_pid: Arc<AtomicU32>,
    }

    struct FixtureShells {
        delegate: Arc<dyn Shells>,
        bin: std::path::PathBuf,
    }

    impl Shells for FixtureShells {
        fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
            let mut base = self.delegate.base_environment(refresh)?;
            base.env.set("PATH", &self.bin);
            Ok(base)
        }

        fn resolve_program(
            &self,
            name: &OsStr,
            env: &Environment,
        ) -> Result<std::path::PathBuf, PlatformError> {
            self.delegate.resolve_program(name, env)
        }

        fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
            self.delegate.default_shell()
        }

        fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
            self.delegate.available()
        }
    }

    impl LocalIpc for PeerEndpoint {
        fn address(&self) -> Result<EndpointAddress, PlatformError> {
            self.delegate.address()
        }

        fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError> {
            Ok(Box::new(PeerListener {
                delegate: self.delegate.bind(guard)?,
                next_pid: self.next_pid.clone(),
            }))
        }

        fn connect(
            &self,
            timeout: Duration,
        ) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
            self.delegate.connect(timeout)
        }
    }

    impl IpcListener for PeerListener {
        fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
            Box::pin(async {
                let mut connection = self.delegate.accept().await?;
                let pid = self.next_pid.swap(0, Ordering::SeqCst);
                if pid != 0 {
                    connection.peer.pid = Some(pid);
                }
                Ok(connection)
            })
        }
    }

    fn connect(core: &Core, features: Value) -> (Box<dyn IpcStream>, Value) {
        let mut stream = core.connect();
        let mut greeting = hello();
        greeting["features"] = features;
        greeting["auth"] = json!({"scheme":"peer"});
        core.write(&mut *stream, &greeting);
        let welcome = core.read(&mut *stream);
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        (stream, welcome)
    }

    fn ok(response: Value) -> Value {
        assert_eq!(response["ok"], true, "{response}");
        response["result"].clone()
    }

    fn args(terminal: &Value, event: &str, fields: Value) -> Value {
        let mut args = json!({
            "terminal_id": terminal["id"],
            "generation": terminal["generation"],
            "session_id": terminal["agent"]["session"]["id"],
            "event": event,
        });
        args.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        args
    }

    fn seed_project(
        platform: &Platform,
        db: &Connection,
        checkout: &Path,
        sandbox: bool,
    ) -> String {
        let project = Uuid::now_v7().to_string();
        let git = checkout.join(".git");
        let paths = platform.paths.as_ref();
        fs::create_dir_all(&git).unwrap();
        let checkout_id = paths.file_id(checkout).unwrap();
        let git_id = paths.file_id(&git).unwrap();
        let origin = if sandbox { "sandbox" } else { "local" };
        db.execute(
            "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at,agent_mode,origin)
             VALUES (?1,?2,'Compaction',?3,?3,?4,?5,?6,'ok',1,1,'team',?7)",
            params![project, checkout.file_name().unwrap().to_str(), checkout.to_str(), checkout_id.as_str(),
                git.to_str(), git_id.as_str(), json!({"kind":origin}).to_string()],
        ).unwrap();
        if sandbox {
            let replay = git.join("ade-replay");
            fs::create_dir_all(replay.join("home")).unwrap();
            for seat in ["pm", "lead"] {
                fs::write(replay.join(format!("{seat}.json")), "{}").unwrap();
            }
            // Only standing roles launch from this checkout. The unused worker
            // entries satisfy the same ownership marker format as sandbox.create.
            let worker = json!({"dir":checkout_id,"git_link_hash":vec![0; 32]});
            fs::write(
                git.join("ade-sandbox.json"),
                json!({
                    "project_id":project,"checkout":checkout_id,"git_dir":git_id,
                    "sibling":checkout_id,"workers":[worker,worker],
                })
                .to_string(),
            )
            .unwrap();
        }
        fs::write(checkout.join("CORRECTIONS.md"), "Correction first").unwrap();
        fs::write(checkout.join("RESTART.md"), "Restart head\nRestart tail").unwrap();
        project
    }

    fn seed_role(db: &Connection, project: &str, key: &str) -> String {
        let id = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at,seat)
             VALUES (?1,?2,?3,'Fixture','claude_code','never_started',1,1,?3)",
            params![id, project, key],
        )
        .unwrap();
        id
    }

    fn native_hook_endpoint(
        platform: &mut Platform,
        owner: &mut Platform,
        machine: &FakeHandle,
        root: &Path,
    ) -> Option<std::path::PathBuf> {
        (std::env::consts::OS == "linux").then(|| {
            let suffix = Uuid::now_v7().simple().to_string();
            let native = ade_platform::native(PlatformConfig {
                root_override: Some(root.to_owned()),
                instance_suffix: Some(suffix[16..].into()),
                paths_override: Some(platform.paths.clone()),
                ..PlatformConfig::default()
            })
            .unwrap();
            machine.set_user(native.processes.current_user());
            platform.ipc = native.ipc.clone();
            owner.ipc = native.ipc;
            let xdg = root.join("xdg");
            platform.paths.ensure_private_dir(&xdg).unwrap();
            ade_platform::fixture_fs::link_directory(
                &platform.paths.dirs().runtime,
                &xdg.join(PRODUCT_DIR_LOWER),
            )
            .unwrap();
            xdg
        })
    }

    fn forward(xdg: &Path, terminal: &Value, payload: &Value, padding: usize) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args([
                "--ade-hook",
                "claude_hook",
                payload["hook_event_name"].as_str().unwrap(),
                "compact",
            ])
            .env("HOME", xdg.parent().unwrap().join("home"))
            .env("XDG_RUNTIME_DIR", xdg)
            .env_remove("ADE_TEST_HOOK_ROOT")
            .env_remove("ADE_TEST_HOOK_INSTANCE")
            .env("ADE_TERMINAL_ID", terminal["id"].as_str().unwrap())
            .env("ADE_GENERATION", terminal["generation"].to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let payload = format!("{payload}{}", " ".repeat(padding));
        if let Err(error) = child.stdin.take().unwrap().write_all(payload.as_bytes()) {
            assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        }
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    }

    fn overlay(args: &[String]) -> Value {
        let settings = args
            .windows(2)
            .find(|pair| pair[0] == "--settings")
            .unwrap();
        serde_json::from_slice(&fs::read(&settings[1]).unwrap()).unwrap()
    }

    /// The compaction hook of `event`. The shape comes from the platform: on Linux and macOS one
    /// string that ends with the event and `compact`, as it always did; on Windows the exec form,
    /// with the whole argument list.
    fn is_compaction_hook(hook: &Value, event: &str) -> bool {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            hook["command"].is_string()
                && hook["args"]
                    == serde_json::json!(["--ade-hook", "claude_hook", event, "compact"])
        } else {
            hook["command"]
                .as_str()
                .unwrap()
                .ends_with(&format!("{event} compact"))
        }
    }

    fn assert_overlay(settings: &Value, enabled: bool) {
        let hooks = &settings["hooks"];
        let compact = hooks["SessionStart"]
            .as_array()
            .unwrap()
            .iter()
            .find(|group| group["matcher"] == "compact");
        assert_eq!(compact.is_some(), enabled);
        assert_eq!(hooks.get("PreCompact").is_some(), enabled);
        if let Some(compact) = compact {
            assert!(is_compaction_hook(&compact["hooks"][0], "SessionStart"));
            assert_eq!(hooks["PreCompact"][0]["matcher"], "auto|manual");
            assert!(is_compaction_hook(
                &hooks["PreCompact"][0]["hooks"][0],
                "PreCompact"
            ));
        }
    }

    #[test]
    fn compaction_round_trip_is_generation_bound_and_writes_no_input() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let mut config = FakeConfig::new(&root);
        config.bundled_dir = Some(bin.clone());
        let (mut platform, machine) = fake::platform(config).unwrap();
        let mut owner_client = machine.another_instance();
        let xdg = native_hook_endpoint(&mut platform, &mut owner_client, &machine, &root);
        let next_pid = Arc::new(AtomicU32::new(0));
        platform.ipc = Arc::new(PeerEndpoint {
            delegate: platform.ipc.clone(),
            next_pid: next_pid.clone(),
        });
        let projects = platform.paths.projects_root_default();
        let project_path = |key| {
            let path = projects.join(key);
            fs::create_dir_all(&path).unwrap();
            platform
                .paths
                .canonicalize(&path)
                .unwrap()
                .as_path()
                .to_owned()
        };
        let checkout = project_path("ade-sandbox");
        let native_checkout = project_path("compaction-native");
        let home = platform.paths.home().join(".claude");
        let adopted = root.join("adopted");
        for path in [&home, &adopted] {
            fs::create_dir_all(path.join("projects/fixture")).unwrap();
            fs::write(path.join("settings.json"), "{}").unwrap();
        }
        let records = root.join("records");
        fs::create_dir(&records).unwrap();
        fs::write(records.join("APPROVED.md"), "Approved record").unwrap();
        let records = platform.paths.canonicalize(&records).unwrap();
        let claude = bin.join("claude");
        let replay = bin.join(format!("ade-replay{}", std::env::consts::EXE_SUFFIX));
        for program in [&claude, &replay] {
            fs::write(program, "").unwrap();
        }
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            bin,
        });
        let (launch_tx, launches) = channel();
        let (input_tx, input) = channel();
        let default_home = home.clone();
        let client: FakeProgram = Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"2.1.345 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                let home = process
                    .environment()
                    .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                    .map(Path::new)
                    .unwrap_or(&default_home);
                process
                    .write_out(
                        json!({
                            "configDirectory":home,"authMethod":"claude.ai",
                        })
                        .to_string()
                        .as_bytes(),
                    )
                    .unwrap();
            } else if crate::claude_answers::asked(&args) {
                crate::claude_answers::answer(&process);
            } else {
                launch_tx.send((process.pid(), args)).unwrap();
                loop {
                    match process.next_event(true, Duration::from_millis(100)) {
                        Ok(Event::Input(bytes)) => input_tx.send(bytes).unwrap(),
                        Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                        _ => {}
                    }
                }
            }
        });
        machine.register_program(&claude, client.clone());
        machine.register_program(&replay, client);
        let db_path = platform.paths.dirs().state.join("ade.sqlite3");
        let (project, native, role, disabled, native_roles) = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            let db = Connection::open(&db_path).unwrap();
            let project = seed_project(&platform, &db, &checkout, true);
            let native = seed_project(&platform, &db, &native_checkout, false);
            let role = seed_role(&db, &project, "pm");
            let disabled = seed_role(&db, &project, "lead");
            let native_roles = ["pm", "lead", "duty"].map(|key| seed_role(&db, &native, key));
            (project, native, role, disabled, native_roles)
        };
        let mut core = Core::start(platform, owner_client);
        let (mut owner, _) = connect(&core, json!(["agents", "accounts", "control"]));
        core.wait_initialized(&mut *owner);
        let mutation = |owner: &mut dyn IpcStream, op: &str, args: Value| {
            core.write(
                owner,
                &json!({"t":"req","id":9,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            );
            ok(core.read(owner))
        };
        let update = |owner: &mut dyn IpcStream, id: &str, fields: Value| {
            let mut update = json!({"role_id":id});
            update
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            core.request(owner, 11, "role.set_control", update)
        };
        let enable = json!({
            "idle_compaction":true,"restart_path":"RESTART.md","corrections_path":"CORRECTIONS.md",
        });
        let created = mutation(
            &mut *owner,
            "account.create",
            json!({"client":"claude_code","kind":"subscription","label":"Created"}),
        );
        assert_eq!(created["account"]["home"]["origin"], "created");
        let created_home = Path::new(created["account"]["home"]["path"].as_str().unwrap());
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(created_home.join("settings.json")).unwrap())
                .unwrap(),
            json!({"idleCompaction":true,"autoCompactWindow":400000}),
        );
        let register = |owner: &mut dyn IpcStream, path: &Path, label: &str| {
            mutation(
                owner,
                "account.register",
                json!({
                    "client":"claude_code","kind":"subscription","label":label,"path":path,
                }),
            )
        };
        let adopted_account = register(&mut *owner, &adopted, "Adopted");
        let kept_account = register(&mut *owner, &home, "Kept");
        assert_eq!(adopted_account["account"]["home"]["origin"], "adopted");
        assert_eq!(adopted_account["account"]["home"]["location"], "elsewhere");
        assert_eq!(
            kept_account["account"]["home"]["location"],
            "client_default"
        );
        for (index, (key, account)) in [
            ("pm", created),
            ("lead", adopted_account),
            ("duty", kept_account),
        ]
        .into_iter()
        .enumerate()
        {
            ok(update(&mut *owner, &native_roles[index], enable.clone()));
            mutation(
                &mut *owner,
                "agent.start",
                json!({
                    "project_id":native,"role":{"key":key,"title":"Fixture"},
                    "client":"claude_code","account_id":account["account"]["id"],
                }),
            );
            let (_, args) = launches.recv_timeout(Duration::from_secs(4)).unwrap();
            assert_overlay(&overlay(&args), true);
        }
        for path in [&home, &adopted] {
            assert_eq!(
                fs::read_to_string(path.join("settings.json")).unwrap(),
                "{}"
            );
        }
        let start = |owner: &mut dyn IpcStream, key: &str| {
            mutation(
                owner,
                "agent.start",
                json!({
                    "project_id":project,"role":{"key":key,"title":"Fixture"},"client":"claude_code",
                }),
            )
        };
        let start_disabled = start(&mut *owner, "lead");
        assert_eq!(start_disabled["role"]["id"], disabled);
        let (_, disabled_args) = launches.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_overlay(&overlay(&disabled_args), false);
        assert_eq!(
            update(
                &mut *owner,
                &role,
                json!({
                    "idle_compaction":true,"restart_path":"../outside","corrections_path":"CORRECTIONS.md",
                })
            )["error"]["code"],
            "invalid_argument"
        );
        ok(update(&mut *owner, &role, enable));
        let decisions = "## Older decision\n- Previous decision text\n\n## Newer decision\n- Recent decision text\n  Continued on this line.\n";
        fs::write(checkout.join("RULE.md"), "Supplemental rule").unwrap();
        fs::write(checkout.join("DECISIONS.md"), decisions).unwrap();
        for (id, value) in [
            ("compaction_records_directory", json!(records.as_str())),
            (
                "compaction_rule_paths",
                json!(["RULE.md", records.as_path().join("APPROVED.md")]),
            ),
            ("compaction_decisions_path", json!("DECISIONS.md")),
        ] {
            let saved = ok(core.request(
                &mut *owner,
                12,
                "settings.set",
                json!({"id":id,"project_id":project,"value":value}),
            ));
            assert_eq!(saved["value"], value);
        }
        let started = start(&mut *owner, "pm");
        let (pid, launch_args) = launches.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_overlay(&overlay(&launch_args), true);
        let terminal = &started["terminal"];
        let pre = args(terminal, "PreCompact", json!({"trigger":"manual"}));
        let compact = args(terminal, "SessionStart", json!({"source":"compact"}));
        let db = Connection::open(db_path).unwrap();
        db.busy_timeout(Duration::from_secs(4)).unwrap();
        let evidence = || {
            db.query_row(
                "SELECT json_extract(launch,'$.adapter.compaction_observed_at'),
                        json_extract(launch,'$.adapter.compaction_reread')
                 FROM generations WHERE terminal_id=?1 AND n=1",
                [terminal["id"].as_str().unwrap()],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .unwrap()
        };
        let invoke = |connection: &mut dyn IpcStream, args: Value| {
            core.request(connection, 10, "adapter.compaction_context", args)
        };
        next_pid.store(pid, Ordering::SeqCst);
        let (mut no_control, _) = connect(&core, json!(["agents"]));
        assert_eq!(invoke(&mut *no_control, pre.clone())["ok"], false);
        assert_eq!(invoke(&mut *owner, compact.clone())["ok"], false);
        next_pid.store(pid, Ordering::SeqCst);
        let (mut peer, welcome) = connect(&core, json!(["agents", "accounts", "control"]));
        assert_eq!(welcome["principal"]["kind"], "role");
        assert!(welcome["grants"].as_array().unwrap().iter().any(|grant| {
            grant["ops"] == json!(["adapter.compaction_context"])
                && grant["scope"]["generation"] == terminal["generation"]
        }));
        assert_eq!(
            update(&mut *peer, &role, json!({"idle_compaction":true}))["ok"],
            false
        );
        assert_eq!(invoke(&mut *peer, compact.clone())["ok"], false);
        assert_eq!(evidence(), (None, None));
        let session = &terminal["agent"]["session"]["id"];
        let mut report = |event: &str, source: &str, payload: Value| {
            core.write(&mut *peer, &json!({
            "t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":1,"source":source,
                "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false,
            }
        }))
        };
        report(
            "SessionStart",
            "claude_hook",
            json!({"session_id":session,"source":"startup"}),
        );

        let mut foreign = compact.clone();
        foreign["generation"] = json!(2);
        assert_eq!(
            invoke(&mut *peer, foreign)["error"]["details"]["reason"],
            "outside_scope"
        );
        let mut wrong = compact.clone();
        wrong["session_id"] = json!(OTHER);
        assert_eq!(invoke(&mut *peer, wrong)["ok"], false);
        for trigger in ["manual", "auto"] {
            let keep = ok(invoke(
                &mut *peer,
                args(terminal, "PreCompact", json!({"trigger":trigger})),
            ));
            assert_eq!(keep["status"], "prepared");
            let text = keep["text"].as_str().unwrap();
            for fragment in [
                "task and worktree",
                "decisions and corrections",
                "blockers",
                "last check",
                "next action",
            ] {
                assert!(text.contains(fragment));
            }
        }
        assert_eq!(evidence(), (None, None));
        let prepared = ok(invoke(&mut *peer, compact.clone()));
        assert_eq!(prepared["status"], "prepared");
        let text = prepared["text"].as_str().unwrap();
        let offsets = [
            "Correction first",
            "Restart head",
            "Restart tail",
            "Supplemental rule",
            "Approved record",
            decisions,
        ]
        .map(|part| text.find(part).unwrap());
        assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
        if let Some(xdg) = xdg {
            let mut fixtures: Value =
                serde_json::from_str(include_str!("fixtures/claude/compaction-hooks.json"))
                    .unwrap();
            for key in ["pre_manual", "pre_auto", "compact_start"] {
                fixtures[key]["session_id"] = session.clone();
            }
            let run_hook = |payload, padding| {
                next_pid.store(pid, Ordering::SeqCst);
                let stdout = forward(&xdg, terminal, payload, padding);
                next_pid.store(0, Ordering::SeqCst);
                stdout
            };
            let manual = &fixtures["pre_manual"];
            assert_eq!(
                run_hook(manual, ade_core::wire::agents::MAX_REPORT_BYTES),
                ""
            );
            let expected = ok(invoke(&mut *peer, pre.clone()));
            let keep = expected["text"].as_str().unwrap();
            assert_eq!(run_hook(manual, 0), format!("{keep}\n"));
            assert_eq!(run_hook(&fixtures["pre_auto"], 0), format!("{keep}\n"));
            let wire: Value =
                serde_json::from_str(&run_hook(&fixtures["compact_start"], 0)).unwrap();
            assert_eq!(
                wire,
                json!({
                    "hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":text}
                })
            );
        }
        let observed = evidence();
        assert!(observed.0.is_some());
        assert_eq!(observed.1.as_deref(), Some("prepared"));
        let late = json!({"session_id": session, "context_window":{"used_percentage":90}});
        core.write(
            &mut *peer,
            &json!({
                "t":"ntf","op":"adapter.report","args":{
                    "terminal_id":terminal["id"],"generation":1,"source":"claude_statusline",
                    "payload_bytes":late.to_string().len(),"payload":late,"truncated":false
                }
            }),
        );
        assert_eq!(invoke(&mut *peer, pre)["ok"], true);
        assert_eq!(evidence(), observed);

        fs::write(
            checkout.join("DECISIONS.md"),
            format!("## Archived\n{}\n{decisions}", "x".repeat(40_000)),
        )
        .unwrap();
        let clipped = ok(invoke(&mut *peer, compact.clone()));
        assert_eq!(clipped["status"], "prepared");
        let clipped = clipped["text"].as_str().unwrap();
        assert!(clipped.contains(decisions));
        assert!(!clipped.contains("xxxx"));

        let outside = root.join("outside.md");
        fs::write(&outside, "OUTSIDE MARKER").unwrap();
        fs::remove_file(checkout.join("RULE.md")).unwrap();
        ade_platform::fixture_fs::link_file(&outside, &checkout.join("RULE.md")).unwrap();
        fs::write(
            checkout.join("CORRECTIONS.md"),
            format!("Correction first{}", "🧪".repeat(3200)),
        )
        .unwrap();
        fs::write(
            checkout.join("RESTART.md"),
            format!("Restart head\n{}\nRestart tail", "x".repeat(16000)),
        )
        .unwrap();
        let partial = ok(invoke(&mut *peer, compact.clone()));
        assert_eq!(partial["status"], "partial");
        let text = partial["text"].as_str().unwrap();
        assert!(text.encode_utf16().count() <= 9_000);
        assert!(text.contains("Restart head") && text.contains("Restart tail"));
        assert!(text.contains("RULE.md") && text.contains("File unavailable."));
        assert!(!text.contains("OUTSIDE MARKER"));

        ok(update(&mut *owner, &role, json!({"idle_compaction":false})));
        assert_eq!(invoke(&mut *peer, compact)["ok"], false);
        assert!(matches!(
            input.recv_timeout(Duration::from_millis(1500)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        core.stop(&mut *owner);
    }

    /// The role's files and the first words of their text; the version follows.
    const FILES: [(&str, &str); 3] = [
        ("CORRECTIONS.md", "Corrections v"),
        ("RESTART.md", "State v"),
        ("RULE.md", "Rule v"),
    ];

    fn write_version(checkout: &Path, version: usize) {
        for (file, name) in FILES {
            fs::write(checkout.join(file), format!("{name}{version}\n")).unwrap();
        }
    }

    /// Sends the hook calls that a real Claude Code made (fixtures/claude/README.md) through an
    /// ordinary launch, the built forwarder and the core. The files change at every `PreCompact`,
    /// so a stale answer shows.
    fn ordinary_launch_gets_its_files_back(run: &str) {
        let fixture: Value =
            serde_json::from_str(include_str!("fixtures/claude/recorded-compaction.json")).unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(&root)).unwrap();
        let mut owner_client = machine.another_instance();
        let xdg = native_hook_endpoint(&mut platform, &mut owner_client, &machine, &root);
        let next_pid = Arc::new(AtomicU32::new(0));
        platform.ipc = Arc::new(PeerEndpoint {
            delegate: platform.ipc.clone(),
            next_pid: next_pid.clone(),
        });
        let checkout = platform
            .paths
            .projects_root_default()
            .join("compaction-ordinary");
        fs::create_dir_all(&checkout).unwrap();
        let checkout = platform.paths.canonicalize(&checkout).unwrap();
        let checkout = checkout.as_path();
        let home = platform.paths.home().join(".claude");
        fs::create_dir_all(home.join("projects/fixture")).unwrap();
        fs::write(home.join("settings.json"), "{}").unwrap();
        let claude = bin.join("claude");
        fs::write(&claude, "").unwrap();
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            bin,
        });
        let version = format!(
            "{} (Claude Code)\n",
            fixture["client_version"].as_str().unwrap()
        );
        let sign_in = json!({"configDirectory":home,"authMethod":"claude.ai"}).to_string();
        let (launch_tx, launches) = channel();
        let (input_tx, input) = channel();
        machine.register_program(
            &claude,
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(version.as_bytes()).unwrap();
                } else if args == ["auth", "status"] {
                    process.write_out(sign_in.as_bytes()).unwrap();
                } else if crate::claude_answers::asked(&args) {
                    crate::claude_answers::answer(&process);
                } else {
                    launch_tx.send((process.pid(), args)).unwrap();
                    loop {
                        match process.next_event(true, Duration::from_millis(100)) {
                            Ok(Event::Input(bytes)) => input_tx.send(bytes).unwrap(),
                            Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                            _ => {}
                        }
                    }
                }
            }),
        );
        let (project, role) = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
            let project = seed_project(&platform, &db, checkout, false);
            let role = seed_role(&db, &project, "pm");
            (project, role)
        };
        let mut version = 1;
        write_version(checkout, version);
        let mut core = Core::start(platform, owner_client);
        let (mut owner, _) = connect(&core, json!(["agents", "accounts", "control"]));
        core.wait_initialized(&mut *owner);
        let mutation = |owner: &mut dyn IpcStream, op: &str, args: Value| {
            core.write(
                owner,
                &json!({"t":"req","id":9,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            );
            ok(core.read(owner))
        };
        ok(core.request(
            &mut *owner,
            11,
            "role.set_control",
            json!({
                "role_id":role,"idle_compaction":true,
                "restart_path":"RESTART.md","corrections_path":"CORRECTIONS.md",
            }),
        ));
        ok(core.request(
            &mut *owner,
            12,
            "settings.set",
            json!({"id":"compaction_rule_paths","project_id":project,"value":["RULE.md"]}),
        ));
        let account = mutation(
            &mut *owner,
            "account.register",
            json!({"client":"claude_code","kind":"subscription","label":"Kept","path":home}),
        );
        let started = mutation(
            &mut *owner,
            "agent.start",
            json!({
                "project_id":project,"role":{"key":"pm","title":"Fixture"},
                "client":"claude_code","account_id":account["account"]["id"],
            }),
        );
        let (pid, launch_args) = launches.recv_timeout(Duration::from_secs(4)).unwrap();
        let settings = overlay(&launch_args);
        assert_overlay(&settings, true);
        let answers_a_compaction = |group: &&Value| {
            group["matcher"]
                .as_str()
                .is_none_or(|sources| sources.split('|').any(|source| source == "compact"))
        };
        let groups = settings["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(groups.iter().filter(answers_a_compaction).count(), 1);

        let terminal = &started["terminal"];
        next_pid.store(pid, Ordering::SeqCst);
        let (mut peer, _) = connect(&core, json!(["agents", "accounts", "control"]));
        for call in fixture[run].as_array().unwrap() {
            let mut payload = call["stdin"].clone();
            payload["session_id"] = terminal["agent"]["session"]["id"].clone();
            let event = payload["hook_event_name"].as_str().unwrap().to_owned();
            if call["answer"].is_null() {
                core.write(
                    &mut *peer,
                    &json!({"t":"ntf","op":"adapter.report","args":{
                        "terminal_id":terminal["id"],"generation":terminal["generation"],
                        "source":"claude_hook","event":event,
                        "payload_bytes":payload.to_string().len(),"payload":payload,
                        "truncated":false,
                    }}),
                );
                // Any answer says that the core is done with the report; this one is a refusal.
                core.request(&mut *peer, 10, "core.status", json!({}));
                continue;
            }
            let text = if let Some(xdg) = &xdg {
                next_pid.store(pid, Ordering::SeqCst);
                let stdout = forward(xdg, terminal, &payload, 0);
                next_pid.store(0, Ordering::SeqCst);
                if event == "PreCompact" {
                    stdout
                } else {
                    let output: Value = serde_json::from_str(&stdout).unwrap();
                    let output = &output["hookSpecificOutput"];
                    assert_eq!(output["hookEventName"], "SessionStart");
                    output["additionalContext"].as_str().unwrap().to_owned()
                }
            } else {
                let field = if event == "PreCompact" {
                    "trigger"
                } else {
                    "source"
                };
                let fields = json!({(field): payload[field]});
                let answer = core.request(
                    &mut *peer,
                    10,
                    "adapter.compaction_context",
                    args(terminal, &event, fields),
                );
                ok(answer)["text"].as_str().unwrap().to_owned()
            };
            if event == "PreCompact" {
                assert!(text.contains("decisions and corrections"), "{text}");
                assert!(FILES.iter().all(|(_, name)| !text.contains(name)));
                version += 1;
                write_version(checkout, version);
                continue;
            }
            let places = FILES.map(|(_, name)| {
                assert_eq!(text.matches(name).count(), 1, "{text}");
                text.find(&format!("{name}{version}\n"))
                    .unwrap_or_else(|| panic!("{name}{version} is not in: {text}"))
            });
            assert!(places.is_sorted(), "{text}");
        }
        assert!(version > 1, "the recording holds a compaction");
        assert!(input.try_recv().is_err());
        core.stop(&mut *owner);
    }

    // Linux hosted measurement only. The command is the installed compaction
    // forwarder, talking over the native endpoint to the real core. Claude is
    // simulated and none of the six sources comes from a live project.
    #[test]
    fn memory_hook_screens_all_six_files_at_one_mib_before_its_deadline() {
        if std::env::consts::OS != "linux" || std::env::var_os("CI").is_none() {
            ade_platform::fixture_fs::left_out(
                "a hosted Linux CI measurement through the native Linux hook endpoint",
            );
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(&root)).unwrap();
        let mut owner_platform = machine.another_instance();
        let xdg = native_hook_endpoint(&mut platform, &mut owner_platform, &machine, &root)
            .expect("native Linux hook endpoint");
        let next_pid = Arc::new(AtomicU32::new(0));
        platform.ipc = Arc::new(PeerEndpoint {
            delegate: platform.ipc.clone(),
            next_pid: next_pid.clone(),
        });
        let checkout = platform
            .paths
            .projects_root_default()
            .join("memory-at-limit");
        fs::create_dir_all(&checkout).unwrap();
        let checkout = platform.paths.canonicalize(&checkout).unwrap();
        let checkout = checkout.as_path();
        let folders = ade_core::claude::PROJECT_FOLDERS;
        assert_eq!(folders, ["ops/", "team/", ""]);
        let rules = folders.map(|folder| format!("{folder}TEAM.md"));
        let decisions = folders.map(|folder| format!("{folder}decisions.md"));
        let shared = [
            rules[0].as_str(),
            rules[1].as_str(),
            rules[2].as_str(),
            decisions[0].as_str(),
        ];
        let owned = ["team/pm/CORRECTIONS.md", "team/pm/SESSION-STATE.md"];
        for path in shared.into_iter().chain(owned) {
            let path = checkout.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut body = "Review the sample changes each Tuesday.\n"
                .repeat(26_000)
                .into_bytes();
            body.resize(1 << 20, b' ');
            fs::write(&path, &body).unwrap();
            assert_eq!(fs::metadata(&path).unwrap().len(), 1 << 20);
        }

        for later in &decisions[1..] {
            fs::write(checkout.join(later), "A lower-priority decision.").unwrap();
        }
        let home = platform.paths.home().join(".claude");
        fs::create_dir_all(home.join("projects/fixture")).unwrap();
        fs::write(home.join("settings.json"), "{}").unwrap();
        let claude = bin.join("claude");
        fs::write(&claude, "").unwrap();
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            bin,
        });
        let sign_in = json!({"configDirectory":home,"authMethod":"claude.ai"}).to_string();
        let (launch_tx, launches) = channel();
        machine.register_program(
            &claude,
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(b"2.1.345 (Claude Code)\n").unwrap();
                } else if args == ["auth", "status"] {
                    process.write_out(sign_in.as_bytes()).unwrap();
                } else if crate::claude_answers::asked(&args) {
                    crate::claude_answers::answer(&process);
                } else {
                    launch_tx.send(process.pid()).unwrap();
                    loop {
                        match process.next_event(true, Duration::from_millis(100)) {
                            Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                            _ => {}
                        }
                    }
                }
            }),
        );
        let (project, role) = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
            let project = seed_project(&platform, &db, checkout, false);
            let role = seed_role(&db, &project, "pm");
            (project, role)
        };
        let mut core = Core::start(platform, owner_platform);
        let (mut owner, _) = connect(
            &core,
            json!(["agents", "accounts", "control", "project_memory_discovery"]),
        );
        core.wait_initialized(&mut *owner);
        let preview = ok(core.request(
            &mut *owner,
            9,
            "project.memory_preview",
            json!({"project_id":project}),
        ));
        let chosen: Vec<_> = preview["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|file| file["kind"] == "decisions")
            .map(|file| file["path"].as_str().unwrap())
            .collect();
        assert_eq!(chosen, [decisions[0].as_str()]);
        for (scope, paths) in [
            (json!({"project_id":project}), shared.as_slice()),
            (
                json!({"project_id":project,"role_id":role}),
                owned.as_slice(),
            ),
        ] {
            ok(core.request(
                &mut *owner,
                10,
                "project.memory_confirm",
                json!({ "scope": scope, "paths": paths }),
            ));
        }
        let mutate = |owner: &mut dyn IpcStream, op: &str, args: Value| {
            core.write(
                owner,
                &json!({"t":"req","id":11,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            );
            ok(core.read(owner))
        };
        let account = mutate(
            &mut *owner,
            "account.register",
            json!({"client":"claude_code","kind":"subscription","label":"Fixture","path":home}),
        );
        let started = mutate(
            &mut *owner,
            "agent.start",
            json!({"project_id":project,"role":{"key":"pm","title":"Fixture"},
                "client":"claude_code","account_id":account["account"]["id"]}),
        );
        let terminal = &started["terminal"];
        let pid = launches.recv_timeout(Duration::from_secs(4)).unwrap();
        let session = &terminal["agent"]["session"]["id"];
        next_pid.store(pid, Ordering::SeqCst);
        let (mut peer, welcome) = connect(&core, json!(["agents", "accounts", "control"]));
        assert_eq!(welcome["principal"]["kind"], "role");
        let startup = json!({"session_id":session,"source":"startup"});
        core.write(
            &mut *peer,
            &json!({"t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":terminal["generation"],
                "source":"claude_hook","event":"SessionStart",
                "payload_bytes":startup.to_string().len(),"payload":startup,"truncated":false,
            }}),
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let listed = ok(core.request(
                &mut *owner,
                12,
                "terminal.list",
                json!({"project_id":project}),
            ));
            let current = &listed["terminals"][0];
            assert_eq!(current["id"], terminal["id"]);
            assert_eq!(current["generation"], terminal["generation"]);
            if current["agent"]["session"]["verification"] == "verified" {
                assert_eq!(&current["agent"]["session"]["id"], session);
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "startup report was not taken"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let payload = json!({
            "hook_event_name": "SessionStart", "source": "compact",
            "session_id": session
        });
        next_pid.store(pid, Ordering::SeqCst);
        let start = std::time::Instant::now();
        let stdout = forward(&xdg, terminal, &payload, 0);
        let elapsed = start.elapsed();
        next_pid.store(0, Ordering::SeqCst);
        let answer: Value =
            serde_json::from_str(&stdout).expect("the forwarder returned hook context");
        let context = answer["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(context.contains("Review the sample changes each Tuesday."));
        assert!(!context.contains("File unavailable."));
        for (title, path) in [
            ("Corrections", owned[0]),
            ("Restart", owned[1]),
            ("Supplemental rule", shared[0]),
            ("Supplemental rule", shared[1]),
            ("Supplemental rule", shared[2]),
            ("Latest decisions", shared[3]),
        ] {
            let heading = format!("## {title} ({path})");
            assert!(
                context.lines().any(|line| line == heading),
                "missing {heading}"
            );
        }
        eprintln!(
            "memory compaction forwarder: 6 files × 1048576 bytes, {} ms",
            elapsed.as_millis()
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "the forwarder exceeded its exchange deadline"
        );
        core.stop(&mut *owner);
    }

    #[test]
    fn a_compaction_by_command_returns_the_files_of_an_ordinary_launch() {
        ordinary_launch_gets_its_files_back("terminal_manual");
    }

    #[test]
    fn a_compaction_of_a_full_context_returns_the_files_of_an_ordinary_launch() {
        ordinary_launch_gets_its_files_back("terminal_auto");
    }

    #[test]
    fn compaction_forwarder_is_silent_without_control() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let mut config = FakeConfig::new(&root);
        config.containment = FakeContainment::Session;
        let (mut platform, machine) = fake::platform(config).unwrap();
        let mut client = machine.another_instance();
        let Some(xdg) = native_hook_endpoint(&mut platform, &mut client, &machine, &root) else {
            ade_platform::fixture_fs::left_out(
                "the Claude hook fixture needs a qualified native IPC endpoint",
            );
            return;
        };
        let mut core = Core::start(platform, client);
        let (mut owner, welcome) = connect(&core, json!(["agents", "accounts", "control"]));
        assert_eq!(welcome["features"], json!(["agents", "accounts"]));
        let fixtures: Value =
            serde_json::from_str(include_str!("fixtures/claude/compaction-hooks.json")).unwrap();
        let terminal = json!({"id":TERMINAL,"generation":1});
        for key in ["pre_manual", "compact_start"] {
            assert_eq!(forward(&xdg, &terminal, &fixtures[key], 0), "");
        }
        core.stop(&mut *owner);
    }

    /// Import, compaction, and the role has its corrections, state, rules and decisions back
    /// (ADE-554).
    #[test]
    fn an_imported_role_gets_its_files_back_after_a_compaction() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let mut config = FakeConfig::new(&root);
        config.bundled_dir = Some(bin.clone());
        let (mut platform, machine) = fake::platform(config).unwrap();
        let owner_client = machine.another_instance();
        let next_pid = Arc::new(AtomicU32::new(0));
        platform.ipc = Arc::new(PeerEndpoint {
            delegate: platform.ipc.clone(),
            next_pid: next_pid.clone(),
        });
        let checkout = platform.paths.projects_root_default().join("ade-sandbox");
        fs::create_dir_all(&checkout).unwrap();
        let checkout = platform.paths.canonicalize(&checkout).unwrap();
        let checkout = checkout.as_path();
        let home = platform.paths.home().join(".claude");
        fs::create_dir_all(home.join("projects/fixture")).unwrap();
        fs::write(home.join("settings.json"), "{}").unwrap();
        let claude = bin.join("claude");
        let replay = bin.join(format!("ade-replay{}", std::env::consts::EXE_SUFFIX));
        for program in [&claude, &replay] {
            fs::write(program, "").unwrap();
        }
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            bin,
        });
        let sign_in = json!({"configDirectory":home,"authMethod":"claude.ai"}).to_string();
        let (launch_tx, launches) = channel();
        let client: FakeProgram = Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"2.1.345 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                process.write_out(sign_in.as_bytes()).unwrap();
            } else if crate::claude_answers::asked(&args) {
                crate::claude_answers::answer(&process);
            } else {
                launch_tx.send(process.pid()).unwrap();
                while !matches!(
                    process.next_event(true, Duration::from_millis(100)),
                    Ok(Event::Eof | Event::Signal(_)) | Err(_)
                ) {}
            }
        });
        machine.register_program(&claude, client.clone());
        machine.register_program(&replay, client);
        let project = {
            let guard = platform.lifetime.acquire_instance().unwrap();
            let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
            let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
            seed_project(&platform, &db, checkout, true)
        };
        fs::write(checkout.join("TEAM.md"), "Team rule").unwrap();
        fs::write(checkout.join("DECISIONS.md"), "Recent decision\n").unwrap();
        let mut core = Core::start(platform, owner_client);
        let (mut owner, _) = connect(&core, json!(["agents", "accounts", "control"]));
        core.wait_initialized(&mut *owner);
        let mutation = |owner: &mut dyn IpcStream, op: &str, args: Value| {
            core.write(
                owner,
                &json!({"t":"req","id":9,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            );
            ok(core.read(owner))
        };
        mutation(
            &mut *owner,
            "account.register",
            json!({"client":"claude_code","kind":"subscription","label":"Main","overage":"none",
                "path":home}),
        );

        let (accounts, compact) = (root.join("accounts.json"), root.join("compact.json"));
        fs::write(
            &accounts,
            json!({"accounts":[{"id":"main","client":"claude","configDir":home}]}).to_string(),
        )
        .unwrap();
        fs::write(
            &compact,
            json!({
                "projects":[{"root":checkout,"decisions":checkout.join("DECISIONS.md"),
                    "rules":[{"path":checkout.join("TEAM.md"),"headings":["## Rules"]}]}],
                "sessions":[{"role":"Fixture PM","project":checkout,
                    "sessionId":"fixture-vendor-session",
                    "read":[checkout.join("CORRECTIONS.md"),checkout.join("RESTART.md")]}],
            })
            .to_string(),
        )
        .unwrap();
        let shown = ok(core.request(
            &mut *owner,
            13,
            "account.import.preview",
            json!({"accounts_path":accounts,"compact_path":compact,"choices":{
                "holds_reviewed":true,"accounts":[{}],
                "roles":[{"key":"pm","account":"source:0"}],
                "rereads":[{"id":project,"take":true}],
            }}),
        ));
        assert_eq!(shown["ready"], true, "{shown}");
        let done = ok(core.request(
            &mut *owner,
            14,
            "account.import.confirm",
            json!({"preview_id":shown["preview_id"]}),
        ));
        assert_eq!((&done["pins"], &done["roles"]), (&json!(1), &json!(1)));

        let started = mutation(
            &mut *owner,
            "agent.start",
            json!({"project_id":project,"role":{"key":"pm","title":"Fixture PM"},
                "client":"claude_code"}),
        );
        let terminal = &started["terminal"];
        let pid = launches.recv_timeout(Duration::from_secs(4)).unwrap();
        next_pid.store(pid, Ordering::SeqCst);
        let (mut peer, _) = connect(&core, json!(["agents", "accounts", "control"]));
        let payload = json!({"session_id":terminal["agent"]["session"]["id"],"source":"startup"});
        core.write(
            &mut *peer,
            &json!({"t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":terminal["generation"],
                "source":"claude_hook","event":"SessionStart",
                "payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false,
            }}),
        );
        let mut hook = |event: &str, fields: Value| {
            let args = args(terminal, event, fields);
            ok(core.request(&mut *peer, 10, "adapter.compaction_context", args))
        };
        hook("PreCompact", json!({"trigger":"auto"}));
        let answer = hook("SessionStart", json!({"source":"compact"}));
        assert_eq!(answer["status"], "prepared", "{answer}");
        let text = answer["text"].as_str().unwrap();
        let places = [
            "Correction first",
            "Restart head",
            "Team rule",
            "Recent decision",
        ]
        .map(|part| text.find(part).unwrap_or_else(|| panic!("{part}: {text}")));
        assert!(places.is_sorted(), "{text}");
        core.stop(&mut *owner);
    }
}
