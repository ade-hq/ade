use std::{
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, mpsc::sync_channel},
    thread::{self, JoinHandle},
    time::Duration,
};

use ade_platform::{
    CoreLifetime, Stopped,
    fake::{self, FakeConfig, ProcCtx},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

use super::{policy, record};
use crate::{
    ipc::{self, Authentication, Caller, Carrier, Fault, Local, Receive},
    store::{Change, ProjectRecord},
    supervisor::{Options, Service, StartError, dispatch_tests::FixtureShells, now, run_service},
    wire::{
        JsonObject,
        agents::AdapterAgentMode,
        common::ErrorCode,
        control::ControlSet,
        projects::{ProjectOrigin, ProjectState},
        tasks::{TaskPolicySetArgs, TaskRef},
    },
};

mod board;
mod mail;
mod sprints;

const BOUND: Duration = Duration::from_secs(8);
const FEATURES: [&str; 2] = ["agents", "tasks"];

/// The service goes first: the core lets go of the instance lock with its last holder, and
/// `running` waits for that.
struct Core {
    service: Arc<Service>,
    running: Running,
    machine: fake::FakeHandle,
    root: tempfile::TempDir,
}

/// The thread of a core. Its drop stops the core, which has to end by itself in time.
pub(super) struct Running {
    lifetime: Arc<dyn CoreLifetime>,
    thread: Option<JoinHandle<Result<(), StartError>>>,
}

impl Running {
    pub(super) fn new(
        lifetime: Arc<dyn CoreLifetime>,
        thread: JoinHandle<Result<(), StartError>>,
    ) -> Self {
        Self {
            lifetime,
            thread: Some(thread),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.lifetime.stop(BOUND).unwrap() == Stopped::Forced {
            // Its thread may never end, so nothing waits for it. A second panic would end the
            // whole test run and hide the first.
            assert!(thread::panicking(), "the core did not stop by itself");
            return;
        }
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap().unwrap();
        }
    }
}

impl Core {
    fn start() -> Self {
        Self::start_with_ci(false)
    }

    fn start_with_ci(missing_checks: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let path = canonical.join("shop");
        let common = path.join(".git");
        std::fs::create_dir_all(&common).unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(&canonical)).unwrap();
        let mut env = platform.shells.base_environment(false).unwrap().env;
        if missing_checks {
            std::fs::create_dir_all(platform.paths.home()).unwrap();
            env.set("PATH", canonical.as_os_str());
            machine.register_program(
                canonical.join("gh"),
                Arc::new(|ctx: ProcCtx, args| {
                    let response = match args.first().map(String::as_str) {
                        Some("auth") => "fixture-only\n",
                        Some("api")
                            if args.iter().any(|arg| {
                                arg == "repos/example/shop/commits/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/check-runs?filter=all&per_page=100"
                            }) => "[{\"check_runs\":[]}]",
                        _ => {
                            ctx.exit(2);
                            return;
                        }
                    };
                    ctx.write_out(response.as_bytes()).unwrap();
                    ctx.exit(0);
                }),
            );
        }
        let git = canonical.join("git-fixture");
        let fixture = canonical.clone();
        machine.register_program(
            &git,
            Arc::new(move |ctx: ProcCtx, args| {
                let response = if args.iter().any(|arg| arg == "status") {
                    Some("status")
                } else if args.iter().any(|arg| arg == "ls-remote") {
                    Some("remote")
                } else if args.iter().any(|arg| arg == "symbolic-ref") {
                    Some("branch")
                } else if args.iter().any(|arg| arg == "merge-base") {
                    Some("base")
                } else if args.last().is_some_and(|arg| arg == "HEAD^{commit}") {
                    Some("tip")
                } else {
                    None
                };
                if let Some(response) = response {
                    let output = std::fs::read(fixture.join(response)).unwrap_or_default();
                    if response == "status"
                        && output == b"? .adehq/scratch\0"
                        && args.iter().any(|arg| arg == ":(top,exclude).adehq")
                    {
                        ctx.exit(0);
                        return;
                    }
                    let _ = ctx.write_out(&output);
                    ctx.exit(0);
                    return;
                }
                let output = match args.last().map(String::as_str) {
                    Some("--version") => "git version 2.49.0\n".into(),
                    Some("--show-toplevel") => format!("{}\n", path.display()),
                    Some("--git-common-dir") => format!("{}\n", common.display()),
                    Some("origin") => "https://github.com/example/shop.git\n".into(),
                    _ => {
                        ctx.exit(2);
                        return;
                    }
                };
                let _ = ctx.write_out(output.as_bytes());
                ctx.exit(0);
            }),
        );
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            git: Some((git, env)),
            refresh_pause: None,
        });
        let lifetime = machine.another_instance().lifetime;
        let (send, receive) = sync_channel(1);
        let thread = thread::spawn(move || {
            run_service(
                platform,
                Options::default(),
                ipc::default_limits(),
                Some(vec![Ipv4Addr::LOCALHOST]),
                |service| {
                    send.send(service.clone()).unwrap();
                },
            )
        });
        let service = receive.recv_timeout(BOUND).unwrap();
        Self {
            service,
            running: Running::new(lifetime, thread),
            machine,
            root,
        }
    }

    /// Runs a connection where the core runs its own. On the test's runtime it would hold the
    /// service for as long as the stop blocks that runtime. The core does not wait for it at a
    /// stop, as it does for one of `endpoint_owner`.
    fn spawn(&self, connection: impl Future<Output = ()> + Send + 'static) {
        self.service.runtime_handle.get().unwrap().spawn(connection);
    }

    fn seed_project(&self, key: &str) -> String {
        let path = self.root.path().canonicalize().unwrap().join(key);
        let git = path.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        let paths = self.service.platform.paths.as_ref();
        let id = Uuid::now_v7().to_string();
        let project = ProjectRecord {
            id: id.clone(),
            key: key.into(),
            name: key.into(),
            path: path.to_string_lossy().into_owned(),
            canonical_path: paths.canonicalize(&path).unwrap(),
            file_id: paths.file_id(&path).unwrap(),
            common_dir: paths.canonicalize(&git).unwrap(),
            common_dir_file_id: paths.file_id(&git).unwrap(),
            default_branch: Some("main".into()),
            state: ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: now(),
            updated_at: now(),
            removed_at: None,
        };
        self.service
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[
                Change::PutProject(&project),
                Change::SetAgentMode {
                    project: &id,
                    mode: AdapterAgentMode::Team,
                },
            ])
            .unwrap();
        id
    }

    fn database(&self) -> PathBuf {
        self.service.platform.paths.dirs().state.join("ade.sqlite3")
    }

    async fn connect(
        &self,
        auth: Authentication,
        hello_auth: Option<Value>,
        features: &[&str],
    ) -> Client {
        let (mut client, carrier) = Client::new(hello_auth, features);
        self.spawn(ipc::connection(self.service.clone(), carrier, auth, BOUND));
        client.enter().await;
        client
    }

    /// The owner over the core's own endpoint, as the window connects. The core accepts this
    /// connection, runs it, and at a stop waits for it to end.
    async fn endpoint_owner(&self, features: &[&str]) -> Client {
        let (mut client, mut carrier) = Client::new(None, features);
        let connected = self.service.platform.ipc.connect(BOUND).await.unwrap();
        let limit = self.service.limits.max_frame_bytes;
        tokio::spawn(async move {
            let mut wire = Local::new(connected.stream);
            loop {
                let passed = tokio::select! {
                    message = carrier.receive(limit) => match message {
                        Receive::Text(text) => wire.send(&text).await.is_ok(),
                        _ => false,
                    },
                    message = wire.receive(limit) => match message {
                        Receive::Text(text) => carrier.send(&text).await.is_ok(),
                        _ => false,
                    },
                };
                if !passed {
                    break;
                }
            }
        });
        client.enter().await;
        client
    }

    async fn owner(&self, features: &[&str]) -> Client {
        self.connect(Authentication::Peer(None), None, features)
            .await
    }
}

struct MemoryCarrier {
    receive: mpsc::UnboundedReceiver<Value>,
    send: mpsc::UnboundedSender<Value>,
}

impl Carrier for MemoryCarrier {
    async fn receive(&mut self, _limit: u64) -> Receive {
        self.receive
            .recv()
            .await
            .map_or(Receive::End, |message| Receive::Text(message.to_string()))
    }

    async fn send(&mut self, text: &str) -> std::io::Result<()> {
        self.send
            .send(serde_json::from_str(text).unwrap())
            .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
    }

    async fn send_binary(&mut self, _data: &[u8]) -> std::io::Result<()> {
        panic!("task operations do not use binary frames")
    }

    async fn close(&mut self, fault: Fault) {
        let _ = self.send(&fault.bye()).await;
    }
}

struct Client {
    input: mpsc::UnboundedSender<Value>,
    output: mpsc::UnboundedReceiver<Value>,
    welcome: Value,
    id: u32,
}

impl Client {
    /// With its hello sent. The carrier is the other end.
    fn new(auth: Option<Value>, features: &[&str]) -> (Self, MemoryCarrier) {
        let (input, receive) = mpsc::unbounded_channel();
        let (send, output) = mpsc::unbounded_channel();
        let client = Self {
            input,
            output,
            welcome: Value::Null,
            id: 0,
        };
        let mut hello = json!({"t":"hello","protocol":{"versions":[1]},"client":{"name":"tasks-test","version":"1"},"features":features});
        if let Some(auth) = auth {
            hello["auth"] = auth;
        }
        client.send(hello);
        (client, MemoryCarrier { receive, send })
    }

    async fn enter(&mut self) {
        self.welcome = self.read().await;
        assert_eq!(self.welcome["t"], "welcome");
    }

    fn send(&self, message: Value) {
        self.input.send(message).unwrap();
    }

    async fn read(&mut self) -> Value {
        timeout(BOUND, self.output.recv()).await.unwrap().unwrap()
    }

    async fn request(&mut self, op: &str, args: Value, operation_id: Option<Uuid>) -> Value {
        self.id += 1;
        let mut request = json!({"t":"req","id":self.id,"op":op,"args":args});
        if let Some(id) = operation_id {
            request["op_id"] = json!(id);
        }
        self.send(request);
        let response = self.read().await;
        assert_eq!(response["id"], self.id);
        response
    }

    async fn ready(&mut self) {
        timeout(BOUND, async {
            loop {
                let response = self.request("core.status", json!({}), None).await;
                match response["result"]["core"]["state"].as_str() {
                    Some("ready") => break,
                    Some("starting") => tokio::time::sleep(Duration::from_millis(10)).await,
                    _ => panic!("unexpected core state: {response}"),
                }
            }
        })
        .await
        .unwrap();
    }

    /// Turns the LAN listener on. Another socket can take the free port before the core does, so
    /// the core's word that this very port is in use gets another one, a few times. Any other
    /// answer fails at once and is printed with the core's reason.
    async fn listen_on_lan(&mut self) {
        let mut tries_left = 5;
        loop {
            tries_left -= 1;
            let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let _thief = probe_steal(port);
            let lan = self
                .request("lan.configure", json!({"enabled":true,"port":port}), None)
                .await;
            let status = result(&lan);
            if status["state"] == "listening" {
                return;
            }
            let taken = status["failure"] == "port_in_use" && status["port"] == port;
            assert!(taken && tries_left > 0, "{tries_left} tries left: {lan}");
        }
    }

    async fn create(&mut self, project_id: &str, key: Option<&str>) -> Value {
        let mut args = json!({"project_id":project_id,"kind":"routine","title":"A task"});
        if let Some(key) = key {
            args["key"] = json!(key);
        }
        self.request("task.create", args, Some(Uuid::now_v7()))
            .await
    }
}

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test);
}

fn result(response: &Value) -> &Value {
    assert_eq!(response["ok"], true, "{response}");
    &response["result"]
}

fn add_account(database: &Path, project: &str, id: &str, client: &str, position: i64) {
    let connection = Connection::open(database).unwrap();
    connection.execute(
        "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical, home_file_id,
             home_location, home_origin, projection, sign_in, created_at, updated_at)
         VALUES (?1, ?2, ?1, 'subscription', '/' || ?1, '/' || ?1, ?1,
             'ade', 'created', 'none', '{}', 1, 1)",
        params![id, client],
    ).unwrap();
    connection
        .execute(
            "INSERT INTO project_accounts (project_id, account_id, position) VALUES (?1, ?2, ?3)",
            params![project, id, position],
        )
        .unwrap();
}

