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
        let launch_account = account(&root, Some("2.1.341"));
        let claude_home = home.join(".claude");
        fs::create_dir_all(&claude_home).unwrap();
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
            db.execute(
                "INSERT INTO accounts (id,client,label,kind,home_path,home_canonical,home_file_id,
                    home_location,home_origin,projection,sign_in,created_at,updated_at)
                 VALUES (?1,'claude_code','Fixture','subscription',?2,?2,'1:4',
                    'client_default','adopted','none',?3,1,1)",
                params![
                    launch_account.account_id,
                    claude_home.to_str(),
                    serde_json::to_string(&ade_core::wire::accounts::AccountSignIn::default())
                        .unwrap()
                ],
            )
            .unwrap();
            db
        };
        let mut core = Core::start(platform, client);
        let mut legacy = core.connect();
        assert_eq!(core.greet(&mut *legacy)["features"], json!([]));
        let mut stream = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents", "accounts"]);
        core.write(&mut *stream, &greeting);
        assert_eq!(
            core.read(&mut *stream)["features"],
            json!(["agents", "accounts"])
        );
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
        let launch = plan(&root, &launch_account, None, None);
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
            child.stdin.take().unwrap().write_all(&payload).unwrap();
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
        let mut events = core.connect();
        core.write(&mut *events, &greeting);
        assert_eq!(core.read(&mut *events)["t"], "welcome");
        let subscribed = core.request(
            &mut *events,
            1,
            "events.subscribe",
            json!({"topics":["accounts"]}),
        );
        assert_eq!(subscribed["ok"], true, "{subscribed}");
        let mut statusline = recorded("statusline");
        emit("claude_statusline", None, statusline.clone());
        let without_windows = core.read(&mut *events);
        assert_eq!(without_windows["name"], "account.updated");
        assert_eq!(
            without_windows["data"]["account"]["limits"]["verdict"],
            "unknown"
        );
        assert_eq!(
            without_windows["data"]["account"]["limits"]["windows"],
            json!([])
        );
        // The stock recording precedes the first API response. Overlay the
        // documented gateway quota shape with synthetic numbers.
        statusline["rate_limits"] = json!({
            "spend_limit":{"used_percentage":105.5,"resets_at":4102444800_i64,"used_usd":12}
        });
        emit("claude_statusline", None, statusline.clone());
        let event = core.read(&mut *events);
        snapshot(&mut *stream, &|agent| {
            agent["effort"] == recorded("statusline")["effort"]["level"]
        });
        let read_limits = |stream: &mut dyn ade_platform::IpcStream| {
            let response = core.request(
                stream,
                8,
                "account.read_limits",
                json!({"account_id":launch_account.account_id}),
            );
            assert_eq!(response["ok"], true, "{response}");
            assert_eq!(response["result"]["account_id"], launch_account.account_id);
            response["result"]["reading"].clone()
        };
        let reading = read_limits(&mut *stream);
        assert_eq!(reading["source"], "claude_statusline");
        assert_eq!(reading["verdict"], "full");
        assert_eq!(
            reading["windows"],
            json!([{
                "name":"spend_limit","used_percent":100,"resets_at":"2100-01-01T00:00:00.000Z",
                "window_minutes":null,"reached":true
            }])
        );
        assert_eq!(event["name"], "account.updated");
        assert_eq!(event["data"]["account"]["id"], launch_account.account_id);
        assert_eq!(event["data"]["account"]["limits"], reading);
        let mut foreign = recorded("SessionStart");
        foreign["session_id"] = json!(OTHER);
        emit("claude_hook", Some("SessionStart"), foreign);
        let unverified = snapshot(&mut *stream, &|agent| {
            agent["session"]["verification"] == "unverified"
        });
        statusline["session_id"] = json!(OTHER);
        statusline["rate_limits"]["spend_limit"]["used_percentage"] = json!(12.0);
        emit("claude_statusline", None, statusline);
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
        assert_eq!(read_limits(&mut *stream), reading);
        drop(events);
        drop(legacy);
        core.stop(&mut *stream);
    }
}

mod service_helpers;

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
