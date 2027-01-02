use std::{
    process::Command,
    sync::{Mutex, mpsc},
};

use ade_platform::{Environment, LaunchSpec, PipedStdio, Signal, Stage, TraceEvent, TraceSink};

use super::*;

#[path = "move_by_hand.rs"]
mod moves;

const ROLLOUT: &str = include_str!("rollout.jsonl");
const NOTIFY: &str = include_str!("notify.json");

struct Launch {
    pid: u32,
    child: u32,
    args: Vec<String>,
    env: Environment,
    program: PathBuf,
}

#[derive(Default)]
struct Reports(Mutex<Vec<(String, &'static str)>>);

impl TraceSink for Reports {
    fn event(&self, event: &TraceEvent) {
        if let Stage::Core(marker) = event.stage
            && (marker.starts_with("adapter.report.")
                || matches!(
                    marker,
                    "notifications.episode_started" | "notifications.report_consumed"
                ))
        {
            self.0.lock().unwrap().push((event.tag.clone(), marker));
        }
    }
}

fn start_fixture(
    reports: Arc<Reports>,
) -> (Fixture, PathBuf, Value, Value, mpsc::Receiver<Launch>) {
    start_fixture_with_launcher(reports, false)
}

fn start_fixture_with_launcher(
    reports: Arc<Reports>,
    wrapped: bool,
) -> (Fixture, PathBuf, Value, Value, mpsc::Receiver<Launch>) {
    let mut fixture = Fixture::with_config(FakeContainment::Cgroup, None, |config| {
        config.trace_sinks.push(reports);
    });
    let home = fixture.account_home.with_file_name("codex-selected");
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join("config.toml"),
        "notify = ['fixture program', 'two words']\n",
    )
    .unwrap();
    let (send, recv) = mpsc::channel();
    let program = fixture.bin.join("codex");
    fs::create_dir_all(&fixture.bin).unwrap();
    fs::write(&program, if wrapped { "#!/bin/sh\n" } else { "" }).unwrap();
    let mut programs = vec![program];
    if wrapped {
        let alternative = fixture
            .account_home
            .with_file_name(".local")
            .join("bin/codex");
        fs::create_dir_all(alternative.parent().unwrap()).unwrap();
        fs::write(&alternative, b"fixture executable").unwrap();
        ade_platform::set_permission_bits(&alternative, 0o755).unwrap();
        programs.push(alternative);
    }
    let child = fixture.bin.join("codex-turn");
    fixture.machine.register_program(
        &child,
        Arc::new(|ctx, _| {
            let _ = ctx.sleep(Duration::from_secs(30));
        }),
    );
    for program in programs {
        let selected = program.clone();
        let child = child.clone();
        let send = send.clone();
        fixture.machine.register_program(
            &program,
            Arc::new(move |ctx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"codex-cli 0.175.0\n").unwrap();
                    return;
                }
                if args == ["app-server"] {
                    return;
                }
                let worker = ctx.spawn_child(child.clone(), vec![], false).unwrap();
                send.send(Launch {
                    pid: ctx.pid(),
                    child: worker,
                    args,
                    env: ctx.environment().clone(),
                    program: selected.clone(),
                })
                .unwrap();
                ctx.write_out(b"sending a turn\n").unwrap();
                let _ = ctx.sleep(Duration::from_secs(30));
            }),
        );
    }
    let registered = ok(fixture.write(
        "account.register",
        json!({"client":"codex","path":home,"kind":"subscription","label":"Codex fixture"}),
    ));
    let account = registered["account"]["id"].clone();
    let canonical_home = PathBuf::from(
        registered["account"]["home"]["canonical_path"]
            .as_str()
            .unwrap(),
    );
    let mut args = fixture.start_args();
    args["client"] = json!("codex");
    args["account_id"] = account.clone();
    args["model"] = json!("gpt-5.2");
    args["effort"] = json!("low");
    args["prompt"] = json!("--fixture prompt");
    let result = ok(fixture.write("agent.start", args));
    (fixture, canonical_home, account, result, recv)
}

