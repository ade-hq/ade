//! The open wait of a team's role in Claude Code's terminal (docs/contracts/tasks.md 3.3): what its
//! `Stop` is answered without one, and the mark of a role that stands without one.
use super::*;
use crate::{
    agents::{ReportOutcome, open_wait::REQUEST, stop_context_args, turn_end::OwnWork},
    ipc::object,
    store::tasks::NewMail,
    wire::{
        agents::{
            AccountClient, AdapterNote, AdapterReportSource, AdapterState, PromptContextArgs,
            ReportArgs, STOP_CONTEXT_OP,
        },
        tasks::{TaskActor, TaskMailKind, TaskMailbox},
    },
};

mod antigravity;
mod qwen;
mod unread;

const ONE_LETTER: &str = "You have 1 unread message. Read it: ade mail inbox. Confirm it: ade mail ack <id>. Then start your wait in the background: ade event wait";
const TWO_LETTERS: &str = "You have 2 unread messages. Read them: ade mail inbox. Confirm each: ade mail ack <id>. Then start your wait in the background: ade event wait";

const TURN_ENDED: &str = "notifications.turn_ended";
/// What Claude Code begins a turn with when a background command of the agent has ended.
const NOTICE: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";
/// Longer than a role is silent before it counts as deaf.
const SILENCE: i64 = 61_000;

/// A role's client whose hooks go the way of the forwarder: a `Stop` asks first.
struct Agent {
    terminal: String,
    role: String,
    launch: Launch,
    hook: Client,
}

impl Agent {
    async fn start(core: &Core, owner: &mut Client, team: &Team, key: &str) -> Self {
        let (tab, launch) = core
            .launch(owner, &team.project, &team.account, key, key)
            .await;
        // The process of the hook is the agent's own child, so it needs no other proof.
        let (hook, welcome) = core
            .hello(launch.pid, Some(json!({"scheme": "peer"})), &["agents"])
            .await;
        assert_eq!(welcome["principal"]["kind"], "role");
        let mut agent = Self {
            terminal: tab["terminal"]["id"].as_str().unwrap().into(),
            role: tab["role"]["id"].as_str().unwrap().into(),
            launch,
            hook,
        };
        let start = json!({"source": "startup"});
        assert_eq!(agent.reports(core, "SessionStart", start).await, None);
        agent
    }

    /// The client's reminder that it stands at its prompt.
    async fn stands(&mut self, core: &Core) -> Option<String> {
        let idle = json!({"notification_type": "idle_prompt"});
        self.reports(core, "Notification", idle).await
    }

    fn report(&self, event: &str, mut payload: Value) -> ReportArgs {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.launch.session);
        ReportArgs {
            terminal_id: self.terminal.clone(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        }
    }

    /// One hook of the client. The core's words, when it has some, and then no report.
    async fn reports(&mut self, core: &Core, event: &str, payload: Value) -> Option<String> {
        let report = self.report(event, payload);
        if let Some(args) = stop_context_args(&report)
            && let Some(text) = self.asks(&args).await
        {
            return Some(text);
        }
        let service = core.service();
        service.pty.adapter_report(&service, &report, None);
        None
    }

    async fn asks(&mut self, args: &PromptContextArgs) -> Option<String> {
        let reply = self.hook.req(STOP_CONTEXT_OP, json!(args)).await;
        ok(&reply)["text"].as_str().map(str::to_owned)
    }

    async fn stops(&mut self, core: &Core) -> Option<String> {
        self.reports(core, "Stop", json!({"background_tasks": []}))
            .await
    }

    async fn begins(&mut self, core: &Core, message: &str) {
        let prompt = json!({"prompt": message});
        assert_eq!(self.reports(core, "UserPromptSubmit", prompt).await, None);
    }

