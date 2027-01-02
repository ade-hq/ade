//! PM rules observed through real core launches with fake clients (ADE-1204).

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
};

use super::*;
use crate::{
    ipc::control::tests::account_plan::{
        failed_answers::{agy, agy_usage},
        keep_model::SOL,
        paid_sign_in::{other_folders::fake_qwen, trust_hooks},
        unseen_payer::has_a_session,
    },
    store::tasks::NewMail,
    wire::tasks::{TaskActor, TaskMailKind, TaskMailbox},
};

const PM: &str = "You are this project's PM in adehq.";
const OWNER_QUESTION: &str = "ade mail send --to owner --question --text-file FILE";
const OWNER_CHOICE: &str = "ade proposal submit --file FILE";
const TEAM_MAIL: &str = "even during a turn started by team mail";
const GREETING: &str = "greet the owner, ask once and wait";
const MAIL_PROMPT: &str = concat!(
    "You have 3 unread messages. Read them: ade mail inbox. Confirm each: ade mail ack <id>.\n",
    "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\n",
    "When it ends, read what it brought and confirm each letter with \"ade mail ack <id>\" or a reply.\n",
    "Start it again before you end your turn."
);
const AGY_MODEL: &str = "gemini-4-neon-high";

/// Each client and scene gets its own result even when the rules are absent on main.
macro_rules! cases {
    ($client:ident, $mail:ident, $silent:ident, $resume:ident) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $mail() {
            owner_mail(AccountClient::$client).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $silent() {
            silent_pm(AccountClient::$client).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $resume() {
            resume_pm(AccountClient::$client).await;
        }
    };
}

cases!(
    ClaudeCode,
    team_rules_claude_new_with_mail,
    team_rules_claude_silent,
    team_rules_claude_resume
);
cases!(
    Codex,
    team_rules_codex_new_with_mail,
    team_rules_codex_silent,
    team_rules_codex_resume
);
cases!(
    QwenCode,
    team_rules_qwen_new_with_mail,
    team_rules_qwen_silent,
    team_rules_qwen_resume
);
cases!(
    Antigravity,
    team_rules_antigravity_new_with_mail,
    team_rules_antigravity_silent,
    team_rules_antigravity_resume
);
cases!(
    OpenCode2,
    team_rules_opencode_new_with_mail,
    team_rules_opencode_silent,
    team_rules_opencode_resume
);

async fn owner_mail(client: AccountClient) {
    let Some(mut pm) = Pm::start(client).await else {
        return;
    };
    let first = pm.launch();
    assert_prompt(client, &pm.core, &pm.started, &first, None);

    pm.stop().await;
    pm.queue_mail().await;
    let fresh = pm.restart("new").await;
    let binding = adapter(&pm.core, &pm.started["terminal"]).unwrap();
    assert_eq!(binding["binding"]["session_mode"], "new");
    assert_ne!(fresh.pid, first.pid);
    if !first.session.is_empty() {
        assert_ne!(fresh.session, first.session);
    }

    // Codex and OpenCode do not use the open-wait launch prompt for ordinary queued mail.
    let expected = match client {
        AccountClient::ClaudeCode | AccountClient::QwenCode | AccountClient::Antigravity => {
            Some(MAIL_PROMPT)
        }
        AccountClient::Codex | AccountClient::OpenCode2 => None,
    };
    assert_prompt(client, &pm.core, &pm.started, &fresh, expected);
    assert_pm_rules(client, &instructions(client, &fresh));
}

async fn silent_pm(client: AccountClient) {
    let Some(pm) = Pm::start(client).await else {
        return;
    };
    let launch = pm.launch();
    assert_prompt(client, &pm.core, &pm.started, &launch, None);
    assert_pm_rules(client, &instructions(client, &launch));
}

async fn resume_pm(client: AccountClient) {
    let Some(mut pm) = Pm::start(client).await else {
        return;
    };
    let first = pm.launch();
    assert_prompt(client, &pm.core, &pm.started, &first, None);
    let initial_rules = instructions(client, &first);
    let session = pm.prove_session(&first).await;

    pm.stop().await;
    let resumed = pm.restart("resume").await;
    let flag = match client {
        AccountClient::ClaudeCode | AccountClient::QwenCode => "--resume",
        AccountClient::Codex => "resume",
        AccountClient::Antigravity => "--conversation",
        AccountClient::OpenCode2 => "--session",
    };
    assert_ne!(resumed.pid, first.pid);
    assert!(
        resumed.args.windows(2).any(|pair| pair == [flag, &session]),
        "{client:?} must resume {session}: {:?}",
        resumed.args
    );
    let binding = adapter(&pm.core, &pm.started["terminal"]).unwrap();
    assert_eq!(binding["binding"]["session_mode"], "resume");
    assert_prompt(client, &pm.core, &pm.started, &resumed, None);

    let resumed_rules = instructions(client, &resumed);
    assert_pm_rules(client, &resumed_rules);
    assert_pm_rules(client, &initial_rules);
    if client == AccountClient::OpenCode2 {
        assert_eq!(opencode_rule_path(&first), opencode_rule_path(&resumed));
        assert_eq!(initial_rules, resumed_rules);
    }
}

struct Pm {
    core: Core,
    owner: Client,
    project: String,
    account: Account,
    launches: Option<mpsc::Receiver<Launch>>,
    events: Events,
    started: Value,
}

impl Pm {
    async fn start(client: AccountClient) -> Option<Self> {
        if !client.definition().launch_available {
            eprintln!("{client:?} launch is unavailable on this platform");
            ade_platform::fixture_fs::left_out(
                "ADE-786: OpenCode launch is qualified only on Linux",
            );
            return None;
        }
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let events = Arc::new(Mutex::new(None));
        let (account, launches, model) = match client {
            AccountClient::ClaudeCode => {
                let account = Account::register(&core, &mut owner, "pm", client, false).await;
                account.reading(&core, 20, now() + 3_600_000);
                (account, None, None)
            }
            AccountClient::Codex => {
                let launches = fake_codex(&core);
                let account = Account::create_codex(&mut owner, "pm").await;
                account.catalogue(&[SOL]);
                trust_hooks(&core, &account);
                account.reading(&core, 20, now() + 3_600_000);
                (account, Some(launches), Some(SOL))
            }
            AccountClient::QwenCode => {
                let launches = fake_qwen(&core);
                let account = Account::in_the_default_folder(&core, &mut owner, client).await;
                (account, Some(launches), None)
            }
            AccountClient::Antigravity => {
                let (account, _, _) = agy(&core, &mut owner).await;
                fs::write(
                    account.home.join("settings.json"),
                    r#"{"useG1Credits":false}"#,
                )
                .unwrap();
                (account, Some(antigravity(&core)), Some(AGY_MODEL))
            }
            AccountClient::OpenCode2 => {
                let launches = opencode(&core, events.clone());
                let account = Account::register(&core, &mut owner, "pm", client, false).await;
                (account, Some(launches), Some(MODEL))
            }
        };
        let mut args = json!({"client":client, "account_id":account.id});
        if let Some(model) = model {
            args["model"] = json!(model);
        }
        let started = start_pm(&mut owner, &project, args).await;
        assert_account(&started, &account);
        Some(Self {
            core,
            owner,
            project,
            account,
            launches,
            events,
            started,
        })
    }

    fn launch(&self) -> Launch {
        match &self.launches {
            Some(launches) => launches
                .recv_timeout(BOUND)
                .expect("the selected client launched"),
            None => last_launch(&self.core),
        }
    }

    async fn stop(&mut self) {
        ok(&self
            .owner
            .mutation("agent.stop", stop(&self.started), Uuid::now_v7())
            .await);
    }

    async fn restart(&mut self, session: &str) -> Launch {
        let mut args = stop(&self.started);
        args["session"] = json!(session);
        let reply = self
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
        let restarted = ok(&reply);
        assert_eq!(restarted["role"]["id"], self.started["role"]["id"]);
        assert_eq!(restarted["terminal"]["id"], self.started["terminal"]["id"]);
        assert_eq!(restarted["terminal"]["generation"], 2);
        assert_account(restarted, &self.account);
        self.started = restarted.clone();
        self.launch()
    }

    async fn queue_mail(&mut self) {
        let role_id = self.started["role"]["id"].as_str().unwrap();
        let shared = self.core.service().store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        for text in [
            "The build is ready",
            "The review is ready",
            "The report is ready",
        ] {
            let letter = NewMail {
                id: Uuid::now_v7().to_string(),
                project_id: self.project.clone(),
                task_id: None,
                from: TaskActor::Owner,
                owner_source: None,
                to: TaskMailbox::Role {
                    role_id: role_id.into(),
                },
                kind: TaskMailKind::Note,
                text: text.into(),
                reply_to: None,
                sent_at: now(),
            };
            store.apply(&[Change::PutMail(&letter)]).unwrap();
        }
        assert_eq!(store.role_queued_mail(role_id).unwrap().len(), 3);
    }

    async fn prove_session(&self, launch: &Launch) -> String {
        let terminal = &self.started["terminal"];
        match self.account.client {
            AccountClient::ClaudeCode => {
                verified_claude(&self.core, terminal, launch, false).await;
            }
            AccountClient::Codex => {
                write_codex_rollout(&self.account, launch);
                prove_codex(&self.core, terminal, launch, false).await;
            }
            AccountClient::QwenCode => qwen_session(&self.core, terminal, &self.account, launch),
            AccountClient::Antigravity => {
                return has_a_session(&self.core, &self.account, terminal).await;
            }
            AccountClient::OpenCode2 => {
                let mut stream = wait("OpenCode listens for session events", || {
                    self.events.lock().unwrap().take()
                })
                .await;
                for kind in ["session.execution.started", "session.execution.succeeded"] {
                    let event =
                        json!({"type":kind,"created":now(),"data":{"sessionID":launch.session}});
                    write!(stream, "data: {event}\n\n").unwrap();
                }
                *self.events.lock().unwrap() = Some(stream);
            }
        }
        wait("the original session is resumable", || {
            let binding = adapter(&self.core, terminal)?;
            (binding["binding"]["session"]["resumable"] == true
                && binding["binding"]["session"]["id"] == launch.session)
                .then_some(())
        })
        .await;
        launch.session.clone()
    }
}

#[track_caller]
fn assert_prompt(
    client: AccountClient,
    core: &Core,
    started: &Value,
    launch: &Launch,
    expected: Option<&str>,
) {
    let prompts = match client {
        AccountClient::ClaudeCode | AccountClient::Codex => launch
            .args
            .iter()
            .position(|arg| arg == "--")
            .map_or_else(Vec::new, |at| {
                launch.args[at + 1..].iter().map(String::as_str).collect()
            }),
        AccountClient::QwenCode | AccountClient::Antigravity => launch
            .args
            .iter()
            .filter_map(|arg| arg.strip_prefix("--prompt-interactive="))
            .collect(),
        AccountClient::OpenCode2 => {
            // OpenCode's first message would be sent by its server, not by a client argument.
            assert_eq!(expected, None);
            let saved = adapter(core, &started["terminal"]).unwrap();
            assert_eq!(
                saved["prompt_passed"], false,
                "OpenCode sent a first message: {saved}"
            );
            assert!(!launch.args.iter().any(|arg| arg.starts_with("--prompt")));
            Vec::new()
        }
    };
    assert_eq!(
        prompts,
        expected.into_iter().collect::<Vec<_>>(),
        "{client:?} first prompt"
    );
    assert_eq!(launch.input_bytes.load(Ordering::Relaxed), 0);
}

#[track_caller]
fn assert_pm_rules(client: AccountClient, text: &str) {
    for rule in [PM, OWNER_QUESTION, OWNER_CHOICE, TEAM_MAIL] {
        assert_eq!(
            text.matches(rule).count(),
            1,
            "{client:?} launch instructions must contain {rule:?} exactly once"
        );
    }
    assert!(
        !text.contains(GREETING),
        "{client:?} launch instructions include the creation greeting"
    );
}

fn instructions(client: AccountClient, launch: &Launch) -> String {
    match client {
        AccountClient::ClaudeCode => told(launch).into(),
        AccountClient::Codex => {
            let values: Vec<_> = launch
                .args
                .windows(2)
                .filter(|pair| pair[0] == "-c" && pair[1].starts_with("developer_instructions="))
                .map(|pair| pair[1].as_str())
                .collect();
            let [value] = values.as_slice() else {
                panic!("one Codex developer_instructions setting");
            };
            toml::from_str::<toml::Table>(value).unwrap()["developer_instructions"]
                .as_str()
                .unwrap()
                .into()
        }
        AccountClient::QwenCode => {
            let values: Vec<_> = launch
                .args
                .iter()
                .filter_map(|arg| arg.strip_prefix("--append-system-prompt="))
                .collect();
            let [value] = values.as_slice() else {
                panic!("one Qwen --append-system-prompt");
            };
            (*value).into()
        }
        AccountClient::Antigravity => {
            let workspace = launch
                .args
                .windows(2)
                .find(|pair| pair[0] == "--add-dir")
                .unwrap();
            let plugin = Path::new(&workspace[1]).join(".agents/plugins/ade");
            assert!(plugin.join("plugin.json").is_file());
            let text = fs::read_to_string(plugin.join("rules/introduction.md")).unwrap();
            assert!(text.starts_with("---\ntrigger: always_on\n"));
            text
        }
        AccountClient::OpenCode2 => {
            let settings: Value =
                serde_json::from_slice(&fs::read(opencode_config(launch)).unwrap()).unwrap();
            let file = opencode_rule_path(launch);
            let paths = settings["instructions"].as_array().unwrap();
            let matching = paths.iter().filter(|path| **path == json!(file)).count();
            assert!(
                matching <= 1,
                "OpenCode lists the same instruction file {matching} times"
            );
            if matching == 0 {
                String::new()
            } else {
                fs::read_to_string(file).unwrap()
            }
        }
    }
}

fn opencode_config(launch: &Launch) -> &Path {
    Path::new(launch.env.get(OsStr::new("OPENCODE_CONFIG")).unwrap())
}

fn opencode_rule_path(launch: &Launch) -> PathBuf {
    opencode_config(launch)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("opencode-introduction.md")
}

fn qwen_session(core: &Core, terminal: &Value, account: &Account, launch: &Launch) {
    let chats = account.home.join("projects/-fixture/chats");
    fs::create_dir_all(&chats).unwrap();
    let record = chats.join(format!("{}.jsonl", launch.session));
    let line = json!({"uuid":Uuid::now_v7(),"sessionId":launch.session,"type":"user",
        "timestamp":timestamp(now()),"message":{"role":"user","parts":[{"text":"Check the build"}]}});
    fs::write(&record, format!("{line}\n")).unwrap();
    let payload = json!({"hook_event_name":"SessionStart","session_id":launch.session,
        "source":"startup","transcript_path":record});
    let report = serde_json::from_value(json!({"terminal_id":terminal["id"],
        "generation":terminal["generation"],"source":"qwen_hook","event":"SessionStart",
        "payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false}))
    .unwrap();
    let service = core.service();
    assert!(matches!(
        service.pty.adapter_report(&service, &report, None),
        crate::agents::ReportOutcome::Accepted
    ));
}

fn antigravity(core: &Core) -> mpsc::Receiver<Launch> {
    let (sent, launches) = mpsc::channel();
    core.machine.register_program(core.root.path().join("bin/agy"), Arc::new(move |ctx: ProcCtx, args| {
        if args == ["--version"] {
            ctx.write_out(b"1.5.32\n").unwrap();
        } else if args == ["usage", "--json"] {
            ctx.write_out(&agy_usage()).unwrap();
        } else if args == ["--output-format", "json", "models"] {
            let models = json!({"status":"SUCCESS","num_turns":0,"usage":{"total_tokens":0},
                "command":{"name":"models","data":{"models":[{"id":AGY_MODEL,"label":"Gemini 4 Neon High"}]}}});
            ctx.write_out(models.to_string().as_bytes()).unwrap();
        } else {
            let session = args.windows(2).find(|pair| pair[0] == "--conversation")
                .map_or_else(String::new, |pair| pair[1].clone());
            record_launch(&ctx, &sent, args, session);
        }
    }));
    launches
}

fn record_launch(ctx: &ProcCtx, sent: &mpsc::Sender<Launch>, args: Vec<String>, session: String) {
    let input_bytes = Arc::new(AtomicUsize::new(0));
    sent.send(Launch {
        pid: ctx.pid(),
        env: ctx.environment().clone(),
        session,
        args,
        input_bytes: input_bytes.clone(),
    })
    .unwrap();
    loop {
        match ctx.next_event(true, BOUND) {
            Ok(Event::Input(bytes)) => {
                input_bytes.fetch_add(bytes.len(), Ordering::Relaxed);
            }
            Ok(Event::Resize(_) | Event::Tick) => {}
            _ => return,
        }
    }
}

/// A private OpenCode server per launch, with sessions retained across server restarts.
type Events = Arc<Mutex<Option<TcpStream>>>;

fn opencode(core: &Core, events: Events) -> mpsc::Receiver<Launch> {
    let (sent, launches) = mpsc::channel();
    let sessions = Arc::new(Mutex::new(std::collections::BTreeMap::new()));
    let program = core.root.path().join("bin/opencode2");
    fs::write(&program, "").unwrap();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"opencode v2.5.1\n").unwrap();
            } else if args.first().is_some_and(|arg| arg == "serve") {
                serve_opencode(&ctx, sessions.clone(), events.clone());
            } else {
                let session =
                    args.windows(2).find(|pair| pair[0] == "--session").unwrap()[1].clone();
                record_launch(&ctx, &sent, args, session);
            }
        }),
    );
    launches
}