#[test]
fn paired_phone_negotiates_tasks_but_pairing_and_legacy_connections_do_not() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project_id = core.seed_project("shop");
        let created = owner.create(&project_id, None).await;
        let task_id = result(&created)["task"]["id"].as_str().unwrap();
        owner.listen_on_lan().await;
        let shown = owner.request("lan.pairing_code", json!({}), None).await;
        let code = shown["result"]["code"]
            .as_str()
            .expect("pairing code issued");
        let mut pairing = core
            .connect(
                Authentication::Lan,
                Some(json!({"scheme":"phone-pairing"})),
                &FEATURES,
            )
            .await;
        assert_eq!(pairing.welcome["features"], json!([]));
        assert_eq!(pairing.welcome["grants"][0]["ops"], json!(["device.pair"]));
        let read = json!({"task":{"task_id":task_id}});
        assert_eq!(
            pairing.request("task.get", read.clone(), None).await["error"]["code"],
            "unknown_op"
        );
        let paired = pairing
            .request(
                "device.pair",
                json!({"code":code,"name":"Test phone"}),
                None,
            )
            .await;
        let proof = paired["result"]["token"].as_str().expect("device paired");
        let mut phone = core
            .connect(
                Authentication::Lan,
                Some(json!({"scheme":"phone-session","proof":proof})),
                &FEATURES,
            )
            .await;
        assert_eq!(phone.welcome["principal"]["kind"], "phone");
        assert_eq!(phone.welcome["features"], json!(FEATURES));
        assert!(
            phone.welcome["grants"][0]["ops"]
                .as_array()
                .unwrap()
                .contains(&json!("task.get"))
        );
        assert!(
            !phone.welcome["grants"][0]["ops"]
                .as_array()
                .unwrap()
                .contains(&json!("mail.inbox"))
        );
        assert_eq!(
            phone.request("mail.inbox", json!({}), None).await["error"]["code"],
            "permission_denied"
        );
        let response = phone.request("task.get", read.clone(), None).await;
        assert_eq!(result(&response)["task"]["id"], task_id);

        let mut legacy = core.owner(&["agents"]).await;
        assert_eq!(
            legacy.request("task.get", read.clone(), None).await["error"]["code"],
            "unknown_op"
        );
        let start = json!({
            "project_id":project_id, "client":"codex", "role":{"key":"worker","title":"Worker"},
            "task":{"task_id":task_id,"purpose":"work"}
        });
        let refused = legacy
            .request("agent.start", start.clone(), Some(Uuid::now_v7()))
            .await;
        assert_eq!(refused["error"]["code"], "invalid_argument");
        assert_eq!(refused["error"]["details"]["pointer"], "/args/task");
        let invalid_task = owner
            .request("agent.start", json!({ "project_id": project_id, "client": "codex", "role": {"key":"worker","title":"Worker"}, "task": {"task_id": Uuid::now_v7(), "purpose":"work"} }), Some(Uuid::now_v7()))
            .await;
        assert_eq!(invalid_task["error"]["code"], "not_found");
        assert_eq!(invalid_task["error"]["details"]["kind"], "task");
        let topics = json!({"topics":["tasks"],"project_id":project_id});
        let refused = legacy
            .request("events.subscribe", topics.clone(), None)
            .await;
        assert_eq!(refused["error"]["details"]["pointer"], "/args/topics/0");
        let subscribed = phone.request("events.subscribe", topics, None).await;
        assert_eq!(result(&subscribed)["sub"], 1);
        let update = owner
            .request(
                "task.update",
                json!({"task_id":task_id,"title":"New title"}),
                Some(Uuid::now_v7()),
            )
            .await;
        result(&update);
        let event = phone.read().await;
        assert_eq!(event["name"], "task.updated");
        assert_eq!(event["data"]["task"]["title"], "New title");
        assert_eq!(event["data"]["event"]["data"]["fields"], json!(["title"]));

        let mut without_agents = core.owner(&["tasks"]).await;
        assert_eq!(without_agents.welcome["features"], json!([]));
        assert_eq!(
            without_agents.request("task.get", read, None).await["error"]["code"],
            "unknown_op"
        );
    });
}

#[test]
fn owner_creation_dispatches_to_a_live_pm_then_lead_with_a_queued_notice() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let other = core.seed_project("other");
        let db = Connection::open(core.database()).unwrap();
        let lead = seed_seated_role(&db, &project, "delivery", "lead");
        let pm = seed_seated_role(&db, &project, "planning", "pm");
        seed_seated_role(&db, &other, "pm", "pm");

        let mut observer = core.owner(&FEATURES).await;
        let subscribed = observer
            .request(
                "events.subscribe",
                json!({"topics":["tasks"],"project_id":project}),
                None,
            )
            .await;
        result(&subscribed);
        for (role, purpose) in [(&pm, "plan"), (&lead, "lead")] {
            let created = owner.create(&project, None).await;
            let created = result(&created);
            let assignment = &created["assignment_id"];
            assert_eq!(
                created["task"]["holder"],
                json!({
                    "holder":{"kind":"role","role_id":role},
                    "assignment_id":assignment,
                    "purpose":purpose,
                })
            );
            let updated = observer.read().await;
            assert_eq!(updated["name"], "task.updated");
            let mail = observer.read().await;
            assert_eq!(mail["name"], "mail.updated");
            let message = &mail["data"]["message"];
            assert_eq!(message["to"], json!({"kind":"role","role_id":role}));
            assert_eq!(message["from"], json!({"kind":"core"}));
            assert_eq!(message["notice"]["event"], "dispatched");
            assert_eq!(message["notice"]["assignment_id"], *assignment);
            assert_eq!(message["notice"]["n"], updated["data"]["event"]["n"]);
            assert_eq!(message["delivery"]["state"], "queued");
            assert_eq!(message["delivery"]["reach"], "stopped");
            let state: String = db
                .query_row(
                    "SELECT state FROM messages WHERE id = ?1",
                    [message["id"].as_str().unwrap()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(state, "queued");
            db.execute("UPDATE roles SET removed_at = 2 WHERE id = ?1", [role])
                .unwrap();
        }

        let created = owner.create(&project, None).await;
        assert!(result(&created)["task"]["holder"].is_null());
        let messages: i64 = db
            .query_row("SELECT count(*) FROM messages", [], |row| row.get(0))
            .unwrap();
        assert_eq!(messages, 2);
    });
}

fn seed_seated_role(db: &Connection, project: &str, key: &str, seat: &str) -> String {
    let id = Uuid::now_v7().to_string();
    db.execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at, seat)
         VALUES (?1, ?2, ?3, ?3, 'codex', 'never_started', 1, 1, ?4)",
        params![id, project, key, seat],
    ).unwrap();
    id
}

#[test]
fn planner_role_and_session_create_and_update_their_own_tasks() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project_id = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm_id = seed_seated_role(&db, &project_id, "planner", "pm");
        let role = |role_id, seat| Caller::Role {
            role_id,
            terminal_id: Uuid::now_v7().to_string(),
            generation: 1,
            seat,
        };
        let pm = role(pm_id.clone(), ControlSet::Pm);
        let worker = role(
            seed_seated_role(&db, &project_id, "worker", "worker"),
            ControlSet::Worker,
        );
        let lead = Caller::Cli {
            project_id: Some(project_id.clone()),
            seat: Some(ControlSet::Lead),
            session: Some("lead-session".into()),
        };
        let outside = Caller::Cli {
            project_id: None,
            seat: None,
            session: None,
        };
        let call = |caller: &Caller, op: &str, args: Value| {
            core.service.dispatch_task_as(
                caller,
                &principal,
                json!({
                    "t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args
                }),
            )
        };
        let create = json!({"project_id":project_id,"kind":"routine","title":"Plan"});
        for (caller, reason) in [(&worker, "not_in_set"), (&outside, "owner_only")] {
            let error = call(caller, "task.create", create.clone()).unwrap_err();
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.details["reason"], reason);
        }
        let pm_task = call(&pm, "task.create", create.clone()).unwrap();
        let lead_task = call(&lead, "task.create", create).unwrap();
        let pm_holder = json!({"kind":"role","role_id":pm_id});
        let lead_holder = json!({"kind":"cli","session":"lead-session"});
        for (caller, result, purpose, holder) in [
            (&pm, &pm_task, "plan", &pm_holder),
            (&lead, &lead_task, "lead", &lead_holder),
        ] {
            assert_eq!(
                result["task"]["holder"],
                json!({
                    "holder":holder,"assignment_id":result["assignment_id"],"purpose":purpose,
                })
            );
            let updated = call(
                caller,
                "task.update",
                json!({
                    "task_id":result["task"]["id"],"title":"Revised plan",
                }),
            )
            .unwrap();
            assert_eq!(updated["task"]["title"], "Revised plan");
        }
        let error = call(
            &lead,
            "task.update",
            json!({
                "task_id":pm_task["task"]["id"],"title":"Other plan",
            }),
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::NotHolder);
        assert_eq!(error.details["holder"], pm_holder);
        let policy = owner
            .request("task.policy.get", json!({"project_id":project_id}), None)
            .await;
        let max_rounds = result(&policy)["policy"]["max_review_rounds"]
            .as_u64()
            .unwrap();
        let error = call(
            &lead,
            "task.update",
            json!({
                "task_id":lead_task["task"]["id"],"max_review_rounds":max_rounds + 1,
            }),
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(error.details["reason"], "not_in_set");
    });
}

#[test]
fn task_keys_are_permanent_and_allocate_under_concurrent_requests() {
    run(async {
        let core = Core::start();
        let mut first = core.owner(&FEATURES).await;
        first.ready().await;
        let project = core.seed_project("shop");
        let created = first.create(&project, None).await;
        assert_eq!(result(&created)["task"]["key"], "SHOP-1");
        let manual = first.create(&project, Some("SHOP-12")).await;
        assert_eq!(result(&manual)["task"]["key"], "SHOP-12");
        assert_eq!(
            first.create(&project, Some("SHOP-12")).await["error"]["code"],
            "already_exists"
        );
        Connection::open(core.database())
            .unwrap()
            .execute(
                "UPDATE tasks SET state = 'closed' WHERE project_id = ?1 AND key = 'SHOP-12'",
                [&project],
            )
            .unwrap();
        assert_eq!(
            first.create(&project, Some("SHOP-12")).await["error"]["code"],
            "already_exists"
        );
        let mut second = core.owner(&FEATURES).await;
        let (a, b) = tokio::join!(first.create(&project, None), second.create(&project, None));
        let mut keys = [
            result(&a)["task"]["key"].as_str().unwrap(),
            result(&b)["task"]["key"].as_str().unwrap(),
        ];
        keys.sort_unstable();
        assert_eq!(keys, ["SHOP-13", "SHOP-14"]);
        let page = first
            .request("task.list", json!({"project_id":project,"limit":1}), None)
            .await;
        let page = result(&page);
        assert_eq!(page["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(page["next"], page["tasks"][0]["id"]);
        let next = first
            .request(
                "task.list",
                json!({"project_id":project,"before":page["next"],"limit":1}),
                None,
            )
            .await;
        assert_ne!(result(&next)["tasks"][0]["id"], page["tasks"][0]["id"]);
    });
}

#[test]
fn task_policy_stays_fixed_and_role_reads_do_not_expose_other_projects() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let shop = core.seed_project("shop");
        let other = core.seed_project("other");
        let db = core.database();
        add_account(&db, &shop, "codex-a", "codex", 0);
        let get = |project: &str| json!({"project_id":project});
        let initialized = owner.request("task.policy.get", get(&shop), None).await;
        let initialized = &result(&initialized)["policy"];
        assert_eq!(initialized["independence"], "role");
        assert_eq!(initialized["ci"]["mode"], "all");
        add_account(&db, &shop, "claude-a", "claude_code", 1);
        let policy = owner.request("task.policy.get", get(&shop), None).await;
        assert_eq!(&result(&policy)["policy"], initialized);

        let mut replacement = initialized.clone();
        replacement["prefix"] = json!("TEAM");
        let changed = owner
            .request(
                "task.policy.set",
                json!({"project_id":shop,"policy":replacement}),
                None,
            )
            .await;
        assert_eq!(result(&changed)["policy"], replacement);
        let created = owner.create(&shop, None).await;
        assert_eq!(result(&created)["task"]["key"], "TEAM-1");
        let task_id = result(&created)["task"]["id"].as_str().unwrap().to_owned();

        let role_id = Uuid::now_v7().to_string();
        Connection::open(db).unwrap().execute(
            "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
             VALUES (?1, ?2, 'lead', 'Lead', 'codex', 'never_started', 1, 1)",
            params![role_id, other],
        ).unwrap();
        let role = Caller::Role {
            role_id,
            terminal_id: Uuid::now_v7().to_string(),
            generation: 1,
            seat: ControlSet::Lead,
        };
        let session = Caller::Cli {
            project_id: Some(shop.clone()),
            seat: Some(ControlSet::Lead),
            session: Some("lead".into()),
        };
        let set = TaskPolicySetArgs {
            project_id: shop,
            policy: serde_json::from_value(replacement).unwrap(),
        };
        let store = core.service.store_handle().unwrap();
        let mut store = store.lock().unwrap();
        for caller in [&role, &session] {
            let error = policy::set(&mut store, caller, &set).unwrap_err();
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.details["reason"], "owner_only");
        }
        let found = TaskRef::Id { task_id };
        let absent = TaskRef::Id {
            task_id: Uuid::now_v7().to_string(),
        };
        let error = record::find(&store, &role, "task.get", &found).unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(
            error,
            record::find(&store, &role, "task.get", &absent).unwrap_err()
        );
        assert!(record::find(&store, &session, "task.get", &found).is_ok());
    });
}