    /// The bytes that the client has got from its tab.
    fn typed(&self) -> usize {
        let bytes = &self.launch.input_bytes;
        bytes.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn args(&self) -> PromptContextArgs {
        stop_context_args(&self.report("Stop", json!({}))).unwrap()
    }

    fn state(&self, core: &Core) -> AdapterState {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let adapter = store.claude_generation(&self.terminal, 1).unwrap();
        adapter.unwrap().binding.state
    }

    /// The core's look at the role a minute of silence from now, and what the clients are shown.
    async fn deaf(&self, core: &Core, owner: &mut Client) -> Value {
        let service = core.service();
        let later = now() + SILENCE;
        service
            .pty
            .test_look_for_wait(&service, &self.terminal, later);
        self.shown(owner).await["deaf"].clone()
    }

    async fn shown(&self, owner: &mut Client) -> Value {
        let list = owner.req("terminal.list", json!({})).await;
        let tabs = ok(&list)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == self.terminal.as_str());
        tab.unwrap().clone()
    }

    /// `ade event wait` in the background, open once this returns.
    async fn waits(&self, core: &Core, conditions: Value) -> Client {
        let service = core.service();
        let calls = || service.mail.waits.calls(&self.terminal, 1);
        let before = calls();
        let (mut wait, _) = core.capability(&self.launch).await;
        let args = json!({"for": conditions, "wait_ms": 20_000});
        wait.send(&json!({"t": "req", "id": 1, "op": "event.wait", "args": args}))
            .await;
        // The core reads a wait beside the connection's other requests, so only its list proves
        // that the wait is open.
        until("the open wait", || {
            calls().iter().any(|call| !before.contains(call))
        })
        .await;
        wait
    }

    async fn hears(&self, core: &Core) -> Client {
        self.waits(core, json!([{"kind": "mail"}])).await
    }

    /// Whether the core lists an open wait that takes this role's mail.
    fn listed(&self, core: &Core) -> bool {
        let service = core.service();
        let waits = &service.mail.waits;
        waits.takes_mail_now(&self.role, &self.terminal, 1)
    }

    fn mail(&self, core: &Core, project: &str) {
        let shared = core.service().store_handle().unwrap();
        let message = NewMail {
            id: Uuid::now_v7().to_string(),
            project_id: project.into(),
            task_id: None,
            from: TaskActor::Owner,
            owner_source: None,
            to: TaskMailbox::Role {
                role_id: self.role.clone(),
            },
            kind: TaskMailKind::Note,
            text: "ALPHA-1 is ready".into(),
            reply_to: None,
            sent_at: now(),
        };
        let mut store = shared.lock().unwrap();
        store.apply(&[Change::PutMail(&message)]).unwrap();
        drop(store);
        core.service().mail.waits.changed.notify_waiters();
    }
}

struct Team {
    project: String,
    account: String,
}

async fn team(core: &Core) -> (Client, Team) {
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    (owner, Team { project, account })
}