type Sessions = Arc<Mutex<std::collections::BTreeMap<String, Value>>>;

fn serve_opencode(ctx: &ProcCtx, sessions: Sessions, events: Events) {
    let path = |name| PathBuf::from(ctx.environment().get(OsStr::new(name)).unwrap());
    let info = json!({"version":"2.5.1","pid":ctx.pid(),"paths":{"tmp":path("TMPDIR").canonicalize().unwrap()}});
    let settings = path("OPENCODE_CONFIG");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let open = Arc::new(AtomicBool::new(true));
    let accepting = open.clone();
    let server = thread::spawn(move || {
        for stream in listener.incoming() {
            if !accepting.load(Ordering::Acquire) {
                break;
            }
            let (info, settings, sessions) = (info.clone(), settings.clone(), sessions.clone());
            let events = events.clone();
            thread::spawn(move || {
                answer_opencode(stream.unwrap(), &info, &settings, &sessions, &events)
            });
        }
    });
    let ready = json!({"url":format!("http://{address}")});
    if ctx.write_out(format!("{ready}\n").as_bytes()).is_ok() {
        while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) = ctx.next_event(true, BOUND)
        {
        }
    }
    open.store(false, Ordering::Release);
    let _ = TcpStream::connect(address);
    server.join().unwrap();
}