#[test]
fn codex_setup_requires_a_click_and_keeps_folder_trust_with_the_selected_launcher() {
    let (mut fixture, home, _, started, recv) = start_fixture_with_launcher(Arc::default(), true);
    let first = recv.recv_timeout(BOUND).unwrap();
    assert_eq!(first.program, fixture.bin.join("codex"));
    let terminal = started["terminal"]["id"].clone();
    let status = json!({"terminal_id": terminal});
    let hooks = home.join("hooks.json");
    let config = fs::read(home.join("config.toml")).unwrap();
    let before = Instant::now();
    let setup = loop {
        let setup = ok(fixture.read("dialogue.read", status.clone()))["codex_setup"].clone();
        if setup["launch_shape"] == true {
            break setup;
        }
        assert!(before.elapsed() < BOUND, "launch shape was not recorded");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(setup["state"], "missing");
    assert!(!hooks.exists());
    assert_eq!(fs::read(home.join("config.toml")).unwrap(), config);
    let source = json!({
        "description": "owner hooks",
        "hooks": {
            "SessionStart": [{"hooks":[{"type":"command","command":"echo first"}]}],
            "PermissionRequest": [{"hooks":[{"type":"command","command":"echo second"}]}],
            "Stop": [{"hooks":[{"type":"command","command":"echo stop"}]}]
        }
    });
    let original = source.to_string();
    fs::write(&hooks, &original).unwrap();
    let stale = fixture.read(
        "dialogue.configure_codex",
        json!({"terminal_id": terminal,
        "change":{"kind":"add_hooks","revision":setup["hook_revision"]}}),
    );
    assert_eq!(stale["error"]["code"], "conflict");
    assert_eq!(fs::read_to_string(&hooks).unwrap(), original);
    let setup = ok(fixture.read("dialogue.read", status))["codex_setup"].clone();
    let added = ok(fixture.read(
        "dialogue.configure_codex",
        json!({"terminal_id": terminal,
        "change":{"kind":"add_hooks","revision":setup["hook_revision"]}}),
    ));
    assert_eq!(added["state"], "approval_needed");
    let installed = fs::read(&hooks).unwrap();
    let document: Value = serde_json::from_slice(&installed).unwrap();
    assert_eq!(document["description"], source["description"]);
    assert_eq!(document["hooks"]["Stop"], source["hooks"]["Stop"]);
    for event in ["SessionStart", "PermissionRequest"] {
        assert_eq!(document["hooks"][event][0], source["hooks"][event][0]);
        let command = document["hooks"][event][1]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(command.ends_with(&format!("--ade-hook codex_hook {event}")));
        assert_eq!(document["hooks"][event].as_array().unwrap().len(), 2);
    }
    assert_eq!(fs::read(home.join("config.toml")).unwrap(), config);
    let expected = fixture
        .account_home
        .with_file_name(".local")
        .join("bin/codex");
    let launcher = PathBuf::from(setup["launcher"].as_str().unwrap());
    assert_eq!(launcher, expected);
    let changed = ok(fixture.read(
        "dialogue.configure_codex",
        json!({"terminal_id": terminal,
        "change":{"kind":"use_launcher","path":setup["launcher"]}}),
    ));
    assert_eq!(changed["launcher_selected"], true);
    assert_eq!(fs::read(&hooks).unwrap(), installed);
    let stopped = ok(fixture.write("agent.stop", target(&started)));
    let relaunched = ok(fixture.relaunch(&stopped, "new", json!({})));
    let second = recv.recv_timeout(BOUND).unwrap();
    assert_eq!(second.program, expected);
    assert_eq!(
        second.env.get(OsStr::new("PATH")),
        first.env.get(OsStr::new("PATH"))
    );
    let trust: toml::Table = second
        .args
        .windows(2)
        .find(|pair| pair[0] == "-c" && pair[1].starts_with("projects="))
        .map(|pair| toml::from_str(&pair[1]).unwrap())
        .expect("fresh default adds project trust");
    let cwd = relaunched["terminal"]["cwd"].as_str().unwrap();
    let key = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        cwd.to_ascii_lowercase()
    } else {
        cwd.to_owned()
    };
    assert_eq!(
        trust["projects"].as_table().unwrap()[&key]["trust_level"].as_str(),
        Some("trusted")
    );
    fixture.core.stop(&mut *fixture.connection);
}

