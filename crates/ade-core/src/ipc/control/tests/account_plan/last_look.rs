//! The last look at the session of an OpenCode agent that is being stopped (adapters.md 6): its tab
//! has ended, and the core asks the tab's server once more before that ends too. A server that
//! says nothing is given 3 s.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    sync::Condvar,
};

use ade_platform::{LaunchSpec, PipedStdio};

use super::{open_code::on_opencode, role_profile::start_args, *};
use crate::{agents::opencode::server::Lease, pty::tests_hook};

const SESSION: &str = "/api/session/ses_fixture";
/// Half of what a silent server is given: who waited for it answers later than this.
const AT_ONCE: Duration = Duration::from_millis(1_500);

/// A stand-in for the private server of the tab.
struct Standin {
    url: String,
    cwd: PathBuf,
    messages: Mutex<Vec<Value>>,
    open: Mutex<Vec<Value>>,
    /// The answers of the person that reached it.
    taken: AtomicUsize,
    /// How many looks at the session have begun.
    looks: AtomicUsize,
    /// Whether it says nothing to a new look, and how many looks wait for it.
    silent: Mutex<(bool, usize)>,
    speaks: Condvar,
    /// The connections of the events stay open.
    events: Mutex<Vec<TcpStream>>,
}

impl Standin {
    fn start(cwd: PathBuf, open: Vec<Value>) -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let standin = Arc::new(Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            cwd,
            messages: Mutex::default(),
            open: Mutex::new(open),
            taken: AtomicUsize::new(0),
            looks: AtomicUsize::new(0),
            silent: Mutex::default(),
            speaks: Condvar::new(),
            events: Mutex::default(),
        });
        let serves = standin.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let serves = serves.clone();
                thread::spawn(move || serves.answer(stream.unwrap()));
            }
        });
        standin
    }

    /// One request to a connection. The core can leave any of them, as it does when it ends.
    fn answer(&self, stream: TcpStream) {
        let mut request = BufReader::new(stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            if request.read_line(&mut head).unwrap_or(0) == 0 {
                return;
            }
        }
        let length = head.lines().find_map(|line| {
            let line = line.to_ascii_lowercase();
            line.strip_prefix("content-length:")?.trim().parse().ok()
        });
        if request
            .read_exact(&mut vec![0; length.unwrap_or(0)])
            .is_err()
        {
            return;
        }
        let target = head.split_whitespace().nth(1).unwrap();
        let route = target.split('?').next().unwrap();
        let mut stream = request.into_inner();
        if route == "/api/event" {
            let connected = json!({"type": "server.connected", "data": {}});
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                 data: {connected}\n\n"
            );
            self.events.lock().unwrap().push(stream);
            return;
        }
        let data = match route {
            SESSION => {
                self.look();
                json!({"id": "ses_fixture", "location": {"directory": self.cwd}, "time": {}})
            }
            "/api/session/active" if self.open.lock().unwrap().is_empty() => json!({}),
            "/api/session/active" => json!({"ses_fixture": {}}),
            "/api/session/ses_fixture/message" => json!(*self.messages.lock().unwrap()),
            "/api/session/ses_fixture/message/msg_complete" => json!({"content": [
                {"type": "tool", "id": "call_shell", "state": {"status": "running",
                    "input": {"command": "touch marker"}}},
            ]}),
            "/api/permission/request" => json!(*self.open.lock().unwrap()),
            _ if route.ends_with("/reply") => {
                self.taken.fetch_add(1, Ordering::SeqCst);
                json!({})
            }
            _ => json!([]),
        };
        let body = json!({"data": data}).to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
    }

    fn look(&self) {
        self.looks.fetch_add(1, Ordering::SeqCst);
        let mut silent = self.silent.lock().unwrap();
        if silent.0 {
            silent.1 += 1;
        }
        while silent.0 {
            silent = self.speaks.wait(silent).unwrap();
        }
    }

    /// From the next look on. One has just begun, and without an event the core begins another
    /// only seconds later, so the next one is that of the stop.
    async fn falls_silent(&self) {
        let before = self.looks.load(Ordering::SeqCst);
        wait("a look at the session", || {
            (self.looks.load(Ordering::SeqCst) > before).then_some(())
        })
        .await;
        self.silent.lock().unwrap().0 = true;
    }

    async fn asked_in_vain(&self) {
        wait("the last look of the stop", || {
            (self.silent.lock().unwrap().1 > 0).then_some(())
        })
        .await;
    }

    fn speaks_again(&self) {
        self.silent.lock().unwrap().0 = false;
        self.speaks.notify_all();
    }
}