async fn until(what: &str, mut holds: impl FnMut() -> bool) {
    tokio::time::timeout(BOUND, async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waiting for {what}"));
}

fn told(core: &Core, stage: &'static str) -> usize {
    let trace = core.trace.0.lock().unwrap();
    trace
        .iter()
        .filter(|event| event.stage == Stage::Core(stage))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_without_a_wait_is_asked_once_in_a_turn_and_nobody_is_told_of_its_end() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    for key in ["pm", "lead"] {
        let mut agent = Agent::start(&core, &mut owner, &team, key).await;
        let mut keys = 0;
        for message in ["Fix the build", "And the tests"] {
            let before = told(&core, TURN_ENDED);
            let line = format!("{message}\r");
            keys += line.len();
            core.service()
                .pty
                .test_type(&agent.terminal, line.as_bytes());
            agent.begins(&core, message).await;
            assert_eq!(agent.stops(&core).await.as_deref(), Some(REQUEST), "{key}");
            assert_eq!(agent.state(&core), AdapterState::Running);
            assert_eq!(told(&core, TURN_ENDED), before);

            // It did not start the wait: this `Stop` ends the turn.
            assert_eq!(agent.stops(&core).await, None);
            assert_eq!(agent.state(&core), AdapterState::WaitingInput);
            // Only the PM's answers go to the person.
            let answered = usize::from(key == "pm");
            assert_eq!(told(&core, TURN_ENDED), before + answered);
        }
        // Nothing is typed into the tab but the person's own lines.
        until("the lines", || agent.typed() >= keys).await;
        assert_eq!(agent.typed(), keys);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_another_hook_continued_is_asked_at_its_next_stop_and_still_once() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;

    // The wait ends during the check that a hook of the owner sent the lead on for.
    lead.begins(&core, "Fix the build").await;
    let wait = lead.hears(&core).await;
    assert_eq!(lead.stops(&core).await, None);
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);
    drop(wait);
    until("the end of the wait", || !lead.listed(&core)).await;
    // The check takes its time: the next `Stop` is a later one.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let continued = json!({"background_tasks": [], "stop_hook_active": true});
    let text = lead.reports(&core, "Stop", continued.clone()).await;
    assert_eq!(text.as_deref(), Some(REQUEST));
    assert_eq!(lead.state(&core), AdapterState::Running);
    assert_eq!(lead.reports(&core, "Stop", continued).await, None);
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_takes_the_mail_is_seen_in_the_list_or_in_the_clients_work() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let named = |command: &str| {
        json!({"background_tasks": [
            {"id": "b1", "type": "shell", "status": "running", "command": command},
        ]})
    };

    lead.begins(&core, "Fix the build").await;
    let wait = named("ade event wait");
    assert_eq!(lead.reports(&core, "Stop", wait).await, None);
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);

    lead.begins(&core, "And the tests").await;
    let wait = lead.hears(&core).await;
    assert!(lead.listed(&core));
    assert_eq!(lead.stops(&core).await, None);
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);
    drop(wait);
    until("the end of the wait", || !lead.listed(&core)).await;

    // A wait for one message leaves the mailbox alone, so the lead would hear nothing.
    lead.mail(&core, &team.project);
    let id: String = core
        .db()
        .query_row("SELECT id FROM messages", [], |row| row.get(0))
        .unwrap();
    lead.begins(&core, "Now the docs").await;
    let side = json!([{"kind": "delivered", "message_id": id}]);
    let _side = lead.waits(&core, side).await;
    let work = named("ade event wait --no-mail --ci abc123");
    let text = lead.reports(&core, "Stop", work).await;
    assert_eq!(text.as_deref(), Some(ONE_LETTER));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_is_asked_while_a_stop_is_pending_and_a_wait_given_up_is_none() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let (service, terminal) = (core.service(), lead.terminal.clone());
    let pending = || service.pty.test_pending_stops(&terminal);
    assert_eq!(pending(), 0);

    lead.begins(&core, "Fix the build").await;
    let role = lead.role.clone();
    let restart = |wait_ms: u32| {
        json!({
            "role_id": role, "expect_generation": 1, "session": "new", "wait_ms": wait_ms,
        })
    };
    // The restart gives up: the role works on, and its count is back.
    let refused = owner
        .mutation("agent.relaunch", restart(100), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "not_idle", "{refused}");
    assert_eq!(pending(), 0);
    assert_eq!(lead.stops(&core).await.as_deref(), Some(REQUEST));
    lead.begins(&core, "And the tests").await;

    let args = restart(20_000);
    let restarted =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    until("the pending restart", || pending() == 1).await;
    assert_eq!(lead.stops(&core).await, None);
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);
    assert_eq!(lead.stands(&core).await, None);
    let restarted = restarted.await.unwrap();
    assert_eq!(ok(&restarted)["terminal"]["generation"], 2);
    assert_eq!(pending(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_the_core_comes_to_too_late_leaves_the_turn_ended() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    lead.begins(&core, "Fix the build").await;
    // The hook gave the request up while it stood at a lock, and has reported the end since.
    let received = now();
    let service = core.service();
    service
        .pty
        .adapter_report(&service, &lead.report("Stop", json!({})), None);
    let late = service
        .pty
        .stop_request_of(&service, &lead.args(), received);
    assert_eq!(late, None);
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);
    // A request that did not count is none: a later `Stop` of the same turn is asked.
    let later = service
        .pty
        .stop_request_of(&service, &lead.args(), now() + 1);
    assert_eq!(later.as_deref(), Some(REQUEST));
}

