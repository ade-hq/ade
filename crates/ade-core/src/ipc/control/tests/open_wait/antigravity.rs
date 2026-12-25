//! The same for a role on Antigravity. It reports the begin of each turn, but its `Stop` says only
//! that something goes on, and its status line whether that is a subagent.
use super::*;
use crate::{
    agents::{open_wait::BEGIN, prompt_context_args},
    pty::GateScope,
    wire::agents::PROMPT_CONTEXT_OP,
};

const PROMPT: &str = "--prompt-interactive=Read your rules.";
const LINES: &str = "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\nWhen it ends, read what it brought and confirm each letter with \"ade mail ack <id>\" or a reply.\nStart it again before you end your turn.";
const LETTER: &str = "This letter ended your wait. Before you end this turn, start it again in the background: ade event wait";
const LETTERS: &str = "These letters ended your wait. Before you end this turn, start it again in the background: ade event wait";
const USAGE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/antigravity/usage/recorded.json"
));

/// The recorded answer, with 60% of each limit used and an hour until its reset.
fn usage() -> Vec<u8> {
    let mut usage: Value = serde_json::from_slice(USAGE).unwrap();
    let groups = usage["command"]["data"]["groups"].as_array_mut().unwrap();
    for group in groups {
        for bucket in group["buckets"].as_array_mut().unwrap() {
            bucket["remaining_fraction"] = json!(0.4);
            bucket["reset_time"] = json!(crate::supervisor::timestamp(now() + 3_600_000));
        }
    }
    usage.to_string().into_bytes()
}

struct Agy {
    agent: Agent,
    project: String,
    account: String,
    /// The processes that `child` in the tab starts.
    children: mpsc::Receiver<u32>,
}

impl Agy {
    /// A role with this set on a Google subscription, and its client in its first turn.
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
        fs::write(bin.join("agy"), "").unwrap();
        core.machine.register_program(
            bin.join("agy"),
            Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
                if args == ["--version"] {
                    ctx.write_out(b"1.5.32\n").unwrap();
                    return;
                }
                if args == ["usage", "--json"] {
                    ctx.write_out(&usage()).unwrap();
                    return;
                }
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session: Uuid::now_v7().to_string(),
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
        let home = core.service().platform.paths.home().to_owned();
        let home = home.join(".gemini/antigravity-cli");
        fs::create_dir_all(&home).unwrap();
        let account = json!({"client": "antigravity", "kind": "subscription", "path": home,
            "label": "agy-one", "overage": "none"});
        let account = owner
            .mutation("account.register", account, Uuid::now_v7())
            .await;
        let account = ok(&account)["account"]["id"].as_str().unwrap().to_owned();
        let args = json!({
            "project_id": project, "role": {"key": set, "title": set}, "client": "antigravity",
            "account_id": account, "cwd": {"kind": "project"}, "control": {"set": set},
            "prompt": "Read your rules.",
        });
        let tab = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        let peer = Some(json!({"scheme": "peer"}));
        let (hook, _) = core.hello(launch.pid, peer, &["agents"]).await;
        let mut agy = Self {
            agent: Agent {
                terminal: ok(&tab)["terminal"]["id"].as_str().unwrap().into(),
                role: ok(&tab)["role"]["id"].as_str().unwrap().into(),
                launch,
                hook,
            },
            project,
            account,
            children,
        };
        assert_eq!(agy.reports(core, "SessionStart", json!({})).await, None);
        agy.begins(core).await;
        agy
    }

    fn report(&self, event: &str, mut payload: Value) -> ReportArgs {
        let session = json!(self.agent.launch.session);
        if event == "statusline" {
            payload["conversation_id"] = session;
        } else {
            payload["hookEventName"] = json!(event);
            payload["conversationId"] = session.clone();
            payload["rootConversationId"] = session;
        }
        ReportArgs {
            source: AdapterReportSource::AntigravityHook,
            payload: object(payload),
            ..self.agent.report(event, json!({}))
        }
    }

    async fn reports(&mut self, core: &Core, event: &str, payload: Value) -> Option<String> {
        let report = self.report(event, payload);
        if let Some(args) = stop_context_args(&report)
            && let Some(text) = self.agent.asks(&args).await
        {
            return Some(text);
        }
        let service = core.service();
        let outcome = service.pty.adapter_report(&service, &report, None);
        let accepted = matches!(outcome, crate::agents::ReportOutcome::Accepted);
        assert!(accepted, "{event}");
        let args = prompt_context_args(&report)?;
        let reply = self.agent.hook.req(PROMPT_CONTEXT_OP, json!(args)).await;
        ok(&reply)["text"].as_str().map(str::to_owned)
    }