#[test]
fn task_words_are_append_only_and_replay_does_not_append_twice() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let words = json!([{"text":"The exact words.","source":"The brief"}]);
        let create = owner
            .request(
                "task.create",
                json!({"project_id":project,"title":"A task","kind":"routine","words":words}),
                Some(Uuid::now_v7()),
            )
            .await;
        let id = &result(&create)["task"]["id"];
        for value in [json!([]), json!(null), json!([{"text":"Replacement"}])] {
            let rejected = owner
                .request(
                    "task.update",
                    json!({"task_id":id,"words":value}),
                    Some(Uuid::now_v7()),
                )
                .await;
            assert_eq!(rejected["error"]["code"], "invalid_argument");
        }
        let op_id = Uuid::now_v7();
        let appended = json!({"text":"A later quote."});
        let update = json!({"task_id":id,"add_words":[appended],"stacked_on":null});
        let first = owner
            .request("task.update", update.clone(), Some(op_id))
            .await;
        let replay = owner.request("task.update", update, Some(op_id)).await;
        assert_eq!(result(&first), result(&replay));

        let read = owner
            .request(
                "task.get",
                json!({"task":{"project_id":project,"key":"SHOP-1"}}),
                None,
            )
            .await;
        assert_eq!(result(&read)["task"]["words"], json!([words[0], appended]));
        let events = owner
            .request("task.events", json!({"task_id":id,"limit":1}), None)
            .await;
        let events = result(&events);
        assert_eq!(events["events"][0]["kind"], "updated");
        assert_eq!(events["events"][0]["data"]["fields"], json!(["words"]));
        let older = owner
            .request(
                "task.events",
                json!({"task_id":id,"before_n":events["next"]}),
                None,
            )
            .await;
        assert_eq!(result(&older)["events"].as_array().unwrap().len(), 1);
        assert_eq!(result(&older)["events"][0]["kind"], "created");
    });
}

fn running_role(db: &Connection, project: &str, key: &str, seat: &str) -> Caller {
    let role_id = seed_seated_role(db, project, key, seat);
    let terminal_id = Uuid::now_v7().to_string();
    db.execute(
        "UPDATE roles SET state = 'running' WHERE id = ?1",
        [&role_id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
                env_names, cols, rows, state, generation, position, created_at, updated_at, role_id)
         SELECT ?1, id, path, canonical_path, 'fake', '[]', '[]', 100, 30, 'running', 1, 1, 1, 1, ?2
         FROM projects WHERE id = ?3",
        params![terminal_id, role_id, project],
    )
    .unwrap();
    Caller::Role {
        role_id,
        terminal_id,
        generation: 1,
        seat: serde_json::from_value(json!(seat)).unwrap(),
    }
}

