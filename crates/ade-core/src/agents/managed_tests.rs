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
        heard: Arc::default(),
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
fn a_waiting_message_taken_back_is_never_sent_and_its_text_comes_again() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let take = |id| DialogueTurnAction::Withdraw { id };
    let long = "\u{44f}".repeat(WAITING_BYTES);
    runtime.queue.initial("a brief", None);
    let brief = runtime.queue.0[0].view.id;
    for (n, text) in [(1, "first"), (2, "second\nline"), (3, long.as_str())] {
        runtime.action(&submit(id(n), text)).unwrap();
    }
    let view = runtime.queue.view(None, true);
    assert_eq!(view.queued, 4);
    let waiting: Vec<_> = view
        .waiting
        .iter()
        .map(|turn| (turn.id, turn.text.as_str(), turn.cut))
        .collect();
    assert_eq!(
        waiting,
        [
            (id(1), "first", false),
            (id(2), "second\nline", false),
            (id(3), &long[..WAITING_BYTES], true),
        ]
    );
    let refused = runtime.action(&take(brief)).err().unwrap();
    assert_eq!(refused.details["reason"], "turn_changed");

    let turn = runtime.action(&take(id(2))).unwrap().withdrawn.unwrap();
    assert_eq!((turn.id, turn.text.as_str()), (id(2), "second\nline"));
    // The next start of the core reads the queue without the message.
    runtime.queue = Queue::load(&runtime.path).unwrap();
    assert_eq!(runtime.queue.view(None, true).waiting.len(), 2);
    assert!(runtime.queue.view(None, true).current.is_none());
    // The window that lost the answer gets the text again, and a late repeat of the send adds
    // nothing.
    let turn = runtime.action(&take(id(2))).unwrap().withdrawn.unwrap();
    assert_eq!(turn.text, "second\nline");
    runtime.action(&submit(id(2), "second\nline")).unwrap();
    assert_eq!(runtime.queue.queued(), 3);

    for sent in [brief, id(1), id(3)] {
        runtime.tick(None, false).unwrap();
        assert_eq!(output.try_recv().unwrap()["uuid"], sent.to_string());
        let refused = runtime.action(&take(sent)).err().unwrap();
        assert_eq!(refused.details["reason"], "turn_changed");
        runtime
            .frame(&json!({
                "type":"result", "session_id":id(9), "subtype":"success", "user_message_uuid":sent,
            }))
            .unwrap();
    }
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
    assert_eq!(runtime.queue.view(None, true).queued, 0);
}

#[test]
fn old_files_keep_only_the_persons_waiting_rows_available_across_sessions() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let old = root.path().join(format!("{}.json", id(8)));
    let mut original = Queue::default();
    original.initial("brief", None);
    original.0.push(Turn::new(id(1), "first", false));
    original.0.push(Turn::new(id(2), "second", false));
    original.0.push(Turn::new(id(3), "mail", true));
    original.0.push(Turn::new(id(4), "already out", false));
    original.0.last_mut().unwrap().view.state = State::Submitting;
    fs::write(&old, serde_json::to_vec(&original).unwrap()).unwrap();

    runtime.path = root.path().join(format!("{}.json", id(9)));
    runtime.queue = Queue::open(&runtime.path).unwrap();
    let view = runtime
        .action(&DialogueTurnAction::Status { id: None })
        .unwrap();
    assert_eq!(view.queued, 0);
    assert!(view.current.is_none());
    assert_eq!(view.waiting.len(), 2);
    assert!(view.waiting.iter().all(|turn| turn.previous));
    assert_eq!(view.waiting[0].id, id(1));
    assert_eq!(view.waiting[1].id, id(2));
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());

    let send = DialogueTurnAction::SendWaiting { id: id(2) };
    runtime.action(&send).unwrap();
    assert!(old.exists());
    // The reply was lost and the core restarted before it could send the frame.
    runtime.queue = Queue::open(&runtime.path).unwrap();
    let receipt = runtime.action(&send).unwrap();
    assert_eq!(receipt.submission.unwrap().id, id(2));
    assert_eq!(receipt.queued, 1);
    assert_eq!(receipt.waiting.len(), 2);
    assert!(!receipt.waiting[1].previous);
    runtime.tick(None, false).unwrap();
    let frame = output.try_recv().unwrap();
    assert_eq!(frame["uuid"], id(2).to_string());
    assert_eq!(frame["message"]["content"], "second");
    runtime.queue = Queue::load(&runtime.path).unwrap();
    runtime.queue.recover(None);
    assert_eq!(
        runtime.action(&send).unwrap().submission.unwrap().state,
        State::Unknown
    );
    runtime
        .action(&DialogueTurnAction::Dismiss { id: id(2) })
        .unwrap();
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
    assert!(
        runtime
            .action(&DialogueTurnAction::TakeWaiting {
                id: id(2),
                claim: id(5)
            })
            .is_err()
    );
    assert_eq!(Queue::load(&old).unwrap().received(id(2), None), None);
}

#[test]
fn a_lost_take_belongs_to_the_same_press_even_after_another_take_and_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let old = root.path().join(format!("{}.json", id(8)));
    let mut original = Queue::default();
    original.0.push(Turn::new(id(1), "first\nline", false));
    original.0.push(Turn::new(id(2), "second", false));
    original.save(runtime.paths.as_ref(), &old).unwrap();
    runtime.path = root.path().join(format!("{}.json", id(9)));
    runtime.queue = Queue::open(&runtime.path).unwrap();
    let take = DialogueTurnAction::TakeWaiting {
        id: id(1),
        claim: id(3),
    };
    runtime.action(&take).unwrap();
    let other = DialogueTurnAction::TakeWaiting {
        id: id(1),
        claim: id(4),
    };
    assert!(runtime.action(&other).is_err());
    let second = DialogueTurnAction::TakeWaiting {
        id: id(2),
        claim: id(4),
    };
    assert_eq!(
        runtime.action(&second).unwrap().withdrawn.unwrap().text,
        "second"
    );
    runtime.queue = Queue::open(&runtime.path).unwrap();
    let answer = runtime.action(&take).unwrap();
    assert_eq!(answer.withdrawn.unwrap().text, "first\nline");
    assert!(answer.waiting.is_empty());
    assert!(
        runtime
            .action(&DialogueTurnAction::SendWaiting { id: id(1) })
            .is_err()
    );
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
}