/// Event: a worker has ended its turn with a question, and the answer lies in its mailbox.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_a_reviewer_and_a_duty_are_asked_too_and_told_of_their_unread_mail() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    for key in ["worker", "reviewer", "duty"] {
        let mut agent = Agent::start(&core, &mut owner, &team, key).await;
        for (letters, words) in [REQUEST, ONE_LETTER, TWO_LETTERS].into_iter().enumerate() {
            if letters > 0 {
                agent.mail(&core, &team.project);
            }
            // Each turn begins at a time of its own.
            tokio::time::sleep(Duration::from_millis(5)).await;
            agent.begins(&core, "Fix the build").await;
            let text = agent.stops(&core).await;
            assert_eq!(text.as_deref(), Some(words), "{key}");
            assert_eq!(agent.state(&core), AdapterState::Running);
            assert_eq!(agent.stops(&core).await, None, "{key}: once in a turn");
            assert_eq!(agent.state(&core), AdapterState::WaitingInput);
        }
        assert_eq!(agent.deaf(&core, &mut owner).await, true, "{key}");
    }
}

/// The core stops it after its return, so it has nothing left to hear.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_with_a_pending_return_stop_is_neither_asked_nor_deaf() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut worker = Agent::start(&core, &mut owner, &team, "worker").await;
    assert_eq!(worker.deaf(&core, &mut owner).await, true);
    let stop = "INSERT INTO task_return_stops (terminal_id, generation, owner_input, observation)
                VALUES (?1, 1, 0, 0)";
    core.db().execute(stop, [&worker.terminal]).unwrap();
    assert_eq!(worker.deaf(&core, &mut owner).await, Value::Null);
    worker.begins(&core, "Hand it in").await;
    assert_eq!(worker.stops(&core).await, None);
    assert_eq!(worker.state(&core), AdapterState::WaitingInput);
    assert_eq!(worker.deaf(&core, &mut owner).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_set_agent_a_dialogue_and_another_client_are_neither_asked_nor_deaf() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut single = Agent::start(&core, &mut owner, &team, "agent").await;
    single.begins(&core, "Fix the build").await;
    assert_eq!(single.stops(&core).await, None);
    assert_eq!(single.state(&core), AdapterState::WaitingInput);
    assert_eq!(single.deaf(&core, &mut owner).await, Value::Null);

    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    lead.begins(&core, "Fix the build").await;
    let shared = core.service().store_handle().unwrap();
    // The same role as a dialogue, then under another client: the core has a way of its own to
    // wake the first, and knows no such background work of the second.
    let change = |dialogue: bool, client: AccountClient| {
        let mut store = shared.lock().unwrap();
        let mut adapter = store.claude_generation(&lead.terminal, 1).unwrap().unwrap();
        adapter.binding.notes.clear();
        if dialogue {
            adapter.binding.notes.push(AdapterNote::ManagedDialogue);
        }
        store.save_claude(&lead.terminal, &adapter).unwrap();
        drop(store);
        core.db()
            .execute(
                "UPDATE roles SET client = ?2 WHERE id = ?1",
                params![lead.role, json!(client).as_str()],
            )
            .unwrap();
    };
    let args = lead.args();
    for (dialogue, client) in [
        (true, AccountClient::ClaudeCode),
        (false, AccountClient::QwenCode),
    ] {
        change(dialogue, client);
        let reply = lead.hook.req(STOP_CONTEXT_OP, json!(args)).await;
        assert_eq!(ok(&reply), &json!({}), "{client:?}");
    }
    change(false, AccountClient::ClaudeCode);
    let reply = lead.hook.req(STOP_CONTEXT_OP, json!(args)).await;
    assert_eq!(ok(&reply)["text"], REQUEST);
    // Only the hook of the role's own process may ask.
    let refused = owner.req(STOP_CONTEXT_OP, json!(args)).await;
    reason(&refused, "capability_required");
}