#[test]
fn codex_setup_writes_no_hooks_into_a_replaced_account_folder() {
    let (mut fixture, home, _, started, recv) = start_fixture(Arc::default());
    recv.recv_timeout(BOUND).unwrap();
    let terminal = started["terminal"]["id"].clone();
    let before = Instant::now();
    let revision = loop {
        let reply = ok(fixture.read("dialogue.read", json!({"terminal_id": terminal})));
        let revision = reply["codex_setup"]["hook_revision"].clone();
        if revision.is_string() {
            break revision;
        }
        assert!(before.elapsed() < BOUND, "no hook revision: {reply}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let add_hooks = json!({"terminal_id": terminal,
        "change":{"kind":"add_hooks","revision":revision}});
    let hooks = home.join("hooks.json");
    let original = home.with_extension("original");
    fs::rename(&home, &original).unwrap();
    fs::create_dir(&home).unwrap();
    // On Windows the fakes derive the identity from the path, so the new folder is given one.
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        let id = serde_json::from_value(json!("fixture-replacement")).unwrap();
        fixture
            .machine
            .set_faults(|faults| faults.paths.file_id_override = Some((home.clone(), id)));
    }
    // Neither folder has a hooks.json, so the reviewed revision itself still matches.
    let refused = fixture.read("dialogue.configure_codex", add_hooks.clone());
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    assert_eq!(refused["error"]["details"]["state"], "codex_setup_changed");
    assert!(!hooks.exists());

    // The same request passes in the account's own folder.
    fs::remove_dir(&home).unwrap();
    fs::rename(&original, &home).unwrap();
    fixture
        .machine
        .set_faults(|faults| faults.paths.file_id_override = None);
    let added = ok(fixture.read("dialogue.configure_codex", add_hooks));
    assert_eq!(added["state"], "approval_needed");
    assert!(hooks.exists());
    fixture.core.stop(&mut *fixture.connection);
}

#[test]
fn codex_role_pins_no_daemon_and_legacy_overrides() {
    let (mut fixture, home, account, result, recv) = start_fixture(Arc::default());
    let launch = recv.recv_timeout(BOUND).unwrap();
    assert_eq!(result["terminal"]["agent"]["client"], "codex");
    assert_eq!(result["terminal"]["accounts"][0]["account_id"], account);
    assert!(launch.args.contains(&"--no-daemon".into()));
    assert_eq!(
        &launch.args[launch.args.len() - 2..],
        ["--", "--fixture prompt"],
    );
    assert!(
        launch
            .args
            .windows(2)
            .any(|args| args == ["--model", "gpt-5.2"])
    );
    let overrides: Vec<toml::Value> = launch
        .args
        .windows(2)
        .filter(|pair| pair[0] == "-c")
        .map(|pair| toml::from_str(&pair[1]).unwrap())
        .collect();
    assert_eq!(overrides.len(), 4);
    let project = result["terminal"]["cwd"].as_str().unwrap();
    let trust = overrides[0]["projects"].as_table().unwrap();
    let key = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        project.to_ascii_lowercase()
    } else {
        project.to_owned()
    };
    assert_eq!(trust.len(), 1);
    assert_eq!(trust[&key]["trust_level"].as_str(), Some("trusted"));
    // What every role is told, whatever the person's own config says.
    let told = overrides[1]["developer_instructions"].as_str().unwrap();
    let rules = told
        .strip_prefix("Answer the user in English.\n\n")
        .expect("ADE answer language before the role rules");
    assert!(rules.starts_with("Do all that was asked, "), "{told}");
    assert_eq!(overrides[3]["model_reasoning_effort"].as_str(), Some("low"));
    let notify = overrides[2]["notify"].as_array().unwrap();
    assert_eq!(
        fs::read_to_string(home.join("config.toml")).unwrap(),
        "notify = ['fixture program', 'two words']\n"
    );
    assert_eq!(notify[1].as_str(), Some("--ade-hook"));
    assert_eq!(notify[2].as_str(), Some("codex_notify"));
    assert_eq!(notify[3].as_str(), Some("fixture program"));
    assert_eq!(notify[4].as_str(), Some("two words"));
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(home.as_os_str())
    );
    assert_eq!(
        launch
            .env
            .get(OsStr::new("ADE_TERMINAL_ID"))
            .and_then(OsStr::to_str),
        result["terminal"]["id"].as_str(),
    );
    assert_eq!(
        launch.env.get(OsStr::new("ADE_GENERATION")),
        Some(OsStr::new("1"))
    );
    for name in ["CODEX_API_KEY", "CODEX_ACCESS_TOKEN"] {
        assert!(
            launch.env.get(OsStr::new(name)).is_none(),
            "{name} was inherited"
        );
    }
    fixture.core.stop(&mut *fixture.connection);
}

