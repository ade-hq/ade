//! The same for a role on Qwen Code, whose `Stop` names no command and which does not report the
//! begin of a turn that the end of a command began. Its turns have an id instead.
use super::*;

/// Qwen Code escapes `<` and `>` in the words of a hook, so these have none.
const ONE_LETTER_TO_QWEN: &str = "You have 1 unread message. Read it: ade mail inbox. Confirm it: ade mail ack ID. Then start your wait in the background: ade event wait";
const PROMPT: &str = "--prompt-interactive=Read your rules.";
const LINES: &str = "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\nWhen it ends, read what it brought and confirm each letter with \"ade mail ack <id>\" or a reply.\nStart it again before you end your turn.";

struct Qwen {
    agent: Agent,
    project: String,
    /// The processes that `child` in the tab starts.
    children: mpsc::Receiver<u32>,
}

impl Qwen {
    /// A role with this set, and its client with a first message.
    async fn start(core: &Core, set: &str) -> Self {
        let bin = core.root.path().canonicalize().unwrap().join("bin");
        let (started, children) = mpsc::channel();
        core.machine.register_program(
            "child",
            Arc::new(move |ctx: ProcCtx, _| {
                started.send(ctx.pid()).unwrap();
                while let Ok(None) = ctx.sleep(Duration::from_millis(20)) {}
            }),
        );
        let (send, launches) = mpsc::channel();
        fs::write(bin.join("qwen"), "").unwrap();
        core.machine.register_program(
            bin.join("qwen"),
            Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
                if args == ["--version"] {
                    ctx.write_out(b"0.31.1\n").unwrap();
                    return;
                }
                let session = args.iter().position(|arg| arg == "--session-id").unwrap();
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session: args[session + 1].clone(),
                    args,
                    input_bytes: Default::default(),
                })
                .unwrap();
                while let Ok(event) = ctx.next_event(true, BOUND) {
                    match event {
                        Event::Input(bytes) if bytes.starts_with(b"child") => {
                            ctx.spawn_child("child".into(), Vec::new(), false).unwrap();
                        }
                        Event::Eof | Event::Signal(_) => break,
                        _ => {}
                    }
                }
            }),
        );
        let mut owner = core.owner().await;
        let project = core.project("team");
        let home = core.root.path().join("qwen-home");
        fs::create_dir(&home).unwrap();
        let account = json!({"client": "qwen_code", "kind": "subscription", "path": home});
        let account = owner
            .mutation("account.register", account, Uuid::now_v7())
            .await;
        let args = json!({
            "project_id": project, "role": {"key": set, "title": set}, "client": "qwen_code",
            "account_id": ok(&account)["account"]["id"], "cwd": {"kind": "project"},
            "control": {"set": set}, "prompt": "Read your rules.",
        });
        let tab = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        let peer = Some(json!({"scheme": "peer"}));
        let (hook, _) = core.hello(launch.pid, peer, &["agents"]).await;
        let mut qwen = Self {
            agent: Agent {
                terminal: ok(&tab)["terminal"]["id"].as_str().unwrap().into(),
                role: ok(&tab)["role"]["id"].as_str().unwrap().into(),
                launch,
                hook,
            },
            project,
            children,
        };
        let start = json!({"source": "startup"});
        assert_eq!(qwen.reports(core, "SessionStart", start).await, None);
        qwen
    }

    async fn reports(&mut self, core: &Core, event: &str, payload: Value) -> Option<String> {
        let mut report = self.agent.report(event, payload);
        report.source = AdapterReportSource::QwenHook;
        if let Some(args) = stop_context_args(&report)
            && let Some(text) = self.agent.asks(&args).await
        {
            return Some(text);
        }
        let service = core.service();
        service.pty.adapter_report(&service, &report, None);
        None
    }

    fn turn(&self, turn: u32) -> Value {
        json!({"prompt_id": format!("{}########{turn}", self.agent.launch.session),
            "background_tasks": [], "crons": []})
    }

    /// The person's prompt. Nothing is reported where the client begins a turn itself.
    async fn begins(&mut self, core: &Core, turn: u32) {
        let mut prompt = self.turn(turn);
        prompt["prompt"] = json!("Fix the build");
        assert_eq!(self.reports(core, "UserPromptSubmit", prompt).await, None);
    }

    async fn stops(&mut self, core: &Core, turn: u32) -> Option<String> {
        // A `Stop` of the same millisecond as the last one is taken for that one.
        tokio::time::sleep(Duration::from_millis(5)).await;
        self.reports(core, "Stop", self.turn(turn)).await
    }

    fn looks(&self, core: &Core, at: i64) {
        let service = core.service();
        let terminal = &self.agent.terminal;
        service.pty.test_look_for_wait(&service, terminal, at);
    }

    /// A letter comes, and the wait ends with it.
    async fn hears_a_letter(&self, core: &Core, wait: &mut Client) {
        self.agent.mail(core, &self.project);
        let brought = wait.read().await;
        assert_eq!(ok(&brought)["state"], "met", "{brought}");
        let text = &ok(&brought)["messages"][0]["text"];
        assert_eq!(text, "ALPHA-1 is ready");
    }

    /// A process of the tab that a turn has started.
    fn child(&self, core: &Core) -> u32 {
        let service = core.service();
        service.pty.test_type(&self.agent.terminal, b"child\r");
        self.children.recv_timeout(BOUND).unwrap()
    }
}