#[test]
fn a_crash_between_the_two_writes_keeps_only_the_committed_copy_visible() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let old = root.path().join(format!("{}.json", id(8)));
    let mut original = Queue::default();
    original.0.push(Turn::new(id(1), "only once", false));
    original.save(runtime.paths.as_ref(), &old).unwrap();
    runtime.path = root.path().join(format!("{}.json", id(9)));
    runtime.queue = Queue::open(&runtime.path).unwrap();
    let send = DialogueTurnAction::SendWaiting { id: id(1) };
    runtime.action(&send).unwrap();
    assert!(!old.exists());
    // Restore exactly the source bytes that would still be there at the crash.
    original.save(runtime.paths.as_ref(), &old).unwrap();
    assert_eq!(Queue::load(&old).unwrap().queued(), 1);
    let third = root.path().join(format!("{}.json", id(10)));
    let later = Queue::open(&third).unwrap().view(None, false);
    assert_eq!(later.waiting.len(), 1);
    assert!(later.waiting[0].previous);
    assert_eq!(Queue::open(&old).unwrap().queued(), 0);

    runtime.queue = Queue::open(&runtime.path).unwrap();
    let receipt = runtime.action(&send).unwrap();
    assert_eq!(receipt.waiting.len(), 1);
    assert!(!receipt.waiting[0].previous);
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(1).to_string());
    runtime.queue = Queue::open(&runtime.path).unwrap();
    runtime.queue.recover(None);
    runtime
        .action(&DialogueTurnAction::Dismiss { id: id(1) })
        .unwrap();
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
    assert!(
        Queue::open(&third)
            .unwrap()
            .view(None, false)
            .waiting
            .is_empty()
    );
}

#[test]
fn damaged_previous_queue_leaves_the_other_messages_and_the_new_session_available() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let broken = root.path().join(format!("{}.json", id(7)));
    let old = root.path().join(format!("{}.json", id(8)));
    fs::write(&broken, b"[{").unwrap();
    let mut original = Queue::default();
    original.0.push(Turn::new(id(1), "still waiting", false));
    original.save(runtime.paths.as_ref(), &old).unwrap();
    runtime.path = root.path().join(format!("{}.json", id(9)));
    runtime.queue = Queue::open(&runtime.path).unwrap();
    let status = runtime.action(&submit(id(2), "fresh")).unwrap();
    assert_eq!(status.waiting.len(), 2);
    assert_eq!(status.waiting[0].text, "still waiting");
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
    assert_eq!(fs::read(&broken).unwrap(), b"[{");
    assert!(Queue::open(&broken).is_err());
}

#[test]
fn the_older_reader_can_still_read_each_sessions_array_without_the_new_fields() {
    #[derive(Deserialize)]
    struct OldTurn {
        view: ManagedTurnView,
        text: Option<String>,
        digest: [u8; 32],
        #[serde(default)]
        from: Option<TaskActor>,
        #[serde(default)]
        withdrawn: bool,
    }
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, _output, _frames) = fixture(root.path());
    let old = root.path().join(format!("{}.json", id(8)));
    let mut original = Queue::default();
    original.initial("brief", Some(TaskActor::Core));
    original.0.push(Turn::new(id(1), "send", false));
    original.0.push(Turn::new(id(2), "take", false));
    original.0.push(Turn::new(id(3), "forget", false));
    original.0.push(Turn::new(id(4), "uncertain", false));
    original.0.last_mut().unwrap().view.state = State::Submitting;
    original.save(runtime.paths.as_ref(), &old).unwrap();
    runtime.path = root.path().join(format!("{}.json", id(9)));
    runtime.queue = Queue::open(&runtime.path).unwrap();
    runtime
        .action(&DialogueTurnAction::SendWaiting { id: id(1) })
        .unwrap();
    let before = fs::read(&runtime.path).unwrap();
    runtime
        .action(&DialogueTurnAction::TakeWaiting {
            id: id(2),
            claim: id(5),
        })
        .unwrap();
    let mut outside = Queue::open(&root.path().join(format!("{}.json", id(10)))).unwrap();
    outside
        .forget_waiting(runtime.paths.as_ref(), id(3))
        .unwrap();
    assert_eq!(fs::read(&runtime.path).unwrap(), before);
    let read =
        |path: &Path| serde_json::from_slice::<Vec<OldTurn>>(&fs::read(path).unwrap()).unwrap();
    let current = read(&runtime.path);
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].view.id, id(1));
    assert_eq!(current[0].view.state, State::Queued);
    assert_eq!(current[0].text.as_deref(), Some("send"));
    assert_eq!(current[0].digest, original.0[1].digest);
    let previous = read(&old);
    assert_eq!(previous.len(), 4);
    assert_eq!(previous[0].from, Some(TaskActor::Core));
    assert!(previous[1].withdrawn);
    assert_eq!(previous[1].text.as_deref(), Some("take"));
    assert!(previous[2].withdrawn);
    assert!(previous[2].text.is_none());
    assert_eq!(previous[3].view.state, State::Submitting);
    assert_eq!(previous[3].view.id, id(4));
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

fn asks(runtime: &mut Runtime, request: &str, tool: &str, input: &Value) {
    runtime
        .frame(&json!({
            "type": "control_request", "request_id": request,
            "request": {"subtype": "can_use_tool", "tool_name": tool, "input": input}
        }))
        .unwrap();
}

