use super::*;

fn id(suffix: u8) -> Uuid {
    Uuid::from_u128(0x00000000000040008000000000000000 | u128::from(suffix))
}

fn fixture(root: &Path) -> (Runtime, Receiver<Value>, SyncSender<Value>) {
    let (platform, _) = ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(
        root.canonicalize().unwrap(),
    ))
    .unwrap();
    let (send, output) = mpsc::sync_channel(8);
    let (input, receive) = mpsc::sync_channel(8);
    let runtime = Runtime {
        paths: platform.paths,
        path: root.join("queue.json"),
        queue: Queue::default(),
        session: id(9).to_string(),
        init: "init".into(),
        deadline: Instant::now() + Duration::from_secs(1),
        transport: TransportState {
            ready: true,
            ..Default::default()
        },
        send,
        receive,
    };
    (runtime, output, input)
}

fn submit(id: Uuid, text: &str) -> DialogueTurnAction {
    DialogueTurnAction::Submit {
        id,
        text: text.into(),
    }
}

#[test]
fn admission_preserves_fifo_and_retries_the_same_receipt() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    runtime.action(&submit(id(1), "first\nline")).unwrap();
    runtime.action(&submit(id(2), "second")).unwrap();
    runtime.action(&submit(id(1), "first\nline")).unwrap();
    assert!(runtime.action(&submit(id(1), "changed")).is_err());
    runtime.tick(None, false).unwrap();
    let written = output.try_recv().unwrap();
    assert_eq!(written["uuid"], id(1).to_string());
    assert_eq!(written["message"]["content"], "first\nline");
    assert_eq!(
        Queue::load(&runtime.path).unwrap().0[0].view.state,
        State::Submitting
    );
    runtime
        .frame(&json!({
            "type":"user", "uuid":id(1), "session_id":id(9), "isReplay":true,
        }))
        .unwrap();
    runtime.frame(&json!({
        "type":"control_request", "request_id":"approval",
        "request":{"subtype":"can_use_tool", "tool_name":"Read", "input":{"file_path":"notes.md"}}
    })).unwrap();
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
    runtime
        .action(&DialogueTurnAction::Decide {
            request_id: "approval".into(),
            allow: true,
        })
        .unwrap();
    assert_eq!(
        output.try_recv().unwrap()["response"]["response"]["behavior"],
        "allow"
    );
    runtime
        .frame(&json!({
            "type":"result", "session_id":id(9), "subtype":"success", "user_message_uuid":id(2),
        }))
        .unwrap();
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
    for origin in [Value::Null, json!({"kind":"task-notification"})] {
        runtime
            .frame(&json!({
                "type": "result", "session_id": id(9), "subtype": "success", "origin": origin,
            }))
            .unwrap();
        runtime.tick(None, false).unwrap();
        assert_eq!(
            runtime.queue.view(None, true).current.unwrap().state,
            State::Running
        );
        assert!(output.try_recv().is_err());
    }
    runtime
        .frame(&json!({
            "type":"result", "session_id":id(9), "subtype":"success", "user_message_uuid":id(1),
        }))
        .unwrap();
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
}

#[test]
fn a_failed_piped_spawn_never_adds_its_prompt_to_the_resume_queue() {
    use ade_platform::fake::{Event, FakeConfig, platform};

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let (platform, machine) = platform(FakeConfig::new(&root)).unwrap();
    let path = root.join("queue.json");
    let mut prior = Queue::default();
    prior.0.push(Turn::new(id(1), "previously queued", false));
    prior.save(platform.paths.as_ref(), &path).unwrap();
    let spec = LaunchSpec {
        program: root.join("claude-recording"),
        args: FLAGS.iter().map(|arg| (*arg).into()).collect(),
        cwd: root,
        env: ade_platform::Environment::new(),
        tag: "managed-recording".into(),
        sandbox: None,
    };
    let size = PtySize::new(80, 24, 0, 0).unwrap();
    let spawn = |prompt| {
        Runtime::spawn(
            &platform,
            &spec,
            size,
            id(9).to_string(),
            path.clone(),
            Queue::load(&path).unwrap(),
            prompt,
        )
    };
    assert!(spawn(Some("dispatch whose spawn failed")).is_err());
    assert_eq!(Queue::load(&path).unwrap().queued(), 1);

    let (observed, pipe) = mpsc::sync_channel(1);
    machine.register_program(
        &spec.program,
        Arc::new(move |ctx, args| {
            assert_eq!(ctx.terminal_size(), None);
            assert!(args.iter().map(String::as_str).eq(FLAGS.iter().copied()));
            let mut input = Vec::new();
            while !input.ends_with(b"\n") {
                match ctx.next_event(true, Duration::from_secs(2)).unwrap() {
                    Event::Input(bytes) => input.extend(bytes),
                    event => panic!("expected structured stdin, saw {event:?}"),
                }
            }
            observed
                .send(serde_json::from_slice::<Value>(&input).unwrap())
                .unwrap();
        }),
    );
    let (mut child, runtime) = spawn(None).unwrap();
    assert!(matches!(
        child.input.write(b"partial draft\n", Duration::ZERO),
        Err(PlatformError::Closed { .. })
    ));
    let initialized = pipe.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(initialized["request"]["subtype"], "initialize");
    assert_eq!(runtime.queue.0.len(), 1);
    assert_eq!(
        runtime.queue.0[0].text.as_deref(),
        Some("previously queued")
    );
}