/// Event: a project's single agent ends its turn beside a wait that it has started. It keeps none
/// open, so its work goes on (tasks.md 2.4, point 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_the_set_agent_names_at_the_end_of_its_turn_is_work() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut single = Agent::start(&core, &mut owner, &team, "agent").await;
    single.begins(&core, "Fix the build").await;
    let wait =
        json!({"id": "b1", "type": "shell", "status": "running", "command": "ade event wait"});
    let whole = json!({"background_tasks": [wait], "session_crons": []});
    assert_eq!(single.reports(&core, "Stop", whole).await, None);
    assert_eq!(single.state(&core), AdapterState::WaitingInput);
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let adapter = store.claude_generation(&single.terminal, 1).unwrap();
    let turn = adapter.unwrap().turn;
    assert_eq!(turn.own_work(), OwnWork::GoesOn);
    assert!(!turn.left_nothing());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_that_stands_without_a_wait_is_deaf_until_a_wait_opens_or_a_turn_begins() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let nothing = Value::Null;

    // After a start without a turn, and not before a minute has passed.
    assert_eq!(lead.shown(&mut owner).await["deaf"], nothing);
    assert_eq!(lead.deaf(&core, &mut owner).await, true);
    assert!(lead.shown(&mut owner).await.get("waits").is_none());

    // A wait opens, and it ends without a new one.
    let wait = lead.hears(&core).await;
    assert_eq!(lead.deaf(&core, &mut owner).await, nothing);
    drop(wait);
    until("the end of the wait", || !lead.listed(&core)).await;
    let service = core.service();
    let look = |at| service.pty.test_look_for_wait(&service, &lead.terminal, at);
    // The client repeats short waits, so a gap between two is no deafness. It takes a minute.
    let waits = &service.mail.waits;
    let (_, closed) = waits.quiet_activity(&lead.role, &lead.terminal, 1);
    assert!(!look(closed.unwrap() + 59_000));
    assert!(look(now() + SILENCE));
    assert_eq!(lead.shown(&mut owner).await["deaf"], true);

    let escape = json!({"source": "user", "reason": "interrupt", "via": "terminal"});
    let error = json!({"error": "server_error"});
    let limit = json!({"error": "rate_limit"});
    for (event, payload) in [
        ("Interrupt", escape),
        ("StopFailure", error),
        ("StopFailure", limit),
    ] {
        // It goes with the turn's begin, and a turn is never deaf.
        lead.begins(&core, "Fix the build").await;
        assert_eq!(lead.shown(&mut owner).await["deaf"], nothing);
        assert_eq!(lead.deaf(&core, &mut owner).await, nothing);
        assert_eq!(lead.reports(&core, event, payload.clone()).await, None);
        assert_eq!(lead.shown(&mut owner).await["deaf"], nothing);
        assert_eq!(lead.deaf(&core, &mut owner).await, true, "{payload}");
    }

    // The client's reminder that it stands is neither a wait nor a turn.
    assert_eq!(lead.stands(&core).await, None);
    let service = core.service();
    assert!(
        !service
            .pty
            .test_look_for_wait(&service, &lead.terminal, now())
    );
    assert_eq!(lead.shown(&mut owner).await["deaf"], true);
}