    /// A call of the model, by its number in the turn, and what the agent is told with it.
    async fn calls(&mut self, core: &Core, number: u32) -> Option<String> {
        let call = json!({"invocationNum": number});
        self.reports(core, "PreInvocation", call).await
    }

    /// A turn at whose begin the agent is told nothing.
    async fn begins(&mut self, core: &Core) {
        assert_eq!(self.calls(core, 0).await, None);
    }

    /// The end of a turn, which asks for nothing.
    async fn stops(&mut self, core: &Core, idle: bool) {
        let end = json!({"terminationReason": "NO_TOOL_CALL", "error": "", "fullyIdle": idle,
            "continuationActive": false, "executionNum": 0});
        assert_eq!(self.reports(core, "Stop", end).await, None);
    }

    /// The end of a turn beside a wait or anything else that goes on.
    async fn leaves_something(&mut self, core: &Core) {
        self.stops(core, false).await;
    }

    /// The status line of the idle client, with a subagent in this status.
    async fn shows(&mut self, core: &Core, subagent: Option<&str>) {
        let mut line = json!({"agent_state": "idle"});
        if let Some(status) = subagent {
            line["subagents"] = json!([{"name": "self", "status": status}]);
        }
        assert_eq!(self.reports(core, "statusline", line).await, None);
    }

    /// `ade event wait` in a process of its own, as in a real tab.
    async fn hears(&mut self, core: &Core) -> Client {
        let pid = self.child(core);
        let client = std::mem::replace(&mut self.agent.launch.pid, pid);
        let wait = self.agent.hears(core).await;
        self.agent.launch.pid = client;
        wait
    }

    /// A process of the tab that a turn has started. The message that starts it begins a turn.
    fn child(&self, core: &Core) -> u32 {
        let service = core.service();
        service.pty.test_type(&self.agent.terminal, b"child\r");
        self.children.recv_timeout(BOUND).unwrap()
    }

    /// What is asked before the agent is stopped or its work is taken for over.
    fn works(&self, core: &Core) -> bool {
        let service = core.service();
        let since = service.pty.test_work_since(&service, &self.agent.terminal);
        since.is_some()
    }

    fn over_its_ceiling(&self, core: &Core) {
        let set = "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1";
        assert_eq!(core.db().execute(set, [&self.account]).unwrap(), 1);
    }

    /// A check that finds the bound reached and lets the agent run.
    async fn is_not_cut(&self, core: &Core, why: &str) {
        const HELD: &str = "account.gate_pending";
        let seen = told(core, HELD);
        let service = core.service();
        let scope = GateScope::Project(self.project.clone());
        service.pty.check_gates(&service, scope);
        until(why, || told(core, HELD) > seen).await;
        assert_eq!(self.ended(core), None, "{why}");
    }

    /// The bound holds its stop back for work of the agent's own.
    fn stop_waits(&self, core: &Core) -> bool {
        let service = core.service();
        let until = service.pty.test_command_wait(&self.agent.terminal);
        until.is_some()
    }

    fn ended(&self, core: &Core) -> Option<String> {
        let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
        let terminal = [&self.agent.terminal];
        core.db()
            .query_row(ended, terminal, |row| row.get(0))
            .unwrap()
    }
}

/// Event: an agent does not start its wait, and a person writes to it. The launch has told it at the
/// begin of its first turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_is_told_once_at_the_begin_of_each_turn_without_a_wait() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Agy::start(&core, "lead").await;
    for turn in [2, 3] {
        lead.stops(&core, true).await;
        assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
        let told = lead.calls(&core, 0).await;
        assert_eq!(told.as_deref(), Some(BEGIN), "turn {turn}");
        assert_eq!(lead.agent.state(&core), AdapterState::Running);
        assert_eq!(lead.calls(&core, 1).await, None, "turn {turn}");
    }
    // Letters that come while it works begin no turn, so the next one tells it again.
    lead.agent.mail(&core, &lead.project);
    lead.agent.mail(&core, &lead.project);
    let mail = json!({"for": [{"kind": "mail"}], "wait_ms": 1_000});
    let (mut wait, _) = core.capability(&lead.agent.launch).await;
    let brought = wait.req("event.wait", mail).await;
    assert_eq!(ok(&brought)["note"], LETTERS);
    lead.stops(&core, true).await;
    assert_eq!(lead.calls(&core, 0).await.as_deref(), Some(BEGIN));
}

