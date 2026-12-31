//! A letter that lies unread beside an idle agent that nothing wakes (docs/contracts/waiting.md 2,
//! `unread`), on Codex, which has no way to be woken.
use std::io::Write as _;

use super::*;
use crate::{
    store::tasks::NewMail,
    wire::{
        accounts::AccountMoveBlocked,
        tasks::{TaskActor, TaskMailKind, TaskMailbox},
    },
};

const NOTICE: &str = "notifications.owner_idle_unread";
const MINUTE: i64 = 60_000;
/// Longer than an agent is idle before its letter asks for the person.
const IDLE: i64 = 61_000;
/// More than two looks of the core at a tab, which come once a second.
const TWO_LOOKS: Duration = Duration::from_millis(2_500);
/// How long the core has to mark the letters of an answered inbox as read.
const READ_BOUND: Duration = Duration::from_secs(10);

struct Worker {
    owner: Client,
    launches: mpsc::Receiver<Launch>,
    account: Account,
    project: String,
    role: String,
    terminal: Value,
    launch: Launch,
}

/// The window of this build, which knows the reason.
async fn window(core: &Core) -> Client {
    drop(core.owner().await);
    let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
    let (window, welcome) = core.hello(core.owner_pid, None, &features).await;
    let agreed = welcome["features"].as_array().unwrap();
    assert!(agreed.contains(&json!("unread_wait")), "{welcome}");
    window
}

fn told(core: &Core) -> usize {
    let trace = core.trace.0.lock().unwrap();
    let notice = |event: &&TraceEvent| event.stage == Stage::Core(NOTICE);
    trace.iter().filter(notice).count()
}

// Carrier only. With no native process in the table, let record_codex publish its
// own verdict before the test tries to supply the stand-in's host.
fn empty_process_table(core: &Core) -> Arc<RebootCodexProcesses> {
    Arc::new(RebootCodexProcesses {
        machine: core.machine.clone(),
        program: core.root.path().canonicalize().unwrap().join("bin/codex"),
        interactive: Mutex::default(),
    })
}

async fn force_observer(core: &Core, terminal: &Value) {
    let generation = terminal["generation"].as_u64().unwrap();
    if std::env::var("ADE1213_GENERATION").unwrap() != generation.to_string() {
        return;
    }
    wait(
        format!("observer verdict for generation {generation}"),
        || {
            let state = adapter(core, terminal)?;
            state["binding"]["notes"]
                .as_array()?
                .contains(&json!("launch_shape"))
                .then_some(())
        },
    )
    .await;
    let running = terminal_generation(core, terminal, generation).is_some();
    eprintln!("ADE-1213 generation={generation} running={running} observer=launch_shape");
    assert!(running, "the generation must still be running");
}

impl Worker {
    /// A Codex role whose first turn is over.
    async fn idle(core: &Core) -> Self {
        let launches = fake_codex(core);
        let mut owner = window(core).await;
        let project = core.project("team");
        let account = Account::create_codex(&mut owner, "codex-one").await;
        account.catalogue(&["gpt-6.2-sol"]);
        let started = start_codex(&mut owner, &project, &account, "worker").await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        force_observer(core, &started["terminal"]).await;
        prove_codex(core, &started["terminal"], &launch, false).await;
        let worker = Self {
            owner,
            launches,
            account,
            project,
            role: started["role"]["id"].as_str().unwrap().into(),
            terminal: started["terminal"].clone(),
            launch,
        };
        worker.begins(core).await;
        worker.ends(core).await;
        worker
    }

    fn id(&self) -> &str {
        self.terminal["id"].as_str().unwrap()
    }

    /// Codex's own record of a turn.
    fn records(&self, event: &str) {
        let name = format!("rollout-2026-12-18T00-00-00-{}.jsonl", self.launch.session);
        let path = self.account.home.join("sessions/2026/12/18").join(name);
        let row = json!({"type": "event_msg", "timestamp": timestamp(now()),
            "payload": {"type": event, "turn_id": "turn"}});
        let mut record = fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(record, "{row}").unwrap();
    }

    async fn reaches(&self, core: &Core, state: &str) {
        wait(state, || {
            (adapter(core, &self.terminal)?["binding"]["state"] == state).then_some(())
        })
        .await;
    }

    async fn begins(&self, core: &Core) {
        self.records("task_started");
        self.reaches(core, "running").await;
    }