fn shown(runtime: &mut Runtime) -> ManagedApprovalView {
    runtime
        .action(&DialogueTurnAction::Status { id: None })
        .unwrap()
        .approval
        .unwrap()
}

fn decide(request: &str, allow: bool) -> DialogueTurnAction {
    DialogueTurnAction::Decide {
        request_id: request.into(),
        allow,
    }
}

fn allow(request: &str, input_bytes: usize, answers: Option<Value>) -> DialogueTurnAction {
    DialogueTurnAction::Allow {
        request_id: request.into(),
        input_bytes,
        answers: answers.map(|answers| serde_json::from_value(answers).unwrap()),
    }
}

/// A `Write` whose JSON text has exactly `bytes` bytes, its text made of `letter`.
fn write_of(bytes: usize, letter: char) -> Value {
    let input = |content: String| json!({"content": content, "file_path": "notes.md"});
    let room = bytes - input(String::new()).to_string().len();
    let mut content = letter.to_string().repeat(room / letter.len_utf8());
    content.push_str(&"a".repeat(room % letter.len_utf8()));
    let input = input(content);
    assert_eq!(input.to_string().len(), bytes);
    input
}

/// Reads the waiting request as a page does.
fn read_whole(runtime: &mut Runtime, request: &str) -> (String, usize) {
    let (mut text, mut offset, mut parts) = (String::new(), 0, 0);
    loop {
        let part = runtime
            .action(&DialogueTurnAction::Input {
                request_id: request.into(),
                offset,
            })
            .unwrap()
            .input_part
            .unwrap();
        assert_eq!((part.request_id.as_str(), part.offset), (request, offset));
        assert!(part.text.len() <= PART_BYTES);
        text.push_str(&part.text);
        parts += 1;
        match part.next {
            Some(next) => offset = next,
            None => return (text, parts),
        }
    }
}

#[test]
fn a_request_within_the_shown_size_is_allowed_as_it_stands() {
    let root = tempfile::tempdir().unwrap();
    for letter in ['a', 'ж'] {
        let (mut runtime, output, _frames) = fixture(root.path());
        let input = write_of(16_384, letter);
        asks(&mut runtime, "whole", "Write", &input);
        let view = shown(&mut runtime);
        assert!(view.can_allow);
        assert_eq!(view.input, input.to_string());
        assert_eq!(view.input_bytes, Some(16_384));
        assert!(view.fields.is_none() && view.allow_after.is_none());
        runtime.action(&decide("whole", true)).unwrap();
        assert_eq!(
            output.try_recv().unwrap()["response"]["response"]["updatedInput"],
            input
        );
    }
}

#[test]
fn a_larger_request_is_allowed_only_by_a_reader_that_holds_all_of_it() {
    let root = tempfile::tempdir().unwrap();
    // One byte over; as many Cyrillic characters as the limit has bytes; the last size kept.
    for (bytes, letter) in [
        (16_385, 'a'),
        (16_385, 'ж'),
        (2 * 16_384, 'ж'),
        (MAX_INPUT_BYTES, 'ж'),
    ] {
        let (mut runtime, output, _frames) = fixture(root.path());
        let input = write_of(bytes, letter);
        asks(&mut runtime, "large", "Write", &input);
        let view = shown(&mut runtime);
        assert!(!view.can_allow);
        assert_eq!(view.allow_after, Some(ManagedAllowAfter::Whole));
        assert_eq!(view.input_bytes, Some(bytes));
        assert!((SHOWN_BYTES - 1..=SHOWN_BYTES).contains(&view.input.len()));
        if bytes == SHOWN_BYTES + 1 {
            // Only the closing brace is cut, so the start still names the file.
            assert_eq!(format!("{}}}", view.input), input.to_string());
        } else {
            // The cut text ends before the path, so the field comes beside it.
            assert!(!view.input.contains("notes.md"));
        }
        let fields = view.fields.unwrap();
        assert_eq!(fields[0].name, "content");
        assert!(fields[0].text.len() <= FIELD_BYTES);
        assert_eq!(fields[0].bytes, input["content"].as_str().unwrap().len());
        assert_eq!(fields[1].text, "notes.md");

        for early in [
            decide("large", true),
            allow("large", 0, None),
            allow("large", SHOWN_BYTES, None),
            allow("large", bytes - 1, None),
        ] {
            let refused = runtime.action(&early);
            assert_eq!(
                refused.err().unwrap().details["reason"],
                "approval_requires_input"
            );
        }
        assert!(output.try_recv().is_err());

        let (text, parts) = read_whole(&mut runtime, "large");
        assert_eq!(text, input.to_string());
        assert!(parts >= bytes.div_ceil(PART_BYTES));
        runtime.action(&allow("large", bytes, None)).unwrap();
        assert_eq!(
            output.try_recv().unwrap()["response"]["response"]["updatedInput"],
            input
        );
    }
}

#[test]
fn a_request_over_the_upper_limit_is_shown_by_its_start_and_only_denied() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    asks(
        &mut runtime,
        "huge",
        "Write",
        &write_of(MAX_INPUT_BYTES + 1, 'a'),
    );
    let view = shown(&mut runtime);
    assert!(!view.can_allow && view.allow_after.is_none());
    assert_eq!(view.input_bytes, Some(MAX_INPUT_BYTES + 1));
    assert_eq!(view.fields.unwrap()[1].text, "notes.md");
    let kept = runtime.transport.approvals.front().unwrap();
    assert!(kept.input.is_null() && kept.text.len() <= SHOWN_BYTES);
    let read = runtime.action(&DialogueTurnAction::Input {
        request_id: "huge".into(),
        offset: 0,
    });
    assert_eq!(read.err().unwrap().details["reason"], "approval_too_large");
    assert!(
        runtime
            .action(&allow("huge", MAX_INPUT_BYTES + 1, None))
            .is_err()
    );
    runtime.action(&decide("huge", false)).unwrap();
    assert_eq!(
        output.try_recv().unwrap()["response"]["response"]["behavior"],
        "deny"
    );
}

