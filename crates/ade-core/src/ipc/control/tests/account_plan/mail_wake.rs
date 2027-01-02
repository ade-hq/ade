//! What wakes an idle agent on OpenCode for its mail (docs/contracts/tasks.md 3.3): a real launch
//! with a stand-in for the tab's own server, whose turns begin and end as a case says.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
};

use super::{role_profile::relaunch, unknown_cost::MODEL, *};
use crate::{
    store::{GenerationState, tasks::NewMail},
    wire::{
        agents::AdapterState,
        control::ControlSet,
        strictness::{Strictness, StrictnessStep},
        tasks::{TaskActor, TaskMailKind, TaskMailbox},
    },
};

mod brought_back;
mod commands;
mod hand_in;
mod start;
mod unread;

const SESSION: &str = "ses_fixture";
const LETTER: &str = "ALPHA-1 is ready";
const ONE: &str =
    "adehq: You have 1 unread message. Read it: ade mail inbox. Confirm it: ade mail ack <id>.";
const TWO: &str = "adehq: You have 2 unread messages. Read them: ade mail inbox. Confirm each: ade mail ack <id>.";
/// The time without the person, and the time before a failed call is repeated.
const QUIET: i64 = 10_000;
const REPEAT: i64 = 60_000;
/// Several looks of the core at the tab.
const LOOKS: Duration = Duration::from_millis(1_000);

#[derive(Default)]
struct Server(Mutex<Seen>);

#[derive(Default)]
struct Seen {
    info: Value,
    settings: PathBuf,
    directory: Value,
    events: Option<TcpStream>,
    runs: bool,
    permissions: Vec<Value>,
    /// How many of the next notices it answers with an error.
    refuses: usize,
    notices: Vec<Value>,
    /// The first messages it was sent; whether it refuses them, or holds its answer back.
    messages: usize,
    deaf: bool,
    holds: bool,
    /// The private servers it was started as: each one's pid and environment.
    servers: Vec<(u32, Environment)>,
    /// A read it holds back, and how many wait for it.
    held: Option<&'static str>,
    waiting: usize,
    /// Its next new session is another one, as a second role's is.
    second: bool,
    /// It has stopped answering, or has ended.
    gone: bool,
}

fn until_the_end(ctx: &ProcCtx) {
    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) = ctx.next_event(true, BOUND) {}
}

/// OpenCode as far as a start and the core's looks ask it.
fn opencode(core: &Core) -> (Arc<Server>, mpsc::Receiver<Launch>) {
    let program = core.root.path().join("bin/opencode2");
    fs::write(&program, "").unwrap();
    let server = Arc::new(Server::default());
    let (serves, (send, launches)) = (server.clone(), mpsc::channel());
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                ctx.write_out(b"opencode v2.5.1\n").unwrap();
                return;
            }
            if args.first().is_some_and(|arg| arg == "serve") {
                serve(&serves, &ctx);
                return;
            }
            // A case reads the first launch only.
            let _ = send.send(Launch {
                pid: ctx.pid(),
                env: ctx.environment().clone(),
                session: SESSION.into(),
                args,
                input_bytes: Default::default(),
            });
            until_the_end(&ctx);
        }),
    );
    (server, launches)
}