    async fn ends(&self, core: &Core) {
        self.records("task_complete");
        self.reaches(core, "waiting_input").await;
    }

    /// Since when the agent stands idle.
    fn idle_since(&self, core: &Core) -> i64 {
        let state = adapter(core, &self.terminal).unwrap();
        let since = state["binding"]["state_since"].as_str().unwrap();
        crate::wire::accounts::parse_limit_timestamp(since).unwrap()
    }

    fn letter(&self, core: &Core) {
        let letter = NewMail {
            id: Uuid::now_v7().to_string(),
            project_id: self.project.clone(),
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
        let shared = core.service().store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        store.apply(&[Change::PutMail(&letter)]).unwrap();
    }

    async fn reads(&self, core: &Core) {
        let (mut inbox, _) = core.capability(&self.launch).await;
        let read = inbox.req("mail.inbox", json!({})).await;
        assert_ne!(ok(&read)["messages"], json!([]), "{read}");
        // The core marks a letter as read once its answer is written.
        let until = Instant::now() + READ_BOUND;
        loop {
            let queued = {
                let shared = core.service().store_handle().unwrap();
                let store = shared.lock().unwrap();
                store.role_queued_mail(&self.role).unwrap()
            };
            if queued.is_empty() {
                break;
            }
            assert!(
                Instant::now() < until,
                "still queued after {READ_BOUND:?}: {queued:#?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The tab after the core's look at it at this time.
    async fn seen_at(&mut self, core: &Core, at: i64) -> Value {
        let service = core.service();
        service.pty.test_look_for_wait(&service, self.id(), at);
        self.shown().await
    }

    async fn shown(&mut self) -> Value {
        let list = self.owner.req("terminal.list", json!({})).await;
        let tabs = ok(&list)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == self.terminal["id"]);
        tab.unwrap().clone()
    }

    async fn reason_at(&mut self, core: &Core, at: i64) -> Value {
        self.seen_at(core, at).await["waits"]["reason"].clone()
    }
}

/// Event: a worker on Codex has handed in and stands idle, and its lead's letter lies there until a
/// person happens to look.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_codex_with_a_letter_waits_after_a_minute_until_it_reads_works_or_ends() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut worker = Worker::idle(&core).await;
    let idle = worker.idle_since(&core);
    // A finished turn alone is no wait.
    assert_eq!(
        worker.reason_at(&core, idle + 60 * MINUTE).await,
        Value::Null
    );

    worker.letter(&core);
    worker.begins(&core).await;
    worker.ends(&core).await;
    let idle = worker.idle_since(&core);
    let early = worker.reason_at(&core, idle + MINUTE - 1).await;
    assert_eq!(early, Value::Null);
    let tab = worker.seen_at(&core, idle + MINUTE).await;
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
    assert_eq!(tab["waits"]["since"], timestamp(idle));
    assert_eq!(tab["unread_mail_count"], 1);

    // Read.
    worker.reads(&core).await;
    assert_eq!(worker.shown().await["waits"], Value::Null);
    let later = now() + IDLE;
    assert_eq!(worker.reason_at(&core, later).await, Value::Null);

    // At work. A letter that comes meanwhile has its minute after the turn.
    worker.letter(&core);
    assert_eq!(worker.reason_at(&core, later).await, "unread");
    worker.begins(&core).await;
    worker.letter(&core);
    assert_eq!(worker.shown().await["waits"], Value::Null);
    assert_eq!(worker.reason_at(&core, later).await, Value::Null);
    worker.ends(&core).await;
    let idle = worker.idle_since(&core);
    let early = worker.reason_at(&core, idle + MINUTE - 1).await;
    assert_eq!(early, Value::Null);
    let tab = worker.seen_at(&core, idle + MINUTE).await;
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
    assert_eq!(tab["unread_mail_count"], 2);

    // Ended.
    let stop = json!({"role_id": worker.role, "expect_generation": 1, "grace_ms": 0});
    let stopped = worker
        .owner
        .mutation("agent.stop", stop, Uuid::now_v7())
        .await;
    ok(&stopped);
    assert_eq!(worker.shown().await["waits"], Value::Null);
}

/// Event: the agent has been idle for long, and the letter comes while the person writes in its
/// tab. The row is there at once, since nothing else would bring the letter, and it goes with the
/// turn that the person begins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_row_beside_a_person_who_writes_goes_with_the_turn_and_does_not_come_back() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut worker = Worker::idle(&core).await;
    let later = now() + IDLE;
    assert_eq!(worker.reason_at(&core, later).await, Value::Null);
    core.service().pty.test_type(worker.id(), b"And the ");
    worker.letter(&core);
    assert_eq!(worker.reason_at(&core, later).await, "unread");

    core.service().pty.test_type(worker.id(), b"tests\r");
    worker.begins(&core).await;
    assert_eq!(worker.shown().await["waits"], Value::Null);
    assert_eq!(worker.reason_at(&core, later).await, Value::Null);
    worker.reads(&core).await;
    worker.ends(&core).await;
    let later = now() + IDLE;
    assert_eq!(worker.reason_at(&core, later).await, Value::Null);
}

/// Any other wait of the tab comes first: the person sees what holds the agent before its mail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_unread_letter_is_the_last_reason_of_a_tab() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut worker = Worker::idle(&core).await;
    worker.letter(&core);
    let later = now() + IDLE;
    assert_eq!(worker.reason_at(&core, later).await, "unread");