#[test]
fn a_part_belongs_to_the_waiting_request_and_begins_at_a_character() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    asks(&mut runtime, "first", "Write", &write_of(40_000, 'ж'));
    asks(&mut runtime, "second", "Write", &write_of(20_000, 'ж'));
    let read = |runtime: &mut Runtime, request: &str, offset| {
        runtime.action(&DialogueTurnAction::Input {
            request_id: request.into(),
            offset,
        })
    };
    // The name and its quotes are ASCII, then come letters of two bytes.
    let inside = "{\"content\":\"".len() + 1;
    for offset in [inside, 40_000, usize::MAX] {
        let refused = read(&mut runtime, "first", offset).err().unwrap();
        assert_eq!(refused.details["pointer"], "/args/action/offset");
    }
    assert!(read(&mut runtime, "first", inside - 1).is_ok());
    assert!(read(&mut runtime, "second", 0).is_err());

    // Answered while another window still reads it, then withdrawn by the client.
    runtime.action(&decide("first", false)).unwrap();
    output.try_recv().unwrap();
    for gone in [
        read(&mut runtime, "first", inside - 1),
        runtime.action(&allow("first", 40_000, None)),
    ] {
        assert_eq!(gone.err().unwrap().details["reason"], "approval_changed");
    }
    assert!(read(&mut runtime, "second", 0).is_ok());
    runtime
        .frame(&json!({"type": "control_cancel_request", "request_id": "second"}))
        .unwrap();
    for gone in [
        read(&mut runtime, "second", 0),
        runtime.action(&allow("second", 20_000, None)),
    ] {
        assert_eq!(gone.err().unwrap().details["reason"], "approval_changed");
    }
    assert!(output.try_recv().is_err());
}

fn questions() -> Value {
    json!({"questions": [
        {"question": "Which format?", "header": "Format", "multiSelect": false, "options": [
            {"label": "Summary", "description": "Short"},
            {"label": "Detailed", "description": "Long"}]},
        {"question": "Which sections?", "header": "Sections", "multiSelect": true, "options": [
            {"label": "Introduction", "description": ""},
            {"label": "Method", "description": ""},
            {"label": "Conclusion", "description": ""}]},
    ], "metadata": {"source": "remember"}})
}

#[test]
fn answers_to_the_agents_questions_go_back_as_its_labels() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let asked_bytes = questions().to_string().len();
    for (given, first, second) in [
        (
            json!([{"choices": [1]}, {"choices": [0]}]),
            "Detailed",
            "Introduction",
        ),
        (
            json!([{"choices": [0]}, {"choices": [2, 0]}]),
            "Summary",
            "Introduction, Conclusion",
        ),
        (
            json!([{"choices": [], "own": " A table "}, {"choices": [1], "own": "Sources"}]),
            "A table",
            "Method, Sources",
        ),
    ] {
        asks(&mut runtime, "asked", QUESTION_TOOL, &questions());
        let view = shown(&mut runtime);
        assert!(!view.can_allow);
        assert_eq!(view.allow_after, Some(ManagedAllowAfter::Answers));
        runtime
            .action(&allow("asked", asked_bytes, Some(given)))
            .unwrap();
        let sent = output.try_recv().unwrap();
        assert_eq!(sent["response"]["request_id"], "asked");
        assert_eq!(
            sent["response"]["response"],
            json!({"behavior": "allow", "updatedInput": {
                "questions": questions()["questions"],
                "answers": {"Which format?": first, "Which sections?": second},
            }})
        );
    }
}

#[test]
fn an_answer_that_does_not_fit_its_question_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    asks(&mut runtime, "asked", QUESTION_TOOL, &questions());
    let asked_bytes = questions().to_string().len();
    let fits = json!({"choices": [0]});
    for (given, pointer) in [
        (json!([]), "/args/action/answers"),
        (json!([fits]), "/args/action/answers"),
        (json!([{"choices": []}, fits]), "/args/action/answers/0"),
        (json!([{"choices": [0, 1]}, fits]), "/args/action/answers/0"),
        (
            json!([{"choices": [0], "own": "And"}, fits]),
            "/args/action/answers/0",
        ),
        (
            json!([{"choices": [], "own": " \n"}, fits]),
            "/args/action/answers/0",
        ),
        (json!([fits, {"choices": [3]}]), "/args/action/answers/1"),
        (json!([fits, {"choices": [1, 1]}]), "/args/action/answers/1"),
        (
            json!([fits, {"choices": [], "own": "я".repeat(OWN_ANSWER_CHARS + 1)}]),
            "/args/action/answers/1",
        ),
    ] {
        let refused = runtime.action(&allow("asked", asked_bytes, Some(given)));
        assert_eq!(refused.err().unwrap().details["pointer"], pointer);
    }
    for bare in [decide("asked", true), allow("asked", asked_bytes, None)] {
        assert_eq!(
            runtime.action(&bare).err().unwrap().details["reason"],
            "approval_requires_input"
        );
    }
    assert!(output.try_recv().is_err());
    runtime.action(&decide("asked", false)).unwrap();
    output.try_recv().unwrap();

    // Answers to a request that asks nothing, and questions that cannot be told apart.
    asks(&mut runtime, "read", "Read", &json!({"file_path": "a.md"}));
    assert!(
        runtime
            .action(&allow("read", 20, Some(json!([fits]))))
            .is_err()
    );
    runtime.action(&decide("read", true)).unwrap();
    output.try_recv().unwrap();
    let twice = &questions()["questions"][0];
    for unreadable in [json!([]), json!([twice, twice]), json!("Which format?")] {
        asks(
            &mut runtime,
            "odd",
            QUESTION_TOOL,
            &json!({"questions": unreadable}),
        );
        let view = shown(&mut runtime);
        assert!(!view.can_allow && view.allow_after.is_none());
        runtime.action(&decide("odd", false)).unwrap();
        output.try_recv().unwrap();
    }
}