fn serve(server: &Arc<Server>, ctx: &ProcCtx) {
    let path = |name: &str| PathBuf::from(ctx.environment().get(OsStr::new(name)).unwrap());
    {
        let mut seen = server.0.lock().unwrap();
        seen.info = json!({"version": "2.5.1", "pid": ctx.pid(),
            "paths": {"tmp": path("TMPDIR").canonicalize().unwrap()}});
        seen.settings = path("OPENCODE_CONFIG");
        seen.servers.push((ctx.pid(), ctx.environment().clone()));
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let open = Arc::new(AtomicBool::new(true));
    let (accepts, answers) = (open.clone(), server.clone());
    let accepting = thread::spawn(move || {
        for stream in listener.incoming() {
            if !accepts.load(Ordering::SeqCst) {
                return;
            }
            let answers = answers.clone();
            thread::spawn(move || answers.answer(stream.unwrap()));
        }
    });
    let ready = json!({"url": format!("http://{address}")});
    ctx.write_out(format!("{ready}\n").as_bytes()).unwrap();
    until_the_end(ctx);
    open.store(false, Ordering::SeqCst);
    // Wakes the listener, which then sees that the server is closed.
    let _ = TcpStream::connect(address);
    accepting.join().unwrap();
}

impl Server {
    /// One request to a connection. The core can leave any of them, as it does when it ends.
    fn answer(&self, stream: TcpStream) {
        let mut stream = BufReader::new(stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            if stream.read_line(&mut head).unwrap_or(0) == 0 {
                return;
            }
        }
        let length = head.lines().find_map(|line| {
            let line = line.to_ascii_lowercase();
            line.strip_prefix("content-length:")?.trim().parse().ok()
        });
        let mut body = vec![0; length.unwrap_or(0)];
        if stream.read_exact(&mut body).is_err() {
            return;
        }
        let mut words = head.split_whitespace();
        let (method, target) = (words.next().unwrap(), words.next().unwrap());
        let route = target.split('?').next().unwrap();
        if self.0.lock().unwrap().gone {
            return;
        }
        if route == "/api/event" {
            let mut seen = self.0.lock().unwrap();
            let connected = json!({"type": "server.connected"});
            let _ = write!(
                stream.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                 data: {connected}\n\n"
            );
            seen.events = stream.get_ref().try_clone().ok();
            drop(seen);
            // Open until the core leaves it.
            let _ = stream.read(&mut [0]);
            return;
        }
        if route.ends_with("/prompt") {
            while self.0.lock().unwrap().holds {
                thread::sleep(Duration::from_millis(20));
            }
        }
        if self.0.lock().unwrap().held == Some(route) {
            self.0.lock().unwrap().waiting += 1;
            while self.0.lock().unwrap().held == Some(route) {
                thread::sleep(Duration::from_millis(20));
            }
        }
        let (status, reply) = self.reply(method, route, &body);
        let reply = reply.to_string();
        let _ = write!(
            stream.get_mut(),
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{reply}",
            reply.len()
        );
    }

    fn reply(&self, method: &str, route: &str, body: &[u8]) -> (&'static str, Value) {
        let mut seen = self.0.lock().unwrap();
        let model = json!({"providerID": "standin", "id": "one"});
        let reply = match (method, route) {
            ("GET", "/api/info") => seen.info.clone(),
            ("GET", "/api/config") => {
                let own: Value =
                    serde_json::from_slice(&fs::read(&seen.settings).unwrap()).unwrap();
                json!([{"type": "document", "path": seen.settings, "info": own}])
            }
            ("GET", "/api/plugin") => json!({"data": [{"id": "standin"}]}),
            ("GET", "/api/agent") => json!({"data": [{"id": "build"}]}),
            ("GET", "/api/model") => json!({"data": [model]}),
            ("GET", "/api/model/default") => json!({"data": model}),
            ("POST", "/api/session") if seen.second => {
                json!({"data": {"id": "ses_second", "location": {"directory": seen.directory},
                    "model": model}})
            }
            ("GET", "/api/session/ses_second") => {
                json!({"data": {"id": "ses_second", "location": {"directory": seen.directory},
                    "model": model}})
            }
            ("POST", "/api/session") | ("GET", "/api/session/ses_fixture") => {
                if method == "POST" {
                    let asked: Value = serde_json::from_slice(body).unwrap();
                    seen.directory = asked["location"]["directory"].clone();
                }
                json!({"data": {"id": SESSION, "location": {"directory": seen.directory},
                    "model": model}})
            }
            ("GET", "/api/session/active") if seen.runs => json!({"data": {SESSION: {}}}),
            ("GET", "/api/session/active") => json!({"data": {}}),
            ("GET", "/api/permission/request") => json!({"data": seen.permissions}),
            ("POST", "/api/session/ses_fixture/prompt") => {
                seen.messages += 1;
                if seen.deaf {
                    return ("500 Internal Server Error", Value::Null);
                }
                json!({"data": {}})
            }
            ("POST", "/api/session/ses_fixture/synthetic") => {
                seen.notices.push(serde_json::from_slice(body).unwrap());
                if seen.refuses > 0 {
                    seen.refuses -= 1;
                    return ("500 Internal Server Error", Value::Null);
                }
                json!({"data": {}})
            }
            _ => json!({"data": []}),
        };
        ("200 OK", reply)
    }

    /// The beginning or an end of a turn.
    fn turn(&self, runs: bool, event: &str) {
        {
            let mut seen = self.0.lock().unwrap();
            seen.runs = runs;
            seen.permissions.clear();
        }
        let kind = format!("session.execution.{event}");
        self.tells(&kind, &json!({"sessionID": SESSION}));
    }

    fn tells(&self, kind: &str, data: &Value) {
        let event = json!({"type": kind, "created": now(), "data": data});
        let mut seen = self.0.lock().unwrap();
        let events = seen.events.as_mut().expect("the core listens");
        write!(events, "data: {event}\n\n").unwrap();
    }
}

/// A role of a team on OpenCode, its lead in most cases.
struct Lead {
    owner: Client,
    core: Core,
    server: Arc<Server>,
    project: String,
    started: Value,
    role: String,
    terminal: String,
}

impl Lead {
    async fn start() -> Self {
        Self::of("lead").await
    }

    /// The same for another role of the team.
    async fn of(set: &str) -> Self {
        Self::with(set, Some("Take ALPHA"), |_| {}).await
    }

    /// With a task or without one, and the server as `prepare` leaves it.
    async fn with(set: &str, task: Option<&str>, prepare: impl FnOnce(&mut Seen)) -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let (server, launches) = opencode(&core);
        prepare(&mut server.0.lock().unwrap());
        let mut owner = core.owner().await;
        let project = core.project("team");
        let client = AccountClient::OpenCode2;
        let account = Account::register(&core, &mut owner, "opencode", client, true).await;
        let mut args = json!({"project_id": project, "role": {"key": set, "title": set},
            "client": client, "account_id": account.id, "model": MODEL, "cwd": {"kind": "project"},
            "control": {"set": set}});
        if let Some(task) = task {
            args["prompt"] = json!(task);
        }
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response).clone();
        launches.recv_timeout(BOUND).unwrap();
        let text = |value: &Value| value["id"].as_str().unwrap().to_owned();
        Self {
            role: text(&started["role"]),
            terminal: text(&started["terminal"]),
            owner,
            core,
            server,
            project,
            started,
        }
    }

    /// The same, with its first turn over.
    async fn idle() -> Self {
        let lead = Self::start().await;
        lead.turn("succeeded").await;
        lead
    }

    async fn turn(&self, end: &str) {
        self.begins().await;
        self.ends(end).await;
    }

    async fn begins(&self) {
        self.server.turn(true, "started");
        self.reaches(AdapterState::Running).await;
    }

    async fn ends(&self, how: &str) {
        self.server.turn(false, how);
        self.reaches(AdapterState::WaitingInput).await;
    }

    async fn reaches(&self, state: AdapterState) {
        let shared = self.core.service().store_handle().unwrap();
        tokio::time::timeout(BOUND, async {
            loop {
                let adapter = shared.lock().unwrap().claude_generation(&self.terminal, 1);
                if adapter.unwrap().unwrap().binding.state == state {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the agent does not reach {state:?}"));
    }

    fn letter(&self) {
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
            text: LETTER.into(),
            reply_to: None,
            sent_at: now(),
        };
        let service = self.core.service();
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        store.apply(&[Change::PutMail(&letter)]).unwrap();
        drop(store);
        service.mail.waits.changed.notify_waiters();
    }

    /// Whether the first generation of the tab has not ended.
    fn runs(&self) -> bool {
        let shared = self.core.service().store_handle().unwrap();
        let generation = shared.lock().unwrap().generation(&self.terminal, 1);
        generation.unwrap().unwrap().state != GenerationState::Ended
    }

    /// The tab ends by itself.
    async fn stops(&self) {
        wait("the tab's end", || (!self.runs()).then_some(())).await;
    }

    /// The core looks several times and the agent goes on.
    async fn runs_on(&self) {
        tokio::time::sleep(LOOKS).await;
        assert!(self.runs(), "the agent was stopped");
    }

    fn later(&self, by: i64) {
        let service = self.core.service();
        service.pty.test_mail_wake_later(&self.terminal, by);
    }

    /// The newest notice, once there are so many.
    async fn hears(&self, count: usize) -> Value {
        tokio::time::timeout(BOUND, async {
            loop {
                let notices = self.server.0.lock().unwrap().notices.clone();
                if notices.len() >= count {
                    return notices;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the agent does not hear {count} notices"))
        .remove(count - 1)
    }

    /// Asks for a new agent once this one stands, and gives the answer to come when the request
    /// waits for that.
    async fn relaunches(
        &self,
        more: Value,
        waits: impl Fn() -> bool,
    ) -> tokio::task::JoinHandle<Value> {
        let mut owner = self.core.owner().await;
        let mut args = json!({"role_id": self.role, "expect_generation": 1, "session": "new",
            "wait_ms": 5_000});
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let asked =
            tokio::spawn(
                async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await },
            );
        wait("the request that waits", || {
            (waits() || asked.is_finished()).then_some(())
        })
        .await;
        if asked.is_finished() {
            panic!("it does not wait: {}", asked.await.unwrap());
        }
        asked
    }

    /// The core looks several times and sends nothing beyond so many.
    async fn hears_no_more_than(&self, count: usize) {
        tokio::time::sleep(LOOKS).await;
        let notices = self.server.0.lock().unwrap().notices.clone();
        assert_eq!(notices.len(), count, "{notices:?}");
    }
}

/// OpenCode starts on Linux alone.
fn starts() -> bool {
    let available = AccountClient::OpenCode2.definition().launch_available;
    if !available {
        ade_platform::fixture_fs::left_out("ADE-786: OpenCode launch is qualified only on Linux");
    }
    available
}

/// Event: a lead has ended its turn, and its worker's hand-in lies in the mailbox until a person
/// writes in the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_wakes_the_agent_once_its_turn_is_over_and_stays_in_the_mailbox() {
    if !starts() {
        return;
    }
    let lead = Lead::start().await;
    lead.letter();
    // Its first message is on the way, and then the turn runs.
    lead.hears_no_more_than(0).await;
    lead.begins().await;
    lead.hears_no_more_than(0).await;
    lead.ends("succeeded").await;
    let first = lead.hears(1).await;
    let id = first["id"].as_str().unwrap();
    assert!(id.starts_with("msg_"), "{id}");
    let expected = json!({"id": id, "text": ONE, "description": "adehq: unread mail",
        "delivery": "queue"});
    assert_eq!(first, expected);

    // The agent went on without reading it.
    lead.turn("succeeded").await;
    lead.hears_no_more_than(1).await;
    lead.letter();
    let second = lead.hears(2).await;
    assert_eq!(second["text"], TWO);
    // OpenCode's own ids rise with the time, too.
    assert!(second["id"].as_str() > first["id"].as_str(), "{second}");
    lead.hears_no_more_than(2).await;
    let queued = "SELECT count(*) FROM messages WHERE state = 'queued'";
    let queued: i64 = lead
        .core
        .db()
        .query_row(queued, [], |row| row.get(0))
        .unwrap();
    assert_eq!(queued, 2);
}

/// Event: the person presses Draft, then Fast, then Usual, while the lead has nothing to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_presses_in_a_row_wake_the_agent_once() {
    if !starts() {
        return;
    }
    let mut lead = Lead::idle().await;
    let project = json!({"project_id": lead.project});
    ok(&lead.owner.req("task.policy.get", project).await);
    let press = |step| {
        let chosen = Strictness {
            step,
            own: None,
            by: TaskActor::Owner,
            at: timestamp(now()),
        };
        let shared = lead.core.service().store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let change = Change::SetStrictness {
            project: &lead.project,
            branch: None,
            strictness: Some(&chosen),
        };
        store.apply(&[change]).unwrap();
        store.role_queued_mail(&lead.role).unwrap()
    };
    let mut ids = Vec::new();
    for (step, name) in [
        (StrictnessStep::Draft, "draft"),
        (StrictnessStep::Fast, "fast"),
        (StrictnessStep::Usual, "usual"),
    ] {
        let queued = press(step);
        let [letter] = queued.as_slice() else {
            panic!("{queued:?}")
        };
        let begins =
            format!("The person changed how strict to work for this project: {name}. It counts");
        assert!(letter.text.starts_with(&begins), "{}", letter.text);
        ids.push(letter.id.clone());
        assert_eq!(lead.hears(1).await["text"], ONE);
        lead.hears_no_more_than(1).await;
    }
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
    // The agent went on without reading it.
    lead.turn("succeeded").await;
    lead.hears_no_more_than(1).await;
}

/// Event: the computer is overloaded, the server's answer does not come, and a second letter comes
/// before the core tries again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_call_is_made_once_more_as_it_was_and_a_later_letter_has_its_own() {
    if !starts() {
        return;
    }
    let lead = Lead::idle().await;
    lead.server.0.lock().unwrap().refuses = 1;
    lead.letter();
    let first = lead.hears(1).await;
    assert_eq!(first["text"], ONE);
    lead.letter();
    lead.hears_no_more_than(1).await;
    lead.later(REPEAT);
    // The first call can have arrived, and OpenCode keeps the text that came with the id.
    assert_eq!(lead.hears(2).await, first);
    let next = lead.hears(3).await;
    assert_eq!(next["text"], TWO);
    assert_ne!(next["id"], first["id"]);

    lead.hears_no_more_than(3).await;
    lead.server.0.lock().unwrap().refuses = 2;
    lead.letter();
    let lost = lead.hears(4).await;
    lead.letter();
    lead.hears_no_more_than(4).await;
    lead.later(REPEAT);
    assert_eq!(lead.hears(5).await, lost);
    // The repeat failed as well. It told of its own letters alone, and they get no third call.
    let newer = lead.hears(6).await;
    assert_eq!(newer["text"], TWO.replace('2', "4"));
    assert_ne!(newer["id"], lost["id"]);
    lead.hears_no_more_than(6).await;
    lead.later(REPEAT);
    lead.hears_no_more_than(6).await;
}

/// Events: the person has begun a line and thinks; they answer a request on the phone and go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_waits_until_the_person_has_done_nothing_for_ten_seconds() {
    if !starts() {
        return;
    }
    let lead = Lead::idle().await;
    let service = lead.core.service();
    let pty = &service.pty;
    pty.test_type(&lead.terminal, b"half a line");
    lead.letter();
    lead.hears_no_more_than(0).await;
    lead.later(QUIET);
    lead.hears(1).await;
    // An answer that did not come through the tab.
    pty.test_person_answered(&lead.terminal, now());
    lead.letter();
    lead.hears_no_more_than(1).await;
    lead.later(QUIET);
    lead.hears(2).await;
}

/// Events: the person says no to a request and types what to do instead; they stop the agent with
/// Escape, also after a yes, after a no to its helper and after a no that it went on from; the
/// turn runs into the account's limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_no_that_ended_the_turn_lets_a_letter_follow() {
    if !starts() {
        return;
    }
    let lead = Lead::idle().await;
    let server = &lead.server;
    let replied = |session: &str, reply: &str| {
        let data = json!({"sessionID": session, "requestID": "per_one", "reply": reply});
        ("permission.replied", data)
    };
    let goes_on = ("session.step.ended", json!({"sessionID": SESSION}));
    let dismissed = json!({"sessionID": SESSION, "id": "frm_one"});
    let mut heard = 0;
    for (events, end, wakes) in [
        (vec![], "interrupted", false),
        (vec![], "failed", false),
        (vec![replied(SESSION, "once")], "interrupted", false),
        (vec![replied("ses_helper", "reject")], "interrupted", false),
        (
            vec![replied(SESSION, "reject"), goes_on],
            "interrupted",
            false,
        ),
        (vec![("form.cancelled", dismissed)], "interrupted", true),
        (vec![replied(SESSION, "reject")], "interrupted", true),
    ] {
        lead.begins().await;
        lead.letter();
        for (kind, data) in &events {
            server.tells(kind, data);
        }
        lead.ends(end).await;
        // The "no" is the person's last action.
        lead.hears_no_more_than(heard).await;
        lead.later(QUIET);
        if wakes {
            heard += 1;
            lead.hears(heard).await;
        }
        lead.hears_no_more_than(heard).await;
    }

    // A look right after the "no" still finds the session at work.
    lead.begins().await;
    lead.letter();
    server.0.lock().unwrap().permissions = vec![json!({"id": "per_one"})];
    lead.reaches(AdapterState::WaitingApproval).await;
    server.0.lock().unwrap().permissions.clear();
    let (kind, data) = replied(SESSION, "reject");
    server.tells(kind, &data);
    lead.reaches(AdapterState::Running).await;
    lead.ends("interrupted").await;
    lead.hears_no_more_than(heard).await;
    lead.later(QUIET);
    lead.hears(heard + 1).await;
}