#[test]
fn new_and_resumed_managed_launches_remove_the_prompt_from_argv() {
    use crate::{
        agents::claude::{LaunchAccount, LaunchPlan, LaunchRequest},
        wire::{
            accounts::{AccountKind, ResolvedBy},
            agents::{AccountClient, AdapterNote, AdapterSession, AdapterVerification},
        },
    };

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let account = LaunchAccount {
        account_id: "fixture-account".into(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::Subscription,
        program: root.join("claude"),
        home: Some(root.join("home")),
        client_version: Some("2.1.345".into()),
    };
    let resumed = AdapterSession {
        client: AccountClient::ClaudeCode,
        id: Some(id(9).to_string()),
        bound_by: None,
        verification: AdapterVerification::Verified,
        resumable: true,
        bound_at: None,
    };
    let prompt = "A launch brief that belongs in the structured queue";
    for resume in [None, Some(&resumed)] {
        let mut plan = LaunchPlan::build(
            LaunchRequest {
                terminal_id: "01a254bc-f780-7006-8006-5eed00000006",
                role_id: "01a254bc-f780-7009-8009-5eed00000009",
                generation: 1,
                cwd: &root,
                owner_home: &root,
                account: &account,
                resume,
                model: None,
                effort: None,
                prompt: Some(prompt),
                title: "Managed role",
                forwarder: &root.join("ade-core"),
                generation_dir: &root.join("generation"),
            },
            ade_platform::Environment::new(),
            0,
        )
        .unwrap();
        assert_eq!(plan.spec.args.last().unwrap(), std::ffi::OsStr::new(prompt));
        plan.use_managed_dialogue(Some(prompt)).unwrap();
        assert_eq!(plan.managed_prompt.as_deref(), Some(prompt));
        assert_eq!(
            plan.spec.env.get(std::ffi::OsStr::new(
                "CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS"
            )),
            Some(std::ffi::OsStr::new("1"))
        );
        assert!(
            plan.recorded["env_names"]
                .as_array()
                .unwrap()
                .iter()
                .any(|name| name == "CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS")
        );
        assert!(
            plan.generation
                .binding
                .notes
                .contains(&AdapterNote::ManagedDialogue)
        );
        assert!(
            plan.spec
                .args
                .iter()
                .all(|arg| arg != std::ffi::OsStr::new(prompt))
        );
        assert!(plan.spec.args.iter().any(|arg| arg == "--input-format"));
        assert!(
            !plan.recorded["args"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg == "<prompt>")
        );
    }
}

#[test]
fn mail_waits_for_a_free_queue_and_uses_the_same_structured_transport() {
    let scratch = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(scratch.path());
    let mail = Uuid::now_v7();
    runtime.tick(Some(mail), true).unwrap();
    assert!(output.try_recv().is_err());
    assert!(runtime.noticed().is_empty());

    runtime.action(&submit(id(1), "owner turn")).unwrap();
    runtime.tick(Some(mail), false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(1).to_string());
    runtime.tick(Some(mail), false).unwrap();
    assert!(output.try_recv().is_err());
    assert!(runtime.noticed().is_empty());

    runtime
        .frame(&json!({
            "type": "result", "subtype": "success", "session_id": id(9),
            "user_message_uuids": [id(1)],
        }))
        .unwrap();
    runtime.tick(Some(mail), false).unwrap();
    let notice = output.try_recv().unwrap();
    assert_eq!(notice["type"], "user");
    assert_eq!(notice["uuid"], mail.to_string());
    assert_eq!(notice["message"]["content"], MAIL_PROMPT);
    assert_eq!(runtime.noticed(), vec![mail.to_string()]);
}

#[test]
fn replays_recorded_claude_approval_results_resume_and_transcript() {
    const SESSION: &str = "603c3fbe-00b9-4f37-b4bd-6adae69ced0c";
    const NEW: &[&str] = &[
        "1f799c76-62a4-4bdf-8005-2d18e62a4b06",
        "1f799c76-62a4-4bdf-8005-2d18e62a4b08",
    ];
    const RESUMED: &[&str] = &["1f799c76-62a4-4bdf-8005-2d18e62a4b07"];
    let records: Vec<Value> = include_str!("../../tests/fixtures/claude/managed-stream.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let transcript = include_str!("../../tests/fixtures/claude/managed-transcript.jsonl");
    let scratch = tempfile::tempdir().unwrap();

    for (phase, prompts) in [("new", NEW), ("resume", RESUMED)] {
        let (mut runtime, output, _frames) = fixture(scratch.path());
        runtime.queue = Queue::load(&runtime.path).unwrap();
        runtime.session = SESSION.into();
        runtime.init = format!("init-{phase}");
        runtime.transport = TransportState::default();
        for prompt in prompts {
            runtime
                .action(&submit(Uuid::parse_str(prompt).unwrap(), "recording"))
                .unwrap();
        }
        let mut sent = Vec::new();
        let mut approvals = 0;
        for record in records.iter().filter(|record| record["recording"] == phase) {
            let frame = &record["frame"];
            runtime.frame(frame).unwrap();
            if let Some(approval) = runtime.transport.approvals.front() {
                assert_eq!(approval.tool, "Bash");
                let request_id = approval.id.clone();
                runtime
                    .action(&DialogueTurnAction::Decide {
                        request_id,
                        allow: false,
                    })
                    .unwrap();
                let response = output.try_recv().unwrap();
                assert_eq!(response["response"]["response"]["behavior"], "deny");
                approvals += 1;
            }
            runtime.tick(None, false).unwrap();
            for message in output.try_iter() {
                assert_eq!(message["type"], "user");
                sent.push(message["uuid"].as_str().unwrap().to_owned());
            }
        }
        assert!(sent.iter().map(String::as_str).eq(prompts.iter().copied()));
        assert_eq!(approvals, usize::from(phase == "new"));
        assert!(runtime.idle());
        assert!(
            runtime
                .queue
                .0
                .iter()
                .all(|turn| turn.view.state == State::Complete)
        );
    }

    let path = scratch.path().join("transcript.jsonl");
    fs::write(&path, transcript).unwrap();
    let mut queue = Queue::default();
    let mut turn = Turn::new(Uuid::parse_str(NEW[0]).unwrap(), "recording", false);
    turn.view.state = State::Submitting;
    queue.0.push(turn);
    queue.recover(Some(&path));
    assert_eq!(queue.0[0].view.state, State::Interrupted);
    let mut generation = None;
    let mut generation_number = 0;
    let mut stops = 0;
    for hook in records.iter().filter_map(|record| record.get("hook")) {
        use crate::agents::claude::{Generation, LaunchedGeneration};
        use crate::wire::agents::{AdapterState, AdapterVerification, ReportArgs};

        let event = hook["hook_event_name"].as_str().unwrap();
        if event == "SessionStart" {
            generation_number += 1;
            let mode = if generation_number == 1 {
                "new"
            } else {
                "resume"
            };
            generation = Some(Generation::launched(LaunchedGeneration {
                binding: serde_json::from_value(json!({
                    "role_id": "01a254bc-f780-7009-8009-5eed00000009",
                    "client": "claude_code", "session_mode": mode,
                    "session": {"client": "claude_code", "id": SESSION,
                                "verification": "pending", "resumable": false},
                    "state": "starting", "state_since": "2026-12-16T00:00:00Z",
                    "notes": ["managed_dialogue"],
                }))
                .unwrap(),
                generation: generation_number,
                home: scratch.path().to_owned(),
                previous: None,
                prompt_passed: false,
                reports_enabled: true,
            }));
        }
        let report: ReportArgs = serde_json::from_value(json!({
            "terminal_id": "01a254bc-f780-7006-8006-5eed00000006",
            "generation": generation_number,
            "source": "claude_hook", "event": event, "payload": hook,
            "truncated": false, "payload_bytes": hook.to_string().len(),
        }))
        .unwrap();
        let generation = generation.as_mut().unwrap();
        generation.report(&report, 1);
        assert_eq!(
            generation.binding.session.verification,
            AdapterVerification::Verified
        );
        if event == "Stop" {
            assert_eq!(generation.binding.state, AdapterState::WaitingInput);
            stops += 1;
        }
    }
    assert_eq!((generation_number, stops), (2, 3));
}

#[test]
fn permission_follows_the_requests_and_not_the_hooks() {
    use crate::agents::claude::{Generation, LaunchedGeneration};
    use crate::wire::agents::{AdapterState, ReportArgs};

    let root = tempfile::tempdir().unwrap();
    let (mut runtime, _output, _frames) = fixture(root.path());
    let mut role = Generation::launched(LaunchedGeneration {
        binding: serde_json::from_value(json!({
            "role_id": "01a254bc-f780-7009-8009-5eed00000009",
            "client": "claude_code", "session_mode": "new",
            "session": {"client": "claude_code", "id": id(9),
                        "verification": "pending", "resumable": false},
            "state": "starting", "state_since": "2026-12-16T00:00:00Z",
            "notes": ["managed_dialogue"],
        }))
        .unwrap(),
        generation: 1,
        home: root.path().to_owned(),
        previous: None,
        prompt_passed: false,
        reports_enabled: true,
    });
    let hook = |role: &mut Generation, event: &str| {
        let report: ReportArgs = serde_json::from_value(json!({
            "terminal_id": "01a254bc-f780-7006-8006-5eed00000006", "generation": 1,
            "source": "claude_hook", "event": event, "truncated": false, "payload_bytes": 2,
            "payload": {"hook_event_name": event, "session_id": id(9), "source": "startup"},
        }))
        .unwrap();
        role.report(&report, 1);
    };
    let ask = |runtime: &mut Runtime, request: &str| {
        runtime
            .frame(&json!({
                "type":"control_request", "request_id":request,
                "request":{"subtype":"can_use_tool", "tool_name":"Bash", "input":{}}
            }))
            .unwrap();
    };
    let decide = |runtime: &mut Runtime, request: &str, allow: bool| {
        runtime
            .action(&DialogueTurnAction::Decide {
                request_id: request.into(),
                allow,
            })
            .unwrap();
    };
    let look = |runtime: &mut Runtime, role: &mut Generation| {
        let permission = runtime.permission();
        if let Some(permission) = permission {
            role.permission(permission, 1);
        }
        (permission, role.binding.state)
    };

    hook(&mut role, "SessionStart");
    hook(&mut role, "UserPromptSubmit");
    assert_eq!(look(&mut runtime, &mut role), (None, AdapterState::Running));
    // The hook is a moment ahead of the request.
    hook(&mut role, "PermissionRequest");
    let waiting = AdapterState::WaitingApproval;
    assert_eq!(look(&mut runtime, &mut role), (None, waiting));
    ask(&mut runtime, "first");
    ask(&mut runtime, "second");
    assert_eq!(
        look(&mut runtime, &mut role),
        (Some(Permission::Asked), waiting)
    );
    assert_eq!(
        look(&mut runtime, &mut role),
        (Some(Permission::Waits), waiting)
    );
    // The first tool has run, and the second request still waits.
    decide(&mut runtime, "first", true);
    hook(&mut role, "PostToolUse");
    assert_eq!(role.binding.state, AdapterState::Running);
    assert_eq!(
        look(&mut runtime, &mut role),
        (Some(Permission::Asked), waiting)
    );
    // A denial brings no hook.
    decide(&mut runtime, "second", false);
    assert_eq!(
        look(&mut runtime, &mut role),
        (Some(Permission::Settled), AdapterState::Running)
    );
    assert_eq!(look(&mut runtime, &mut role), (None, AdapterState::Running));
}

#[test]
fn uncertain_vendor_write_holds_the_queue_until_reconciled() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    runtime.action(&submit(id(1), "first")).unwrap();
    runtime.action(&submit(id(2), "second")).unwrap();
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(1).to_string());

    let mut recovered = Queue::load(&runtime.path).unwrap();
    recovered.recover(None);
    assert_eq!(recovered.0[0].view.state, State::Unknown);
    runtime.queue = recovered;
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());

    let transcript = root.path().join("transcript.jsonl");
    fs::write(
        &transcript,
        format!("{}\n", json!({"type":"user", "uuid":id(1)})),
    )
    .unwrap();
    runtime.queue.recover(Some(&transcript));
    assert_eq!(runtime.queue.0[0].view.state, State::Interrupted);
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
}