/// The process that holds the server's place in the tab. It ends at EOF, as OpenCode's does.
fn lease(core: &Core) -> Lease {
    let program = core.root.path().join("private-server");
    core.machine.register_program(
        &program,
        Arc::new(|ctx: ProcCtx, _| {
            while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    let spec = LaunchSpec {
        program,
        args: vec![],
        cwd: core.root.path().canonicalize().unwrap(),
        env: Environment::new(),
        tag: "private-server".into(),
        sandbox: None,
    };
    let stdio = PipedStdio {
        stdin: true,
        stdout: false,
        stderr: false,
    };
    let processes = core.service().platform.processes.clone();
    let child = processes.spawn_piped(&spec, stdio).unwrap();
    Lease::new(child.stdin, child.tree).unwrap()
}

/// A worker on OpenCode, and another account of the person's on which nothing runs.
struct Worker {
    project: String,
    idle_account: String,
    started: Value,
    terminal: String,
    server: Arc<Standin>,
}

impl Worker {
    async fn start(core: &Core, owner: &mut Client, open: Vec<Value>) -> Self {
        let pair = Pair::claude(core, owner, false).await;
        let response = owner
            .mutation("agent.start", start_args(&pair, "worker"), Uuid::now_v7())
            .await;
        let started = ok(&response).clone();
        let launch = last_launch(core);
        drop(verified_claude(core, &started["terminal"], &launch, false).await);
        on_opencode(core, &started, &pair);
        core.db()
            .execute("DELETE FROM account_readings", [])
            .unwrap();
        let terminal = started["terminal"]["id"].as_str().unwrap().to_owned();
        tests_hook::give_server(&core.service().pty, &terminal, lease(core));
        let cwd = core.root.path().canonicalize().unwrap();
        let server = Standin::start(cwd.clone(), open);
        tests_hook::follow_server(&core.service().pty, &terminal, &server.url, cwd);
        Self {
            project: pair.project,
            idle_account: pair.second.id,
            started,
            terminal,
            server,
        }
    }

    /// The person stops it while its server says nothing, up to the last look.
    async fn stopping(&self, mut window: Client) -> tokio::task::JoinHandle<Value> {
        self.server.falls_silent().await;
        let args = stop(&self.started);
        let stopping =
            tokio::spawn(async move { window.mutation("agent.stop", args, Uuid::now_v7()).await });
        self.server.asked_in_vain().await;
        stopping
    }

    async fn state(&self, window: &mut Client) -> Value {
        let tabs = window
            .req("terminal.list", json!({"project_id": self.project}))
            .await;
        let tabs = ok(&tabs)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == self.terminal.as_str());
        tab.unwrap()["state"].clone()
    }
}

/// Event: the person stops an agent whose server hangs, and «Лимиты» reads an account meanwhile.
/// The page goes on, and shows the agent as it was until its end is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_server_of_a_stopped_agent_holds_nobody_else_up() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (window, mut limits) = (core.owner().await, core.owner().await);
    let worker = Worker::start(&core, &mut owner, vec![]).await;
    let stopping = worker.stopping(window).await;

    let until = tokio::time::Instant::now() + AT_ONCE;
    let read = json!({"account_id": worker.idle_account});
    let limits = tokio::spawn(async move { limits.req("account.read_limits", read).await });
    let mut listed = 0;
    let goes_on = loop {
        match tokio::time::timeout_at(until, worker.state(&mut owner)).await {
            Ok(state) => assert_eq!(state, "running"),
            Err(_) => break false,
        }
        listed += 1;
        if limits.is_finished() {
            break true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(
        goes_on,
        "the list of tabs came {listed} times, the limits were read: {}",
        limits.is_finished()
    );
    ok(&limits.await.unwrap());

    worker.server.speaks_again();
    ok(&stopping.await.unwrap());
    assert_eq!(worker.state(&mut owner).await, "exited");
}

/// Event: the agent's last answer is on its server when the person stops it, and the server is slow
/// to tell. The control of the other two: the core waits for that answer as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_answer_of_a_stopped_agent_is_still_counted() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let window = core.owner().await;
    let worker = Worker::start(&core, &mut owner, vec![]).await;
    let stopping = worker.stopping(window).await;

    let at = now();
    worker.server.messages.lock().unwrap().push(json!({
        "id": "msg_last", "type": "assistant", "finish": "stop",
        "time": {"created": at, "completed": at},
        "model": {"providerID": "standin", "id": "one"},
        "tokens": {"input": 100, "output": 20, "reasoning": 3, "cache": {"read": 0, "write": 0}},
    }));
    // The end is not written before that answer is. The file is read, since the list of tabs asks
    // the monitor.
    let ended = "SELECT ended_at IS NOT NULL FROM generations WHERE terminal_id = ?1";
    let ended: bool = core
        .db()
        .query_row(ended, [&worker.terminal], |row| row.get(0))
        .unwrap();
    assert!(!ended);
    worker.server.speaks_again();
    ok(&stopping.await.unwrap());

    assert_eq!(worker.state(&mut owner).await, "exited");
    let sum = "SELECT sum(input_tokens), sum(output_tokens) FROM usage_buckets";
    let sum: (Option<i64>, Option<i64>) = core
        .db()
        .query_row(sum, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!(sum, (Some(100), Some(23)));
}

/// Event: an agent asks whether it may run a command, the person stops it, and a "yes" pressed on
/// another device comes while the core still waits for the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_after_the_stop_does_not_reach_the_server_of_the_agent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let window = core.owner().await;
    let records: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/opencode/v2/pending.json"
    ))
    .unwrap();
    let request = records["required"].clone();
    let wanted = [FEATURES, &["agent_answer"]].concat();
    let (mut phone, _) = core.hello(core.owner_pid, None, &wanted).await;
    let worker = Worker::start(&core, &mut owner, vec![request.clone()]).await;
    let shown = format!("permission:1:{}", request["id"].as_str().unwrap());
    tokio::time::timeout(BOUND, async {
        loop {
            let asked = json!({"terminal_id": worker.terminal});
            let asked = phone.req("agent.question", asked).await;
            if ok(&asked)["question"]["id"] == shown.as_str() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the page shows the question");
    let stopping = worker.stopping(window).await;

    let yes = json!({"terminal_id": worker.terminal, "id": shown, "choice": "once"});
    let answer = phone.req("agent.answer", yes).await;
    assert_eq!(answer["ok"], false, "{answer}");
    worker.server.speaks_again();
    ok(&stopping.await.unwrap());
    assert_eq!(worker.server.taken.load(Ordering::SeqCst), 0);
}
