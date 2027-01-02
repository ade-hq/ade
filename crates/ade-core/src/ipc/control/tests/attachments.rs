//! Owner uploads through the live IPC dispatcher and the Codex PTY input queue.

use std::sync::atomic::{AtomicBool, Ordering};

use base64::{Engine, engine::general_purpose::STANDARD};

use super::*;
use crate::{
    agents::ReportOutcome,
    homes::codex_process::{ProcessStamp, Recorded},
    wire::agents::ReportArgs,
};

const OP: &str = "attachment.put";
const MODEL: &str = "fixture-vision-model";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture content";

type Writes = mpsc::Receiver<Vec<u8>>;

fn git(core: &Core, park: Option<GitPause>) {
    git_for_project(core, "team", park);
}

fn git_for_project(core: &Core, folder: &str, park: Option<GitPause>) {
    let root = core.root.path().canonicalize().unwrap().join(folder);
    core.machine.register_program(
        core.root.path().join("bin/git"),
        Arc::new(move |ctx, args| {
            let last = args.last().map(String::as_str);
            if args.iter().any(|arg| arg == "check-ignore") {
                if let Some(pause) = &park
                    && last.is_some_and(|name| name.ends_with(".txt"))
                {
                    let _ = pause.entered.send(());
                    while !pause.release.load(Ordering::Acquire) {
                        if !matches!(ctx.sleep(Duration::from_millis(5)), Ok(None)) {
                            return;
                        }
                    }
                }
                ctx.exit(0);
                return;
            }
            let output = match last {
                Some("--version") => "git version 2.49.0\n".to_owned(),
                Some("--show-toplevel") => format!("{}\n", root.display()),
                Some("--git-common-dir") => format!("{}\n", root.join(".git").display()),
                Some("origin") => "https://github.com/example/team.git\n".to_owned(),
                _ if args.iter().any(|arg| arg == "ls-files") => String::new(),
                _ => {
                    ctx.exit(1);
                    return;
                }
            };
            if !output.is_empty() {
                ctx.write_out(output.as_bytes()).unwrap();
            }
            ctx.exit(0);
        }),
    );
}

struct GitPause {
    entered: mpsc::Sender<()>,
    release: Arc<AtomicBool>,
}

fn codex(core: &Core) -> (mpsc::Receiver<(u32, String)>, Writes) {
    let binary = core.root.path().join("bin/codex");
    fs::write(&binary, "fixture Codex executable").unwrap();
    let (launched, launches) = mpsc::channel();
    let (written, writes) = mpsc::channel();
    core.machine.register_program(
        binary,
        Arc::new(move |ctx, args| {
            if args == ["--version"] {
                ctx.write_out(b"codex-cli 0.180.0\n").unwrap();
                return;
            }
            let server = args.last().is_some_and(|arg| arg == "app-server");
            if !server {
                launched
                    .send((ctx.pid(), Uuid::now_v7().to_string()))
                    .unwrap();
            }
            let mut lines = Vec::new();
            loop {
                match ctx.next_event(true, BOUND) {
                    Ok(Event::Input(bytes)) if !server => {
                        if written.send(bytes).is_err() {
                            return;
                        }
                    }
                    Ok(Event::Input(bytes)) => {
                        lines.extend(bytes);
                        while let Some(end) = lines.iter().position(|byte| *byte == b'\n') {
                            let line: Vec<_> = lines.drain(..=end).collect();
                            let message: Value = serde_json::from_slice(&line).unwrap();
                            let result = match message["method"].as_str() {
                                Some("initialize") => json!({"userAgent":"fixture"}),
                                Some("account/read") => json!({"requiresOpenaiAuth":true,
                                    "account":{"type":"chatgpt","planType":"plus"}}),
                                Some("account/rateLimits/read") => json!({"rateLimits":{
                                    "limitId":"codex","primary":{"usedPercent":20,
                                    "windowDurationMins":300,"resetsAt":now()/1000+3600}}}),
                                Some("config/read") => json!({"config":{}}),
                                _ => continue,
                            };
                            let frame = json!({"id":message["id"],"result":result});
                            if ctx.write_out(format!("{frame}\n").as_bytes()).is_err() {
                                return;
                            }
                        }
                    }
                    Ok(Event::Tick | Event::Resize(_)) => {}
                    _ => return,
                }
            }
        }),
    );
    (launches, writes)
}