/// F22: the client wakes the lead by itself when its wait ends, and the draft stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hand_in_wakes_a_lead_with_a_draft_and_its_wait_opens_again_or_it_is_deaf() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let mut wait = lead.hears(&core).await;
    lead.begins(&core, "Take ALPHA-1").await;
    assert_eq!(lead.stops(&core).await, None);
    let service = core.service();
    let typed = || service.pty.test_prompt_last_write(&lead.terminal);
    let before = typed();
    service.pty.test_type(&lead.terminal, b"And the ");
    until("the draft", || typed() != before).await;
    // Claude's idle report counts five seconds after the last input.
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    let ended = told(&core, TURN_ENDED);

    // The first lead starts its wait again, the second time it does not.
    for again in [true, false] {
        lead.mail(&core, &team.project);
        let brought = wait.read().await;
        assert_eq!(ok(&brought)["state"], "met", "{brought}");
        assert_eq!(ok(&brought)["messages"][0]["text"], "ALPHA-1 is ready");
        until("the end of the wait", || !lead.listed(&core)).await;
        lead.begins(&core, NOTICE).await;
        assert_eq!(lead.state(&core), AdapterState::Running);
        let (mut inbox, _) = core.capability(&lead.launch).await;
        let read = inbox.req("mail.inbox", json!({})).await;
        let messages = ok(&read)["messages"].as_array().unwrap();
        let ids: Vec<_> = messages.iter().map(|message| &message["id"]).collect();
        let ack = inbox.req("mail.ack", json!({"message_ids": ids})).await;
        assert_eq!(ok(&ack)["messages"][0]["delivery"]["state"], "acked");
        assert_eq!(lead.stops(&core).await.as_deref(), Some(REQUEST));
        if again {
            wait = lead.hears(&core).await;
        }
        assert_eq!(lead.stops(&core).await, None);
        assert_eq!(lead.state(&core), AdapterState::WaitingInput);
        assert_eq!(lead.listed(&core), again);
        let deaf = if again { Value::Null } else { json!(true) };
        assert_eq!(lead.deaf(&core, &mut owner).await, deaf);

        // The draft is where it was, and still counts as one.
        assert_eq!(lead.stands(&core).await, None);
        let restart = json!({
            "role_id": lead.role, "expect_generation": 1, "session": "new", "wait_ms": 100,
        });
        let kept = owner
            .mutation("agent.relaunch", restart, Uuid::now_v7())
            .await;
        assert_eq!(kept["error"]["code"], "not_idle", "{kept}");
        assert_eq!(kept["error"]["details"]["reason"], "draft_possible");
        assert_eq!(lead.typed(), "And the ".len());
    }
    assert_eq!(told(&core, TURN_ENDED), ended);
}

/// A connection of another program in the middle of a write to the store.
fn other_writer(core: &Core) -> Connection {
    let state = core.service().platform.paths.dirs().state.clone();
    hold_store(&state.join("ade.sqlite3"), WRITING)
}

/// Event: another program holds the store for a moment, and the client's turn ends then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_report_is_kept_when_another_writer_lets_go_at_once() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    lead.begins(&core, "Fix the build").await;

    let held = other_writer(&core);
    let report = lead.report("Stop", json!({}));
    let service = core.service();
    let shared = service.store_handle().unwrap();
    // Each look lets the store go at once: a case that fails while it holds the lock poisons it,
    // and the core's own threads then end the whole test program.
    let wait = shared.lock().unwrap().busy_timeout_ms();
    assert_eq!(wait, 250);
    // The other writer goes when the report has met it, however slow the machine is.
    let asked = shared.lock().unwrap().let_go_when_asked(held);
    let outcome = service.pty.adapter_report(&service, &report, None);

    assert!(
        asked.try_recv().is_ok(),
        "SQLite did not ask the core to wait"
    );
    assert!(matches!(outcome, ReportOutcome::Accepted));
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);
}

/// Event: another program holds the store for longer than the core waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_report_waits_no_longer_than_the_bound_for_a_held_store() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    lead.begins(&core, "Fix the build").await;
    let before = lead.state(&core);

    let held = other_writer(&core);
    let report = lead.report("Stop", json!({}));
    let service = core.service();
    let started = std::time::Instant::now();
    let outcome = service.pty.adapter_report(&service, &report, None);
    let waited = started.elapsed();

    assert!(matches!(outcome, ReportOutcome::StoreUnavailable));
    assert_eq!(lead.state(&core), before);
    // Held until the state is read: let go, the core writes this report by itself.
    drop(held);
    // The core waits 250 ms, a little less by a coarse clock. SQLite's own default is 5 s.
    assert!(
        waited >= Duration::from_millis(200) && waited < Duration::from_secs(3),
        "{waited:?}"
    );
}
