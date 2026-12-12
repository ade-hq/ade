use std::{
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, mpsc::sync_channel},
    thread::{self, JoinHandle},
    time::Duration,
};

use ade_platform::{
    CoreLifetime,
    fake::{self, FakeConfig, ProcCtx},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

use super::{policy, record};
use crate::{
    ipc::{self, Authentication, Caller, Carrier, Fault, Receive},
    store::{Change, ProjectRecord},
    supervisor::{Options, Service, StartError, dispatch_tests::FixtureShells, now, run_service},
    wire::{
        agents::AdapterAgentMode,
        common::ErrorCode,
        control::ControlSet,
        projects::{ProjectOrigin, ProjectState},
        tasks::{TaskPolicySetArgs, TaskRef},
    },
};

const BOUND: Duration = Duration::from_secs(8);
const FEATURES: [&str; 2] = ["agents", "tasks"];

struct Core {
    root: tempfile::TempDir,
    service: Arc<Service>,
    lifetime: Arc<dyn CoreLifetime>,
    thread: Option<JoinHandle<Result<(), StartError>>>,
}

impl Core {
    fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let path = canonical.join("shop");
        let common = path.join(".git");
        std::fs::create_dir_all(&common).unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(&canonical)).unwrap();
        let env = platform.shells.base_environment(false).unwrap().env;
        let git = canonical.join("git-fixture");
        machine.register_program(
            &git,
            Arc::new(move |ctx: ProcCtx, args| {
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
            root,
            service,
            lifetime,
            thread: Some(thread),
        }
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
        let (input, receive) = mpsc::unbounded_channel();
        let (send, output) = mpsc::unbounded_channel();
        let mut client = Client {
            input,
            output,
            welcome: Value::Null,
            id: 0,
        };
        let mut hello = json!({"t":"hello","protocol":{"versions":[1]},"client":{"name":"tasks-test","version":"1"},"features":features});
        if let Some(auth) = hello_auth {
            hello["auth"] = auth;
        }
        client.send(hello);
        tokio::spawn(ipc::connection(
            self.service.clone(),
            MemoryCarrier { receive, send },
            auth,
            BOUND,
        ));
        client.welcome = client.read().await;
        assert_eq!(client.welcome["t"], "welcome");
        client
    }

    async fn owner(&self, features: &[&str]) -> Client {
        self.connect(Authentication::Peer(None), None, features)
            .await
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.lifetime.stop(BOUND).unwrap();
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap().unwrap();
        }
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
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let lan = owner
            .request("lan.configure", json!({"enabled":true,"port":port}), None)
            .await;
        assert_eq!(result(&lan)["state"], "listening");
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
        let unsupported = owner
            .request("agent.start", start, Some(Uuid::now_v7()))
            .await;
        assert_eq!(unsupported["error"]["code"], "unsupported");
        assert_eq!(unsupported["error"]["details"], json!({"what":"tasks"}));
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
        let messages: u64 = db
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