#[test]
fn codex_stop_ends_the_mid_turn_process_tree() {
    let (mut fixture, _, _, started, recv) = start_fixture(Arc::default());
    let launch = recv.recv_timeout(BOUND).unwrap();
    for pid in [launch.pid, launch.child] {
        assert!(
            fixture.machine.identity_of(pid).is_some(),
            "fixture was not running"
        );
    }
    let stopped = ok(fixture.write("agent.stop", target(&started)));
    assert_eq!(stopped["terminal"]["agent"]["state"], "ended");
    assert_eq!(stopped["terminal"]["survivors"], "none");
    for pid in [launch.pid, launch.child] {
        assert!(
            fixture.machine.identity_of(pid).is_none(),
            "process {pid} survived"
        );
    }
    let again = ok(fixture.relaunch(&stopped, "new", json!({})));
    fixture.assert_identity(&started, &again);
    assert_eq!(again["terminal"]["generation"], 2);
    assert_eq!(again["role"]["model"], "gpt-5.2");
    let stopped_again = ok(fixture.write("agent.stop", target(&again)));
    let claude = fixture.account();
    let replacement = ok(fixture.relaunch(
        &stopped_again,
        "new",
        json!({"client":"claude_code","account_id":claude}),
    ));
    fixture.assert_identity(&started, &replacement);
    assert_eq!(replacement["terminal"]["generation"], 3);
    assert!(replacement["role"]["model"].is_null());
    assert!(replacement["role"]["effort"].is_null());
    let exited = ok(fixture.write("agent.stop", target(&replacement)));
    assert_eq!(
        exited["terminal"]["agent"]["session"]["client"],
        "claude_code"
    );
    fixture.core.stop(&mut *fixture.connection);
}

