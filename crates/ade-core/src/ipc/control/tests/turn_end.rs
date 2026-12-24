//! What a running core keeps of the end of a turn (docs/contracts/tasks.md 2.4): the processes a
//! turn left in its tab, and the values after a restart.
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::{
    agents::turn_end::{OwnWork, Turn, TurnOutcome},
    ipc::object,
    supervisor::timestamp,
    wire::agents::{AdapterReportSource, AdapterState, ReportArgs},
};

struct Agent {
    terminal: String,
    session: String,
    /// One message for each command that its client has started.
    commands: mpsc::Receiver<()>,
    /// Lets the command `build` end.
    built: Arc<AtomicBool>,
}

impl Agent {
    /// Claude Code in a terminal that starts the command whose name is typed into it.
    async fn start(core: &Core) -> Self {
        let (send, commands) = mpsc::channel();
        let built = Arc::new(AtomicBool::new(false));
        for (name, done) in [
            ("helper", Arc::new(AtomicBool::new(false))),
            ("build", built.clone()),
        ] {
            core.machine.register_program(
                name,
                Arc::new(move |ctx: ProcCtx, _| {
                    while !done.load(Ordering::Acquire) {
                        if ctx.sleep(Duration::from_millis(20)).is_err() {
                            return;
                        }
                    }
                    ctx.exit(0);
                }),
            );
        }
        let registrations = claude_answers::Registrations::default();
        let claude = core.root.path().canonicalize().unwrap().join("bin/claude");
        core.machine.register_program(
            claude,
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"2.1.357 (Claude Code)\n").unwrap();
                    return;
                }
                if args == ["auth", "status"] {
                    registrations.status(&ctx);
                    let home = ctx
                        .environment()
                        .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                        .map(PathBuf::from);
                    let status = json!({"authMethod": "claude.ai", "configDirectory": home});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                    return;
                }
                if claude_answers::asked(&args) {
                    registrations.answer(&ctx);
                    return;
                }
                loop {
                    match ctx.next_event(true, BOUND) {
                        Ok(Event::Input(bytes)) => {
                            let name = String::from_utf8_lossy(&bytes).trim().to_owned();
                            if ["helper", "build"].contains(&name.as_str()) {
                                ctx.spawn_child(name.into(), Vec::new(), false).unwrap();
                                send.send(()).unwrap();
                            }
                        }
                        Ok(Event::Tick | Event::Resize(_)) => {}
                        Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                    }
                }
            }),
        );
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = core.account(&mut owner).await;
        let response = owner
            .mutation(
                "agent.start",
                json!({
                    "project_id": project, "role": {"key": "worker", "title": "worker"},
                    "client": "claude_code", "account_id": account, "cwd": {"kind": "project"}
                }),
                Uuid::now_v7(),
            )
            .await;
        let terminal = &ok(&response)["terminal"];
        let agent = Self {
            terminal: terminal["id"].as_str().unwrap().into(),
            session: terminal["agent"]["session"]["id"].as_str().unwrap().into(),
            commands,
            built,
        };
        let record = agent.record(core);
        agent.report(
            core,
            "SessionStart",
            json!({"source": "startup", "transcript_path": record}),
        );
        agent
    }

    fn record(&self, core: &Core) -> PathBuf {
        let home = core.root.path().canonicalize().unwrap().join("account");
        home.join("projects/shop")
            .join(format!("{}.jsonl", self.session))
    }

    fn report(&self, core: &Core, event: &str, mut payload: Value) {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.session);
        let service = core.service();
        let report = ReportArgs {
            terminal_id: self.terminal.clone(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        };
        service.pty.adapter_report(&service, &report, None);
    }

    fn runs(&self, core: &Core, command: &str) {
        let line = format!("{command}\r");
        core.service()
            .pty
            .test_type(&self.terminal, line.as_bytes());
        self.commands.recv_timeout(BOUND).unwrap();
    }

    fn turn(&self, core: &Core) -> (AdapterState, Turn) {
        let shared = core.service().store_handle().unwrap();
        let adapter = shared.lock().unwrap().claude_generation(&self.terminal, 1);
        let adapter = adapter.unwrap().unwrap();
        (adapter.binding.state, adapter.turn)
    }

    async fn until(&self, core: &Core, work: OwnWork) {
        tokio::time::timeout(BOUND, async {
            while self.turn(core).1.own_work() != work {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{work:?} did not come: {:?}", self.turn(core).1));
    }

    /// The same answer over several looks at the processes.
    async fn stays_unknown(&self, core: &Core) {
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let turn = self.turn(core).1;
            assert!(turn.end.is_some());
            assert_eq!(turn.own_work(), OwnWork::Unknown);
        }
    }
}

/// An older Claude Code, whose `Stop` has no lists.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn processes_of_any_turn_are_work_and_those_from_before_the_first_are_not() {
    let core = Core::start(FakeContainment::Cgroup);
    let worker = Agent::start(&core).await;
    worker.runs(&core, "helper");
    worker.report(&core, "UserPromptSubmit", json!({"prompt": "Build it"}));
    worker.runs(&core, "build");
    worker.report(&core, "Stop", json!({}));
    worker.until(&core, OwnWork::GoesOn).await;

    // The build of the first turn still runs after a short second one.
    worker.report(&core, "UserPromptSubmit", json!({"prompt": "And?"}));
    assert_eq!(worker.turn(&core).1.own_work(), OwnWork::Unknown);
    worker.report(&core, "Stop", json!({}));
    worker.until(&core, OwnWork::GoesOn).await;

    worker.built.store(true, Ordering::Release);
    worker.until(&core, OwnWork::Nothing).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn processes_that_cannot_all_be_read_prove_nothing() {
    let core = Core::start(FakeContainment::Session);
    let worker = Agent::start(&core).await;
    worker.report(&core, "UserPromptSubmit", json!({"prompt": "Build it"}));
    worker.report(&core, "Stop", json!({}));
    worker.stays_unknown(&core).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_turn_whose_begin_was_not_reported_proves_nothing() {
    let core = Core::start(FakeContainment::Cgroup);
    let worker = Agent::start(&core).await;
    worker.report(&core, "PostToolUse", json!({"tool_name": "Bash"}));
    worker.report(&core, "Stop", json!({}));
    worker.stays_unknown(&core).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_and_named_work_are_still_there_after_a_restart() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let worker = Agent::start(&core).await;
    let task = json!({"id": "b1", "type": "shell", "status": "running", "command": "npm test"});
    let stop = json!({"background_tasks": [task], "session_crons": []});
    worker.report(&core, "UserPromptSubmit", json!({"prompt": "Test it"}));
    worker.report(&core, "Stop", stop);
    core.restart();
    // The core answers before its store is open; `owner` waits until it is ready.
    core.owner().await;
    let (state, turn) = worker.turn(&core);
    assert_eq!(state, AdapterState::Ended);
    assert_eq!(turn.end.as_ref().unwrap().outcome, TurnOutcome::Done);
    assert_eq!(turn.own_work(), OwnWork::GoesOn);
    drop(core);

    let mut core = Core::start(FakeContainment::Cgroup);
    let reviewer = Agent::start(&core).await;
    reviewer.report(&core, "UserPromptSubmit", json!({"prompt": "Review it"}));
    let refused = json!({"type": "system", "subtype": "model_refusal_no_fallback",
        "timestamp": timestamp(now()), "apiRefusalCategory": "cyber"});
    let record = reviewer.record(&core);
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(record, format!("{refused}\n")).unwrap();
    reviewer.report(&core, "StopFailure", json!({"error": "invalid_request"}));
    core.restart();
    core.owner().await;
    let (state, turn) = reviewer.turn(&core);
    assert_eq!(state, AdapterState::Ended);
    let end = turn.end.unwrap();
    assert_eq!(end.outcome, TurnOutcome::Refused);
    assert_eq!(end.code.as_deref(), Some("cyber"));
}