fn answer_opencode(
    stream: TcpStream,
    info: &Value,
    settings: &Path,
    sessions: &Sessions,
    events: &Events,
) {
    let mut stream = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if stream.read_line(&mut head).unwrap_or(0) == 0 {
            return;
        }
    }
    let length = head.lines().find_map(|line| {
        line.to_ascii_lowercase()
            .strip_prefix("content-length:")?
            .trim()
            .parse::<usize>()
            .ok()
    });
    let mut body = vec![0; length.unwrap_or(0)];
    if stream.read_exact(&mut body).is_err() {
        return;
    }
    let mut words = head.split_whitespace();
    let (method, route) = (
        words.next().unwrap(),
        words.next().unwrap().split('?').next().unwrap(),
    );
    if route == "/api/event" {
        let connected = json!({"type":"server.connected"});
        let _ = write!(
            stream.get_mut(),
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {connected}\n\n"
        );
        *events.lock().unwrap() = Some(stream.get_ref().try_clone().unwrap());
        let _ = stream.read(&mut [0]);
        return;
    }
    let model = json!({"providerID":"standin","id":"one"});
    let reply = match (method, route) {
        ("GET", "/api/info") => info.clone(),
        ("GET", "/api/config") => {
            let config: Value = serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
            json!([{"type":"document","path":settings,"info":config}])
        }
        ("GET", "/api/plugin") => json!({"data":[{"id":"standin"}]}),
        ("GET", "/api/agent") => json!({"data":[{"id":"build"}]}),
        ("GET", "/api/model") => json!({"data":[model]}),
        ("GET", "/api/model/default") => json!({"data":model}),
        ("POST", "/api/session") => {
            let request: Value = serde_json::from_slice(&body).unwrap();
            let id = format!("ses_{}", Uuid::now_v7().simple());
            let session = json!({"id":id,"location":request["location"],"model":model});
            sessions.lock().unwrap().insert(id, session.clone());
            json!({"data":session})
        }
        ("GET", "/api/session/active") => json!({"data":{}}),
        ("GET", route) if route.starts_with("/api/session/ses_") => {
            let sessions = sessions.lock().unwrap();
            json!({"data":sessions.get(route.trim_start_matches("/api/session/"))})
        }
        _ => json!({"data":[]}),
    }
    .to_string();
    let _ = write!(
        stream.get_mut(),
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
}