#[test]
fn the_line_of_a_recovery_is_one_turn_of_adehqs_own() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let free = (false, false);
    runtime.transport.ready = false;
    assert_eq!(
        runtime.go_on(id(5), "go on", free, None).unwrap(),
        GoOn::Later
    );
    runtime.transport.ready = true;
    // A move or a handover holds the queue.
    let held = runtime.go_on(id(5), "go on", (true, false), None);
    assert_eq!(held.unwrap(), GoOn::Later);
    assert!(output.try_recv().is_err());

    assert_eq!(
        runtime.go_on(id(5), "go on", free, None).unwrap(),
        GoOn::Submitted
    );
    let written = output.try_recv().unwrap();
    assert_eq!(written["uuid"], id(5).to_string());
    assert_eq!(written["message"]["content"], "go on");
    // Saved before Claude could read it, and adehq's own.
    let saved = Queue::load(&runtime.path).unwrap();
    assert_eq!(saved.0[0].view.state, State::Submitting);
    assert_eq!(saved.0[0].from, Some(TaskActor::Core));
    // A second look, or a reason that comes later, sends nothing more.
    assert_eq!(
        runtime.go_on(id(5), "go on", free, None).unwrap(),
        GoOn::Submitted
    );
    let late = runtime.go_on(id(5), "go on", free, Some("policy"));
    assert_eq!(late.unwrap(), GoOn::Submitted);
    // A core that stopped now reads the same queue: carried, and not known to have arrived.
    assert_eq!(saved.received(id(5), None), Some(false));
    let transcript = root.path().join("transcript.jsonl");
    fs::write(
        &transcript,
        format!("{}\n", json!({"type":"user", "uuid":id(5)})),
    )
    .unwrap();
    assert_eq!(saved.received(id(5), Some(&transcript)), Some(true));
    assert_eq!(saved.received(id(6), Some(&transcript)), None);

    runtime
        .frame(&json!({
            "type":"user", "uuid":id(5), "session_id":id(9), "isReplay":true,
        }))
        .unwrap();
    assert_eq!(
        runtime.go_on(id(5), "go on", free, None).unwrap(),
        GoOn::Received
    );
    assert!(!runtime.queue.last_complete());
    runtime
        .frame(&json!({
            "type":"result", "session_id":id(9), "subtype":"success", "user_message_uuid":id(5),
        }))
        .unwrap();
    assert!(runtime.queue.last_complete());
    assert!(output.try_recv().is_err());
}

#[test]
fn the_line_of_a_recovery_yields_to_whatever_goes_on_already() {
    type Set = fn(&mut Runtime);
    let cases: [(&str, Set, bool, Option<&'static str>, &str); 6] = [
        (
            "the person's message waits in the queue",
            |runtime| {
                runtime.action(&submit(id(1), "mine")).unwrap();
            },
            false,
            None,
            "person_wrote",
        ),
        (
            "an earlier turn is uncertain",
            |runtime| {
                runtime.queue.0.push(Turn::new(id(1), "first", false));
                runtime.queue.0[0].view.state = State::Unknown;
            },
            false,
            None,
            "unconfirmed_turn",
        ),
        (
            "the agent asks for a permission",
            |runtime| {
                asks(
                    runtime,
                    "approval",
                    "Read",
                    &json!({"file_path":"notes.md"}),
                )
            },
            false,
            None,
            "waiting",
        ),
        ("the agent works", |_| {}, true, None, "working"),
        ("the switch is off", |_| {}, false, Some("policy"), "policy"),
        (
            "the account has no room",
            |_| {},
            false,
            Some("account"),
            "account",
        ),
    ];
    for (case, set, began, kept, reason) in cases {
        let root = tempfile::tempdir().unwrap();
        let (mut runtime, output, _frames) = fixture(root.path());
        set(&mut runtime);
        assert_eq!(
            runtime.go_on(id(5), "go on", (false, began), kept).unwrap(),
            GoOn::Kept(reason),
            "{case}"
        );
        assert!(output.try_recv().is_err(), "{case}");
        assert_eq!(runtime.queue.received(id(5), None), None, "{case}");
    }
}

/// A standing role's line has its row in the history before its turn is in the queue, so a core
/// that stops at any point leaves both telling the same.
#[test]
fn the_row_of_a_line_comes_before_its_turn_and_the_turn_before_claude() {
    let free = (false, false);
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let path = runtime.path.clone();
    let saved = || Queue::load(&path).unwrap().received(id(5), None);

    // The core stops before the row, or cannot write it: nothing is sent.
    let failed = runtime.go_on_with(id(5), "go on", free, None, || Err(internal()));
    assert!(failed.is_err());
    assert_eq!(saved(), None);
    assert!(output.try_recv().is_err());

    // After the row the queue does not have the turn yet: never sent.
    let step = runtime.go_on_with(id(5), "go on", free, None, || {
        assert_eq!(saved(), None);
        assert!(output.try_recv().is_err());
        Ok(())
    });
    assert_eq!(step.unwrap(), GoOn::Submitted);
    // After the turn is saved, nothing says whether it arrived.
    assert_eq!(saved(), Some(false));
    assert_eq!(output.try_recv().unwrap()["uuid"], id(5).to_string());
    assert!(!runtime.received(id(5)));
    let replay = json!({"type":"user","uuid":id(5),"session_id":id(9),"isReplay":true});
    runtime.frame(&replay).unwrap();
    assert!(runtime.received(id(5)));
}

#[test]
fn a_line_that_is_held_back_leaves_no_row() {
    type Set = fn(&mut Runtime);
    let cases: [(Set, GoOn); 4] = [
        (
            |runtime| {
                runtime.action(&submit(id(1), "mine")).unwrap();
            },
            GoOn::Kept("person_wrote"),
        ),
        (
            |runtime| asks(runtime, "approval", "Read", &json!({"file_path":"a.md"})),
            GoOn::Kept("waiting"),
        ),
        (
            |runtime| {
                runtime.queue.0.push(Turn::new(id(1), "first", false));
                runtime.queue.0[0].view.state = State::Unknown;
            },
            GoOn::Kept("unconfirmed_turn"),
        ),
        (|runtime| runtime.transport.ready = false, GoOn::Later),
    ];
    for (set, expected) in cases {
        let root = tempfile::tempdir().unwrap();
        let (mut runtime, output, _frames) = fixture(root.path());
        set(&mut runtime);
        let step = runtime.go_on_with(id(5), "go on", (false, false), None, || {
            panic!("a row for a line that does not go out")
        });
        assert_eq!(step.unwrap(), expected);
        assert!(output.try_recv().is_err());
    }
}

#[test]
fn the_persons_message_counts_from_the_queue_until_claude_reports_it() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let received =
        |id: Uuid| json!({"type":"user","uuid":id,"session_id":self::id(9),"isReplay":true});
    assert!(!runtime.addressed());
    // adehq's own line was submitted, and Claude never repeats it.
    let line = runtime.go_on(id(5), "go on", (false, false), None);
    assert_eq!(line.unwrap(), GoOn::Submitted);
    assert!(!runtime.addressed());
    runtime.frame(&received(id(5))).unwrap();
    assert!(!runtime.addressed());

    let root = tempfile::tempdir().unwrap();
    let (mut runtime, _output, _frames) = fixture(root.path());
    runtime.action(&submit(id(1), "mine")).unwrap();
    assert!(runtime.addressed());
    runtime.tick(None, false).unwrap();
    assert_eq!(runtime.queue.0[0].view.state, State::Submitting);
    assert!(runtime.addressed());
    runtime.frame(&received(id(1))).unwrap();
    assert_eq!(runtime.queue.0[0].view.state, State::Running);
    assert!(runtime.addressed());

    // An earlier turn is uncertain: the message is held back, and the agent stands.
    runtime.queue = Queue::default();
    runtime
        .queue
        .0
        .push(Turn::new(id(2), "before the stop", false));
    runtime.queue.0[0].view.state = State::Unknown;
    runtime.action(&submit(id(3), "mine too")).unwrap();
    runtime.tick(None, false).unwrap();
    assert!(!runtime.addressed());
    drop(output);
}