#[test]
fn journal_round_trip_with_role_and_cli_leads() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let other_project = core.seed_project("other");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead_role = running_role(&db, &project, "developer", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let lead_session = Caller::Cli {
            project_id: Some(project.clone()),
            seat: Some(ControlSet::Lead),
            session: Some("external-lead".into()),
        };
        db.execute("INSERT INTO control_sessions (name, project_id, seat, proof_sha256, created_at, expires_at)
            VALUES ('external-lead', ?1, 'lead', zeroblob(32), 1, ?2)", params![project, now() + 60_000]).unwrap();
        let outside = Caller::Cli {
            project_id: None,
            seat: None,
            session: None,
        };
        let request = |caller: &Caller, op: &str, args: Value, id: Uuid| {
            core.service.dispatch_task_as(
                caller,
                &principal,
                json!({
                    "t":"req", "id": 1, "op": op, "op_id": id, "args": args
                }),
            )
        };
        let call = |caller, op, args| request(caller, op, args, Uuid::now_v7());
        let holder = |caller| serde_json::to_value(super::caller_holder(caller).unwrap()).unwrap();
        let create = |caller, project: &str| {
            call(
                caller,
                "task.create",
                json!({"project_id":project,"kind":"research","title":"Read the design"}),
            )
            .unwrap()
        };
        let initialized = owner
            .request("task.policy.get", json!({"project_id":project}), None)
            .await;
        result(&initialized);
        {
            let shared = core.service.store_handle().unwrap();
            let mut store = shared.lock().unwrap();
            let mut policy = store.task_policy(&project).unwrap().unwrap();
            policy.prefix = "OTHER".into();
            store.put_task_policy(&other_project, &policy).unwrap();
        }
        let other = create(&Caller::Owner, &other_project);
        let read = core.service.dispatch_task_as(&outside, &principal,
            json!({"t":"req","id":1,"op":"task.get","args":{"task":{"task_id":other["task"]["id"]}}})).unwrap();
        assert_eq!(read["task"]["id"], other["task"]["id"]);
        for lead in [&lead_role, &lead_session] {
            let created = create(&pm, &project);
            let id = &created["task"]["id"];
            let initial_generations: i64 = db
                .query_row(
                    "SELECT count(*) FROM assignment_generations g
                 JOIN task_assignments a ON a.id = g.assignment_id
                 WHERE a.task_id = ?1 AND a.purpose = 'plan' AND g.ended_at IS NULL",
                    [id.as_str().unwrap()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(initial_generations, 1);
            let dispatch = |from, to, purpose| {
                call(
                    from,
                    "task.dispatch",
                    json!({"task_id":id,"to":holder(to),"purpose":purpose}),
                )
                .unwrap()
            };
            let to_lead = dispatch(&pm, lead, "lead");
            assert_eq!(to_lead["task"]["step"], "lead");
            assert_eq!(to_lead["task"]["holder"]["holder"], holder(lead));
            assert_eq!(
                to_lead["task"]["status"],
                if matches!(lead, Caller::Cli { .. }) {
                    "waiting"
                } else {
                    "working"
                }
            );
            let work = dispatch(lead, &worker, "work");
            assert_eq!(work["task"]["step"], "worker");
            assert_eq!(work["task"]["status"], "working");
            let second = create(&pm, &project);
            let busy = call(
                &pm,
                "task.dispatch",
                json!({"task_id":second["task"]["id"],"to":holder(&worker),"purpose":"work"}),
            )
            .unwrap_err();
            assert_eq!(busy.code, ErrorCode::RoleBusy);
            let return_id = Uuid::now_v7();
            let args =
                json!({"task_id":id,"result":"ready","summary":"Done","report":"First report"});
            let handed_in = request(&worker, "task.return", args.clone(), return_id).unwrap();
            assert_eq!(handed_in["task"]["holder"]["holder"], holder(lead));
            assert_eq!(
                request(&worker, "task.return", args, return_id).unwrap(),
                handed_in
            );
            let review = dispatch(lead, &reviewer, "review");
            assert_eq!(review["task"]["step"], "review");
            let review_return = call(
                &reviewer,
                "task.return",
                json!({"task_id":id,"result":"blocked","summary":"Needs another pass"}),
            )
            .unwrap();
            assert_eq!(review_return["task"]["holder"]["holder"], holder(lead));
            let fix = dispatch(lead, &worker, "work");
            assert_eq!(fix["task"]["status"], "returned");
            let events: Vec<String> = db
                .prepare("SELECT kind FROM task_events WHERE task_id = ?1 ORDER BY n")
                .unwrap()
                .query_map([id.as_str().unwrap()], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(
                events,
                [
                    "created",
                    "dispatched",
                    "dispatched",
                    "returned",
                    "dispatched",
                    "returned",
                    "dispatched"
                ]
            );
            let close = json!({"task_id":id,"outcome":"abandoned"});
            assert_eq!(
                call(lead, "task.close", close.clone()).unwrap_err().code,
                ErrorCode::TaskBusy
            );
            let mut withdraw = close;
            withdraw["withdraw"] = json!(true);
            let closed = call(lead, "task.close", withdraw).unwrap();
            assert_eq!(closed["task"]["status"], "closed");
            call(
                &Caller::Owner,
                "task.reopen",
                json!({"task_id":id,"why":"Recheck the report"}),
            )
            .unwrap();
            let review = dispatch(lead, &reviewer, "review");
            let prompt: String = db.query_row(
                "SELECT text FROM messages WHERE task_id = ?1 AND json_extract(notice, '$.assignment_id') = ?2",
                params![id.as_str().unwrap(), review["assignment_id"].as_str().unwrap()],
                |row| row.get(0),
            ).unwrap();
            assert!(prompt.contains("This is round 1 of "));
            call(
                lead,
                "task.close",
                json!({"task_id":id,"outcome":"abandoned","withdraw":true}),
            )
            .unwrap();
        }
        for (op, args) in [
            (
                "task.dispatch",
                json!({"task_id":other["task"]["id"],"to":holder(&worker),"purpose":"work"}),
            ),
            (
                "task.return",
                json!({"task_id":other["task"]["id"],"result":"blocked","summary":"Waiting"}),
            ),
            (
                "task.recall",
                json!({"assignment_id":Uuid::now_v7(),"why":"Recall"}),
            ),
            (
                "task.reassign",
                json!({"project_id":project,"from":holder(&lead_role),"to":holder(&lead_session)}),
            ),
            (
                "task.close",
                json!({"task_id":other["task"]["id"],"outcome":"abandoned"}),
            ),
            (
                "task.reopen",
                json!({"task_id":other["task"]["id"],"why":"Reopen"}),
            ),
            (
                "task.update",
                json!({"task_id":other["task"]["id"],"head":"1111111111111111111111111111111111111111"}),
            ),
        ] {
            let refused = call(&outside, op, args).unwrap_err();
            assert_eq!(refused.code, ErrorCode::PermissionDenied);
            assert_eq!(refused.details["reason"], "owner_only");
        }
    });
}

#[test]
fn journal_notices_are_unique_and_exclude_the_actor_and_owner() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "pm", "pm");
        let lead = running_role(&db, &project, "lead", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let replacement = running_role(&db, &project, "replacement", "worker");
        let call = |caller: &Caller, op: &str, args: Value| {
            core.service.dispatch_task_as(
                caller,
                &principal,
                json!({"t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            )
        };
        let create = || {
            call(
                &pm,
                "task.create",
                json!({"project_id":project,"title":"Work","kind":"routine"}),
            )
            .unwrap()
        };
        let dispatch = |caller: &Caller, target: &Caller, id: &str, purpose: &str| {
            call(
                caller,
                "task.dispatch",
                json!({"task_id":id,"to":super::caller_holder(target),"purpose":purpose}),
            )
            .unwrap()
        };
        let assignment =
            |response: JsonObject| response["assignment_id"].as_str().unwrap().to_owned();
        let chain = |with_worker: bool| {
            let id = create()["task"]["id"].as_str().unwrap().to_owned();
            let lead_assignment = assignment(dispatch(&pm, &lead, &id, "lead"));
            let work = with_worker.then(|| assignment(dispatch(&lead, &worker, &id, "work")));
            (id, lead_assignment, work)
        };
        let last_event = || {
            db.query_row("SELECT max(n) FROM task_events", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        let notices = |id: &str, since: i64| -> Vec<(Option<String>, String, String)> {
            db.prepare(
                "SELECT coalesce(to_role_id, to_session), json_extract(notice, '$.event'),
                        json_extract(notice, '$.assignment_id') FROM messages WHERE task_id = ?1
                        AND json_extract(notice, '$.n') > ?2 ORDER BY json_extract(notice, '$.n')",
            )
            .unwrap()
            .query_map(params![id, since], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };
        let expected = |recipient: &Caller, event: &str, id: &str| {
            let super::TaskHolder::Role { role_id } = super::caller_holder(recipient).unwrap()
            else {
                unreachable!()
            };
            (Some(role_id), event.to_owned(), id.to_owned())
        };
        let recall = |caller: &Caller, id: &str| {
            call(
                caller,
                "task.recall",
                json!({"assignment_id":id,"why":"Change of plan"}),
            )
            .unwrap()
        };
        let close = |id: &str, withdraw| {
            call(
                &lead,
                "task.close",
                json!({"task_id":id,"outcome":"abandoned","withdraw":withdraw}),
            )
            .unwrap()
        };

        let (id, lead_assignment, work) = chain(true);
        let work = work.unwrap();
        let Caller::Role { terminal_id, .. } = &worker else {
            unreachable!()
        };
        db.execute("INSERT INTO generations (terminal_id,n,state,boot,unit_kind,cwd_canonical,core_instance,started_at)
                    SELECT id,1,'running','fixture-boot','unknown',cwd_canonical,'fixture-core',1 FROM terminals WHERE id = ?1",
            [terminal_id]).unwrap();
        let take_over = || {
            call(
                &lead,
                "task.dispatch",
                json!({
                    "task_id":id,"to":super::caller_holder(&replacement),"purpose":"work",
                    "continues":{"assignment_id":work,"cause":"limit"}
                }),
            )
        };
        assert_eq!(take_over().unwrap_err().details["reason"], "author_running");
        db.execute("UPDATE generations SET state = 'ended', ended_at = 2, end_reason = 'closed' WHERE terminal_id = ?1", [terminal_id]).unwrap();
        let replacement_assignment = assignment(take_over().unwrap());
        let since = last_event();
        let recalled = recall(&lead, &replacement_assignment);
        assert_eq!(recalled["task"]["holder"]["assignment_id"], lead_assignment);
        assert_eq!(
            notices(&id, since),
            [expected(&replacement, "withdrawn", &replacement_assignment)]
        );
        close(&id, false);

        let (id, lead_assignment, work) = chain(true);
        let since = last_event();
        recall(&pm, &lead_assignment);
        assert_eq!(
            notices(&id, since),
            [
                expected(&worker, "withdrawn", &work.unwrap()),
                expected(&lead, "withdrawn", &lead_assignment)
            ]
        );

        for withdraw in [true, false] {
            let (id, _, work) = chain(withdraw);
            let pm_assignment: String = db
                .query_row(
                    "SELECT id FROM task_assignments WHERE task_id = ?1 AND purpose = 'plan'",
                    [&id],
                    |row| row.get(0),
                )
                .unwrap();
            let since = last_event();
            close(&id, withdraw);
            let mut want = Vec::new();
            if let Some(work) = work {
                want.push(expected(&worker, "withdrawn", &work));
            }
            want.push(expected(&pm, "closed", &pm_assignment));
            assert_eq!(notices(&id, since), want);
        }

        let task = create();
        let id = task["task"]["id"].as_str().unwrap();
        recall(&Caller::Owner, task["assignment_id"].as_str().unwrap());
        dispatch(&Caller::Owner, &worker, id, "work");
        let since = last_event();
        let refused = call(&worker, "task.return", json!({"task_id":id,"result":"ready","summary":"Done","head":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"})).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(!refused.retryable);
        assert_eq!(refused.details["reason"], "task_worktree_required");
        call(
            &worker,
            "task.return",
            json!({"task_id":id,"result":"blocked","summary":"Waiting"}),
        )
        .unwrap();
        assert!(notices(id, since).is_empty());

        let (id, lead_assignment, work) = chain(true);
        let since = last_event();
        let Caller::Role { role_id, .. } = &lead else {
            unreachable!()
        };
        let pm_holder = super::caller_holder(&pm).unwrap();
        core.service
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[Change::RemoveRole {
                role: role_id,
                by: Some(&pm_holder),
                at: now(),
            }])
            .unwrap();
        assert_eq!(
            notices(&id, since),
            [
                expected(&worker, "withdrawn", &work.unwrap()),
                expected(&lead, "withdrawn", &lead_assignment),
            ],
        );
    });
}

#[test]
fn handin_requires_the_tip_a_clean_checkout_and_the_remote_branch() {
    run(async {
        let core = Core::start_with_ci(true);
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let lead = running_role(&db, &project, "lead", "lead");
        let role = super::caller_holder(&worker).unwrap();
        let call = |caller: &Caller, op: &str, args: Value| {
            core.service.dispatch_task_as(
                caller,
                &principal,
                json!({
                    "t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args
                }),
            )
        };
        let created = call(
            &pm,
            "task.create",
            json!({"project_id":project,"kind":"implementation","title":"Ship the change"}),
        )
        .unwrap();
        let id = created["task"]["id"].as_str().unwrap();
        let tree = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, location,
                    origin, branch, state, created_at, updated_at)
             SELECT ?1, id, path, canonical_path, file_id, 'sibling', 'ade', 'topic', 'ready', 1, 1
             FROM projects WHERE id = ?2",
            params![tree, project],
        )
        .unwrap();
        let Caller::Role { terminal_id, .. } = &worker else {
            unreachable!()
        };
        db.execute(
            "UPDATE terminals SET worktree_id = ?1 WHERE id = ?2",
            params![tree, terminal_id],
        )
        .unwrap();
        call(
            &pm,
            "task.dispatch",
            json!({"task_id":id,"to":super::caller_holder(&lead),"purpose":"lead"}),
        )
        .unwrap();
        let implementation = call(
            &lead,
            "task.dispatch",
            json!({"task_id":id,"to":role,"purpose":"work"}),
        )
        .unwrap();
        let dispatch_notice = |task_id: &str, assignment: &Value| -> String {
            db.query_row(
                "SELECT text FROM messages WHERE task_id = ?1
                 AND json_extract(notice, '$.event') = 'dispatched'
                 AND json_extract(notice, '$.assignment_id') = ?2",
                params![task_id, assignment.as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap()
        };
        let implementation_prompt = dispatch_notice(id, &implementation["assignment_id"]);
        assert!(implementation_prompt.contains("Work in this folder. When you are done, commit."));
        assert!(implementation_prompt.contains("--ready --head <commit>"));
        db.execute(
            "UPDATE projects SET task_policy = json_set(task_policy, '$.target.remote','origin',
            '$.handin.pushed',json('true')) WHERE id = ?1",
            [&project],
        )
        .unwrap();
        let tip = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let other = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let write =
            |file: &str, value: &[u8]| std::fs::write(core.root.path().join(file), value).unwrap();
        write("tip", tip.as_bytes());
        write("base", other.as_bytes());
        write("branch", b"topic\n");
        let handin = |head| {
            call(
                &worker,
                "task.return",
                json!({"task_id":id,"result":"ready","summary":"Done","head":head}),
            )
        };
        assert_eq!(handin(other).unwrap_err().code, ErrorCode::StaleHead);
        for status in [b"1 M. tracked\0".as_slice(), b"? new-file\0"] {
            write("status", status);
            let fault = handin(tip).unwrap_err();
            assert_eq!(fault.code, ErrorCode::WorktreeDirty);
            assert_eq!(fault.details["count"], 1);
        }
        write("status", b"! ignored.log\0");
        assert_eq!(handin(tip).unwrap_err().details["reason"], "not_pushed");
        write("status", b"? .adehq/scratch\0");
        write("remote", format!("{tip}\trefs/heads/topic\n").as_bytes());
        let handin_policy = |policy: Value| {
            db.execute(
                "UPDATE projects SET task_policy = json_set(task_policy, '$.handin.ci', json(?2))
                 WHERE id = ?1",
                params![project, policy.to_string()],
            )
            .unwrap();
        };
        handin_policy(json!({"mode":"required","required":[{"check":"quick"}]}));
        let missing = handin(tip).unwrap_err();
        assert_eq!(missing.code, ErrorCode::Conflict);
        assert_eq!(missing.details["reason"], "handin_checks");
        assert_eq!(missing.details["state"], "missing");
        handin_policy(json!({"mode":"none"}));
        assert_eq!(handin(tip).unwrap()["task"]["head"], tip);
        handin_policy(json!({"mode":"required","required":[{"check":"quick"}]}));
        let lead_ready = |head: Option<&str>| {
            let mut args =
                json!({"task_id":id,"result":"ready","summary":"Done","report":"Lead report"});
            if let Some(head) = head {
                args["head"] = json!(head);
            }
            call(&lead, "task.return", args)
        };
        let rejected = lead_ready(None).unwrap_err();
        assert_eq!(rejected.details["pointer"], "/args/head");
        assert_eq!(
            lead_ready(Some(other)).unwrap_err().code,
            ErrorCode::StaleHead
        );
        write("status", b"? new-file\0");
        assert_eq!(
            lead_ready(Some(tip)).unwrap_err().code,
            ErrorCode::WorktreeDirty
        );
        write("status", b"");
        write("remote", b"");
        assert_eq!(lead_ready(Some(tip)).unwrap()["task"]["head"], tip);
        write("tip", other.as_bytes());
        let lead_again = call(
            &pm,
            "task.dispatch",
            json!({"task_id":id,"to":super::caller_holder(&lead),"purpose":"lead"}),
        )
        .unwrap();
        let observed: String = db.query_row("SELECT json_extract(data, '$.head') FROM task_events WHERE task_id = ?1 AND kind = 'head_changed'", [id], |row| row.get(0)).unwrap();
        assert_eq!(observed, other);
        let prompt: String = db.query_row("SELECT text FROM messages WHERE task_id = ?1 AND json_extract(notice, '$.assignment_id') = ?2", params![id, lead_again["assignment_id"].as_str().unwrap()], |row| row.get(0)).unwrap();
        assert!(prompt.contains(&format!("--ready --head {tip}")));

        let report = call(
            &lead,
            "task.create",
            json!({"project_id":project,"kind":"research","title":"Read the design"}),
        )
        .unwrap();
        let report_task = report["task"]["id"].as_str().unwrap();
        let research = call(
            &lead,
            "task.dispatch",
            json!({"task_id":report_task,"to":role,"purpose":"work"}),
        )
        .unwrap();
        assert_eq!(research["task"]["worktree_id"], tree);
        assert!(research["task"]["head"].is_null());
        let key = research["task"]["key"].as_str().unwrap();
        let research_prompt = dispatch_notice(report_task, &research["assignment_id"]);
        assert!(research_prompt.contains(&format!("Read it first: ade task show {key}\n")));
        assert!(research_prompt.contains(&format!(
            "ade task return {key} --ready --summary \"<what changed>\" --report <file>\n"
        )));
        for forbidden in [
            "When you are done, commit.",
            "Push your branch.",
            "ade event wait --ci",
            "--head",
        ] {
            assert!(
                !research_prompt.contains(forbidden),
                "unexpected research instruction: {forbidden}"
            );
        }
        assert!(research_prompt.contains(&format!("ade task return {key} --blocked")));
        assert!(research_prompt.contains("Your messages: ade mail inbox."));
        write("tip", tip.as_bytes());
        let return_report = || {
            call(
                &worker,
                "task.return",
                json!({"task_id":report_task,"result":"ready","summary":"Done","report":"Report body"}),
            )
        };
        write("base", other.as_bytes());
        let changed = return_report().unwrap_err();
        assert_eq!(changed.code, ErrorCode::InvalidArgument);
        assert_eq!(changed.details["pointer"], "/args/head");
        write("base", tip.as_bytes());
        write("status", b"1 M. tracked\0");
        let dirty = return_report().unwrap_err();
        assert_eq!(dirty.code, ErrorCode::WorktreeDirty);
        assert_eq!(dirty.details["count"], 1);
        write("status", b"? first.txt\0? second.txt\0");
        call(
            &worker,
            "task.return",
            json!({"task_id":report_task,"result":"ready","summary":"Done","report":"Report body"}),
        )
        .unwrap();
        let notice: String = db.query_row("SELECT text FROM messages WHERE task_id = ?1 AND json_extract(notice, '$.event') = 'hand_in'", [report_task], |row| row.get(0)).unwrap();
        assert!(notice.contains("Untracked files in the worktree: 2."));
    });
}

#[test]
fn close_keeps_missing_evidence_and_limits_reopenings() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let call = |op, args| {
            core.service.dispatch_task_as(
                &Caller::Owner,
                &principal,
                json!({"t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            )
        };
        let task = call(
            "task.create",
            json!({"project_id":project,"kind":"research","title":"Read the design"}),
        )
        .unwrap();
        let id = &task["task"]["id"];
        let child = call(
            "task.create",
            json!({"project_id":project,"kind":"routine","title":"Child","parent_id":id}),
        )
        .unwrap();
        let close = |id: &Value| {
            call(
                "task.close",
                json!({"task_id":id,"outcome":"abandoned","withdraw":true}),
            )
        };
        let error = close(id).unwrap_err();
        assert_eq!(error.code, ErrorCode::TaskBusy);
        assert_eq!(error.details["task_ids"], json!([child["task"]["id"]]));
        close(&child["task"]["id"]).unwrap();
        Connection::open(core.database()).unwrap().execute(
            "UPDATE projects SET task_policy = json_set(task_policy, '$.ci', json_object('mode', 'none')) WHERE id = ?1",
            [&project],
        ).unwrap();
        let denied = call(
            "task.close",
            json!({"task_id":id,"outcome":"abandoned","typed":{"gate":"pass"}}),
        )
        .unwrap_err();
        assert_eq!(denied.code, ErrorCode::InvalidArgument);
        assert_eq!(denied.details["pointer"], "/args/typed/gate");
        let reopen = || call("task.reopen", json!({"task_id":id,"why":"More work"}));
        for _ in 0..20 {
            close(id).unwrap();
            reopen().unwrap();
        }
        close(id).unwrap();
        assert_eq!(reopen().unwrap_err().details["reason"], "reopen_limit");
        let detail = core
            .service
            .dispatch_task_as(
                &Caller::Owner,
                &principal,
                json!({
                    "t":"req","id":1,"op":"task.get","args":{"task":{"task_id":id}}
                }),
            )
            .unwrap();
        let record = &detail["task"]["close"];
        assert!(record["reviews"].is_null());
        assert!(
            record["missing"]
                .as_array()
                .unwrap()
                .contains(&json!("reviews"))
        );
    });
}

#[test]
fn merge_close_counts_the_evidence_from_the_journal_and_receipts() {
    use super::close::{MergeEvidence, close};
    use crate::{supervisor::timestamp, wire::tasks::*};

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let reply = owner.create(&project, None).await;
        let id = result(&reply)["task"]["id"].as_str().unwrap();
        let db = Connection::open(core.database()).unwrap();
        let Caller::Role { role_id, .. } = running_role(&db, &project, "author", "worker") else {
            unreachable!()
        };
        let Caller::Role {
            role_id: reviewer, ..
        } = running_role(&db, &project, "reader", "reviewer")
        else {
            unreachable!()
        };
        let at = now() + 100;
        let base = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let head = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let actor = json!({"kind":"owner"}).to_string();
        let work = Uuid::now_v7().to_string();
        let review = Uuid::now_v7().to_string();
        for (assignment, holder, purpose, reason, ended) in [
            (&work, &role_id, "work", "returned", at + 1),
            (&review, &reviewer, "review", "reviewed", at + 3),
        ] {
            let end = json!({"reason":reason,"at":timestamp(ended)}).to_string();
            db.execute(
                "INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor,
                     started_at, ended_at, end) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8)",
                params![
                    assignment,
                    id,
                    holder,
                    purpose,
                    actor,
                    ended - 1,
                    ended,
                    end
                ],
            )
            .unwrap();
        }
        let report = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO task_reports (id,task_id,sha256,bytes,text) VALUES (?1,?2,?3,2,'OK')",
            params![report, id, crate::homes::hashing::sha256_hex(b"OK")],
        )
        .unwrap();
        let review_id = Uuid::now_v7().to_string();
        let subject = json!({"kind":"commit","base":base,"head":head}).to_string();
        db.execute(
            "INSERT INTO review_receipts (id, task_id, assignment_id, round, subject, by_actor,
                 vendors, author_vendors, verdict, report_id, at)
             VALUES (?1,?2,?3,1,?4,?5,'[\"anthropic\"]','[\"openai\"]','approve',?6,?7)",
            params![review_id, id, review, subject, actor, report, at + 3],
        )
        .unwrap();
        for (finding, action) in [("F1.1", "fixed"), ("F1.2", "dropped"), ("F1.3", "backlog")] {
            let resolution = json!({"action":action,"ref":"Reference","by":{"kind":"owner"},"at":timestamp(at + 4)}).to_string();
            db.execute(
                "INSERT INTO review_findings (task_id,id,action) VALUES (?1,?2,?3)",
                params![id, finding, resolution],
            )
            .unwrap();
            db.execute(
                "INSERT INTO finding_reports (task_id,finding_id,receipt_id,severity,observed,text)
                VALUES (?1,?2,?3,'blocking',1,'Fixture finding')",
                params![id, finding, review_id],
            )
            .unwrap();
        }
        db.execute(
            "UPDATE tasks SET head = ?2 WHERE id = ?1",
            params![id, head],
        )
        .unwrap();
        let mut newest_receipts = Vec::new();
        for (check_id, check, conclusion) in [
            (1, "format", Some("success")),
            (2, "tests", None),
            (3, "tests", Some("success")),
        ] {
            let receipt = Uuid::now_v7().to_string();
            let read_at = at + check_id + 4;
            let completed = conclusion.is_some();
            let data = json!({
                "id":receipt,"project_id":project,"head":head,"check":check,"check_id":check_id,
                "app":null,"status":if completed { "completed" } else { "running" },
                "conclusion":conclusion,"run":null,"runner":null,
                "accepted":completed,"refused":null,
                "superseded_by":null,"read_at":timestamp(read_at)
            })
            .to_string();
            db.execute("INSERT INTO ci_receipts (id,project_id,head,check_name,check_id,data,accepted,final,read_at)
                        VALUES (?1,?2,?3,?4,?5,?6,?7,?7,?8)",
                params![receipt, project, head, check, check_id, data, completed, read_at]).unwrap();
            if completed {
                newest_receipts.push(receipt);
            }
        }
        db.execute(
            "INSERT INTO task_events (task_id,project_id,kind,by_actor,at,data)
                    VALUES (?1,?2,'regression',?3,?4,'{}')",
            params![id, project, actor, at],
        )
        .unwrap();
        let gate = TaskCloseGate {
            result: TaskCloseGateResult::Pass,
            head: Some(head.into()),
            receipt_ids: newest_receipts,
        };
        let size = TaskCloseSize {
            files: 2,
            added: 6,
            deleted: 3,
        };
        let shared = core.service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut task = super::chain::find(&store, &Caller::Owner, "task.close", id).unwrap();
        let args = TaskCloseArgs {
            task_id: id.into(),
            outcome: TaskOutcome::Merged,
            superseded_by: None,
            note: None,
            withdraw: None,
            typed: None,
        };
        let mut pending = task.clone();
        close(
            &store,
            &Caller::Owner,
            &mut pending,
            &args,
            Some(MergeEvidence {
                gate: Some(gate.clone()),
                commits: vec![head.into()],
                size: Some(size.clone()),
            }),
            at + 8,
        )
        .unwrap();
        let pending = pending.close.unwrap();
        assert_eq!(pending.first_gate, None);
        assert!(pending.missing.contains(&TaskCloseMissingItem::FirstGate));
        db.execute(
            "UPDATE ci_receipts SET final = 1, read_at = ?2,
                    data = json_set(data, '$.status', 'completed', '$.conclusion', 'failure',
                                    '$.refused', 'conclusion', '$.read_at', ?3)
                    WHERE project_id = ?1 AND check_id = 2",
            params![project, at + 9, timestamp(at + 9)],
        )
        .unwrap();
        let mutation = close(
            &store,
            &Caller::Owner,
            &mut task,
            &args,
            Some(MergeEvidence {
                gate: Some(gate.clone()),
                commits: vec![head.into()],
                size: Some(size.clone()),
            }),
            at + 10,
        )
        .unwrap();
        store
            .apply(&[Change::MutateTask(&task, &mutation)])
            .unwrap();
        let saved = super::chain::find(&store, &Caller::Owner, "task.get", id)
            .unwrap()
            .close
            .unwrap();
        assert_eq!(saved.gate, Some(gate));
        assert_eq!(saved.first_gate, Some(TaskCloseFirstGate::Fail));
        assert_eq!(saved.reviews, Some(1));
        assert_eq!(saved.verdict, Some(TaskVerdict::Approve));
        assert_eq!(
            saved.accepted,
            Some(TaskCloseAccepted {
                by: TaskCloseAcceptedBy::Review,
                receipt_id: review_id
            })
        );
        assert_eq!(saved.serious, Some(3));
        assert_eq!(
            saved.findings,
            Some(TaskCloseFindings {
                fixed: Some(1),
                backlog: Some(1),
                dropped: Some(1),
                open: Some(0)
            })
        );
        assert_eq!(saved.rollback, Some(1));
        assert_eq!(saved.commits, Some(vec![head.to_string()]));
        assert_eq!(saved.size, Some(size));
        assert_eq!(saved.worker_ended_at, Some(timestamp(at + 1)));
        assert!(saved.typed.is_empty());
        assert!(saved.missing.is_empty());
    });
}