#[test]
fn codex_turn_notifications_open_an_episode_without_binding_or_charging_a_role() {
    let reports = Arc::new(Reports::default());
    let (mut fixture, home, _, started, recv) = start_fixture(reports.clone());
    let _running = recv.recv_timeout(BOUND).unwrap();
    let session_dir = home.join("sessions/2026/12/10");
    fs::create_dir_all(&session_dir).unwrap();
    let cwd = started["terminal"]["cwd"].as_str().unwrap();
    let id = started["terminal"]["id"].as_str().unwrap();
    let platform = fixture.machine.another_instance();
    let mut env = Environment::new();
    env.set("CODEX_HOME", &home);
    let ordinary = platform
        .processes
        .spawn_piped(
            &LaunchSpec {
                program: fixture.bin.join("codex"),
                args: vec![],
                cwd: cwd.into(),
                env,
                tag: "ordinary-codex".into(),
                sandbox: None,
            },
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: false,
            },
        )
        .unwrap();
    let alongside = recv.recv_timeout(BOUND).unwrap();
    assert!(alongside.env.get(OsStr::new("ADE_TERMINAL_ID")).is_none());
    assert_eq!(
        alongside.env.get(OsStr::new("CODEX_HOME")),
        Some(home.as_os_str())
    );
    let observation: Value = serde_json::from_str(NOTIFY).unwrap();
    let template = "00000000-0000-7000-8000-000000000009";
    for (index, candidate) in [
        "00000000-0000-7000-8000-000000000021",
        "00000000-0000-7000-8000-000000000022",
    ]
    .into_iter()
    .enumerate()
    {
        let material = ROLLOUT.replace(template, candidate);
        let mut lines = material.lines();
        let mut meta: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        meta["payload"]["cwd"] = json!(cwd);
        meta["payload"]["source"] = json!("cli");
        fs::write(
            session_dir.join(format!("rollout-2026-12-10T10-00-00-{candidate}.jsonl")),
            format!("{meta}\n{}\n", lines.collect::<Vec<_>>().join("\n")),
        )
        .unwrap();
        let mut payload = observation["body"].clone();
        payload["thread-id"] = json!(candidate);
        payload["cwd"] = json!(cwd);
        fixture.core.write(
            &mut *fixture.connection,
            &json!({"t":"ntf","op":"adapter.report","args":{
                "terminal_id":id,"generation":1,"source":"codex_notify","event":null,"payload":payload,
                "truncated":false,"payload_bytes":payload.to_string().len()
            }}),
        );
        let deadline = Instant::now() + BOUND;
        loop {
            let events = reports.0.lock().unwrap();
            if let Some((tag, marker)) = events
                .iter()
                .filter(|(_, marker)| marker.starts_with("adapter.report."))
                .nth(index)
            {
                assert_eq!((tag.as_str(), *marker), (id, "adapter.report.accepted"));
                assert_eq!(
                    events
                        .iter()
                        .filter(
                            |(tag, marker)| tag == id && *marker == "notifications.episode_started"
                        )
                        .count(),
                    1,
                    "the first completion opens one episode and the next does not reopen it",
                );
                break;
            }
            drop(events);
            assert!(Instant::now() < deadline, "no outcome for Codex notify");
            std::thread::sleep(Duration::from_millis(10));
        }
        let tab = loop {
            let tab = fixture.listed().remove(0);
            if tab["agent"]["state"] != "starting" {
                break tab;
            }
            assert!(Instant::now() < deadline, "role did not leave starting");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(tab["agent"]["state"], "unknown");
        assert_eq!(tab["agent"]["session"]["verification"], "pending");
        assert!(tab["agent"]["session"]["id"].is_null());
        assert!(tab["agent"]["usage"].is_null());
    }
    let stopped = ok(fixture.write("agent.stop", target(&started)));
    assert!(fixture.machine.identity_of(alongside.pid).is_some());
    ordinary
        .tree
        .stop(Signal::Terminate, Duration::ZERO)
        .unwrap();
    assert_eq!(
        failed(
            fixture.relaunch(&stopped, "resume", json!({})),
            "not_resumable",
            false
        )["reason"],
        "pending",
    );
    let usage = ok(fixture.read("agent.usage", json!({"from":"2026-12-10T00:00:00.000Z"})));
    assert_eq!(usage["buckets"], json!([]));
    let db = fixture.db();
    for table in ["usage_records", "adapter_cursors"] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    fixture.core.stop(&mut *fixture.connection);
}

#[test]
fn codex_rollout_preserves_the_pinned_serialized_event_and_usage_records() {
    let records: Vec<Value> = ROLLOUT
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let metadata = &records[0]["payload"];
    assert_eq!(metadata["cli_version"], "0.175.0");
    let mut events = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut totals = [0; 5];
    for record in &records[1..] {
        let payload = &record["payload"];
        match record["type"].as_str().unwrap() {
            "event_msg" => {
                let tag = payload["type"].as_str().unwrap();
                events.push(tag);
                if let Some(kind) = payload["rate_limits"]["rate_limit_reached_type"].as_str() {
                    assert_eq!(kind, "rate_limit_reached");
                    assert_eq!(payload["rate_limits"]["primary"]["used_percent"], 100.0);
                    assert_eq!(payload["rate_limits"]["primary"]["resets_at"], 1797000000);
                    events.push(kind);
                }
            }
            "token_usage_record" => {
                assert_eq!(payload["thread_id"], metadata["id"]);
                if seen.insert(payload["response_id"].as_str().unwrap()) {
                    let usage = &payload["usage"];
                    let cached = usage["cached_input_tokens"].as_u64().unwrap();
                    totals[0] += usage["input_tokens"].as_u64().unwrap() - cached;
                    totals[1] += cached;
                    totals[2] += usage["cache_write_input_tokens"].as_u64().unwrap();
                    totals[3] += usage["output_tokens"].as_u64().unwrap();
                    totals[4] += usage["reasoning_output_tokens"].as_u64().unwrap();
                }
            }
            other => panic!("unexpected rollout row {other}"),
        }
    }
    assert_eq!(
        events,
        [
            "task_started",
            "token_count",
            "task_complete",
            "task_started",
            "turn_aborted",
            "task_started",
            "token_count",
            "rate_limit_reached",
            "task_complete",
            "task_started",
            "token_count",
            "task_complete",
        ],
    );
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        ["response-1", "response-4"]
    );
    assert_eq!(totals, [36, 10, 0, 14, 4]);
}