#[test]
fn only_the_persons_own_compact_goes_out_as_a_command() {
    let first = |fill: &dyn Fn(&mut Runtime)| {
        let root = tempfile::tempdir().unwrap();
        let (mut runtime, output, _frames) = fixture(root.path());
        fill(&mut runtime);
        runtime.tick(None, false).unwrap();
        output.try_recv().unwrap()
    };
    for (typed, command) in [
        ("/compact", "/compact"),
        (" /compact \n", "/compact"),
        ("/compact keep the plan", "/compact keep the plan"),
        ("/compact\nkeep\nthe plan", "/compact keep\nthe plan"),
    ] {
        let message = first(&|runtime| {
            runtime.action(&submit(id(1), typed)).unwrap();
        });
        assert_eq!(message["message"]["content"], command);
        assert!(message.get("client_composed").is_none(), "{message}");
    }
    for typed in ["/clear", "/compaction", "/Compact", "please /compact"] {
        let message = first(&|runtime| {
            runtime.action(&submit(id(1), typed)).unwrap();
        });
        assert_eq!(message["message"]["content"], typed);
        assert_eq!(message["client_composed"], true);
    }
    // A brief: a role's, or one without a sender.
    for from in [Some(TaskActor::Core), None] {
        let message = first(&|runtime| runtime.queue.initial("/compact", from.clone()));
        assert_eq!(message["message"]["content"], "/compact");
        assert_eq!(message["client_composed"], true);
    }
}

#[test]
fn a_recorded_compact_runs_while_the_context_is_compacted_and_settles_once() {
    let recording: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/claude/recorded-compaction.json"
    ))
    .unwrap();
    let frames = recording["command_frames"].as_array().unwrap();
    let session = &frames[0]["frame"]["session_id"];
    let command = frames
        .iter()
        .find_map(|record| record["frame"]["user_message_uuid"].as_str())
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    runtime.session = session.as_str().unwrap().into();
    let command = Uuid::parse_str(command).unwrap();
    runtime.action(&submit(command, "/compact")).unwrap();
    runtime.action(&submit(id(2), "and now?")).unwrap();
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], command.to_string());

    let mut states = Vec::new();
    for record in frames {
        assert!(output.try_recv().is_err());
        runtime.frame(&record["frame"]).unwrap();
        runtime.tick(None, false).unwrap();
        let state = runtime.queue.0[0].view.state;
        if states.last() != Some(&state) {
            states.push(state);
        }
    }
    assert_eq!(states, [State::Submitting, State::Running, State::Complete]);
    // The next message goes out once Claude is idle again.
    assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
}