#[test]
fn task_handover_prefers_the_active_work_and_counts_other_open_tasks() {
    use crate::handover::RoleTask;

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "planner", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let Caller::Role {
            role_id: lead_id, ..
        } = &lead
        else {
            unreachable!()
        };
        let Caller::Role {
            role_id: worker_id, ..
        } = &worker
        else {
            unreachable!()
        };
        let call = |caller: &Caller, op, args| {
            core.service.dispatch_task_as(
                caller,
                &principal,
                json!({"t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            )
        };
        let create = |title| {
            call(&lead, "task.create",
            json!({"project_id":project,"kind":"routine","title":title,"body":"Keep this brief"})).unwrap()
        };
        let first = create("Earlier");
        let newest = create("Newest");
        let context = core.service.current_for(lead_id).unwrap().unwrap();
        assert_eq!(context.title, "Newest");
        assert_eq!(context.other_open, 1);
        call(
            &lead,
            "task.dispatch",
            json!({"task_id":first["task"]["id"],"purpose":"work",
            "to":{"kind":"role","role_id":worker_id}}),
        )
        .unwrap();
        let context = core.service.current_for(worker_id).unwrap().unwrap();
        assert_eq!(context.title, "Earlier");
        assert_eq!(context.body, "Keep this brief");
        assert_eq!(context.other_open, 0);
        assert_eq!(
            core.service.current_for(lead_id).unwrap().unwrap().id,
            newest["task"]["id"]
        );
        call(
            &worker,
            "task.return",
            json!({"task_id":first["task"]["id"],"result":"ready",
            "summary":"Done","report":"Result"}),
        )
        .unwrap();
        let shared = core.service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        assert_eq!(
            store.tasks_worked_by(worker_id).unwrap(),
            [first["task"]["id"].as_str().unwrap()]
        );
    });
}

#[test]
fn worker_stops_use_generation_evidence_and_activity_rearms_the_notice() {
    use crate::{
        agents::claude::Generation,
        store::{EndReason, GenerationRecord, GenerationState, UnitKind},
        tasks::ended::{Activity, generation_changes, observe},
        wire::{
            agents::{
                AccountClient, AdapterBinding, AdapterLimit, AdapterLimitKind, AdapterLimitSource,
                AdapterSession, AdapterSessionMode, AdapterState, AdapterVerification,
            },
            tasks::{TaskEventDataCause, TaskWorkerEndedEvidence, TaskWorkerEndedReason},
            terminals::Survivors,
        },
    };

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &project, "planner", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let Caller::Role {
            role_id,
            terminal_id,
            ..
        } = &worker
        else {
            unreachable!()
        };
        let call = |caller: &Caller, op, args| {
            core.service.dispatch_task_as(
                caller,
                &principal,
                json!({"t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            )
        };
        let task = call(
            &lead,
            "task.create",
            json!({"project_id":project,"title":"Work","kind":"routine"}),
        )
        .unwrap();
        let task_id = task["task"]["id"].as_str().unwrap();
        let assigned = call(
            &lead,
            "task.dispatch",
            json!({"task_id":task_id,"to":{"kind":"role","role_id":role_id},"purpose":"work"}),
        )
        .unwrap();
        let assignment_id = assigned["assignment_id"].as_str().unwrap();
        let clock = now() + 100;
        let stamp = crate::supervisor::timestamp(clock);
        let adapter = AdapterBinding {
            role_id: role_id.clone(),
            client: AccountClient::ClaudeCode,
            session_mode: AdapterSessionMode::New,
            model: None,
            effort: None,
            session: AdapterSession {
                client: AccountClient::ClaudeCode,
                id: None,
                bound_by: None,
                verification: AdapterVerification::Pending,
                resumable: false,
                bound_at: None,
            },
            state: AdapterState::WaitingInput,
            state_since: stamp.clone(),
            idle_confirmed_at: Some(stamp),
            limit: None,
            last_error: None,
            usage: None,
            notes: Vec::new(),
            gate_stop: None,
            profile: None,
        };
        let mut adapter = Generation::new_unbound(adapter, 1, core.root.path().into());
        let shared = core.service.store_handle().unwrap();
        let tick = |generation: &Generation, activity: Activity, at| {
            let mut store = shared.lock().unwrap();
            observe(
                &core.service,
                &mut store,
                terminal_id,
                generation,
                &activity,
                at,
            )
            .unwrap();
            store
                .task_assignments(task_id)
                .unwrap()
                .into_iter()
                .find(|assignment| assignment.id == assignment_id)
                .unwrap()
                .worker_ended
        };
        let confirmed = |latest| Activity {
            latest: Some(latest),
            confirmed_idle: true,
            turn_report: false,
            waiting: false,
        };
        assert!(tick(&adapter, confirmed(clock), clock + 299_999).is_none());
        let ended = tick(&adapter, confirmed(clock), clock + 300_000).unwrap();
        assert_eq!(ended.evidence, TaskWorkerEndedEvidence::ConfirmedIdle);
        assert_eq!(
            tick(&adapter, confirmed(clock), clock + 300_010),
            Some(ended)
        );
        let later = clock + 300_020;
        assert!(tick(&adapter, confirmed(later), later).is_none());
        assert_eq!(
            tick(&adapter, confirmed(later), later + 300_000)
                .unwrap()
                .evidence,
            TaskWorkerEndedEvidence::ConfirmedIdle
        );
        let count: i64 = db
            .query_row(
                "SELECT count(*) FROM task_events WHERE task_id = ?1 AND kind = 'worker_ended'",
                [task_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
        adapter.binding.client = AccountClient::Codex;
        let episode = |latest, turn_report, waiting| Activity {
            latest: Some(latest),
            confirmed_idle: false,
            turn_report,
            waiting,
        };
        let next = later + 300_010;
        assert!(tick(&adapter, episode(next, true, true), next + 300_000).is_none());
        assert_eq!(
            tick(&adapter, episode(next, true, false), next + 300_000)
                .unwrap()
                .evidence,
            TaskWorkerEndedEvidence::TurnReport
        );
        let next = next + 300_010;
        assert_eq!(
            tick(&adapter, episode(next, false, false), next + 300_000)
                .unwrap()
                .evidence,
            TaskWorkerEndedEvidence::Quiet
        );
        let next = next + 300_010;
        adapter.binding.state = AdapterState::WaitingApproval;
        assert_eq!(
            tick(&adapter, episode(next, false, false), next + 300_000)
                .unwrap()
                .reason,
            TaskWorkerEndedReason::NeedsApproval
        );
        let next = next + 300_010;
        adapter.binding.state = AdapterState::AtLimit;
        adapter.binding.state_since = crate::supervisor::timestamp(next);
        adapter.binding.limit = Some(AdapterLimit {
            kind: AdapterLimitKind::UsageLimit,
            resets_at: None,
            source: AdapterLimitSource::Forwarder,
        });
        let limit = tick(&adapter, episode(next, false, false), next).unwrap();
        assert_eq!(limit.reason, TaskWorkerEndedReason::AtLimit);
        assert_eq!(
            tick(&adapter, episode(next + 1, false, false), next + 2),
            Some(limit)
        );
        adapter.binding.state = AdapterState::Running;
        adapter.binding.state_since = crate::supervisor::timestamp(next + 3);
        assert!(tick(&adapter, episode(next + 4, false, false), next + 5).is_none());
        adapter.binding.state = AdapterState::AtLimit;
        adapter.binding.state_since = crate::supervisor::timestamp(next + 6);
        assert_eq!(
            tick(&adapter, episode(next + 6, false, false), next + 6)
                .unwrap()
                .at,
            crate::supervisor::timestamp(next + 6)
        );
        let count: i64 = db.query_row(
            "SELECT count(*) FROM messages WHERE task_id = ?1 AND json_extract(notice, '$.result') = 'at_limit'",
            [task_id], |row| row.get(0),
        ).unwrap();
        assert_eq!(count, 2);
        let next = next + 10;
        {
            let mut store = shared.lock().unwrap();
            let role = store.role(role_id).unwrap().unwrap();
            let mut terminal = store.terminal(terminal_id).unwrap().unwrap();
            for (cause, label) in [
                (TaskEventDataCause::Restart, "restart"),
                (TaskEventDataCause::Resume, "resume"),
                (TaskEventDataCause::Move, "move"),
                (TaskEventDataCause::Handover, "handover"),
            ] {
                terminal.generation += 1;
                terminal.updated_at = next + terminal.generation as i64;
                let changes = generation_changes(&store, &role, &terminal, cause).unwrap();
                let (task, mutation) = &changes[0];
                assert_eq!(
                    task.summary.holder.as_ref().unwrap().assignment_id,
                    assignment_id
                );
                assert_eq!(
                    serde_json::to_value(mutation.events.last().unwrap().data.cause).unwrap(),
                    label
                );
                store
                    .apply(&[
                        Change::PutTerminal(&terminal),
                        Change::MutateTask(task, mutation),
                    ])
                    .unwrap();
            }
            let end = |n, end_reason| GenerationRecord {
                terminal_id: terminal.id.clone(),
                n,
                op_id: None,
                state: GenerationState::Ended,
                boot: ade_platform::BootId::Known("boot-1".into()),
                process: None,
                tree: None,
                unit_kind: UnitKind::Unknown,
                cwd_canonical: terminal.cwd_canonical.clone(),
                core_instance: "fixture".into(),
                started_at: next,
                ended_at: Some(next + 10),
                end_reason: Some(end_reason),
                exit_status: None,
                forced: None,
                final_seq: None,
                survivors: Survivors::None,
            };
            let assignment = |store: &crate::store::Store| {
                store
                    .task_assignments(task_id)
                    .unwrap()
                    .into_iter()
                    .find(|assignment| assignment.id == assignment_id)
                    .unwrap()
            };
            let held = assignment(&store);
            assert_eq!(held.generations.len(), 5);
            assert!(held.generations[..4].iter().all(|g| g.ended_at.is_some()));
            store
                .apply(&[Change::PutGeneration(&end(
                    terminal.generation,
                    EndReason::Closed,
                ))])
                .unwrap();
            assert!(assignment(&store).worker_ended.is_none());
            for (offset, reason) in [EndReason::Exited, EndReason::CoreCrash]
                .into_iter()
                .enumerate()
            {
                terminal.generation += 1;
                terminal.updated_at = next + 20 + i64::try_from(offset).unwrap() * 20;
                let changes =
                    generation_changes(&store, &role, &terminal, TaskEventDataCause::Restart)
                        .unwrap();
                let (task, mutation) = &changes[0];
                let mut ended = end(terminal.generation, reason);
                ended.started_at = terminal.updated_at;
                ended.ended_at = Some(terminal.updated_at + 10);
                store
                    .apply(&[
                        Change::PutTerminal(&terminal),
                        Change::MutateTask(task, mutation),
                        Change::PutGeneration(&ended),
                    ])
                    .unwrap();
                assert_eq!(
                    assignment(&store).worker_ended.unwrap().evidence,
                    TaskWorkerEndedEvidence::ProcessExit
                );
            }
            terminal.generation = 1;
            store.apply(&[Change::PutTerminal(&terminal)]).unwrap();
        }
        call(
            &worker,
            "task.return",
            json!({"task_id":task_id,"result":"blocked","summary":"Need a decision"}),
        )
        .unwrap();
        let next = next + 300_010;
        assert!(tick(&adapter, episode(next, true, false), next).is_none());
    });
}

#[test]
fn review_rounds_keep_finding_identity_and_allow_a_lead_fix() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let lead = running_role(&db, &project, "lead", "lead");
        let worker = running_role(&db, &project, "builder", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let call_id = |caller: &Caller, op: &str, args: Value, op_id: Uuid| {
            let mut request = json!({"t":"req","id":1,"op":op,"args":args});
            if op != "review.resolve" && op != "task.report" {
                request["op_id"] = json!(op_id);
            }
            core.service.dispatch_task_as(caller, &principal, request)
        };
        let call =
            |caller: &Caller, op: &str, args: Value| call_id(caller, op, args, Uuid::now_v7());
        let task = call(
            &pm,
            "task.create",
            json!({"project_id":project,"kind":"research","title":"Report"}),
        )
        .unwrap();
        let id = &task["task"]["id"];
        let dispatch = |from, to, purpose| {
            call(
                from,
                "task.dispatch",
                json!({"task_id":id,"to":super::caller_holder(to),"purpose":purpose}),
            )
        };
        dispatch(&pm, &lead, "lead").unwrap();
        let hand_in = |text| {
            dispatch(&lead, &worker, "work").unwrap();
            call(
                &worker,
                "task.return",
                json!({"task_id":id,"result":"ready","summary":"Done","report":text}),
            )
            .unwrap()
        };
        let report1 = hand_in("report one")["task"]["report_id"].clone();
        assert_eq!(
            dispatch(&lead, &worker, "review").unwrap_err().code,
            ErrorCode::NotIndependent
        );
        dispatch(&lead, &reviewer, "review").unwrap();
        let first = json!({"task_id":id,"of":{"kind":"report","report_id":report1},"verdict":"changes",
            "findings":[{"severity":"blocking","trigger":"observed","text":"Fix the count"}],"report":"First review"});
        let op = Uuid::now_v7();
        let received = call_id(&reviewer, "review.submit", first.clone(), op).unwrap();
        assert_eq!(
            call_id(&reviewer, "review.submit", first, op).unwrap(),
            received
        );
        assert_eq!(
            received["task"]["holder"]["holder"],
            json!(super::caller_holder(&lead))
        );
        let resolve = |report: &Value| {
            call(
                &lead,
                "review.resolve",
                json!({"task_id":id,"finding":"F1.1","action":"fixed","ref":report}),
            )
        };
        assert_eq!(
            resolve(&report1).unwrap_err().details["pointer"],
            "/args/ref"
        );
        let report2 = hand_in("report two")["task"]["report_id"].clone();
        resolve(&report2).unwrap();
        let review2 = dispatch(&lead, &reviewer, "review").unwrap();
        let review_id = review2["assignment_id"].as_str().unwrap();
        let (subject, prompt): (String, String) = db
            .query_row(
                "SELECT a.subject, m.text FROM task_assignments a JOIN messages m
               ON m.task_id = a.task_id AND json_extract(m.notice, '$.assignment_id') = a.id
             WHERE a.id = ?1 AND json_extract(m.notice, '$.event') = 'dispatched'",
                [review_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let report_id = report2.as_str().unwrap();
        let report = call(&reviewer, "task.report", json!({"report_id":report_id})).unwrap();
        let digest = crate::homes::hashing::sha256_hex(b"report two");
        assert_eq!(report["report"]["sha256"], digest);
        assert_eq!(report["text"], "report two");
        assert_eq!(
            serde_json::from_str::<Value>(&subject).unwrap(),
            json!({
                "kind":"report","report_id":report_id,"sha256":digest
            })
        );
        assert!(prompt.contains(&format!("Review the report: ade task report {report_id}\n")));
        assert!(prompt.contains(&format!("--of-report {report_id} --findings")));
        assert!(!prompt.contains("--head"));
        let stale = call(
            &reviewer,
            "review.submit",
            json!({
                "task_id":id,"of":{"kind":"report","report_id":report1},
                "verdict":"approve","findings":[],"report":"Stale report"
            }),
        )
        .unwrap_err();
        assert_eq!(stale.code, ErrorCode::Conflict);
        assert_eq!(stale.details["reason"], "other_report");
        let second = call(&reviewer, "review.submit", json!({"task_id":id,"of":{"kind":"report","report_id":report2},
            "verdict":"changes","findings":[{"id":"F1.1","severity":"blocking","trigger":"constructed","text":"Count still wrong"}],
            "report":"Second review"})).unwrap();
        assert_eq!(
            dispatch(&lead, &reviewer, "review").unwrap_err().code,
            ErrorCode::RoundLimit
        );
        let report3 = hand_in("report three")["task"]["report_id"].clone();
        let verify = || {
            call(
                &lead,
                "review.verify_fix",
                json!({"task_id":id,"review_id":second["receipt_id"],
            "of":{"kind":"report","report_id":report3},"cause":"findings","report":"Verified the count"}),
            )
        };
        assert_eq!(verify().unwrap_err().code, ErrorCode::InvalidArgument);
        resolve(&report3).unwrap();
        let verified = verify().unwrap();
        assert_eq!(verified["task"]["review"]["rounds_used"], 2);
        assert_eq!(verified["task"]["review"]["accepted_by"], "lead");
        let update = |caller| {
            call(
                caller,
                "task.update",
                json!({"task_id":id,"max_review_rounds":3}),
            )
        };
        assert_eq!(update(&lead).unwrap_err().code, ErrorCode::PermissionDenied);
        update(&pm).unwrap();
        dispatch(&lead, &reviewer, "review").unwrap();
        let get = core
            .service
            .dispatch_task_as(
                &pm,
                &principal,
                json!({"t":"req","id":1,"op":"task.get","args":{"task":{"task_id":id}}}),
            )
            .unwrap();
        assert_eq!(get["task"]["reviews"][1]["round"], 2);
        assert_eq!(get["task"]["findings"][0]["id"], "F1.1");
        assert_eq!(
            get["task"]["findings"][0]["reported"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            get["task"]["verifications"][0]["finding_ids"],
            json!(["F1.1"])
        );
    });
}

#[test]
fn review_dispatch_compares_model_makers_across_clients_and_generations() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let author = running_role(&db, &project, "builder", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let Caller::Role {
            role_id: author_id, ..
        } = &author
        else {
            unreachable!()
        };
        let Caller::Role {
            role_id: reviewer_id,
            ..
        } = &reviewer
        else {
            unreachable!()
        };
        let call = |caller: &Caller, op: &str, args: Value| {
            core.service.dispatch_task_as(
                caller,
                &principal,
                json!({"t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args}),
            )
        };
        let task = call(
            &pm,
            "task.create",
            json!({"project_id":project,"kind":"research","title":"Report"}),
        )
        .unwrap();
        let id = &task["task"]["id"];
        let set_policy = |policy: &str| {
            db.execute("UPDATE projects SET task_policy = json_set(task_policy, '$.independence', ?2) WHERE id = ?1", params![project,policy]).unwrap();
        };
        let set_model = |id, client, model| {
            db.execute(
                "UPDATE roles SET client = ?2, model = ?3 WHERE id = ?1",
                params![id, client, model],
            )
            .unwrap();
        };
        set_policy("vendor");
        set_model(author_id, "claude_code", "claude-sonnet");
        let dispatch = |to, purpose| {
            call(
                &pm,
                "task.dispatch",
                json!({"task_id":id,"to":super::caller_holder(to),"purpose":purpose}),
            )
        };
        let work = dispatch(&author, "work").unwrap();
        let hand_in = call(
            &author,
            "task.return",
            json!({"task_id":id,"result":"ready","summary":"Done","report":"Text"}),
        )
        .unwrap();
        set_model(reviewer_id, "antigravity", "vendor/claude-sonnet");
        let blocked = || dispatch(&reviewer, "review").unwrap_err();
        let same = blocked();
        assert_eq!(same.code, ErrorCode::NotIndependent);
        assert_eq!(same.details["vendors"], json!(["anthropic"]));
        set_model(reviewer_id, "antigravity", "unmapped-model");
        assert_eq!(blocked().details["vendors"], json!(["unknown"]));
        set_model(reviewer_id, "codex", "gpt-5");
        let Caller::Role { terminal_id, .. } = &author else {
            unreachable!()
        };
        db.execute(
            "INSERT INTO assignment_generations
                 (assignment_id, terminal_id, generation, client, model, vendors, started_at, ended_at)
             VALUES (?1, ?2, 2, 'codex', 'gpt-5', '[\"openai\"]', 2, 3)",
            params![work["assignment_id"].as_str().unwrap(),terminal_id],
        ).unwrap();
        assert_eq!(
            blocked().details["author_vendors"],
            json!(["anthropic", "openai"])
        );
        let exception = call(
            &pm,
            "task.dispatch",
            json!({"task_id":id,"to":super::caller_holder(&reviewer),"purpose":"review",
                   "same_maker":{"why":"No account of another maker"}}),
        )
        .unwrap();
        let submit = || {
            call(
                &reviewer,
                "review.submit",
                json!({"task_id":id,"of":{"kind":"report","report_id":hand_in["task"]["report_id"]},
                   "verdict":"approve","findings":[],"report":"Approved"}),
            )
            .unwrap()
        };
        let first = submit();
        let exception_id: String = db
            .query_row(
                "SELECT same_maker_id FROM task_assignments WHERE id = ?1",
                [exception["assignment_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        let stored: String = db
            .query_row(
                "SELECT same_maker_id FROM review_receipts WHERE id = ?1",
                [first["receipt_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, exception_id);
        set_policy("role");
        dispatch(&reviewer, "review").unwrap();
        submit();
    });
}

#[test]
fn review_pins_commit_when_target_moves_and_verifies_bounded_fixes() {
    use std::process::Command;

    run(async {
        let core = Core::start();
        let root = core.root.path().canonicalize().unwrap();
        let path = root.join("shop");
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(&path)
                .env("GIT_CONFIG_GLOBAL", root.join("global.gitconfig"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?}: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "--initial-branch=main"]);
        git(&["config", "user.name", "ADE review fixture"]);
        git(&["config", "user.email", "test@example.invalid"]);
        let commit = |file: &str, text: &str| {
            std::fs::write(path.join(file), text).unwrap();
            git(&["add", "--", file]);
            git(&["commit", "-m", file]);
            git(&["rev-parse", "HEAD"])
        };
        let old_base = commit("base.txt", "main\n");
        git(&["switch", "-c", "topic"]);
        let head = commit("feature.txt", "work\n");
        let fixture_path = path.clone();
        let config = root.join("global.gitconfig");
        core.machine.register_program(
            root.join("git-fixture"),
            Arc::new(move |ctx: ProcCtx, args| {
                let output = Command::new("git")
                    .args(args)
                    .current_dir(&fixture_path)
                    .env("GIT_CONFIG_GLOBAL", &config)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .output()
                    .unwrap();
                ctx.write_out(&output.stdout).unwrap();
                ctx.exit(u32::try_from(output.status.code().unwrap_or(128)).unwrap());
            }),
        );
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let call = |caller: &Caller, op: &str, args: Value| {
            let mut request = json!({"t":"req","id":1,"op":op,"args":args});
            if op != "task.get" && op != "review.resolve" {
                request["op_id"] = json!(Uuid::now_v7());
            }
            core.service.dispatch_task_as(caller, &principal, request)
        };
        let task = call(
            &pm,
            "task.create",
            json!({"project_id":project,"kind":"implementation","title":"Real history"}),
        )
        .unwrap();
        let id = &task["task"]["id"];
        let tree = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, location,
                 origin, branch, state, created_at, updated_at)
             SELECT ?1, id, path, canonical_path, file_id, 'sibling', 'ade', 'topic', 'ready', 1, 1
             FROM projects WHERE id = ?2",
            params![tree, project],
        )
        .unwrap();
        let Caller::Role { terminal_id, .. } = &worker else {
            unreachable!()
        };
        db.execute(
            "UPDATE terminals SET worktree_id = ?1 WHERE id = ?2",
            params![tree, terminal_id],
        )
        .unwrap();
        let dispatch = |to, purpose| {
            call(
                &pm,
                "task.dispatch",
                json!({"task_id":id,"to":super::caller_holder(to),"purpose":purpose}),
            )
            .unwrap()
        };
        let hand_in = |head: &str| {
            call(
                &worker,
                "task.return",
                json!({"task_id":id,"result":"ready",
            "summary":"Done","head":head}),
            )
            .unwrap()
        };

        dispatch(&worker, "work");
        hand_in(&head);
        let assignment = dispatch(&reviewer, "review")["assignment_id"].clone();
        git(&["switch", "main"]);
        let new_target = commit("main-only.txt", "target moved\n");
        git(&["switch", "topic"]);
        // Moving the task branch too must not invalidate the assigned submission.
        git(&["merge", "--no-edit", "main"]);
        let moved_head = git(&["rev-parse", "HEAD"]);
        let submit = |of: &str| {
            call(
                &reviewer,
                "review.submit",
                json!({"task_id":id,"of":{"kind":"commit","head":of},
            "verdict":"changes","findings":[{"severity":"blocking","trigger":"observed","text":"Fix the output"}],
            "report":"Read feature.txt:1"}),
            )
        };
        assert_eq!(submit(&moved_head).unwrap_err().code, ErrorCode::StaleHead);
        let submitted = submit(&head).unwrap();
        let get = || call(&pm, "task.get", json!({"task":{"task_id":id}})).unwrap();
        let reviewed = get();
        assert_eq!(
            reviewed["task"]["assignments"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == assignment)
                .unwrap()["subject"],
            json!({"kind":"commit","base":old_base,"head":head})
        );
        assert_eq!(reviewed["task"]["reviews"][0]["subject"]["base"], old_base);
        assert_eq!(
            reviewed["task"]["reviews"][0]["files"],
            json!({"changed":1,"unnamed_count":0,"unnamed":[]})
        );

        dispatch(&worker, "work");
        commit("feature.txt", "work fixed\n");
        let fix = commit("support.txt", "bounded helper\n");
        hand_in(&fix);
        call(
            &pm,
            "review.resolve",
            json!({"task_id":id,"finding":"F1.1","action":"fixed","ref":fix}),
        )
        .unwrap();
        let verify = |why: Option<&str>| {
            let mut args = json!({"task_id":id,"review_id":submitted["receipt_id"],"of":{"kind":"commit","head":fix},
                "cause":"findings","report":"Read the fix"});
            if let Some(why) = why {
                args["why_bounded"] = json!(why);
            }
            call(&pm, "review.verify_fix", args)
        };
        assert_eq!(
            verify(None).unwrap_err().details["pointer"],
            "/args/why_bounded"
        );
        verify(Some("The helper is used by the fixed output")).unwrap();
        let detail = get();
        let verification = &detail["task"]["verifications"][0];
        assert_eq!(verification["outside"], json!(["support.txt"]));
        assert_eq!(verification["subject"]["base"], new_target);
        assert_eq!(
            verification["size"],
            json!({"files":2,"added":2,"deleted":1})
        );
    });
}

#[test]
fn review_verifies_failed_ci_on_a_covered_rebase_and_keeps_closed_acceptance() {
    verify_ci_after_rebase(false);
}

#[test]
fn review_verifies_failed_ci_on_a_stack_of_a_covered_rebase() {
    verify_ci_after_rebase(true);
}

fn verify_ci_after_rebase(stacked: bool) {
    use std::{
        process::Command,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::close::{MergeEvidence, close};
    use crate::{supervisor::timestamp, wire::tasks::TaskOutcome};

    run(async {
        let core = Core::start();
        let root = core.root.path().canonicalize().unwrap();
        let path = root.join("shop");
        let config = root.join("global.gitconfig");
        let git_command = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&path)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap()
        };
        let git = |args: &[&str]| {
            let output = git_command(args);
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "--initial-branch=main"]);
        git(&["config", "user.name", "ADE review fixture"]);
        git(&["config", "user.email", "test@example.invalid"]);
        let commit = |file: &str, text: &str| {
            std::fs::write(path.join(file), text).unwrap();
            git(&["add", "--", file]);
            git(&["commit", "-m", file]);
            git(&["rev-parse", "HEAD"])
        };
        commit("base.txt", "base\n");
        git(&["switch", "-c", "topic"]);
        let original = commit("feature.txt", "work\n");
        let fixture_path = path.clone();
        let fixture_config = config.clone();
        let git_calls = Arc::new(AtomicUsize::new(0));
        let observed = git_calls.clone();
        core.machine.register_program(
            root.join("git-fixture"),
            Arc::new(move |ctx: ProcCtx, args| {
                observed.fetch_add(1, Ordering::Relaxed);
                let output = Command::new("git")
                    .args(args)
                    .current_dir(&fixture_path)
                    .env("GIT_CONFIG_GLOBAL", &fixture_config)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .output()
                    .unwrap();
                ctx.write_out(&output.stdout).unwrap();
                ctx.exit(u32::try_from(output.status.code().unwrap_or(128)).unwrap());
            }),
        );
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let call = |caller: &Caller, op: &str, args: Value| {
            let mut request = json!({"t":"req","id":1,"op":op,"args":args});
            if !matches!(op, "task.get" | "task.list") {
                request["op_id"] = json!(Uuid::now_v7());
            }
            core.service.dispatch_task_as(caller, &principal, request)
        };
        let task = call(
            &pm,
            "task.create",
            json!({"project_id":project,"kind":"implementation","title":"Feature"}),
        )
        .unwrap();
        let id = task["task"]["id"].as_str().unwrap();
        db.execute(
            "UPDATE projects SET task_policy = json_set(task_policy, '$.ci', json(?2)) WHERE id = ?1",
            params![project, json!({"mode":"all"}).to_string()],
        )
        .unwrap();
        let tree = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, location,
                 origin, branch, state, created_at, updated_at)
             SELECT ?1, id, path, canonical_path, file_id, 'sibling', 'ade', 'topic', 'ready', 1, 1
             FROM projects WHERE id = ?2",
            params![tree, project],
        )
        .unwrap();
        let Caller::Role { terminal_id, .. } = &worker else {
            unreachable!()
        };
        db.execute(
            "UPDATE terminals SET worktree_id = ?1 WHERE id = ?2",
            params![tree, terminal_id],
        )
        .unwrap();
        let dispatch = |to, purpose| {
            call(
                &pm,
                "task.dispatch",
                json!({"task_id":id,"to":super::caller_holder(to),"purpose":purpose}),
            )
            .unwrap()
        };
        let offer = |head: &str| {
            dispatch(&worker, "work");
            call(
                &worker,
                "task.return",
                json!({"task_id":id,"result":"ready","summary":"Done","head":head}),
            )
            .unwrap();
        };
        offer(&original);
        dispatch(&reviewer, "review");
        let review = call(
            &reviewer,
            "review.submit",
            json!({"task_id":id,"of":{"kind":"commit","head":original},
                "verdict":"approve","findings":[],"report":"Approved feature.txt"}),
        )
        .unwrap();
        git(&["switch", "main"]);
        commit("main-only.txt", "target moved\n");
        git(&["switch", "topic"]);
        git(&["rebase", "main"]);
        let rebased = git(&["rev-parse", "HEAD"]);
        assert_ne!(rebased, original);
        offer(&rebased);

        let save_failure = |head: &str, check_id| {
            let receipt = Uuid::now_v7().to_string();
            let at = now();
            let data = json!({
                "id":receipt,"project_id":project,"head":head,"check":"tests","check_id":check_id,
                "app":null,"status":"completed","conclusion":"failure","run":null,"runner":null,
                "accepted":false,"refused":"conclusion","superseded_by":null,"read_at":timestamp(at)
            })
            .to_string();
            db.execute(
                "INSERT INTO ci_receipts (id,project_id,head,check_name,check_id,data,accepted,final,read_at)
                 VALUES (?1,?2,?3,'tests',?4,?5,0,1,?6)",
                params![receipt, project, head, check_id, data, at],
            )
            .unwrap();
            receipt
        };
        let failed_head = if stacked {
            git(&["switch", "-c", "stack"]);
            let head = commit("stack.txt", "stacked change\n");
            git(&["switch", "topic"]);
            let child = call(
                &pm,
                "task.create",
                json!({"project_id":project,"kind":"implementation","title":"Stack","stacked_on":id}),
            )
            .unwrap();
            db.execute(
                "UPDATE tasks SET head = ?2 WHERE id = ?1",
                params![child["task"]["id"].as_str().unwrap(), head],
            )
            .unwrap();
            head
        } else {
            rebased
        };
        let failure = save_failure(&failed_head, 1);
        let fix = commit("feature.txt", "work with CI fix\n");
        offer(&fix);

        let verify = |receipt: &str| {
            call(
                &pm,
                "review.verify_fix",
                json!({"task_id":id,"review_id":review["receipt_id"],"of":{"kind":"commit","head":fix},
                    "cause":"ci","ci_receipt_id":receipt,"report":"Verified the CI fix"}),
            )
        };
        let uncovered = save_failure(&fix, 2);
        assert_eq!(
            verify(&uncovered).unwrap_err().details["pointer"],
            "/args/ci_receipt_id"
        );
        let verified = verify(&failure).unwrap();
        assert_eq!(verified["task"]["review"]["accepted_by"], "lead");
        if stacked {
            return;
        }

        // Merge recording uses this same close path. Keep the real commit and journal
        // evidence, then read the durable result after removing the checkout.
        {
            let shared = core.service.store_handle().unwrap();
            let mut store = shared.lock().unwrap();
            let mut task = super::chain::find(&store, &pm, "task.close", id).unwrap();
            let args = serde_json::from_value(json!({"task_id":id,"outcome":TaskOutcome::Merged}))
                .unwrap();
            let mutation = close(
                &store,
                &pm,
                &mut task,
                &args,
                Some(MergeEvidence {
                    gate: None,
                    commits: vec![fix],
                    size: None,
                }),
                now(),
            )
            .unwrap();
            store
                .apply(&[Change::MutateTask(&task, &mutation)])
                .unwrap();
        }
        let assert_closed = || {
            let count = git_calls.load(Ordering::Relaxed);
            let detail = call(&pm, "task.get", json!({"task":{"task_id":id}})).unwrap();
            let list = call(
                &pm,
                "task.list",
                json!({"project_id":project,"state":"closed"}),
            )
            .unwrap();
            assert_eq!(git_calls.load(Ordering::Relaxed), count);
            assert_eq!(
                detail["task"]["close"]["accepted"]["receipt_id"],
                verified["receipt_id"]
            );
            assert_eq!(detail["task"]["review"], verified["task"]["review"]);
            assert_eq!(list["tasks"][0]["review"], verified["task"]["review"]);
        };
        assert_closed();
        std::fs::rename(&path, root.join("removed-shop")).unwrap();
        assert_closed();
    });
}

#[test]
fn same_maker_exception_refuses_available_account_and_records_active_limit() {
    use std::ffi::OsStr;

    use crate::{supervisor::timestamp, wire::accounts::AccountSignIn};

    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let env = core
            .service
            .platform
            .shells
            .base_environment(false)
            .unwrap()
            .env;
        let bin = std::env::split_paths(env.get(OsStr::new("PATH")).unwrap())
            .find(|path| path.is_absolute())
            .unwrap();
        core.machine.register_program(
            bin.join("claude"),
            Arc::new(|ctx, _| {
                ctx.exit(1);
            }),
        );
        let account = Uuid::now_v7().to_string();
        add_account(&core.database(), &project, &account, "claude_code", 1);
        let home = core.root.path().join("account-home");
        std::fs::create_dir(&home).unwrap();
        let paths = &core.service.platform.paths;
        let canonical = paths.canonicalize(&home).unwrap();
        let file_id = paths.file_id(canonical.as_path()).unwrap();
        let sign_in = serde_json::to_string(&AccountSignIn::default()).unwrap();
        db.execute(
            "UPDATE accounts SET home_path = ?2, home_canonical = ?2, sign_in = ?3,
             home_file_id = ?4 WHERE id = ?1",
            params![account, canonical.as_str(), sign_in, file_id.as_str()],
        )
        .unwrap();
        let call = |caller: &Caller, op: &str, args: Value| {
            let mut request = json!({"t":"req","id":1,"op":op,"args":args});
            if op != "task.get" {
                request["op_id"] = json!(Uuid::now_v7());
            }
            core.service.dispatch_task_as(caller, &principal, request)
        };
        let task = call(
            &pm,
            "task.create",
            json!({"project_id":project,"kind":"research","title":"Research"}),
        )
        .unwrap();
        let id = &task["task"]["id"];
        db.execute(
            "UPDATE projects SET task_policy = json_set(task_policy, '$.independence', 'vendor') WHERE id = ?1",
            [&project],
        )
        .unwrap();
        call(
            &pm,
            "task.dispatch",
            json!({"task_id":id,"to":super::caller_holder(&worker),"purpose":"work"}),
        )
        .unwrap();
        call(
            &worker,
            "task.return",
            json!({"task_id":id,"result":"ready","summary":"Done","report":"Text"}),
        )
        .unwrap();
        let exception = || {
            call(
                &pm,
                "task.dispatch",
                json!({"task_id":id,"to":super::caller_holder(&reviewer),"purpose":"review",
                    "same_maker":{"why":"No usable alternative"}}),
            )
        };
        let refusal = exception().unwrap_err();
        assert_eq!(refusal.code, ErrorCode::NotIndependent, "{refusal:?}");
        assert_eq!(refusal.details["available"], json!(["anthropic"]));

        let at = now();
        let reset = timestamp(at + 60_000);
        let reading = json!({
            "source":"claude_statusline","read_at":timestamp(at),"verdict":"full",
            "windows":[{"name":"five_hour","used_percent":100,"resets_at":reset,
                        "window_minutes":300,"reached":true}]
        });
        db.execute(
            "INSERT INTO account_readings (account_id,reading,read_at) VALUES (?1,?2,?3)",
            params![account, reading.to_string(), at],
        )
        .unwrap();
        exception().unwrap();
        let detail = call(&pm, "task.get", json!({"task":{"task_id":id}})).unwrap();
        assert_eq!(
            detail["task"]["same_maker"][0]["pool"],
            json!([{"account_id":account,"client":"claude_code","vendor":"anthropic",
                   "reason":"limit_reached","until":reset}])
        );
    });
}

#[path = "merge/tests.rs"]
mod merge;

#[test]
fn board_placement_keeps_tied_cards_in_order_and_preserves_the_holder() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        seed_seated_role(&db, &project, "planner", "pm");
        let mut created = Vec::new();
        for (title, column) in [("First", "todo"), ("Second", "todo"), ("Moving", "backlog")] {
            let reply = owner.request(
                "task.create",
                json!({"project_id":project, "title":title, "kind":"routine", "board":{"status":column}}),
                Some(Uuid::now_v7()),
            ).await;
            created.push(result(&reply)["task"].clone());
        }
        let [first, second, moving] = created.as_slice() else {
            unreachable!()
        };
        assert_eq!(first["board"]["position"], second["board"]["position"]);
        assert!(moving["holder"].is_object());
        let id = Uuid::now_v7();
        let args = json!({
            "task_id":moving["id"], "board":{"status":"todo"}, "board_before_id":second["id"]
        });
        let placed = owner.request("task.update", args.clone(), Some(id)).await;
        let moved = &result(&placed)["task"];
        assert_eq!(moved["holder"], moving["holder"]);
        assert_eq!(moved["state"], moving["state"]);
        assert_eq!(moved["step"], moving["step"]);
        let replay = owner.request("task.update", args, Some(id)).await;
        assert_eq!(result(&replay), result(&placed));

        let comment = owner
            .request(
                "task.comment",
                json!({"task_id":moving["id"],"body":"Ready to work"}),
                Some(Uuid::now_v7()),
            )
            .await;
        assert_eq!(result(&comment)["task"]["comment_count"], 1);
        let listed = owner
            .request(
                "task.list",
                json!({"project_id":project,"state":"all"}),
                None,
            )
            .await;
        let mut lane = result(&listed)["tasks"].as_array().unwrap().clone();
        let position = |task: &Value| task["board"]["position"].as_u64().unwrap();
        lane.sort_by(|a, b| {
            position(a)
                .cmp(&position(b))
                .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
        });
        assert!(
            lane.windows(2)
                .all(|pair| position(&pair[0]) < position(&pair[1]))
        );
        assert_eq!(
            lane.iter().map(|task| &task["id"]).collect::<Vec<_>>(),
            [&first["id"], &moving["id"], &second["id"]],
        );
        assert_eq!(lane[1]["comment_count"], 1);

        let invalid = owner.request(
            "task.update",
            json!({"task_id":first["id"],"board":{"status":"done"},"board_before_id":second["id"]}),
            Some(Uuid::now_v7()),
        ).await;
        assert_eq!(
            invalid["error"]["details"]["reason"],
            "board_position_changed"
        );
        let confirmed = owner
            .request("task.get", json!({"task":{"task_id":first["id"]}}), None)
            .await;
        assert_eq!(result(&confirmed)["task"]["board"]["status"], "todo");
    });
}