/// Event: an agent does not start its wait. Each more request would be a call of the model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_is_asked_once_in_each_turn_also_in_one_that_its_client_began() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Qwen::start(&core, "lead").await;
    lead.begins(&core, 1).await;
    // No prompt is reported before the second turn and the third.
    for (turn, words) in [(1, REQUEST), (2, REQUEST), (3, ONE_LETTER_TO_QWEN)] {
        if turn == 3 {
            lead.agent.mail(&core, &lead.project);
        }
        let text = lead.stops(&core, turn).await;
        assert_eq!(text.as_deref(), Some(words), "turn {turn}");
        assert_eq!(lead.agent.state(&core), AdapterState::Running);
        for _ in 0..2 {
            assert_eq!(lead.stops(&core, turn).await, None, "turn {turn}");
            assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
        }
    }
    // Nothing tells this turn from another one.
    let unnamed = json!({"background_tasks": []});
    assert_eq!(lead.reports(&core, "Stop", unnamed).await, None);

    lead.begins(&core, 4).await;
    // The letter still lies there, so the first wait ends with it at once. The next one stays open.
    let (mut first, _) = core.capability(&lead.agent.launch).await;
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": 20_000});
    let brought = first.req("event.wait", args).await;
    assert_eq!(ok(&brought)["state"], "met", "{brought}");
    let _wait = lead.agent.hears(&core).await;
    assert_eq!(lead.stops(&core, 4).await, None);
    assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
}

/// Event: the agent starts its wait as the last thing of its turn, and the client reports the end
/// before the wait has reached the core.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_is_on_its_way_at_the_stop_is_seen() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Qwen::start(&core, "lead").await;
    lead.begins(&core, 1).await;
    let mut report = lead.agent.report("Stop", lead.turn(1));
    report.source = AdapterReportSource::QwenHook;
    let args = json!(stop_context_args(&report).unwrap());
    let peer = Some(json!({"scheme": "peer"}));
    let (mut hook, _) = core.hello(lead.agent.launch.pid, peer, &["agents"]).await;
    let (answer, _wait) = tokio::join!(hook.req(STOP_CONTEXT_OP, args), async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        lead.agent.hears(&core).await
    });
    assert_eq!(ok(&answer), &json!({}));
}

/// Event: a colleague writes to a role that has ended its turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_puts_it_to_work_until_its_next_stop() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Qwen::start(&core, "lead").await;
    lead.begins(&core, 1).await;
    let mut wait = lead.agent.hears(&core).await;
    assert_eq!(lead.stops(&core, 1).await, None);
    for turn in [2, 3] {
        assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
        lead.hears_a_letter(&core, &mut wait).await;
        assert_eq!(lead.agent.state(&core), AdapterState::Running);
        wait = lead.agent.hears(&core).await;
        assert_eq!(lead.stops(&core, turn).await, None);
    }
    assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
}

/// Event: a dialog of the client is open, so the end of the wait begins no turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_stands_again_after_a_minute_of_silence_when_no_turn_comes() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Qwen::start(&core, "lead").await;
    lead.begins(&core, 1).await;
    let mut wait = lead.agent.hears(&core).await;
    assert_eq!(lead.stops(&core, 1).await, None);
    // Read before the letter: a runner that stalls after it must not make the silence longer.
    let before = now();
    lead.hears_a_letter(&core, &mut wait).await;
    lead.looks(&core, before + 59_000);
    assert_eq!(lead.agent.state(&core), AdapterState::Running);
    lead.looks(&core, now() + SILENCE);
    assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
    let mut owner = core.owner().await;
    assert_eq!(lead.agent.deaf(&core, &mut owner).await, true);
}

/// Event: a worker ends its turn beside its wait, once with a build that runs on. Whoever stops the
/// agent or takes its work for over asks for this time (control.md 7.1).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn its_wait_is_no_work_and_a_command_beside_the_wait_is() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut worker = Qwen::start(&core, "worker").await;
    worker.begins(&core, 1).await;
    // The wait is a process of its own, as in a real tab.
    let pid = worker.child(&core);
    let client = std::mem::replace(&mut worker.agent.launch.pid, pid);
    let _wait = worker.agent.hears(&core).await;
    worker.agent.launch.pid = client;
    assert_eq!(worker.stops(&core, 1).await, None);
    let service = core.service();
    let terminal = &worker.agent.terminal;
    let since = || service.pty.test_work_since(&service, terminal);
    assert_eq!(since(), None);
    worker.child(&core);
    assert!(since().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_role_that_others_write_to_gets_the_lines_the_request_and_the_state() {
    for (set, prompt) in [
        ("lead", format!("{PROMPT}\n{LINES}")),
        ("agent", PROMPT.into()),
    ] {
        let core = Core::start(FakeContainment::Cgroup);
        let mut role = Qwen::start(&core, set).await;
        assert_eq!(role.agent.launch.args.last(), Some(&prompt), "{set}");
        if set == "lead" {
            continue;
        }
        role.begins(&core, 1).await;
        assert_eq!(role.stops(&core, 1).await, None);
        let mut wait = role.agent.hears(&core).await;
        role.hears_a_letter(&core, &mut wait).await;
        assert_eq!(role.agent.state(&core), AdapterState::WaitingInput);
        let mut owner = core.owner().await;
        assert_eq!(role.agent.deaf(&core, &mut owner).await, Value::Null);
    }
}