/// Events: the agent's own `ade event wait` takes the letter; the account has reached its ceiling.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_and_a_ceiling_hold_the_notice_back() {
    if !starts() {
        return;
    }
    let lead = Lead::idle().await;
    let service = lead.core.service();
    let caller = Caller::Role {
        role_id: lead.role.clone(),
        terminal_id: lead.terminal.clone(),
        generation: 1,
        seat: ControlSet::Lead,
    };
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": 20_000});
    let args = serde_json::from_value(args).unwrap();
    let open = crate::tasks::wait::prepare(&service, &caller, &args).unwrap();
    lead.letter();
    // The wait is open and has not come to the letter yet.
    lead.hears_no_more_than(0).await;
    let (connection, _abort) = service.hub.attach();
    let (answer, record) = open.finish(connection).await.unwrap();
    record.unwrap().after_write(&service)();
    assert_eq!(answer.messages.len(), 1);
    lead.hears_no_more_than(0).await;

    service.pty.test_ceiling(&lead.terminal, true);
    lead.letter();
    lead.hears_no_more_than(0).await;
    service.pty.test_ceiling(&lead.terminal, false);
    lead.hears(1).await;
}

/// Event: adehq starts again overnight and takes the lead's session up without a message, while a
/// letter it was told of is still unread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_taken_up_again_without_a_message_hears_of_its_mail() {
    if !starts() {
        return;
    }
    let mut lead = Lead::idle().await;
    lead.letter();
    let before = lead.hears(1).await;
    relaunch(&mut lead.owner, &lead.started, "resume", json!({})).await;
    let after = lead.hears(2).await;
    assert_eq!(after["text"], ONE);
    assert_ne!(after["id"], before["id"], "OpenCode takes one id once");
}