async fn call(client: &mut Client, op: &str, args: Value) -> Value {
    client.id += 1;
    client
        .send(&json!({"t":"req","id":client.id,"op":op,"args":args}))
        .await;
    tokio::time::timeout(BOUND, async {
        loop {
            let size = client.stream.read_u32().await.unwrap();
            let kind = client.stream.read_u8().await.unwrap();
            let mut bytes = vec![0; usize::try_from(size - 1).unwrap()];
            client.stream.read_exact(&mut bytes).await.unwrap();
            if kind == 0 {
                let frame: Value = serde_json::from_slice(&bytes).unwrap();
                if frame["t"] == "res" && frame["id"] == client.id {
                    return frame;
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{op} did not reply"))
}

async fn window(core: &Core) -> Client {
    let (client, welcome) = core
        .hello(core.owner_pid, None, &[FEATURES, &["attachments"]].concat())
        .await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("attachments"))
    );
    client
}

struct Tab {
    launch: Value,
    terminal: Value,
    project: String,
    stream: Value,
    writes: Writes,
    root: PathBuf,
    home: PathBuf,
    pid: u32,
    session: String,
}

impl Tab {
    async fn start(
        core: &Core,
        owner: &mut Client,
        modalities: Option<Value>,
        working: bool,
    ) -> Self {
        Self::start_with_model(core, owner, modalities, working, Some(MODEL)).await
    }

    async fn start_with_model(
        core: &Core,
        owner: &mut Client,
        modalities: Option<Value>,
        working: bool,
        selected: Option<&str>,
    ) -> Self {
        let (launches, writes) = codex(core);
        let project = core.project("team");
        let account = owner
            .mutation(
                "account.create",
                json!({
                    "client":"codex","kind":"subscription","label":"Fixture Codex","overage":"none"
                }),
                Uuid::now_v7(),
            )
            .await;
        let account = &ok(&account)["account"];
        let home = PathBuf::from(account["home"]["canonical_path"].as_str().unwrap());
        let mut model = json!({"slug":MODEL,"visibility":"list",
            "supported_reasoning_levels":[{"effort":"high"}]});
        if let Some(modalities) = modalities {
            model["input_modalities"] = modalities;
        }
        fs::write(
            home.join("fixture-models.json"),
            json!({"models":[model]}).to_string(),
        )
        .unwrap();
        fs::write(
            home.join("config.toml"),
            "model_catalog_json = 'fixture-models.json'\n",
        )
        .unwrap();
        let mut args = json!({
            "project_id":project, "role":{"key":"worker","title":"Worker"}, "client":"codex",
            "account_id":account["id"], "cwd":{"kind":"project"}, "control":{"set":"worker"},
        });
        if let Some(selected) = selected {
            args["model"] = json!(selected);
            args["effort"] = json!("high");
        }
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let launch = ok(&response).clone();
        let terminal = launch["terminal"].clone();
        let (pid, session) = launches.recv_timeout(BOUND).unwrap();
        let host = ProcessStamp { pid, start: 1 };
        let terminal_id = terminal["id"].as_str().unwrap();
        let service = core.service();
        assert!(
            service
                .pty
                .test_set_prompt_codex_host(terminal_id, Recorded::Native(host))
        );
        let payload = json!({"session_id":session,"source":"startup"});
        let report: ReportArgs = serde_json::from_value(json!({
            "terminal_id":terminal["id"], "generation":terminal["generation"], "source":"codex_hook",
            "event":"SessionStart", "payload":payload, "payload_bytes":payload.to_string().len(),
            "truncated":false,"host":{"pid":pid,"start":host.start},
        })).unwrap();
        assert!(matches!(
            service.pty.adapter_report(&service, &report, Some(host)),
            ReportOutcome::Accepted
        ));

        if working {
            let folder = home.join("sessions/2026/12/31");
            fs::create_dir_all(&folder).unwrap();
            let meta =
                json!({"type":"session_meta","payload":{"id":session,"model_provider":"openai"}});
            let running = json!({"timestamp":crate::supervisor::timestamp(now()),"type":"event_msg",
                "payload":{"type":"task_started","turn_id":"fixture-turn"}});
            fs::write(
                folder.join(format!("rollout-2026-12-31T00-00-00-{session}.jsonl")),
                format!("{meta}\n{running}\n"),
            )
            .unwrap();
        }
        let expected = if working { "running" } else { "waiting_input" };
        tokio::time::timeout(BOUND, async {
            loop {
                let response = owner.req("terminal.list", json!({})).await;
                let tabs = ok(&response)["terminals"].as_array().unwrap();
                if tabs
                    .iter()
                    .any(|tab| tab["id"] == terminal["id"] && tab["agent"]["state"] == expected)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Codex tab did not show {expected}"));
        let attached = call(
            owner,
            "terminal.attach",
            json!({"terminal_id":terminal["id"],"mode":"control"}),
        )
        .await;
        let stream = ok(&attached)["stream"].clone();
        Self {
            launch,
            terminal,
            project,
            stream,
            writes,
            root: core.root.path().join("team"),
            home,
            pid,
            session,
        }
    }

    fn begin(&self, files: Value) -> Value {
        json!({"action":"begin","project_id":self.project,"terminal_id":self.terminal["id"],
            "expect_generation":self.terminal["generation"],"surface":"terminal","files":files})
    }

    async fn draft(&self, owner: &mut Client, text: &[u8]) {
        let reply = call(
            owner,
            "terminal.input",
            json!({"stream":self.stream,
            "expect_generation":self.terminal["generation"],"data":STANDARD.encode(text)}),
        )
        .await;
        assert_eq!(ok(&reply)["written"], text.len());
        assert_eq!(self.writes.recv_timeout(BOUND).unwrap(), text);
    }

    fn insert(&self, upload: &Value, explicit: bool, path_only: bool) -> Value {
        json!({"action":"insert","upload_id":upload,"index":0,"stream":self.stream,
            "expect_generation":self.terminal["generation"],"explicit":explicit,"path_only":path_only})
    }

    fn expect_paste(&self, reply: &Value, receipt: &Value, path_only: bool) {
        let path = receipt["path"].as_str().unwrap().replace('\'', "'\\''");
        let quoted = format!("'{path}'");
        let text = if path_only {
            format!("`{quoted}`")
        } else {
            quoted
        };
        let expected = format!("\x1b[200~{text}\x1b[201~ ");
        assert_eq!(ok(reply)["written"], expected.len());
        let actual = self.writes.recv_timeout(BOUND).unwrap();
        assert_eq!(actual, expected.as_bytes());
        assert!(!actual.contains(&b'\r') && !actual.contains(&b'\n'));
        self.no_input();
    }

    fn no_input(&self) {
        assert!(matches!(
            self.writes.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }
}

fn refused(response: &Value, expected: &str) {
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(
        response["error"]["details"]["reason"], expected,
        "{response}"
    );
}

async fn stage(owner: &mut Client, tab: &Tab, name: &str, bytes: &[u8]) -> Value {
    stage_upload(
        owner,
        tab.begin(json!([{"name":name,"size":bytes.len()}])),
        bytes,
    )
    .await
}

async fn stage_upload(owner: &mut Client, begin: Value, bytes: &[u8]) -> Value {
    let started = call(owner, OP, begin).await;
    let upload = ok(&started)["upload_id"].clone();
    let part = call(
        owner,
        OP,
        json!({"action":"part","upload_id":upload,
        "index":0,"offset":0,"data":STANDARD.encode(bytes)}),
    )
    .await;
    assert_eq!(ok(&part)["next_offset"], bytes.len());
    upload
}

async fn finish(owner: &mut Client, upload: &Value) -> Value {
    call(
        owner,
        OP,
        json!({"action":"finish","upload_id":upload,"index":0}),
    )
    .await
}

async fn native_image(working: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, Some(json!(["text", "image"])), working).await;
    tab.draft(&mut owner, b"unsent draft").await;
    let invalid = call(
        &mut owner,
        OP,
        tab.begin(json!([{"name":"фото '\"\n.png","size":PNG.len()}])),
    )
    .await;
    refused(&invalid, "attachment_name");
    let upload = stage(&mut owner, &tab, "фото '\"_.png", PNG).await;
    tab.no_input();
    let sealed = finish(&mut owner, &upload).await;
    let receipt = ok(&sealed);
    assert_eq!(receipt["name"], "фото '\"_.png");
    assert_eq!(receipt["media_type"], "image/png");
    let path = Path::new(receipt["path"].as_str().unwrap());
    let root = core
        .service()
        .platform
        .paths
        .canonicalize(&tab.root)
        .unwrap();
    assert!(path.starts_with(root.as_path().join(".adehq/attachments")));
    assert_eq!(fs::read(path).unwrap(), PNG);
    assert_eq!(ok(&finish(&mut owner, &upload).await), receipt);
    tab.no_input();
    let inserted = call(&mut owner, OP, tab.insert(&upload, false, false)).await;
    tab.expect_paste(&inserted, receipt, false);
    let repeat = call(&mut owner, OP, tab.insert(&upload, true, false)).await;
    refused(&repeat, "attachment_uncertain");
    tab.no_input();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_codex_draft_gets_the_image_in_one_paste() {
    native_image(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_working_codex_draft_gets_the_image_in_one_paste() {
    native_image(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_code_draft_gets_a_raw_photo_path_or_a_fenced_literal_path() {
    let core = Core::start_with_claude_managed_settings(account_plan::SAFE_CLAUDE_MANAGED_SETTINGS);
    drop(core.owner().await);
    let folder = "Claude's project";
    git_for_project(&core, folder, None);
    let project = core.project(folder);
    let mut owner = window(&core).await;
    let account = core.account(&mut owner).await;
    let (written, writes) = mpsc::channel();
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.357 (Claude Code)\n").unwrap();
                return;
            }
            if args == ["auth", "status"] {
                let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                let status =
                    json!({"authMethod":"claude.ai","configDirectory":home.map(PathBuf::from)});
                ctx.write_out(status.to_string().as_bytes()).unwrap();
                return;
            }
            if claude_answers::asked(&args) {
                claude_answers::answer(&ctx);
                return;
            }
            loop {
                match ctx.next_event(true, BOUND) {
                    Ok(Event::Input(bytes)) => {
                        if written.send(bytes).is_err() {
                            return;
                        }
                    }
                    Ok(Event::Tick | Event::Resize(_)) => {}
                    _ => return,
                }
            }
        }),
    );

    let started = owner
        .mutation(
            "agent.start",
            json!({"project_id":project,"role":{"key":"worker","title":"Worker"},
                "client":"claude_code","account_id":account,"cwd":{"kind":"project"},
                "control":{"set":"worker"}}),
            Uuid::now_v7(),
        )
        .await;
    let launch = ok(&started).clone();
    let terminal = launch["terminal"].clone();
    let session = terminal["agent"]["session"]["id"].as_str().unwrap();
    let startup = report(&launch, session, &core.root.path().join("session.jsonl"));
    let report: ReportArgs = serde_json::from_value(startup["args"].clone()).unwrap();
    let service = core.service();
    assert!(matches!(
        service.pty.adapter_report(&service, &report, None),
        ReportOutcome::Accepted
    ));
    let attached = call(
        &mut owner,
        "terminal.attach",
        json!({"terminal_id":terminal["id"],"mode":"control"}),
    )
    .await;
    let tab = Tab {
        stream: ok(&attached)["stream"].clone(),
        pid: u32::try_from(terminal["process"]["pid"].as_u64().unwrap()).unwrap(),
        session: session.to_owned(),
        home: core.root.path().join("account"),
        root: core.root.path().join(folder),
        terminal,
        launch,
        project,
        writes,
    };

    tab.draft(&mut owner, b"already typed").await;
    for path_only in [false, true] {
        // Each upload receipt is single-use. Both modes receive the same photo bytes.
        let upload = stage(&mut owner, &tab, "photo.png", PNG).await;
        let sealed = finish(&mut owner, &upload).await;
        let receipt = ok(&sealed);
        assert_eq!(receipt["media_type"], "image/png");
        let path = receipt["path"].as_str().unwrap();
        assert!(path.contains(folder), "{path}");
        assert_eq!(fs::read(path).unwrap(), PNG);
        tab.no_input();

        let inserted = call(&mut owner, OP, tab.insert(&upload, path_only, path_only)).await;
        if path_only {
            tab.expect_paste(&inserted, receipt, true);
        } else {
            let expected = format!("\x1b[200~{path}\x1b[201~ ");
            assert_eq!(ok(&inserted)["written"], expected.len());
            assert_eq!(tab.writes.recv_timeout(BOUND).unwrap(), expected.as_bytes());
            tab.no_input();
        }
        let listed = call(
            &mut owner,
            "terminal.list",
            json!({"project_id":tab.project}),
        )
        .await;
        let current = &ok(&listed)["terminals"][0];
        assert_eq!(current["id"], tab.terminal["id"]);
        assert_eq!(current["unsent_line"], true);
        tab.no_input();
    }
}

mod hand_started {
    use ade_platform::{
        Delivery, ForegroundClient, ForegroundSession, LaunchSpec, PtyChild, PtyControl, PtyInput,
        PtyOutput, PtySize, PtySystem, StopReport, TerminalState,
    };

    use super::*;

    struct HandStartedPty {
        delegate: Arc<dyn PtySystem>,
        foreground: Arc<Mutex<ForegroundClient>>,
        written: mpsc::Sender<usize>,
    }

    impl PtySystem for HandStartedPty {
        fn has_cgroup_containment(&self) -> bool {
            self.delegate.has_cgroup_containment()
        }

        fn spawn(
            &self,
            spec: &LaunchSpec,
            size: PtySize,
            output: Arc<dyn PtyOutput>,
        ) -> Result<PtyChild, PlatformError> {
            let child = self.delegate.spawn(spec, size, output)?;
            Ok(PtyChild {
                control: Box::new(HandStartedControl {
                    delegate: child.control,
                    foreground: self.foreground.clone(),
                    cwd: spec.cwd.clone(),
                }),
                input: Box::new(RecordingInput {
                    delegate: child.input,
                    written: self.written.clone(),
                }),
                tree: child.tree,
            })
        }
    }

    struct HandStartedControl {
        delegate: Box<dyn PtyControl>,
        foreground: Arc<Mutex<ForegroundClient>>,
        cwd: PathBuf,
    }

    impl PtyControl for HandStartedControl {
        fn foreground_session(&self) -> Option<ForegroundSession> {
            let client = *self.foreground.lock().unwrap();
            Some(ForegroundSession {
                client,
                pid: match client {
                    ForegroundClient::ClaudeCode => 101,
                    ForegroundClient::Codex => 102,
                },
                started_ms: 0,
                cwd: self.cwd.clone(),
                home: None,
            })
        }

        fn resize(&self, size: PtySize) -> Result<(), PlatformError> {
            self.delegate.resize(size)
        }

        fn size(&self) -> PtySize {
            self.delegate.size()
        }

        fn interrupt_foreground(&self) -> Result<Delivery, PlatformError> {
            self.delegate.interrupt_foreground()
        }

        fn close(&self, grace: Duration) -> Result<StopReport, PlatformError> {
            self.delegate.close(grace)
        }

        fn detach_output(&self) {
            self.delegate.detach_output();
        }

        fn state(&self) -> TerminalState {
            self.delegate.state()
        }
    }

    struct RecordingInput {
        delegate: Box<dyn PtyInput>,
        written: mpsc::Sender<usize>,
    }

    impl PtyInput for RecordingInput {
        fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError> {
            let written = self.delegate.write(bytes, wait)?;
            let _ = self.written.send(written);
            Ok(written)
        }
    }

    async fn observe(owner: &mut Client, terminal: &Value, client: &str) {
        tokio::time::timeout(BOUND, async {
            loop {
                let listed = call(owner, "terminal.list", json!({})).await;
                let current = &ok(&listed)["terminals"][0];
                if current["hand_session"]["client"] == client {
                    assert_eq!(current["id"], terminal["id"]);
                    assert_eq!(current["generation"], terminal["generation"]);
                    assert!(current["agent"].is_null());
                    assert!(current["hand_session"]["session_id"].is_null());
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("shell did not observe {client} in the foreground"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_upload_refuses_a_different_foreground_client_in_the_same_shell() {
        let mut core = Core::start(FakeContainment::Cgroup);
        drop(core.owner().await);
        assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
        core.thread.take().unwrap().join().unwrap().unwrap();

        let bin = core.root.path().canonicalize().unwrap().join("bin");
        let bash = bin.join("bash");
        fs::write(&bash, "fixture shell executable").unwrap();
        core.machine.register_program(
            bash,
            Arc::new(|ctx, _| {
                while matches!(
                    ctx.next_event(true, BOUND),
                    Ok(Event::Tick | Event::Resize(_) | Event::Input(_))
                ) {}
            }),
        );
        let foreground = Arc::new(Mutex::new(ForegroundClient::ClaudeCode));
        let (written, writes) = mpsc::channel();
        let mut platform = core.machine.another_instance();
        platform.pty = Arc::new(HandStartedPty {
            delegate: platform.pty,
            foreground: foreground.clone(),
            written,
        });
        let (service, thread) = Core::serve(platform, &bin, None, false, None);
        core.service = service;
        core.thread = Some(thread);
        drop(core.owner().await);
        git(&core, None);
        let project = core.project("team");
        let mut owner = window(&core).await;
        let created = owner
            .mutation(
                "terminal.create",
                json!({"cwd":{"kind":"project","project_id":project}}),
                Uuid::now_v7(),
            )
            .await;
        let terminal = &ok(&created)["terminal"];
        let attached = call(
            &mut owner,
            "terminal.attach",
            json!({"terminal_id":terminal["id"],"mode":"control"}),
        )
        .await;
        let stream = &ok(&attached)["stream"];

        let mut outcomes = Vec::new();
        for (from, to, next) in [
            ("claude_code", "codex", ForegroundClient::Codex),
            ("codex", "claude_code", ForegroundClient::ClaudeCode),
        ] {
            observe(&mut owner, terminal, from).await;
            let note = b"draft attachment";
            let upload = stage_upload(
                &mut owner,
                json!({"action":"begin","project_id":project,"terminal_id":terminal["id"],
                    "expect_generation":terminal["generation"],"surface":"terminal",
                    "files":[{"name":"note.txt","size":note.len()}]}),
                note,
            )
            .await;
            ok(&finish(&mut owner, &upload).await);
            assert_eq!(writes.try_iter().sum::<usize>(), 0);
            *foreground.lock().unwrap() = next;
            observe(&mut owner, terminal, to).await;
            let reply = call(
                &mut owner,
                OP,
                json!({"action":"insert","upload_id":upload,"index":0,"stream":stream,
                    "expect_generation":terminal["generation"],"explicit":true,"path_only":false}),
            )
            .await;
            outcomes.push((
                from,
                to,
                reply["ok"].clone(),
                reply["error"]["details"]["reason"].clone(),
                writes.try_iter().sum::<usize>(),
            ));
        }
        assert_eq!(
            outcomes,
            [
                (
                    "claude_code",
                    "codex",
                    json!(false),
                    json!("attachment_generation"),
                    0
                ),
                (
                    "codex",
                    "claude_code",
                    json!(false),
                    json!("attachment_generation"),
                    0
                ),
            ],
            "both client changes must refuse the previous client's attachment without writing input"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_text_only_model_gets_only_an_explicit_path() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, Some(json!(["text"])), false).await;
    let upload = stage(&mut owner, &tab, "photo.png", PNG).await;
    let sealed = finish(&mut owner, &upload).await;
    let denied = call(&mut owner, OP, tab.insert(&upload, false, false)).await;
    refused(&denied, "attachment_image_unsupported");
    tab.no_input();
    let literal = call(&mut owner, OP, tab.insert(&upload, true, true)).await;
    tab.expect_paste(&literal, ok(&sealed), true);
}

async fn unknown_model_image(named: bool, subfolder: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start_with_model(&core, &mut owner, None, false, named.then_some(MODEL)).await;
    if subfolder {
        let path = tab.root.join("src");
        fs::create_dir_all(&path).unwrap();
        let cwd = core.service().platform.paths.canonicalize(&path).unwrap();
        core.db()
            .execute(
                "UPDATE terminals SET cwd = ?1, cwd_canonical = ?1 WHERE id = ?2",
                params![cwd.as_str(), tab.terminal["id"].as_str().unwrap()],
            )
            .unwrap();
    }
    if named {
        fs::write(
            tab.home.join("fixture-models.json"),
            json!({"models":[{"slug":"another-fixture-model","visibility":"list",
                "input_modalities":["text","image"]}]})
            .to_string(),
        )
        .unwrap();
    }
    let upload = stage(&mut owner, &tab, "photo.png", PNG).await;
    let sealed = finish(&mut owner, &upload).await;
    let inserted = call(&mut owner, OP, tab.insert(&upload, false, false)).await;
    tab.expect_paste(&inserted, ok(&sealed), false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_default_codex_tab_accepts_a_photo_without_a_named_model() {
    unknown_model_image(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlisted_model_accepts_the_photo_in_the_draft() {
    unknown_model_image(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_tab_in_a_subfolder_accepts_a_photo_without_a_catalogue_answer() {
    unknown_model_image(true, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permission_question_during_the_device_fence_wait_prevents_the_paste() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, None, false).await;
    let upload = stage(&mut owner, &tab, "note.txt", b"read this note").await;
    ok(&finish(&mut owner, &upload).await);
    let service = core.service();
    let gate = crate::pty::tests_hook::park_at(
        "attachment before fence",
        tab.terminal["id"].as_str().unwrap(),
    );
    let args = tab.insert(&upload, false, false);
    let inserting = tokio::spawn(async move { call(&mut owner, OP, args).await });
    tokio::time::timeout(BOUND, gate.arrived()).await.unwrap();
    let payload = json!({"session_id":tab.session});
    let report: ReportArgs = serde_json::from_value(json!({
        "terminal_id":tab.terminal["id"],"generation":tab.terminal["generation"],
        "source":"codex_hook","event":"PermissionRequest","payload":payload,
        "payload_bytes":payload.to_string().len(),"truncated":false,
        "host":{"pid":tab.pid,"start":1},
    }))
    .unwrap();
    let outcome = service.pty.adapter_report(
        &service,
        &report,
        Some(ProcessStamp {
            pid: tab.pid,
            start: 1,
        }),
    );
    gate.open();
    assert!(matches!(outcome, ReportOutcome::Accepted));
    let reply = inserting.await.unwrap();
    refused(&reply, "attachment_draft");
    tab.no_input();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_enter_the_same_receipt_needs_a_fresh_insert_press() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, None, false).await;
    tab.draft(&mut owner, b"first draft").await;
    let upload = stage(&mut owner, &tab, "note.txt", b"read this note").await;
    tab.draft(&mut owner, b"\r").await;
    tab.draft(&mut owner, b"new draft").await;
    let receipt = finish(&mut owner, &upload).await;
    let automatic = call(&mut owner, OP, tab.insert(&upload, false, false)).await;
    refused(&automatic, "attachment_draft");
    tab.no_input();
    let manual = call(&mut owner, OP, tab.insert(&upload, true, false)).await;
    tab.expect_paste(&manual, ok(&receipt), false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_finishes_while_publish_is_in_git_and_the_file_stays_unpublished() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut stopper = core.owner().await;
    let (entered, parked) = mpsc::channel();
    let release = Arc::new(AtomicBool::new(false));
    git(
        &core,
        Some(GitPause {
            entered,
            release: release.clone(),
        }),
    );
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, None, false).await;
    let upload = stage(&mut owner, &tab, "note.txt", b"keep private").await;
    let finishing = tokio::spawn(async move { finish(&mut owner, &upload).await });
    parked
        .recv_timeout(BOUND)
        .expect("finish is held in the Git ignore check");
    let stopping = stopper.mutation("agent.stop", stop(&tab.launch), Uuid::now_v7());
    tokio::pin!(stopping);
    tokio::pin!(finishing);
    tokio::select! {
        biased;
        reply = &mut stopping => { ok(&reply); }
        _ = &mut finishing => panic!("finish replied while Git was held and stop was pending"),
    }
    release.store(true, Ordering::Release);
    let stale = finishing.await.unwrap();
    refused(&stale, "attachment_generation");
    assert_eq!(
        fs::read_dir(tab.root.join(".adehq/attachments"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_peer_cannot_upload_attachments() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, None, false).await;
    let (mut peer, welcome) = core
        .hello(tab.pid, None, &[FEATURES, &["attachments"]].concat())
        .await;
    assert_eq!(welcome["principal"]["kind"], "role");
    assert!(
        !welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("attachments"))
    );
    let args = tab.begin(json!([{"name":"note.txt","size":1}]));
    reason(&peer.req(OP, args).await, "capability_required");
    assert!(!tab.root.join(".adehq/attachments").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cli_approval_session_cannot_upload_attachments() {
    use sha2::{Digest, Sha256};

    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, None, false).await;
    let proof = "c2Vzc2lvbg==";
    let digest = Sha256::digest(proof.as_bytes());
    core.db()
        .execute(
            "INSERT INTO control_sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                "fixture-cli",
                tab.project,
                "lead",
                digest.as_slice(),
                now(),
                now() + 60_000
            ],
        )
        .unwrap();
    let (mut cli, welcome) = core
        .hello(
            core.owner_pid,
            Some(json!({"scheme":"cli-approval","proof":proof})),
            &[FEATURES, &["attachments"]].concat(),
        )
        .await;
    assert_eq!(welcome["principal"]["kind"], "cli");
    assert!(
        !welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("attachments"))
    );
    let args = tab.begin(json!([{"name":"note.txt","size":1}]));
    reason(&cli.req(OP, args).await, "owner_only");
    assert!(!tab.root.join(".adehq/attachments").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn limits_and_offsets_are_enforced_before_publication_and_cancel_discards_the_part() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, None, false).await;
    let mib = 1024 * 1024;
    let too_many = call(
        &mut owner,
        OP,
        tab.begin(json!(vec![json!({"name":"note.txt","size":1}); 9])),
    )
    .await;
    assert_eq!(too_many["ok"], false, "{too_many}");
    assert_eq!(too_many["error"]["code"], "invalid_argument", "{too_many}");
    assert_eq!(
        too_many["error"]["details"]["pointer"], "/args",
        "{too_many}"
    );
    let oversized = call(
        &mut owner,
        OP,
        tab.begin(json!([{"name":"note.txt","size":32*mib+1}])),
    )
    .await;
    assert_eq!(oversized["ok"], false, "{oversized}");
    assert_eq!(
        oversized["error"]["code"], "invalid_argument",
        "{oversized}"
    );
    let total = tab.begin(json!(vec![json!({"name":"note.txt","size":32*mib}); 3]));
    refused(&call(&mut owner, OP, total).await, "attachment_total_size");
    let too_big = call(
        &mut owner,
        OP,
        tab.begin(json!([{"name":"photo.png","size":10*mib+1}])),
    )
    .await;
    let too_big = &ok(&too_big)["upload_id"];
    let part = call(
        &mut owner,
        OP,
        json!({"action":"part","upload_id":too_big,
        "index":0,"offset":0,"data":STANDARD.encode(PNG)}),
    )
    .await;
    refused(&part, "attachment_photo_size");

    let started = call(
        &mut owner,
        OP,
        tab.begin(json!([{"name":"note.txt","size":4}])),
    )
    .await;
    let upload = &ok(&started)["upload_id"];
    let part = |offset: u64, bytes: &[u8]| {
        json!({"action":"part","upload_id":upload,
        "index":0,"offset":offset,"data":STANDARD.encode(bytes)})
    };
    refused(
        &call(&mut owner, OP, part(1, b"a")).await,
        "attachment_offset",
    );
    assert_eq!(
        ok(&call(&mut owner, OP, part(0, b"ab")).await)["next_offset"],
        2
    );
    refused(
        &call(&mut owner, OP, part(1, b"a")).await,
        "attachment_offset",
    );
    refused(
        &call(&mut owner, OP, part(2, b"abc")).await,
        "attachment_offset",
    );
    refused(&finish(&mut owner, upload).await, "attachment_size");
    let folder = tab.root.join(".adehq/attachments");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    ok(&call(
        &mut owner,
        OP,
        json!({"action":"cancel","upload_id":upload,"index":0}),
    )
    .await);
    refused(&finish(&mut owner, upload).await, "attachment_expired");
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    tab.no_input();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoking_a_paired_phone_discards_its_unfinished_upload() {
    use std::net::TcpStream;
    use tungstenite::{
        Message, WebSocket, client,
        client::IntoClientRequest,
        http::{HeaderValue, header},
    };

    fn reply(socket: &mut WebSocket<TcpStream>, frame: &Value) -> Value {
        socket
            .send(Message::Text(frame.to_string().into()))
            .unwrap();
        serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap()
    }

    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    git(&core, None);
    let mut owner = window(&core).await;
    let tab = Tab::start(&core, &mut owner, None, false).await;
    owner.keep_events();
    let address = owner.listen_on_lan().await;
    let code = ok(&owner.req("lan.pairing_code", json!({})).await)["code"].clone();

    let connect = |auth: Value| {
        let transport = TcpStream::connect_timeout(&address, BOUND).unwrap();
        transport.set_read_timeout(Some(BOUND)).unwrap();
        transport.set_write_timeout(Some(BOUND)).unwrap();
        let mut request = format!("ws://{address}/core")
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_str(&format!("http://{address}")).unwrap(),
        );
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_static("ade-core.1"),
        );
        let (mut socket, _) = client(request, transport).unwrap();
        let welcome = reply(
            &mut socket,
            &json!({"t":"hello","protocol":{"versions":[1]},
            "client":{"name":"phone-fixture","version":"1"},"features":["agents","attachments"],"auth":auth}),
        );
        (socket, welcome)
    };
    let (mut pairing, welcome) = connect(json!({"scheme":"phone-pairing"}));
    assert_eq!(welcome["principal"]["kind"], "pairing");
    let paired = reply(
        &mut pairing,
        &json!({"t":"req","id":1,"op":"device.pair","args":{"code":code,"name":"Fixture phone"}}),
    );
    let proof = &ok(&paired)["token"];
    let (mut phone, welcome) = connect(json!({"scheme":"phone-session","proof":proof}));
    assert_eq!(welcome["principal"]["kind"], "phone");
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("attachments"))
    );
    let put = |phone: &mut WebSocket<TcpStream>, id, args| {
        reply(phone, &json!({"t":"req","id":id,"op":OP,"args":args}))
    };
    let start = put(
        &mut phone,
        1,
        tab.begin(json!([{"name":"note.txt","size":4}])),
    );
    let upload = &ok(&start)["upload_id"];
    let part = put(
        &mut phone,
        2,
        json!({"action":"part","upload_id":upload,"index":0,
        "offset":0,"data":STANDARD.encode(b"ab")}),
    );
    assert_eq!(ok(&part)["next_offset"], 2);

    let folder = tab.root.join(".adehq/attachments");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);

    let devices = owner.req("device.list", json!({})).await;
    let device = &ok(&devices)["devices"][0]["id"];
    ok(&owner
        .req("device.revoke", json!({"device_id":device}))
        .await);
    let bye = phone.read().unwrap();
    let bye: Value = serde_json::from_str(bye.to_text().unwrap()).unwrap();
    assert_eq!(bye["t"], "bye");
    assert_eq!(bye["code"], "capability_revoked");
    assert!(phone.read().unwrap().is_close());
    tokio::time::timeout(BOUND, async {
        while fs::read_dir(&folder).unwrap().count() != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("revocation drops the staged file");
    tab.no_input();
}