/// Event: a colleague writes to a role that has ended its turn. The client reports the turn that
/// the end of the wait begins, so nothing but that report puts the role to work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_reaches_it_while_it_stands_and_the_client_reports_the_turn() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Agy::start(&core, "lead").await;
    let mut wait = lead.hears(&core).await;
    lead.begins(&core).await;
    lead.leaves_something(&core).await;
    lead.shows(&core, None).await;
    assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
    lead.agent.mail(&core, &lead.project);
    let brought = wait.read().await;
    assert_eq!(ok(&brought)["state"], "met", "{brought}");
    assert_eq!(ok(&brought)["note"], LETTER);
    assert_eq!(lead.agent.state(&core), AdapterState::WaitingInput);
    // The letter has just told it, so the begin of its turn does not.
    lead.begins(&core).await;
    assert_eq!(lead.agent.state(&core), AdapterState::Running);
    lead.stops(&core, true).await;
    assert_eq!(lead.calls(&core, 0).await.as_deref(), Some(BEGIN));
}

/// Event: a worker ends its turn beside its wait, once with a subagent and once with a build that
/// runs on. Whoever stops the agent or takes its work for over asks for this (control.md 7.1).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn its_wait_is_no_work_and_a_subagent_or_a_command_beside_the_wait_is() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut worker = Agy::start(&core, "worker").await;
    let _wait = worker.hears(&core).await;
    worker.begins(&core).await;
    worker.leaves_something(&core).await;
    assert!(worker.works(&core), "no line has said what goes on");
    // The order of the real client: the first line does not name the subagent yet, and the list
    // keeps it after its end.
    for (subagent, works) in [
        (None, false),
        (Some("running"), true),
        (Some("completed"), false),
    ] {
        worker.shows(&core, subagent).await;
        assert_eq!(worker.works(&core), works, "{subagent:?}");
    }
    worker.child(&core);
    worker.begins(&core).await;
    worker.leaves_something(&core).await;
    worker.shows(&core, None).await;
    assert!(worker.works(&core), "a command beside the wait");
}

/// The single agent of a project keeps no wait open, so one that it has started is its work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_role_that_others_write_to_gets_the_texts_and_a_wait_that_is_no_work() {
    for (set, prompt) in [
        ("lead", format!("{PROMPT}\n{LINES}")),
        ("agent", PROMPT.into()),
    ] {
        let core = Core::start(FakeContainment::Cgroup);
        let mut role = Agy::start(&core, set).await;
        assert_eq!(role.agent.launch.args.last(), Some(&prompt), "{set}");
        if set == "lead" {
            continue;
        }
        role.stops(&core, true).await;
        role.begins(&core).await;
        let mut wait = role.hears(&core).await;
        role.begins(&core).await;
        role.leaves_something(&core).await;
        role.shows(&core, None).await;
        assert!(role.works(&core));
        role.agent.mail(&core, &role.project);
        assert_eq!(ok(&wait.read().await)["note"], Value::Null);
    }
}

/// Event: the account reaches its ceiling while a lead works, and the lead ends its turn with its
/// wait open, as it always does. A command would hold the stop for an hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reached_bound_stops_it_at_the_end_of_its_turn_beside_its_wait() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Agy::start(&core, "lead").await;
    let _wait = lead.hears(&core).await;
    lead.begins(&core).await;
    lead.over_its_ceiling(&core);
    lead.is_not_cut(&core, "a turn runs").await;
    // The turn is longer than the gate's quiet time after a key, so no check is due for that.
    tokio::time::sleep(Duration::from_millis(2_200)).await;
    lead.leaves_something(&core).await;
    until(
        "a stop that waits, since no line has said what goes on",
        || lead.stop_waits(&core),
    )
    .await;
    // Nothing but this line asks for the next check.
    lead.shows(&core, None).await;
    until("the stop at the end of the turn", || {
        lead.ended(&core).is_some()
    })
    .await;
}

/// Event: the same with a subagent. The line that names it comes 0.35 s after the first one, and the
/// gate's two quiet seconds are longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reached_bound_does_not_cut_a_subagent_that_the_first_line_does_not_name() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut lead = Agy::start(&core, "lead").await;
    lead.over_its_ceiling(&core);
    let _wait = lead.hears(&core).await;
    // The tab was busy a moment ago, as at the end of any real turn.
    let service = core.service();
    let terminal = &lead.agent.terminal;
    service.pty.test_type(terminal, b"Go on\r");
    lead.begins(&core).await;
    // The turn takes longer than the millisecond in which its Enter was pressed.
    tokio::time::sleep(Duration::from_millis(5)).await;
    lead.leaves_something(&core).await;
    lead.shows(&core, None).await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    lead.shows(&core, Some("running")).await;
    tokio::time::sleep(Duration::from_millis(2_200)).await;
    lead.is_not_cut(&core, "a subagent works").await;
    assert!(lead.stop_waits(&core), "for the subagent");
    lead.shows(&core, Some("completed")).await;
    until("the stop after the subagent", || {
        lead.ended(&core).is_some()
    })
    .await;
}