/// Event: a lead restarts its worker with `--wait-rest` while the person's unsent line stands in
/// that tab, and a letter comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_starts_no_turn_in_an_agent_that_is_to_be_restarted() {
    if !starts() {
        return;
    }
    let lead = Lead::idle().await;
    let service = lead.core.service();
    service.pty.test_type(&lead.terminal, b"half a line");
    lead.later(QUIET);
    let pending = || service.pty.test_pending_stops(&lead.terminal) == 1;
    let asked = lead.relaunches(json!({}), pending).await;
    lead.letter();
    lead.hears_no_more_than(0).await;
    // The line stayed, so the restart gives up and the agent goes on.
    let refused = asked.await.unwrap();
    assert_eq!(refused["error"]["code"], "not_idle", "{refused}");
    lead.hears(1).await;
}

/// Event: a letter comes while an ordinary handover waits for its agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_starts_no_turn_in_an_agent_that_is_being_handed_over() {
    if !starts() {
        return;
    }
    let lead = Lead::idle().await;
    pack_git(&lead.core, true);
    let service = lead.core.service();
    let store = service.store_handle().unwrap();
    let begun = || {
        let handover = store.lock().unwrap().unfinished_handover(&lead.role);
        handover.unwrap().is_some()
    };
    let handover = json!({"handover": {"note": "skip", "confirm": false}});
    let asked = lead.relaunches(handover, begun).await;
    lead.letter();
    lead.hears_no_more_than(0).await;
    let refused = asked.await.unwrap();
    assert_eq!(refused["error"]["code"], "not_idle", "{refused}");
    lead.hears(1).await;
}