#[test]
fn codex_notify_chains_with_missing_generation_and_invalid_payload() {
    if std::env::consts::OS != "linux" {
        ade_platform::fixture_fs::left_out("the existing fixture is qualified only on Linux");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let observation: Value = serde_json::from_str(NOTIFY).unwrap();
    let terminal = observation["terminal"].as_str().unwrap();
    let generation = observation["generation"].as_str().unwrap();
    assert_eq!(terminal, "00000000-0000-7000-8000-000000000001");
    assert_eq!(generation, "7");
    assert_eq!(observation["body"]["type"], "agent-turn-complete");
    let valid = observation["body"].to_string();
    let path = root.path().join("notified");
    for (input, terminal_id, n) in [
        (valid.as_str(), Some(terminal), None),
        (valid.as_str(), None, Some(generation)),
        ("not JSON", Some(terminal), Some(generation)),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ade-core"));
        command
            .args([
                "--ade-hook",
                "codex_notify",
                "/bin/sh",
                "-c",
                "printf %s \"$2\" > \"$1\"",
                "notify",
            ])
            .arg(&path)
            .arg(input)
            .env_clear();
        if let Some(terminal_id) = terminal_id {
            command.env("ADE_TERMINAL_ID", terminal_id);
        }
        if let Some(n) = n {
            command.env("ADE_GENERATION", n);
        }
        assert!(command.status().unwrap().success());
        let deadline = Instant::now() + BOUND;
        loop {
            if fs::read_to_string(&path).is_ok_and(|written| written == input) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "owner notifier did not receive the payload"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        fs::remove_file(&path).unwrap();
    }
}

#[test]
fn a_codex_move_is_refused_without_a_verified_binding() {
    let (mut fixture, _home, account, result, _recv) = start_fixture(Arc::default());
    let reply = fixture.write(
        "account.move",
        json!({
            "terminal_id":result["terminal"]["id"],
            "expect_generation":result["terminal"]["generation"],
            "to_account_id":Uuid::now_v7(),
        }),
    );
    let details = failed(reply, "move_not_supported", false);
    assert_eq!(details["reason"], "no_session_id");
    // The tab still runs on its account and nothing was recorded.
    let listed = fixture.listed();
    assert_eq!(listed[0]["state"], "running");
    assert_eq!(listed[0]["accounts"][0]["account_id"], account);
    let moves: i64 = fixture
        .db()
        .query_row("SELECT COUNT(*) FROM account_moves", [], |row| row.get(0))
        .unwrap();
    assert_eq!(moves, 0);
}

#[test]
fn codex_notify_confirms_the_launch_and_turn_without_proving_rest() {
    let reports = Arc::<Reports>::default();
    let (mut fixture, _, _, started, recv) = start_fixture(reports.clone());
    let _launch = recv.recv_timeout(BOUND).unwrap();
    super::wait::enable_control(&mut fixture);
    let roles = ok(fixture.read("role.list", json!({})));
    assert_eq!(
        roles["roles"][0]["control"]["launch"]["state"],
        "unverified"
    );
    assert_eq!(
        roles["roles"][0]["control"]["launch"]["reason"],
        "no_source"
    );
    let watch = json!([{"terminal_id":started["terminal"]["id"]}]);
    let result = fixture.read(
        "terminal.wait",
        json!({"watch":watch, "until":["at_rest"], "wait_ms":0}),
    );
    assert_eq!(result["error"]["code"], "unsupported");
    assert_eq!(result["error"]["details"]["what"], "at_rest");

    for thread in [None, Some(json!(null)), Some(json!(7)), Some(json!(""))] {
        let mut payload = json!({"type":"agent-turn-complete"});
        if let Some(thread) = thread {
            payload["thread-id"] = thread;
        }
        notify_turn(&mut fixture, &started["terminal"], payload);
        let observed = ok(fixture.read(
            "terminal.wait",
            json!({"watch":watch, "until":["brief_running","turn_ended"], "wait_ms":0}),
        ));
        assert_eq!(observed["met"], json!([]), "{observed}");
        assert!(observed["tabs"][0]["at_rest"].is_null());
    }
    assert_eq!(
        reports
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(
                |(tag, stage)| tag == started["terminal"]["id"].as_str().unwrap()
                    && *stage == "adapter.report.accepted"
            )
            .count(),
        4
    );
    assert!(!reports.0.lock().unwrap().iter().any(|(_, stage)| matches!(
        *stage,
        "notifications.episode_started" | "notifications.report_consumed"
    )));

    let recording: Value = serde_json::from_str(NOTIFY).unwrap();
    notify_turn(
        &mut fixture,
        &started["terminal"],
        recording["body"].clone(),
    );
    let confirmed = ok(fixture.read(
        "terminal.wait",
        json!({"watch":watch, "until":["brief_running"], "wait_ms":1000}),
    ));
    assert_eq!(confirmed["met"][0]["condition"], "brief_running");
    assert_eq!(
        confirmed["tabs"][0]["launch"]["evidence"],
        "agent-turn-complete"
    );
    assert!(confirmed["tabs"][0]["at_rest"].is_null());
    let ended = ok(fixture.read(
        "terminal.wait",
        json!({"watch":watch, "until":["turn_ended"], "wait_ms":0}),
    ));
    assert_eq!(ended["met"][0]["condition"], "turn_ended");
    assert!(reports.0.lock().unwrap().iter().any(|(tag, stage)| {
        tag == started["terminal"]["id"].as_str().unwrap()
            && *stage == "notifications.report_consumed"
    }));

    let mut connection = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "window_close"]);
    fixture.core.write(&mut *connection, &greeting);
    assert_eq!(
        fixture.core.read(&mut *connection)["features"],
        greeting["features"]
    );
    fixture.connection = connection;
    let close = ok(fixture.write("core.prepare_window_close", json!({})));
    assert_eq!(close["failures"], json!([]), "{close}");
    assert_eq!(close["stopped"][0]["role_id"], started["role"]["id"]);
    assert_eq!(close["stopped"][0]["interrupted"], false);
}