    let block: AccountMoveBlocked = serde_json::from_value(json!({
        "block_id": Uuid::now_v7(), "terminal_id": worker.id(), "role_id": worker.role,
        "client": "codex", "from_account_id": worker.account.id,
        "evidence": {"signal": "codex_usage_limit_exceeded", "detail": "fixture", "reading": null},
        "skipped": [], "created_at": timestamp(now()),
    }))
    .unwrap();
    {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        store
            .record_move_block(&block, &worker.role, now())
            .unwrap();
    }
    assert_eq!(worker.shown().await["waits"]["reason"], "move_blocked");
    core.db()
        .execute("UPDATE account_move_blocks SET cleared_at = 1", [])
        .unwrap();
    assert_eq!(worker.shown().await["waits"]["reason"], "unread");

    let asks = json!({"session_id": worker.launch.session});
    let (terminal, launch) = (&worker.terminal, &worker.launch);
    codex_native_event(&core, terminal, launch, "PermissionRequest", asks);
    assert_eq!(worker.shown().await["waits"]["reason"], "permission");
    assert_eq!(worker.reason_at(&core, later).await, "permission");
}

/// Event: the person is told, does not write, and adehq restarts for an update that night.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_letter_gives_one_notice_after_five_minutes_and_none_after_a_restart() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let processes = empty_process_table(&core);
    core.service().set_test_codex_processes(processes.clone());
    let mut worker = Worker::idle(&core).await;
    let state = core.service().platform.paths.dirs().state.clone();
    fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
    let service = core.service();
    service.notifications.test_capture(&service);
    wait("a session that can be resumed", || {
        let state = adapter(&core, &worker.terminal)?;
        (state["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    worker.letter(&core);
    let tab = worker.seen_at(&core, now() + IDLE).await;
    let wait_id = tab["waits"]["id"].clone();
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");

    // The row stands for four minutes and three quarters, and then for more than five.
    let pty = &service.pty;
    pty.test_unread_later(worker.id(), IDLE + 285_000);
    tokio::time::sleep(TWO_LOOKS).await;
    assert_eq!(told(&core), 0);
    pty.test_unread_later(worker.id(), 15_000);
    wait("the notice", || {
        (told(&core) == 1 && !service.notifications.test_shown().is_empty()).then_some(())
    })
    .await;
    let shown = service.notifications.test_shown();
    let text = "The agent is idle and has not read a message: write to it";
    assert_eq!(shown, [text]);
    // Another letter is no other wait.
    worker.letter(&core);
    tokio::time::sleep(TWO_LOOKS).await;
    assert_eq!(told(&core), 1);
    assert_eq!(worker.shown().await["waits"]["id"], wait_id);
    drop(service);

    core.restart_with_codex_processes(Some(processes));
    let before = told(&core);
    worker.owner = window(&core).await;
    let resume = json!({"role_id": worker.role, "expect_generation": 1, "session": "resume"});
    let resumed = worker
        .owner
        .mutation("agent.relaunch", resume, Uuid::now_v7())
        .await;
    worker.terminal = ok(&resumed)["terminal"].clone();
    worker.launch = worker.launches.recv_timeout(BOUND).unwrap();
    assert_eq!(worker.terminal["generation"], 2);
    // Codex reports nothing before its first turn, and it stands all the same.
    let until = Instant::now() + BOUND;
    let tab = loop {
        let tab = worker.seen_at(&core, now() + IDLE).await;
        if tab["waits"]["reason"] == "unread" {
            break tab;
        }
        assert!(Instant::now() < until, "no row after the restart: {tab}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(tab["agent"]["session"]["verification"], "pending");
    assert_eq!(tab["waits"]["id"], wait_id);
    let service = core.service();
    service
        .pty
        .test_unread_later(worker.id(), IDLE + 10 * MINUTE);
    tokio::time::sleep(TWO_LOOKS).await;
    assert_eq!(told(&core), before);

    // The person writes, and the agent goes on without its mail: that is the next wait.
    service.pty.test_type(worker.id(), b"Go on\r");
    let later = now() + IDLE;
    assert_eq!(worker.reason_at(&core, later).await, Value::Null);
    force_observer(&core, &worker.terminal).await;
    prove_codex(&core, &worker.terminal, &worker.launch, true).await;
    worker.begins(&core).await;
    worker.ends(&core).await;
    let tab = worker.seen_at(&core, now() + IDLE).await;
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
    assert_ne!(tab["waits"]["id"], wait_id);
    service
        .pty
        .test_unread_later(worker.id(), IDLE + 5 * MINUTE);
    wait("the next notice", || {
        (told(&core) == before + 1).then_some(())
    })
    .await;
}

/// Event: adehq was updated, and a window or a phone of the build before is still open. It would
/// refuse a tab with a reason that it does not know, and with it the list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_that_does_not_know_the_reason_gets_the_tab_without_the_wait() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut worker = Worker::idle(&core).await;
    let subscribe = json!({"topics": ["terminals"], "snapshot": true});
    let (mut old, mut new) = (core.owner().await, window(&core).await);
    for reader in [&mut old, &mut new] {
        ok(&reader.req("events.subscribe", subscribe.clone()).await);
    }
    worker.letter(&core);
    let known = worker.seen_at(&core, now() + IDLE).await;
    assert_eq!(known["waits"]["reason"], "unread", "{known}");

    let waits = |event: &Value| event["data"]["terminal"]["waits"].clone();
    let told = loop {
        let event = new.read().await;
        if waits(&event)["reason"] == "unread" {
            break event["ev"].clone();
        }
    };
    loop {
        let event = old.read().await;
        assert_eq!(waits(&event), Value::Null, "{event}");
        if event["ev"] == told {
            assert_eq!(event["data"]["terminal"]["unread_mail"], true);
            break;
        }
    }

    let mut old = core.owner().await;
    let subscribed = old.req("events.subscribe", subscribe).await;
    let list = old.req("terminal.list", json!({})).await;
    let read = json!({"terminal_id": worker.id()});
    let read = old.req("terminal.read", read).await;
    for tab in [
        &ok(&subscribed)["snapshot"]["terminals"][0],
        &ok(&list)["terminals"][0],
        &ok(&read)["terminal"],
    ] {
        assert_eq!(tab["id"], worker.terminal["id"], "{tab}");
        assert_eq!(tab["unread_mail"], true, "{tab}");
        assert!(tab.get("waits").is_none(), "{tab}");
    }
}

/// Event: the first letter is read without a turn just before its notice is due, and the next one
/// has lain there for a moment. That one has its own five minutes, and the row stays meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_that_becomes_the_oldest_waits_its_own_five_minutes() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut worker = Worker::idle(&core).await;
    worker.letter(&core);
    assert_eq!(worker.reason_at(&core, now() + IDLE).await, "unread");
    // The row stands for four minutes and three quarters.
    let service = core.service();
    service.pty.test_unread_later(worker.id(), IDLE + 285_000);
    tokio::time::sleep(TWO_LOOKS).await;
    worker.letter(&core);
    let read = "UPDATE messages SET state = 'acked'
                WHERE id = (SELECT min(id) FROM messages WHERE state = 'queued')";
    assert_eq!(core.db().execute(read, []).unwrap(), 1);
    tokio::time::sleep(TWO_LOOKS).await;
    service.pty.test_unread_later(worker.id(), 30_000);
    tokio::time::sleep(TWO_LOOKS).await;
    assert_eq!(told(&core), 0, "the next letter has waited for seconds");
    assert_eq!(worker.shown().await["waits"]["reason"], "unread");

    service.pty.test_unread_later(worker.id(), 5 * MINUTE);
    wait("its notice", || (told(&core) == 1).then_some(())).await;
}