/// Event: a worker has handed in, and a letter comes before its tab is stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_starts_no_turn_in_a_worker_that_has_handed_in() {
    if !starts() {
        return;
    }
    let worker = Lead::of("worker").await;
    worker.turn("succeeded").await;
    let stop = "INSERT INTO task_return_stops (terminal_id, generation, owner_input, observation)
                VALUES (?1, 1, 0, 0)";
    let stops = worker.core.db().execute(stop, [&worker.terminal]);
    assert_eq!(stops.unwrap(), 1);
    worker.letter();
    worker.hears_no_more_than(0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_wakes_for_a_dispatch_without_an_unread_warning() {
    if !starts() {
        return;
    }
    let mut worker = Lead::of("worker").await;
    let account = worker.core.account(&mut worker.owner).await;
    let (_, launch) = worker
        .core
        .launch(&mut worker.owner, &worker.project, &account, "lead", "lead")
        .await;
    let (mut lead, _) = worker.core.capability(&launch).await;
    worker.turn("succeeded").await;
    worker.later(QUIET);
    let created = worker
        .owner
        .mutation(
            "task.create",
            json!({"project_id":worker.project,"title":"A task that wakes OpenCode","kind":"research"}),
            Uuid::now_v7(),
        )
        .await;
    let assigned = lead
        .mutation(
            "task.dispatch",
            json!({"task_id":ok(&created)["task"]["id"],
                "to":{"kind":"role","role_id":worker.role},"purpose":"work"}),
            Uuid::now_v7(),
        )
        .await;
    let result = ok(&assigned);
    assert!(result["assignment_id"].is_string());
    assert!(result["unread_dispatch"].is_null(), "{assigned}");
    worker.hears(1).await;
}