fn notify_turn(fixture: &mut Fixture, terminal: &Value, payload: Value) {
    fixture.core.write(
        &mut *fixture.connection,
        &json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":terminal["id"],"generation":terminal["generation"],"source":"codex_notify",
            "event":null,"payload":payload,"truncated":false,"payload_bytes":payload.to_string().len()
        }}),
    );
}

#[test]
fn a_codex_completion_for_an_ended_generation_cannot_confirm_its_replacement() {
    let reports = Arc::<Reports>::default();
    let (mut fixture, _, _, started, recv) = start_fixture(reports.clone());
    let _first = recv.recv_timeout(BOUND).unwrap();
    super::wait::enable_control(&mut fixture);
    let stopped = ok(fixture.write("agent.stop", target(&started)));
    let next = ok(fixture.relaunch(&stopped, "new", json!({"prompt":"Replacement brief"})));
    let _second = recv.recv_timeout(BOUND).unwrap();
    fixture.assert_identity(&started, &next);
    assert_eq!(next["terminal"]["generation"], 2);

    let payload = json!({"type":"agent-turn-complete","thread-id":"shared-thread"});
    notify_turn(&mut fixture, &started["terminal"], payload.clone());
    let watch = json!([{"terminal_id":next["terminal"]["id"],"generation":2}]);
    let probe = json!({"watch":watch,"until":["brief_running","turn_ended"],"wait_ms":0});
    let observed = ok(fixture.read("terminal.wait", probe.clone()));
    assert_eq!(observed["met"], json!([]), "{observed}");
    assert!(reports.0.lock().unwrap().iter().any(|(tag, stage)| {
        tag == next["terminal"]["id"].as_str().unwrap()
            && *stage == "adapter.report.refused.foreign_generation"
    }));

    notify_turn(&mut fixture, &next["terminal"], payload);
    let observed = ok(fixture.read("terminal.wait", probe));
    assert_eq!(observed["met"].as_array().unwrap().len(), 2, "{observed}");
}
