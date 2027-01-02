//! ADE does not know the cost of OpenCode or what is left. So an agent that asks for it waits for the person (control.md 5.1), and no role goes on there without one (accounts.md 1.4),
//! also when the account was stored as a subscription.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
};

use super::{open_code::on_opencode, role_profile::start_args, *};

pub(super) const MODEL: &str = "standin/one";
const SESSION: &str = "ses_fixture";

/// OpenCode as far as a start asks it: its version, the private server of the launch, and the
/// client. Gives how many servers were started, which is the first step of a launch, and the
/// clients.
pub(super) fn fake_opencode(core: &Core) -> (Arc<AtomicUsize>, mpsc::Receiver<Launch>) {
    fake_opencode_with(core, Vec::new())
}

/// `sign_in`: the settings that come with the account's sign-in. Only a server knows them.
pub(super) fn fake_opencode_with(
    core: &Core,
    sign_in: Vec<Value>,
) -> (Arc<AtomicUsize>, mpsc::Receiver<Launch>) {
    let program = core.root.path().join("bin/opencode2");
    fs::write(&program, "").unwrap();
    let servers = Arc::new(AtomicUsize::new(0));
    let started = servers.clone();
    let (send, launches) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"opencode v2.5.1\n").unwrap();
                return;
            }
            if args.first().is_some_and(|arg| arg == "serve") {
                started.fetch_add(1, Ordering::SeqCst);
                serve(&ctx, sign_in.clone());
                return;
            }
            let session = args.windows(2).find(|pair| pair[0] == "--session");
            send.send(Launch {
                pid: ctx.pid(),
                env: ctx.environment().clone(),
                session: session.expect("the client gets its session")[1].clone(),
                args,
                input_bytes: Default::default(),
            })
            .unwrap();
            until_the_end(&ctx);
        }),
    );
    (servers, launches)
}

fn until_the_end(ctx: &ProcCtx) {
    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) = ctx.next_event(true, BOUND) {}
}

/// What the private server says of itself, and the folder of its session.
struct Standin {
    info: Value,
    settings: PathBuf,
    sign_in: Vec<Value>,
    directory: Mutex<Value>,
}