/// PROBE ADE-601: so many times another socket takes the port before the core does.
static PROBE_STEALS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn probe_steal(port: u16) -> Option<TcpListener> {
    use std::sync::atomic::Ordering::SeqCst;
    let left = PROBE_STEALS.load(SeqCst);
    (left > 0).then(|| {
        PROBE_STEALS.store(left - 1, SeqCst);
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap()
    })
}

#[test]
#[should_panic(expected = "port_in_use")]
fn probe_601_the_old_form_fails_on_a_port_in_use() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        PROBE_STEALS.store(1, std::sync::atomic::Ordering::SeqCst);
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let _thief = probe_steal(port);
        let lan = owner
            .request("lan.configure", json!({"enabled":true,"port":port}), None)
            .await;
        assert_eq!(result(&lan)["state"], "listening", "{lan}");
    });
}

#[test]
fn probe_601_four_ports_taken_then_a_free_one() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        PROBE_STEALS.store(4, std::sync::atomic::Ordering::SeqCst);
        owner.listen_on_lan().await;
        assert_eq!(PROBE_STEALS.load(std::sync::atomic::Ordering::SeqCst), 0);
    });
}

#[test]
#[should_panic(expected = "0 tries left")]
fn probe_601_five_ports_taken_fail() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        PROBE_STEALS.store(5, std::sync::atomic::Ordering::SeqCst);
        owner.listen_on_lan().await;
        assert_eq!(PROBE_STEALS.load(std::sync::atomic::Ordering::SeqCst), 0);
    });
}

#[test]
#[should_panic(expected = "4 tries left")]
fn probe_601_another_refusal_fails_at_once() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        PROBE_STEALS.store(0, std::sync::atomic::Ordering::SeqCst);
        crate::lan::PROBE_REFUSES.store(true, std::sync::atomic::Ordering::SeqCst);
        owner.listen_on_lan().await;
        assert_eq!(PROBE_STEALS.load(std::sync::atomic::Ordering::SeqCst), 0);
    });
}