#[test]
fn a_recorded_result_with_a_529_is_an_overload_of_its_turns_model() {
    let recorded = include_str!("../../tests/fixtures/claude/recorded-overload.jsonl");
    let rows: Vec<Value> = (recorded.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &Value| row["kind"] == "stream")
        .collect();
    let names: std::collections::BTreeSet<_> = (rows.iter())
        .map(|row| row["recording"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 6, "{names:?}");
    for name in names {
        let root = tempfile::tempdir().unwrap();
        let (mut runtime, _output, _frames) = fixture(root.path());
        let mut model = Value::Null;
        for row in rows.iter().filter(|row| row["recording"] == name) {
            let mut frame = row["value"].clone();
            frame["session_id"] = json!(id(9));
            if frame["subtype"] == "init" {
                model = frame["model"].clone();
            }
            runtime.frame(&frame).unwrap();
        }
        let seen: Vec<_> = (runtime.take_overloads().into_iter())
            .map(|entry| (json!(entry.model), entry.effort))
            .collect();
        let expected = if name.contains("-529-") {
            vec![(model, None)]
        } else {
            vec![]
        };
        assert_eq!(seen, expected, "{name}");
        assert!(runtime.take_overloads().is_empty(), "each one is told once");
    }
}

#[test]
fn the_first_model_only_stop_writes_one_line_without_conversation_text() {
    const LINE: &str = "Claude Code reported a model-only usage limit";
    const CONVERSATION: &str = "Sample conversation to keep out of the log";
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let log = tempfile::NamedTempFile::new().unwrap();
    let writer = log.reopen().unwrap();
    let subscriber = crate::log::subscriber(tracing::level_filters::LevelFilter::INFO, move || {
        writer.try_clone().unwrap()
    });
    let rejection = |kind: &str| {
        json!({"type": "rate_limit_event", "session_id": id(9), "rate_limit_info": {
            "status": "rejected", "rateLimitType": kind, "isUsingOverage": false
        }})
    };
    let refusal = |turn: Uuid| {
        json!({"type": "result", "subtype": "success", "is_error": true,
            "api_error": LIMIT_REACHED, "session_id": id(9), "user_message_uuid": turn,
            "result": CONVERSATION
        })
    };
    let read_log = || std::fs::read_to_string(log.path()).unwrap();
    tracing::subscriber::with_default(subscriber, || {
        runtime.action(&submit(id(1), CONVERSATION)).unwrap();
        runtime.tick(None, false).unwrap();
        assert_eq!(output.try_recv().unwrap()["uuid"], id(1).to_string());
        runtime.frame(&rejection("five_hour")).unwrap();
        runtime.frame(&refusal(id(1))).unwrap();
        runtime.tick(None, false).unwrap();
        assert!(!read_log().contains(LINE));

        runtime.action(&submit(id(2), CONVERSATION)).unwrap();
        runtime.tick(None, false).unwrap();
        assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
        let report = rejection("seven_day_opus");
        runtime.frame(&report).unwrap();
        assert!(
            !read_log().contains(LINE),
            "Claude has not finished its turn yet"
        );
        let stop = refusal(id(2));
        runtime.frame(&stop).unwrap();
        runtime.frame(&report).unwrap();
        runtime.frame(&stop).unwrap();
        runtime.tick(None, false).unwrap();
    });
    let recorded = read_log();
    assert_eq!(
        recorded.lines().filter(|line| line.ends_with(LINE)).count(),
        1
    );
    assert!(!recorded.contains(CONVERSATION));
}

/// A refusal while the window is open holds nothing back.
#[test]
fn the_persons_messages_wait_at_a_limit_and_adehqs_own_line_does_not() {
    let hour = now() / 1000 + 3600;
    let refused = |runtime: &mut Runtime, turn: Uuid, window: &str| {
        for frame in [
            json!({"type": "rate_limit_event", "session_id": id(9), "rate_limit_info": {
                "status": "rejected", "rateLimitType": "five_hour", "resetsAt": hour,
                "isUsingOverage": false,
                "unifiedWindows": {"five_hour": {"status": window, "resetsAt": hour}},
            }}),
            json!({"type": "result", "subtype": "success", "is_error": true,
                   "api_error": LIMIT_REACHED, "session_id": id(9), "user_message_uuid": turn}),
        ] {
            runtime.frame(&frame).unwrap();
        }
        runtime.tick(None, false).unwrap();
    };
    let passed = |runtime: &mut Runtime, turn: Value| {
        let frame = json!({"type": "result", "subtype": "success", "session_id": id(9),
                           "user_message_uuid": turn});
        runtime.frame(&frame).unwrap();
        runtime.tick(None, false).unwrap();
    };
    for window in ["allowed", "rejected"] {
        let root = tempfile::tempdir().unwrap();
        let (mut runtime, output, _frames) = fixture(root.path());
        for (n, text) in [(1, "first"), (2, "second")] {
            runtime.action(&submit(id(n), text)).unwrap();
        }
        runtime.tick(None, false).unwrap();
        assert_eq!(output.try_recv().unwrap()["uuid"], id(1).to_string());
        assert!(runtime.busy());
        refused(&mut runtime, id(1), window);
        if window == "allowed" {
            assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
            assert_eq!(runtime.held_until(), None);
            continue;
        }
        assert!(output.try_recv().is_err());
        assert_eq!(runtime.held_until(), Some(hour * 1000));
        // No turn is about to begin, and a letter begins none.
        assert!(!runtime.busy() && !runtime.idle());
        runtime.tick(Some(id(7)), false).unwrap();
        assert!(output.try_recv().is_err());

        runtime.queue.initial("go on", Some(TaskActor::Core));
        runtime.tick(None, false).unwrap();
        let line = output.try_recv().unwrap();
        assert_eq!(line["message"]["content"], "go on");
        assert!(output.try_recv().is_err());
        passed(&mut runtime, line["uuid"].clone());
        assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
        passed(&mut runtime, json!(id(2)));

        // The next start of the session takes the limit over.
        runtime.hold(Some(hour * 1000));
        runtime.action(&submit(id(3), "third")).unwrap();
        runtime.tick(None, false).unwrap();
        assert!(output.try_recv().is_err());
        runtime.hold(Some(now() - 1));
        runtime.tick(None, false).unwrap();
        assert_eq!(output.try_recv().unwrap()["uuid"], id(3).to_string());
    }
}

/// The stream tells of the window and a hook of the stop. Either can reach the core first.
#[test]
fn a_recorded_refusal_proves_the_limit_in_a_dialogue_only_when_its_window_is_used_up() {
    use crate::agents::claude::{Generation, LaunchedGeneration};
    use crate::supervisor::timestamp;
    use crate::wire::agents::{AdapterLimitKind, AdapterState, ReportArgs};

    // All scenes began within five seconds of this.
    const START: i64 = 1_798_184_835_340;
    const END: i64 = i64::MAX;
    let recorded = include_str!("../../tests/fixtures/claude/recorded-dialogue-limit.jsonl");
    let rows: Vec<Value> = (recorded.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let reset = Some(1_798_195_590_000);
    let cases = [
        ("mid", 10_000, reset),
        // The client does not repeat its word on the limits at the last two refusals.
        ("mid", END, reset),
        ("before", END, reset),
        ("resets", 10_000, Some(1_798_184_881_000)),
        ("resets", END, None),
        ("allowed-429", END, None),
        ("plain-429", END, None),
        ("model", END, None),
        ("overage", END, None),
        ("overloaded", END, None),
        ("refused", END, None),
        ("network", END, None),
    ];
    for ((scene, until, resets_at), hook_first) in
        (cases.into_iter()).flat_map(|case| [(case, false), (case, true)])
    {
        let name = format!("{scene} until {until}, hook first: {hook_first}");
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
        let mut refusal = None;
        let mut last = 0;
        for row in rows.iter().filter(|row| row["scene"] == scene) {
            let at = row["at_ms"].as_i64().unwrap();
            if at > until {
                break;
            }
            last = START + at;
            let mut value = row["value"].clone();
            value["session_id"] = json!(id(9));
            match row["kind"].as_str().unwrap() {
                "sent" => {
                    let message = serde_json::from_value(value["uuid"].clone()).unwrap();
                    // Recorded without the hold, whose end goes by the clock of today.
                    runtime.hold(None);
                    runtime.action(&submit(message, "Go on")).unwrap();
                    runtime.tick(None, false).unwrap();
                }
                "stream" => {
                    runtime.frame(&value).unwrap();
                    if let Some(mut told) = runtime.take_limit() {
                        told.at = last;
                        refusal = Some(told);
                    }
                }
                _ => {
                    let report: ReportArgs = serde_json::from_value(json!({
                        "terminal_id": "01a254bc-f780-7006-8006-5eed00000006", "generation": 1,
                        "source": "claude_hook", "event": value["hook_event_name"],
                        "truncated": false, "payload_bytes": 2, "payload": value,
                    }))
                    .unwrap();
                    assert!(role.report(&report, last), "{name}");
                }
            }
            if (!hook_first || row["kind"] == "hook")
                && let Some(told) = refusal.take()
            {
                role.refused_at_limit(told, last);
            }
        }
        let proof = [0, 60_000].map(|later| role.stood_at_limit(None, last + later));
        let limit = (role.binding.limit.as_ref())
            .filter(|_| role.binding.state == AdapterState::AtLimit)
            .map(|limit| (limit.kind, limit.resets_at.clone()));
        if let Some(resets_at) = resets_at {
            assert_eq!(proof, [Some(false), Some(true)], "{name}");
            let used_up = (AdapterLimitKind::UsageLimit, Some(timestamp(resets_at)));
            assert_eq!(limit, Some(used_up), "{name}");
        } else {
            assert_eq!(proof, [None, None], "{name}");
            let short = (AdapterLimitKind::RateLimit, None);
            assert!(limit.is_none_or(|limit| limit == short), "{name}");
        }
    }
}

/// The client's own state can come again and again while a tool hangs.
#[test]
fn a_part_of_an_answer_is_a_sign_of_life_and_the_clients_state_is_not() {
    use ade_platform::fake::{FakeConfig, platform};

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let (platform, machine) = platform(FakeConfig::new(&root)).unwrap();
    let spec = LaunchSpec {
        program: root.join("claude-stream"),
        args: Vec::new(),
        cwd: root.clone(),
        env: ade_platform::Environment::new(),
        tag: "managed-stream".into(),
        sandbox: None,
    };
    let (answers, answer) = mpsc::channel::<()>();
    let answer = Mutex::new(answer);
    machine.register_program(
        &spec.program,
        Arc::new(move |ctx, _| {
            ctx.write_out(b"{\"type\":\"system\",\"subtype\":\"status\"}\n")
                .unwrap();
            let bound = Duration::from_secs(5);
            answer.lock().unwrap().recv_timeout(bound).unwrap();
            ctx.write_out(b"{\"type\":\"assistant\",\"message\":{}}\n")
                .unwrap();
        }),
    );
    let (_child, runtime) = Runtime::spawn(
        &platform,
        &spec,
        PtySize::new(80, 24, 0, 0).unwrap(),
        id(9).to_string(),
        root.join("queue.json"),
        Queue::default(),
        None,
    )
    .unwrap();
    let state = runtime.receive.recv_timeout(Duration::from_secs(3));
    assert_eq!(state.unwrap()["type"], "system");
    assert_eq!(runtime.heard(), None);
    let before = now();
    answers.send(()).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while runtime.heard().is_none() {
        assert!(Instant::now() < until, "the answer is a sign");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.heard() >= Some(before));
}

/// Event: a lead's brief stood in the queue when the window closed. Where another payer than the plan
/// is named it waits after the window is opened again, and the person's own does not.
#[test]
fn what_others_queued_waits_and_what_the_person_queued_goes_out() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    let lead = TaskActor::Cli {
        session: "night-lead".into(),
    };
    runtime.queue.initial("a lead's brief", Some(lead));
    runtime.keep_others(true);
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err(), "the lead's brief went out");
    assert!(runtime.others_wait() && !runtime.person_wrote());

    runtime.queue.initial("the person's brief", None);
    runtime.tick(None, false).unwrap();
    let own = output.try_recv().unwrap();
    assert_eq!(own["message"]["content"], "the person's brief");
    assert!(runtime.person_wrote());
    let passed = json!({"type": "result", "subtype": "success", "session_id": id(9),
                        "user_message_uuid": own["uuid"]});
    runtime.frame(&passed).unwrap();
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());

    runtime.keep_others(false);
    runtime.tick(None, false).unwrap();
    let brief = output.try_recv().unwrap();
    assert_eq!(brief["message"]["content"], "a lead's brief");
}