fn serve(ctx: &ProcCtx, sign_in: Vec<Value>) {
    let path = |name: &str| PathBuf::from(ctx.environment().get(OsStr::new(name)).unwrap());
    let standin = Arc::new(Standin {
        info: json!({"version":"2.5.1", "pid":ctx.pid(),
            "paths":{"tmp":path("TMPDIR").canonicalize().unwrap()}}),
        settings: path("OPENCODE_CONFIG"),
        sign_in,
        directory: Mutex::default(),
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let open = Arc::new(AtomicBool::new(true));
    let accepts = open.clone();
    let accepting = thread::spawn(move || {
        for stream in listener.incoming() {
            if !accepts.load(Ordering::SeqCst) {
                return;
            }
            let standin = standin.clone();
            thread::spawn(move || standin.answer(stream.unwrap()));
        }
    });
    let ready = json!({"url":format!("http://{address}")});
    ctx.write_out(format!("{ready}\n").as_bytes()).unwrap();
    until_the_end(ctx);
    open.store(false, Ordering::SeqCst);
    // Wakes the listener, which then sees that the server is closed.
    let _ = TcpStream::connect(address);
    accepting.join().unwrap();
}

impl Standin {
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
        if route == "/api/event" {
            let connected = json!({"type":"server.connected"});
            let _ = write!(
                stream.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                 data: {connected}\n\n"
            );
            // Open until the core leaves it.
            let _ = stream.read(&mut [0]);
            return;
        }
        let reply = self.reply(method, route, &body).to_string();
        let _ = write!(
            stream.get_mut(),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{reply}",
            reply.len()
        );
    }

    fn reply(&self, method: &str, route: &str, body: &[u8]) -> Value {
        let model = json!({"providerID":"standin", "id":"one"});
        match (method, route) {
            ("GET", "/api/info") => self.info.clone(),
            // The launch's own settings file, read again each time.
            ("GET", "/api/config") => {
                let own: Value =
                    serde_json::from_slice(&fs::read(&self.settings).unwrap()).unwrap();
                let mut entries = self.sign_in.clone();
                entries.push(json!({"type":"document", "path":self.settings, "info":own}));
                json!(entries)
            }
            ("GET", "/api/plugin") => json!({"data":[{"id":"standin"}]}),
            ("GET", "/api/agent") => json!({"data":[{"id":"build"}]}),
            ("GET", "/api/model") => json!({"data":[model]}),
            ("GET", "/api/model/default") => json!({"data":model}),
            ("POST", "/api/session") | ("GET", "/api/session/ses_fixture") => {
                let mut directory = self.directory.lock().unwrap();
                if method == "POST" {
                    let asked: Value = serde_json::from_slice(body).unwrap();
                    *directory = asked["location"]["directory"].clone();
                }
                json!({"data":{"id":SESSION, "location":{"directory":*directory}, "model":model}})
            }
            ("GET", "/api/session/active") => json!({"data":{}}),
            _ => json!({"data":[]}),
        }
    }
}

/// Event: a person asks the lead to give a piece of work to OpenCode. The account that was stored
/// as a subscription without extra charges asks like the one with a key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_names_opencode_waits_for_the_person() {
    if !AccountClient::OpenCode2.definition().launch_available {
        ade_platform::fixture_fs::left_out("ADE-786: OpenCode launch is qualified only on Linux");
        return;
    }
    for by_key in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let (servers, launches) = fake_opencode(&core);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let client = AccountClient::OpenCode2;
        let asked_for = Account::register(&core, &mut owner, "opencode", client, by_key).await;
        let accounts = [
            (&pair.first, None),
            (&pair.second, None),
            (&asked_for, None),
        ];
        plan(&core, &pair.project, &accounts, &[], true);
        let (_, launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
            .await;
        let (mut lead, _) = core.capability(&launch).await;

        let mut args = start_args(&pair, "worker");
        args["client"] = json!(client);
        args["account_id"] = json!(asked_for.id);
        args["model"] = json!(MODEL);
        let mut asked = Value::Null;
        // Asking again is no answer.
        for _ in 0..2 {
            let response = lead
                .mutation("agent.start", args.clone(), Uuid::now_v7())
                .await;
            let error = &response["error"];
            assert_eq!(error["code"], "approval_required", "{response}");
            assert_eq!(error["details"]["reasons"], json!(["api_account"]));
            asked = error["details"]["approval_id"].clone();
        }
        let listed = owner.req("control.approval.list", json!({})).await;
        let cards = ok(&listed)["approvals"].as_array().unwrap();
        assert_eq!(cards.len(), 1, "{listed}");
        assert_eq!(cards[0]["id"], asked);
        assert_eq!(cards[0]["state"], "pending");
        assert_eq!(cards[0]["subject"]["terms"]["client"], json!(client));
        assert_eq!(cards[0]["subject"]["terms"]["account_id"], asked_for.id);
        assert_eq!(servers.load(Ordering::SeqCst), 0);
        assert!(launches.try_recv().is_err());

        let yes = json!({"approval_id":asked, "decision":"approve"});
        ok(&owner.req("control.approval.decide", yes).await);
        lead.id += 1;
        lead.send(
            &json!({"t":"req", "id":lead.id, "op":"agent.start", "op_id":Uuid::now_v7(),
            "approval":{"approval_id":asked}, "args":args}),
        )
        .await;
        let started = lead.read().await;
        assert_account(ok(&started), &asked_for);
        assert_eq!(launches.recv_timeout(BOUND).unwrap().session, SESSION);
        assert_eq!(servers.load(Ordering::SeqCst), 1);
    }
}

/// Event: the computer restarts while a role works on OpenCode, whose account was stored as a
/// subscription without extra charges and has room. The role is to come back after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_leaves_a_role_on_opencode_to_the_person() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let response = owner
        .mutation("agent.start", start_args(&pair, "worker"), Uuid::now_v7())
        .await;
    let started = ok(&response).clone();
    let launch = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    reboot_policy(&mut owner, &started).await;
    on_opencode(&core, &started, &pair);
    drop(peer);
    core.restart();
    let mut owner = core.owner().await;
    let last = wait_recovery(&mut owner, &pair.project, &started, "failed").await;
    assert_eq!(last["reason"], "metered", "{last}");
    assert_no_launch(&core);
}

/// ADE cannot tell how much of a Qwen Code subscription is used, so a limit of the project cannot
/// hold its start back (accounts.md 4.4). Event: a lead asks for such an account while the project
/// has a share on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_names_qwen_under_a_project_limit_waits_for_the_person() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let program = core.root.path().join("bin/qwen");
    fs::write(&program, "").unwrap();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"qwen 0.29.9\n").unwrap();
                return;
            }
            until_the_end(&ctx);
        }),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let client = AccountClient::QwenCode;
    let asked_for = Account::register(&core, &mut owner, "qwen", client, false).await;
    let accounts = [
        (&pair.first, None),
        (&pair.second, None),
        (&asked_for, Some(50)),
    ];
    plan(&core, &pair.project, &accounts, &[], false);
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
        .await;
    let (mut lead, _) = core.capability(&launch).await;

    let mut args = start_args(&pair, "worker");
    args["client"] = json!(client);
    args["account_id"] = json!(asked_for.id);
    let response = lead.mutation("agent.start", args, Uuid::now_v7()).await;
    let error = &response["error"];
    assert_eq!(error["code"], "approval_required", "{response}");
    assert_eq!(error["details"]["reasons"], json!(["unmeasured_limit"]));
}