pub(in crate::ipc::control::tests::account_plan) fn standing_rules(kind: &str) -> String {
    let text = rule_text(kind);
    text.rsplit_once("\n\n").unwrap().0.to_owned()
}

fn rule_text(kind: &str) -> String {
    let texts: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(
        include_str!("../../../../../../../../ui/src/i18n/introductions/en.json"),
    )
    .unwrap();
    texts[kind].join("\n")
}

fn saved_text(core: &Core, started: &Value) -> Option<String> {
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .first_prompt(started["role"]["id"].as_str().unwrap())
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edited_add_role_text_is_kept_but_its_greeting_is_sent_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let default = rule_text("pm");
    let (body, closing) = default.rsplit_once("\n\n").unwrap();
    let edit = "Review the release checklist before assigning work.";
    let saved = format!("{default}\n\n{edit}");
    let expected = format!("{body}\n\n{edit}");
    let started = start_pm(
        &mut owner,
        &pair.project,
        json!({
            "client":"claude_code", "account_id":pair.first.id, "prompt":saved
        }),
    )
    .await;
    let first = last_launch(&core);
    assert_eq!(saved_text(&core, &started).as_deref(), Some(saved.as_str()));
    let greeting = crate::agents::open_wait::first_message(closing);
    assert_eq!(first_message(&first), Some(greeting.as_str()));
    let second = relaunch(&mut owner, &started, "new").await;
    let again = last_launch(&core);
    assert_eq!(first_message(&again), None);
    for launch in [&first, &again] {
        assert_eq!(told(launch).matches(&expected).count(), 1);
        assert!(!told(launch).contains(closing));
    }
    assert_eq!(saved_text(&core, &second).as_deref(), Some(saved.as_str()));

    mode(&core, &pair.project, AdapterAgentMode::Single);
    let store = core.service().store_handle().unwrap();
    let id = started["role"]["id"].as_str().unwrap();
    assert_eq!(store.lock().unwrap().team_prompt(id).unwrap(), None);
    mode(&core, &pair.project, AdapterAgentMode::Team);
    assert_eq!(store.lock().unwrap().team_prompt(id).unwrap(), Some(saved));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_first_task_is_delivered_once_and_never_becomes_rules() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let task = "Fix the failing build";
    let started = start_pm(
        &mut owner,
        &pair.project,
        json!({
            "client":"claude_code", "account_id":pair.first.id, "prompt":task
        }),
    )
    .await;
    let first = last_launch(&core);
    let prompt = crate::agents::open_wait::first_message(task);
    assert_eq!(first_message(&first), Some(prompt.as_str()));
    assert_eq!(saved_text(&core, &started), None);
    relaunch(&mut owner, &started, "new").await;
    let again = last_launch(&core);
    assert_eq!(first_message(&again), None);
    for launch in [&first, &again] {
        assert_pm_rules(AccountClient::ClaudeCode, told(launch));
        assert!(!told(launch).contains(task));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_brief_from_a_pm_is_not_saved_even_if_it_looks_like_rules() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    start_pm(
        &mut owner,
        &pair.project,
        json!({
            "client":"claude_code", "account_id":pair.first.id
        }),
    )
    .await;
    let (mut caller, _) = core.capability(&last_launch(&core)).await;
    let brief = format!(
        "{}\n\nCheck the logs for this task only.",
        rule_text("worker")
    );
    let answer = caller
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "role":{"key":"worker","title":"Worker"},
                "control":{"set":"worker"}, "client":"claude_code", "cwd":{"kind":"project"},
                "account_id":pair.first.id, "prompt":brief
            }),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&answer);
    let launch = last_launch(&core);
    let prompt = crate::agents::open_wait::first_message(&brief);
    assert_eq!(first_message(&launch), Some(prompt.as_str()));
    assert_eq!(saved_text(&core, started), None);
    assert!(!told(&launch).contains("Check the logs for this task only."));
    relaunch(&mut owner, started, "new").await;
    let again = last_launch(&core);
    assert_eq!(first_message(&again), None);
    assert!(!told(&again).contains("Check the logs for this task only."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_codex_brief_is_not_a_teams_standing_text() {
    let core = Core::start(FakeContainment::Cgroup);
    let _launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&[SOL]);
    account.reading(&core, 20, now() + 3_600_000);
    let task = owner
        .mutation(
            "task.create",
            json!({"project_id":project,"kind":"routine","title":"Check the release"}),
            Uuid::now_v7(),
        )
        .await;
    let brief = format!("{}\n\nOnly this release.", rule_text("worker"));
    let answer = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project, "role":{"key":"worker","title":"Worker"},
                "client":"codex","account_id":account.id,"model":SOL,
                "cwd":{"kind":"project"},"control":{"set":"worker"},
                "task":{"task_id":ok(&task)["task"]["id"],"purpose":"work"},"prompt":brief
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        answer["error"]["details"]["reason"], "codex_hooks_pending",
        "{answer}"
    );
    let id = answer["error"]["details"]["role_id"].as_str().unwrap();
    let store = core.service().store_handle().unwrap();
    let store = store.lock().unwrap();
    assert_eq!(store.first_prompt(id).unwrap(), Some(brief));
    assert_eq!(store.team_prompt(id).unwrap(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_with_unreadable_codex_instructions_gets_one_letter_with_both_texts() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&[SOL]);
    fs::write(
        account.home.join("config.toml"),
        "model_catalog_json = 'fixture-models.json'\ndeveloper_instructions = 5\n",
    )
    .unwrap();
    let started = start_pm(
        &mut owner,
        &project,
        json!({
            "client":"codex","account_id":account.id,"model":SOL,"effort":"high"
        }),
    )
    .await;
    let first = launches.recv_timeout(BOUND).unwrap();
    relaunch(&mut owner, &started, "new").await;
    let second = launches.recv_timeout(BOUND).unwrap();
    for launch in [first, second] {
        assert!(!launch.args.iter().any(|arg| arg.contains(PM)));
    }
    let letters: Vec<String> = core
        .db()
        .prepare("SELECT text FROM messages WHERE to_role_id = ?1")
        .unwrap()
        .query_map([started["role"]["id"].as_str().unwrap()], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let [letter] = letters.as_slice() else {
        panic!("one letter: {letters:?}")
    };
    assert_pm_rules(AccountClient::Codex, letter);
    assert!(letter.contains("Begin your answer to the person"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_qwen_worker_gets_rules_before_the_task_brief() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let program = core.root.path().canonicalize().unwrap().join("bin/qwen");
    fs::write(&program, "").unwrap();
    let (sent, launches) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                ctx.write_out(b"0.29.8\n").unwrap();
                return;
            }
            sent.send(args).unwrap();
            while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(
        &core,
        &mut owner,
        "older-qwen",
        AccountClient::QwenCode,
        false,
    )
    .await;
    plan(&core, &project, &[(&account, None)], &[], false);
    let created = owner
        .mutation(
            "task.create",
            json!({"project_id":project, "kind":"research", "title":"Read this"}),
            Uuid::now_v7(),
        )
        .await;
    let brief = "Check the report for this release.";
    let answer = owner.mutation("agent.start", json!({
        "project_id":project,"role":{"key":"builder","title":"Builder"},"client":"qwen_code",
        "account_id":account.id,"cwd":{"kind":"project"},"control":{"set":"worker"},
        "task":{"task_id":ok(&created)["task"]["id"],"purpose":"work","note":brief}
    }), Uuid::now_v7()).await;
    assert_eq!(
        ok(&answer)["terminal"]["agent"]["document_language_delivery"],
        "first_task"
    );
    let args = launches.recv_timeout(BOUND).unwrap();
    let text = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--prompt-interactive="))
        .unwrap();
    let rules = rule_text("worker");
    let (body, closing) = rules.rsplit_once("\n\n").unwrap();
    assert_eq!(text.matches(body).count(), 1);
    assert!(text.find(body).unwrap() < text.find(brief).unwrap());
    assert!(!text.contains(closing));
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--append-system-prompt="))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_promoted_worker_gets_lead_rules_once_without_rewriting_its_saved_text() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    start_pm(
        &mut owner,
        &pair.project,
        json!({"client":"claude_code", "account_id":pair.first.id}),
    )
    .await;
    let (mut pm, _) = core.capability(&last_launch(&core)).await;
    let note = "Check the worker queue before taking the next issue.";
    let saved = format!("{}\n\n{note}", rule_text("worker"));
    let started = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "role":{"key":"development","title":"Development"},
                "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"},
                "control":{"set":"worker"}, "prompt":saved,
            }),
            Uuid::now_v7(),
        )
        .await;
    let worker = ok(&started);
    let original = last_launch(&core);
    assert!(told(&original).contains(note));
    assert_eq!(saved_text(&core, worker).as_deref(), Some(saved.as_str()));
    let terminal = &worker["terminal"];
    let mut peer = verified_claude(&core, terminal, &original, false).await;
    super::super::open_wait::turn(&mut peer, terminal, &original, None).await;
    super::super::open_wait::ended(&core, terminal, 1).await;
    idle(&core, &mut peer, terminal, &original).await;
    let service = core.service();
    service
        .pty
        .test_look_for_wait(&service, terminal["id"].as_str().unwrap(), now() + 61_000);
    let task = pm
        .mutation(
            "task.create",
            json!({"project_id":pair.project, "kind":"routine", "title":"Coordinate the next task"}),
            Uuid::now_v7(),
        )
        .await;
    let args = json!({
        "project_id":pair.project, "role":{"key":"development","title":"Development"},
        "control":{"set":"lead"}, "task":{"task_id":ok(&task)["task"]["id"],"purpose":"lead"},
    });
    let op_id = Uuid::now_v7();
    let requested = pm.mutation("agent.start", args.clone(), op_id).await;
    assert_eq!(
        requested["error"]["code"], "approval_required",
        "{requested}"
    );
    let approval = &requested["error"]["details"]["approval_id"];
    let decision = owner
        .req(
            "control.approval.decide",
            json!({"approval_id":approval,"decision":"approve"}),
        )
        .await;
    assert_eq!(
        ok(&decision)["approval"]["reasons"],
        json!(["standing_role"])
    );
    pm.id += 1;
    pm.send(
        &json!({"t":"req","id":pm.id,"op":"agent.start","op_id":op_id,
        "approval":{"approval_id":approval},"args":args}),
    )
    .await;
    let response = pm.read().await;
    let lead = ok(&response);
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &original);
    assert_eq!(lead["role"]["id"], worker["role"]["id"]);
    assert_eq!(lead["role"]["control"]["set"], "lead");
    assert_eq!(lead["terminal"]["id"], terminal["id"]);
    assert_eq!(lead["terminal"]["generation"], 2);
    let text = rule_text("lead");
    let (rules, closing) = text.rsplit_once("\n\n").unwrap();
    let instructions = told(&resumed);
    assert_eq!(instructions.matches(rules).count(), 1);
    assert!(!instructions.contains(closing));
    assert!(!instructions.contains(note));
    let worker_text = rule_text("worker");
    let (worker_rules, _) = worker_text.rsplit_once("\n\n").unwrap();
    assert!(!instructions.contains(worker_rules));
    let message = first_message(&resumed).unwrap();
    assert!(message.starts_with(&format!("{closing}\n\n")));
    assert!(message.contains("Coordinate the next task"));
    assert!(!message.contains(rules));
    assert_eq!(saved_text(&core, lead).as_deref(), Some(saved.as_str()));
}
