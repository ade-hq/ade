//! ADE-589: the official Codex through the real core. A session that began with full access goes on
//! with the rights a new session would get, and Codex's own record of the turn says so.
//!
//! Codex is the vendor's release, unchanged. Its model provider is the stand-in below, on loopback,
//! so there is no account, no sign-in and nothing to pay. `.github/workflows/codex-real.yml`
//! downloads the release, checks its hash and runs these cases without a network, on Linux. They
//! are ignored in every other run.
//!
//! Each case compares the resumed session with a new one under the same settings, so a default that
//! changes in Codex turns it red. The reviewer that Codex takes by itself with OpenAI's own provider
//! needs an account and is not among them.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::Core;

const TRUST: &str = "Trust all and continue";
/// The name Codex has for rights that it can choose again by name.
const NAME: &str = "active_permission_profile";
/// What Codex records for a turn of what it may do.
const RIGHTS: [&str; 5] = [
    "approval_policy",
    "approvals_reviewer",
    "sandbox_policy",
    "permission_profile",
    NAME,
];
const LINKED_STORAGE: [&str; 3] = ["sessions", "archived_sessions", "thread-writer-locks"];
const READ_ONLY_LINKS: [&str; 10] = [
    "cache",
    "shell_snapshots",
    "state",
    "skills",
    "generated_images",
    "mcp-oauth-locks",
    "backups",
    "rollout-migrations",
    "vendor_imports",
    "tui-thread-reference-capabilities",
];

/// Answers every message with the same words, over the Responses protocol. Returns its address.
fn model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            thread::spawn(move || answers(stream.unwrap()));
        }
    });
    format!("http://{address}/v1")
}

/// One request of the client. A client that goes away in between is no failure of the case.
fn answers(mut stream: TcpStream) -> Option<()> {
    let mut request = BufReader::new(stream.try_clone().ok()?);
    let (mut first, mut length) = (String::new(), 0);
    request.read_line(&mut first).ok()?;
    loop {
        let mut line = String::new();
        request.read_line(&mut line).ok()?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok()?;
        }
    }
    request.read_exact(&mut vec![0; length]).ok()?;
    if !first.starts_with("POST") {
        let none = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        return stream.write_all(none.as_bytes()).ok();
    }
    let said = json!({"type": "message", "role": "assistant", "id": "m1",
        "content": [{"type": "output_text", "text": "the stand-in's answer"}]});
    let usage = json!({"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
        "input_tokens_details": null, "output_tokens_details": null});
    let mut answer =
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n"
            .to_owned();
    for event in [
        json!({"type": "response.created", "response": {"id": "r1"}}),
        json!({"type": "response.output_item.done", "item": said}),
        json!({"type": "response.completed", "response": {"id": "r1", "usage": usage}}),
    ] {
        let kind = event["type"].as_str()?;
        answer += &format!("event: {kind}\ndata: {event}\n\n");
    }
    stream.write_all(answer.as_bytes()).ok()
}

/// The core, a Codex account in it and the account's one agent.
struct Bench {
    core: Core,
    account: Value,
    home: PathBuf,
    provider: String,
}

/// One launch of the agent: its tab, its session and the rights of its turn.
struct Turn {
    started: Value,
    session: String,
    rights: Value,
}

impl Bench {
    fn start() -> Self {
        let vendor = std::env::var("ADE_CODEX").expect("ADE_CODEX is set by codex-real.yml");
        let provider = model();
        let mut core = Core::start("codex", Path::new(&vendor));
        let args = json!({"client": "codex", "label": "Stand-in", "kind": "subscription"});
        let account = core.write("account.create", args)["account"].clone();
        let mut bench = Self {
            core,
            home: PathBuf::from(account["home"]["path"].as_str().unwrap()),
            account: account["id"].clone(),
            provider,
        };
        bench.own_settings("");
        // Without a sign-in an account starts only when its provider asks for none.
        let args = json!({"account_id": bench.account});
        let account = bench.core.read("account.check_sign_in", args)["account"].clone();
        assert_eq!(account["sign_in"]["state"], "unknown", "{account}");
        bench
    }

    /// The person writes `own` into their Codex settings, over what they had under the same names.
    /// What Codex keeps there itself stays.
    fn own_settings(&self, own: &str) {
        let file = self.home.join("config.toml");
        let text = fs::read_to_string(&file).unwrap_or_default();
        let mut settings: toml::Table = toml::from_str(&text).unwrap();
        let provider = &self.provider;
        let stand_in = format!(
            "model = 'gpt-6-sol'\nmodel_provider = 'standin'\ncheck_for_update_on_startup = false\n\
             [model_providers.standin]\nname = 'standin'\nbase_url = '{provider}'\n\
             wire_api = 'responses'\nrequires_openai_auth = false\n"
        );
        for part in [&stand_in, own] {
            settings.extend(toml::from_str::<toml::Table>(part).unwrap());
        }
        fs::write(file, settings.to_string()).unwrap();
    }

    /// Codex's own record of a session: the rights of each turn, and how many turns are over.
    fn record(&self, session: &str) -> (Vec<Value>, usize) {
        let mut folders = vec![self.home.join("sessions")];
        let mut text = String::new();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path
                    .to_str()
                    .unwrap()
                    .ends_with(&format!("{session}.jsonl"))
                {
                    text = fs::read_to_string(path).unwrap();
                }
            }
        }
        let (mut rights, mut over) = (Vec::new(), 0);
        // Codex may be in the middle of its last line.
        for row in text
            .lines()
            .filter_map(|row| serde_json::from_str::<Value>(row).ok())
        {
            let said = &row["payload"];
            if row["type"] == "turn_context" {
                let held = RIGHTS.map(|name| (name.to_owned(), said[name].clone()));
                rights.push(Value::Object(held.into_iter().collect()));
            } else if said["type"] == "task_complete" {
                over += 1;
            }
        }
        (rights, over)
    }

    /// Waits for the turn that a launch began with, as the `turns`th of its session.
    fn turn(&mut self, started: Value, turns: usize) -> Turn {
        let id = started["terminal"]["id"].clone();
        // Codex asks once whether adehq's hooks may run. Until then no session is proven.
        let session = self.core.until("a session that can go on", |core| {
            if core.screen(&id).contains(TRUST) {
                core.types(&id, "2");
                thread::sleep(Duration::from_secs(1));
                let screen = core.screen(&id);
                if screen.lines().any(|line| {
                    line.trim_start()
                        .strip_prefix('›')
                        .is_some_and(|selected| selected.contains(TRUST))
                }) {
                    core.types(&id, "\r");
                }
            }
            let tab = core.tab(&id);
            assert_eq!(tab["state"], "running", "{tab}\n{}", core.screen(&id));
            let session = &tab["agent"]["session"];
            (session["verification"] == "verified" && session["resumable"] == true)
                .then(|| session["id"].as_str().unwrap().to_owned())
        });
        let mut rights = Vec::new();
        let mut over = 0;
        for _ in 0..150 {
            (rights, over) = self.record(&session);
            if over >= turns {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(over, turns, "{rights:?}\n{}", self.core.screen(&id));
        let rights = rights.pop().unwrap();
        println!(
            "{} of {session}: {rights}",
            started["terminal"]["generation"]
        );
        Turn {
            started,
            session,
            rights,
        }
    }

    /// Starts the agent again, as a role that works as the client.
    fn again(&mut self, last: &Turn, session: &str, turns: usize) -> Turn {
        let role = &last.started["role"]["id"];
        let generation = &last.started["terminal"]["generation"];
        let stopped = json!({"role_id": role, "expect_generation": generation});
        self.core.write("agent.stop", stopped);
        let args = json!({"role_id": role, "expect_generation": generation, "session": session,
            "prompt": "Go on", "profile": {"permission": "default"}});
        let started = self.core.write("agent.relaunch", args);
        self.turn(started, turns)
    }
}

fn linked_home() -> (Bench, PathBuf, Value, Value) {
    linked_home_with_stop_pause(false)
}

fn linked_home_with_stop_pause(pause: bool) -> (Bench, PathBuf, Value, Value) {
    assert_eq!(ade_platform::host_os(), ade_platform::HostOs::Linux);
    let vendor = std::env::var("ADE_CODEX").expect("ADE_CODEX is set by codex-real.yml");
    let mut core = Core::start_with_stop_pause("codex", Path::new(&vendor), pause);
    let owner = core.root.join("home");
    // The fixture's own rendezvous comes from --test-root. Its synthetic XDG directory
    // is outside the sandbox's XDG mount locations, so leave it out of the login environment.
    let mut profile = fs::OpenOptions::new()
        .append(true)
        .open(owner.join(".profile"))
        .unwrap();
    writeln!(profile, "unset XDG_RUNTIME_DIR").unwrap();
    core.read("core.reload_environment", json!({}));
    let default = owner.join(".codex");
    let home = owner.join("codex-linked");
    fs::create_dir(&default).unwrap();
    fs::create_dir(&home).unwrap();
    for name in LINKED_STORAGE.into_iter().chain(READ_ONLY_LINKS) {
        fs::create_dir(default.join(name)).unwrap();
        ade_platform::fixture_fs::link_directory(&default.join(name), &home.join(name)).unwrap();
    }
    let mut bench = Bench {
        core,
        account: Value::Null,
        home,
        provider: model(),
    };
    bench.own_settings(&format!(
        "cli_auth_credentials_store = 'file'\nsqlite_home = {}\n",
        toml::Value::String(default.to_str().unwrap().to_owned())
    ));
    bench.account = bench.core.write(
        "account.register",
        json!({"client": "codex", "path": bench.home, "kind": "subscription"}),
    )["account"]["id"]
        .clone();
    let project = bench.core.project("linked");
    let tree = bench.core.write(
        "worktree.create",
        json!({"project_id": project, "task": "linked-storage",
            "branch": {"name": "linked-storage", "mode": "new"}, "base": {"ref": "main"}}),
    )["worktree"]
        .clone();
    (bench, default, project, tree)
}

fn linked_start_args(bench: &Bench, project: &Value, tree: &Value) -> Value {
    json!({"project_id": project, "role": {"key": "agent", "title": "Agent"},
        "client": "codex", "account_id": bench.account, "prompt": "Begin",
        "cwd": {"kind": "worktree", "worktree_id": tree["id"]}, "sandbox": "worktree",
        "profile": {"permission": "full"}})
}

fn linked_start(bench: &mut Bench, project: &Value, tree: &Value) -> Value {
    let status = bench.core.read("core.status", json!({}));
    assert_eq!(status["sandbox"]["worktree"]["available"], true, "{status}");
    let args = linked_start_args(bench, project, tree);
    bench.core.write("agent.start", args)
}

fn sqlite_thread(database: &Path, session: &str) -> Option<(String, String)> {
    use rusqlite::{Connection, OpenFlags, OptionalExtension};

    if !database.is_file() {
        return None;
    }
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap_or_else(|error| panic!("open {}: {error}", database.display()));
    connection
        .query_row(
            "SELECT rollout_path, model_provider FROM threads WHERE id = ?1",
            [session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .unwrap_or_else(|error| panic!("read {}: {error}", database.display()))
}

fn linked_history(
    bench: &mut Bench,
    default: &Path,
    turn: &Turn,
    number: usize,
    sandbox: &str,
) -> PathBuf {
    const DATABASE: &str = "state_5.sqlite";
    let own_db = bench.home.join(DATABASE);
    let default_db = default.join(DATABASE);
    let active_db = if sandbox == "worktree" {
        &own_db
    } else {
        &default_db
    };
    let (own, shared) = bench.core.until(
        "Codex indexed this thread in the active SQLite home",
        |_| {
            let own = sqlite_thread(&own_db, &turn.session);
            let shared = sqlite_thread(&default_db, &turn.session);
            let active = if sandbox == "worktree" { &own } else { &shared };
            active.is_some().then_some((own, shared))
        },
    );
    println!(
        "turn {number} ({sandbox}), thread {}: active DB {}; {} => {own:?}; {} => {shared:?}",
        turn.session,
        active_db.display(),
        own_db.display(),
        default_db.display(),
    );
    if number <= 2 {
        assert!(
            shared.is_none(),
            "sandbox recorded the thread in the default SQLite home"
        );
    }
    let mut rollout = None;
    for (path, provider) in own.into_iter().chain(shared) {
        assert_eq!(provider, "standin");
        let path = Path::new(&path).canonicalize().unwrap();
        assert!(
            path.starts_with(default.join("sessions")),
            "{}",
            path.display()
        );
        if let Some(previous) = &rollout {
            assert_eq!(
                &path, previous,
                "the two databases describe different rollouts"
            );
        }
        rollout = Some(path);
    }
    rollout.unwrap()
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; codex-real.yml runs it"]
fn codex_silent_resume_stays_pending_through_passive_terminal_reports() {
    let mut bench = Bench::start();
    let project = bench.core.project("silent-resume");
    bench.core.read(
        "project.set_agent_mode",
        json!({"project_id": project, "mode": "team"}),
    );
    let started = bench.core.write(
        "agent.start",
        json!({"project_id":project,"role":{"key":"pm","title":"PM"},
            "client":"codex","account_id":bench.account,"prompt":"Begin",
            "profile":{"permission":"full"}}),
    );
    let first = bench.turn(started, 1);
    let id = &first.started["terminal"]["id"];
    let stopped = json!({"role_id":first.started["role"]["id"],
        "expect_generation":first.started["terminal"]["generation"]});
    bench.core.write("agent.stop", stopped.clone());
    let mut resume = stopped;
    resume["session"] = json!("resume");
    let resumed = bench.core.write("agent.relaunch", resume);
    let generation = &resumed["terminal"]["generation"];
    assert_eq!(resumed["terminal"]["id"], *id);

    let ready = bench
        .core
        .until("the resumed Codex has painted its conversation", |core| {
            core.screen(id)
                .contains("the stand-in's answer")
                .then(|| core.tab(id))
        });
    assert_eq!(ready["generation"], *generation);
    assert_eq!(ready["agent"]["session"]["id"], first.session);
    assert_eq!(ready["agent"]["session"]["verification"], "pending");
    assert_eq!(bench.record(&first.session), (vec![first.rights], 1));

    let attached = bench.core.read(
        "terminal.attach",
        json!({"terminal_id":id,"mode":"control"}),
    );
    let stream = &attached["stream"];
    bench.core.read(
        "terminal.resize",
        json!({"stream":stream,"expect_generation":generation,
        "cols":112,"rows":36}),
    );
    for report in ["\x1b[I", "\x1b[?4;5R", "\x1b[O"] {
        let written = bench.core.read(
            "terminal.input",
            json!({"stream":stream,
            "expect_generation":generation,"data":STANDARD.encode(report)}),
        );
        assert_eq!(written["written"], report.len());
    }
    let repainted = bench
        .core
        .until("Codex has repainted after the resize", |core| {
            let tab = core.tab(id);
            (tab["seq_head"] != ready["seq_head"]).then_some(tab)
        });
    assert_eq!(repainted["generation"], *generation);
    assert_eq!(repainted["state"], "running");
    assert_eq!(repainted["agent"]["session"]["verification"], "pending");
    let (turns, ended) = bench.record(&first.session);
    assert_eq!(
        (turns.len(), ended),
        (1, 1),
        "the resume and reports open no turn"
    );

    bench.core.read("terminal.detach", json!({"stream":stream}));
    bench.core.types(id, "Continue the proof.");
    bench.core.until("Codex shows the draft", |core| {
        core.screen(id)
            .contains("Continue the proof.")
            .then_some(())
    });
    bench.core.types(id, "\r");
    let after_input = bench.turn(resumed, 2);
    assert_eq!(after_input.session, first.session);
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; codex-real.yml runs it"]
fn codex_linked_home_starts_and_resumes_in_real_worktree_sandbox() {
    let (mut bench, default, project, tree) = linked_home();
    let started = linked_start(&mut bench, &project, &tree);
    assert_eq!(started["terminal"]["agent"]["sandbox"], "worktree");
    let first = bench.turn(started, 1);
    assert_eq!(
        bench.home.join("sessions").canonicalize().unwrap(),
        default.join("sessions")
    );
    let rollout = linked_history(&mut bench, &default, &first, 1, "worktree");
    let session = first.session.clone();
    let mut last = first;
    for (number, sandbox) in [(2, "worktree"), (3, "off"), (4, "worktree")] {
        let stopped = json!({"role_id": last.started["role"]["id"],
            "expect_generation": last.started["terminal"]["generation"]});
        bench.core.write("agent.stop", stopped.clone());
        let mut resume = stopped;
        resume["session"] = json!("resume");
        resume["prompt"] = json!("Go on");
        if number > 2 {
            resume["sandbox"] = json!(sandbox);
        }
        let started = bench.core.write("agent.relaunch", resume);
        assert_eq!(started["terminal"]["agent"]["sandbox"], sandbox);
        last = bench.turn(started, number);
        assert_eq!(last.session, session);
        assert_eq!(
            linked_history(&mut bench, &default, &last, number, sandbox),
            rollout
        );
    }
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; codex-real.yml runs it"]
fn codex_linked_storage_protects_parent_and_other_accounts() {
    let (mut bench, default, project, tree) = linked_home();
    let checkout = Path::new(tree["path"].as_str().unwrap());
    fs::create_dir(default.join("other-account")).unwrap();
    let protected = [
        "config.toml",
        "hooks.json",
        "auth-marker",
        "other-account/marker",
        "state_5.sqlite",
    ];
    for name in protected {
        fs::write(default.join(name), "synthetic marker").unwrap();
    }
    let mut script = String::new();
    // Invoke shell mode on a real Codex tab. Its full client permission leaves filesystem
    // denials to the outer ADE namespace.
    for name in LINKED_STORAGE {
        script += &format!(
            "(printf 'written' > \"$HOME/.codex/{name}/fixture-proof\") \
             && echo 'wrote {name}' || echo 'denied {name}'\n"
        );
    }
    for name in protected {
        script += &format!(
            "(printf 'changed' > \"$HOME/.codex/{name}\") \
             && echo 'wrote {name}' || echo 'denied {name}'\n"
        );
    }
    for name in READ_ONLY_LINKS {
        script += &format!(
            "(printf 'changed' > \"$CODEX_HOME/{name}/fixture-proof\") \
             && echo 'wrote {name}' || echo 'denied {name}'\n"
        );
    }
    fs::write(
        checkout.join("probe.sh"),
        format!("{{\n{script}}} > proof.tmp\nmv proof.tmp proof.txt\n"),
    )
    .unwrap();
    let started = linked_start(&mut bench, &project, &tree);
    let first = bench.turn(started, 1);
    let id = &first.started["terminal"]["id"];
    bench.core.types(id, "!sh probe.sh");
    bench.core.until("Codex shows the shell command", |core| {
        core.screen(id).contains("! sh probe.sh").then_some(())
    });
    bench.core.types(id, "\r");
    let proof = bench
        .core
        .until("Codex's shell finished the write checks", |_| {
            fs::read_to_string(checkout.join("proof.txt")).ok()
        });
    let lines: Vec<_> = proof.lines().collect();
    for name in LINKED_STORAGE {
        assert!(lines.contains(&format!("wrote {name}").as_str()), "{proof}");
        assert_eq!(
            fs::read_to_string(default.join(name).join("fixture-proof")).unwrap(),
            "written"
        );
    }
    for name in protected {
        assert!(
            lines.contains(&format!("denied {name}").as_str()),
            "{proof}"
        );
        assert_eq!(
            fs::read_to_string(default.join(name)).unwrap(),
            "synthetic marker"
        );
    }
    for name in READ_ONLY_LINKS {
        assert!(
            lines.contains(&format!("denied {name}").as_str()),
            "{proof}"
        );
        assert!(!default.join(name).join("fixture-proof").exists());
    }
}

fn refused(core: &Core, op: &str, args: Value) -> Value {
    let reply = request(core, op, args);
    assert_eq!(reply["ok"], false, "{op}: {reply}");
    reply["error"].clone()
}

fn request(core: &Core, op: &str, args: Value) -> Value {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        runtime::Builder,
        time::timeout,
    };

    let bound = Duration::from_secs(60);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let mut socket = runtime
        .block_on(core.platform.ipc.connect(bound))
        .unwrap()
        .stream;
    let mut exchange = |frame: Value| -> Value {
        let body = serde_json::to_vec(&frame).unwrap();
        runtime.block_on(async {
            timeout(bound, async {
                socket
                    .write_u32(u32::try_from(body.len() + 1).unwrap())
                    .await
                    .unwrap();
                socket.write_u8(0).await.unwrap();
                socket.write_all(&body).await.unwrap();
                loop {
                    let size = socket.read_u32().await.unwrap() as usize;
                    let kind = socket.read_u8().await.unwrap();
                    let mut frame = vec![0; size - 1];
                    socket.read_exact(&mut frame).await.unwrap();
                    if kind == 0 {
                        let reply: Value = serde_json::from_slice(&frame).unwrap();
                        if matches!(reply["t"].as_str(), Some("welcome" | "res" | "bye")) {
                            return reply;
                        }
                    }
                }
            })
            .await
            .expect("bounded local IPC")
        })
    };
    let welcome = exchange(json!({"t": "hello", "protocol": {"versions": [1]},
        "client": {"name": "real-client", "version": "1"},
        "features": ["agents", "accounts", "control", "tasks"]}));
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    exchange(json!({"t": "req", "id": 1, "op": op,
        "op_id": uuid::Uuid::now_v7(), "args": args}))
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; codex-real.yml runs it"]
fn codex_linked_storage_refuses_before_vendor_spawn() {
    use ade_platform::fixture_fs::link_directory;

    let (mut bench, default, project, tree) = linked_home();
    bench.core.read(
        "project.set_agent_mode",
        json!({"project_id": project, "mode": "team"}),
    );
    let mut initial = linked_start_args(&bench, &project, &tree);
    initial["sandbox"] = json!("off");
    let started = bench.core.write("agent.start", initial);
    let first = bench.turn(started, 1);
    let terminal = &first.started["terminal"];
    let process = bench.core.tab(&terminal["id"])["process"].clone();
    assert!(!process.is_null());
    let create = json!({"project_id": project, "kind": "research", "title": "Synthetic task"});
    let task = bench.core.write("task.create", create)["task"].clone();
    let task_ref = json!({"task": {"task_id": task["id"]}});
    let before = bench.core.read("task.get", task_ref.clone());

    let folder = "archived_sessions";
    let link = bench.home.join(folder);
    let target = default.join(folder);
    let saved = default.join("fixture-saved-archive");
    let foreign = bench.core.root.join("foreign");
    fs::create_dir(&foreign).unwrap();
    for (reason, storage) in [
        ("missing", folder),
        ("other_place", folder),
        ("not_writable", folder),
        ("setting", "sqlite_home"),
    ] {
        match reason {
            "missing" | "not_writable" => fs::rename(&target, &saved).unwrap(),
            "other_place" => {
                fs::remove_file(&link).unwrap();
                link_directory(&foreign, &link).unwrap();
            }
            "setting" => bench.own_settings(&format!("sqlite_home = {:?}\n", foreign)),
            _ => unreachable!(),
        }
        if reason == "not_writable" {
            fs::write(&target, "synthetic file in place of the folder").unwrap();
        }

        let mut start = linked_start_args(&bench, &project, &tree);
        start["role"] = json!({"key": "next", "title": "Next"});
        start["task"] = json!({"task_id": task["id"], "purpose": "work"});
        let replace = json!({"role_id": first.started["role"]["id"],
            "expect_generation": terminal["generation"], "session": "new",
            "sandbox": "worktree", "prompt": "Replace"});
        for (op, args) in [("agent.start", start), ("agent.relaunch", replace)] {
            let error = refused(&bench.core, op, args);
            assert_eq!(error["code"], "spawn_failed", "{error}");
            assert_eq!(error["admitted"], false, "{error}");
            assert_eq!(error["details"]["reason"], reason, "{error}");
            assert_eq!(error["details"]["storage"], storage, "{error}");
            assert!(
                error["message"].as_str().unwrap().contains("--sandbox off"),
                "{error}"
            );
        }
        assert_eq!(bench.core.read("task.get", task_ref.clone()), before);
        let tabs = bench.core.read("terminal.list", json!({}));
        let tabs = tabs["terminals"].as_array().unwrap();
        assert_eq!(tabs.len(), 1, "{tabs:?}");
        assert_eq!(tabs[0]["id"], terminal["id"]);
        assert_eq!(tabs[0]["generation"], terminal["generation"]);
        assert_eq!(tabs[0]["process"], process);
        assert_eq!(tabs[0]["state"], "running");

        match reason {
            "missing" => fs::rename(&saved, &target).unwrap(),
            "not_writable" => {
                fs::remove_file(&target).unwrap();
                fs::rename(&saved, &target).unwrap();
            }
            "other_place" => {
                fs::remove_file(&link).unwrap();
                link_directory(&target, &link).unwrap();
            }
            "setting" => {}
            _ => unreachable!(),
        }
    }
}

enum HandoverStorage {
    MissingArchive,
    ForeignSqlite,
}

fn handover_storage_refusal(storage: HandoverStorage, after_admission: bool) {
    let (mut bench, default, project, tree) = linked_home_with_stop_pause(after_admission);
    bench.core.read(
        "project.set_agent_mode",
        json!({"project_id": project, "mode": "team"}),
    );
    let source_home = bench.core.root.join("home/codex-outgoing");
    fs::create_dir(&source_home).unwrap();
    let settings = fs::read_to_string(bench.home.join("config.toml")).unwrap();
    let mut settings: toml::Table = toml::from_str(&settings).unwrap();
    settings.remove("sqlite_home");
    fs::write(source_home.join("config.toml"), settings.to_string()).unwrap();
    let source_account = bench.core.write(
        "account.register",
        json!({"client": "codex", "path": source_home, "kind": "subscription"}),
    )["account"]["id"]
        .clone();
    let task = bench.core.write(
        "task.create",
        json!({"project_id": project, "kind": "research", "title": "Handover task"}),
    )["task"]
        .clone();
    let task_id = &task["id"];
    let mut start = linked_start_args(&bench, &project, &tree);
    start["account_id"] = source_account;
    start["sandbox"] = json!("off");
    let started = bench.core.write("agent.start", start);
    let mut source = Bench {
        core: bench.core,
        account: bench.account,
        home: source_home,
        provider: bench.provider,
    };
    let first = source.turn(started, 1);
    let assignment = source.core.write(
        "task.dispatch",
        json!({"task_id": task_id, "purpose": "work",
            "to": {"kind": "role", "role_id": first.started["role"]["id"]}}),
    );
    let terminal = &first.started["terminal"];
    let before = source.core.tab(&terminal["id"]);
    assert_eq!(before["state"], "running", "{before}");
    assert!(!before["process"].is_null(), "{before}");
    let events_args = json!({"task_id": task_id});
    let task_args = json!({"task": {"task_id": task_id}});
    let approval_args = json!({"project_id": project});
    let task_before = source.core.until("the assigned task is waiting", |core| {
        let task = core.read("task.get", task_args.clone());
        (task["task"]["status"] == "waiting").then_some(task)
    });
    assert_eq!(
        task_before["task"]["holder"]["assignment_id"], assignment["assignment_id"],
        "{task_before}"
    );
    assert!(!assignment["assignment_id"].is_null());
    let events_before = source.core.read("task.events", events_args.clone());
    let approvals_before = source
        .core
        .read("control.approval.list", approval_args.clone());

    let foreign = source.core.root.join("foreign-sqlite");
    fs::create_dir(&foreign).unwrap();
    let target_home = bench.home;
    let break_storage = || match storage {
        HandoverStorage::MissingArchive => {
            fs::rename(
                default.join("archived_sessions"),
                default.join("saved-archive"),
            )
            .unwrap();
        }
        HandoverStorage::ForeignSqlite => {
            // Change the successor's config without changing the running account.
            let mut settings: toml::Table =
                toml::from_str(&fs::read_to_string(target_home.join("config.toml")).unwrap())
                    .unwrap();
            settings.insert(
                "sqlite_home".into(),
                toml::Value::String(foreign.display().to_string()),
            );
            fs::write(target_home.join("config.toml"), settings.to_string()).unwrap();
        }
    };
    let args = json!({
        "role_id": first.started["role"]["id"], "expect_generation": terminal["generation"],
        "session": "new", "client": "codex", "account_id": source.account,
        "sandbox": "worktree", "handover": {"confirm": true, "note": "skip"}
    });
    let reply = if after_admission {
        let markers = source.core.root.join("stop-markers");
        let reached = markers.join("handover_stopping.reached");
        let go = markers.join("handover_stopping.go");
        assert!(!reached.exists() && !go.exists(), "stale stop markers");
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let deadline = std::time::Instant::now() + Duration::from_secs(30);
                while !reached.exists() {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "pre-stop pause was never reached"
                    );
                    thread::sleep(Duration::from_millis(20));
                }
                break_storage();
                fs::write(&go, []).unwrap();
            });
            let reply = request(&source.core, "agent.relaunch", args);
            worker.join().unwrap();
            reply
        })
    } else {
        break_storage();
        request(&source.core, "agent.relaunch", args)
    };
    let after = source.core.tab(&terminal["id"]);
    let events_after = source.core.read("task.events", events_args);
    let task_after = source.core.read("task.get", task_args);
    let approvals_after = source.core.read("control.approval.list", approval_args);
    let roles = source
        .core
        .read("role.list", json!({"project_id": project}));
    let role = roles["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["id"] == first.started["role"]["id"])
        .unwrap();
    let handover = &role["handover"];
    let (reason, name, wording) = match storage {
        HandoverStorage::MissingArchive => (
            "missing",
            "archived_sessions",
            "The folder “archived_sessions” that this account links to is not on the disk.",
        ),
        HandoverStorage::ForeignSqlite => (
            "setting",
            "sqlite_home",
            "Codex keeps its database elsewhere (setting sqlite_home), where the sandbox gives no access.",
        ),
    };
    eprintln!(
        "handover storage: stage={} reason={reason} reply_ok={} code={} admitted={} phase={} generation={} state={} same_process={} same_task={} same_task_events={} same_approvals={}",
        if after_admission {
            "pre-stop"
        } else {
            "admission"
        },
        reply["ok"],
        reply["error"]["code"],
        reply["error"]["admitted"],
        handover["phase"],
        after["generation"],
        after["state"],
        after["process"] == before["process"],
        task_after == task_before,
        events_after == events_before,
        approvals_after == approvals_before,
    );
    assert_eq!(
        reply["ok"], false,
        "handover must refuse at the storage check"
    );
    let error = &reply["error"];
    assert_eq!(error["code"], "spawn_failed", "{error}");
    assert_eq!(error["admitted"], after_admission, "{error}");
    assert_eq!(error["details"]["what"], "codex_sandbox_storage", "{error}");
    assert_eq!(error["details"]["reason"], reason, "{error}");
    assert_eq!(error["details"]["storage"], name, "{error}");
    assert_eq!(
        error["message"],
        format!("{wording} Start the agent with --sandbox off or on another account.")
    );
    if after_admission {
        assert_eq!(handover["phase"], "failed", "{handover}");
        assert_eq!(handover["failure"]["phase"], "stopping", "{handover}");
        assert_eq!(handover["running"], "outgoing", "{handover}");
        assert_eq!(handover["input_held"], false, "{handover}");
    } else {
        assert!(handover.is_null(), "{handover}");
    }
    assert_eq!(after["generation"], before["generation"]);
    assert_eq!(after["state"], "running");
    assert_eq!(after["process"], before["process"]);
    assert_eq!(task_after, task_before);
    assert_eq!(events_after, events_before);
    assert_eq!(approvals_after, approvals_before);
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; ADE-1207 carrier runs it"]
fn codex_handover_missing_archive_is_refused_at_admission() {
    handover_storage_refusal(HandoverStorage::MissingArchive, false);
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; ADE-1207 carrier runs it"]
fn codex_handover_foreign_sqlite_is_refused_at_admission() {
    handover_storage_refusal(HandoverStorage::ForeignSqlite, false);
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; ADE-1207 carrier runs it"]
fn codex_handover_missing_archive_is_refused_before_stop() {
    handover_storage_refusal(HandoverStorage::MissingArchive, true);
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; ADE-1207 carrier runs it"]
fn codex_handover_foreign_sqlite_is_refused_before_stop() {
    handover_storage_refusal(HandoverStorage::ForeignSqlite, true);
}

fn ordinary_storage(bench: &Bench) {
    for name in LINKED_STORAGE.into_iter().chain(READ_ONLY_LINKS) {
        let path = bench.home.join(name);
        fs::remove_file(&path).unwrap();
        fs::create_dir(path).unwrap();
    }
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; ADE-1207 carrier runs it"]
fn codex_plain_home_keeps_sqlite_in_the_account() {
    let (mut bench, default, project, tree) = linked_home();
    ordinary_storage(&bench);
    let started = linked_start(&mut bench, &project, &tree);
    let first = bench.turn(started, 1);
    assert!(sqlite_thread(&bench.home.join("state_5.sqlite"), &first.session).is_some());
    let database = default.join("state_5.sqlite");
    assert!(sqlite_thread(&database, &first.session).is_none());
    if database.is_file() {
        use rusqlite::{Connection, OpenFlags};

        let connection = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("the default database must be readable");
        let threads: i64 = connection
            .query_row("SELECT count(*) FROM threads", [], |row| row.get(0))
            .expect("the default database must expose its threads");
        assert_eq!(threads, 0, "the default home must have no threads");
    }
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; ADE-1207 carrier runs it"]
fn codex_plain_home_refuses_foreign_sqlite_before_spawn() {
    let (mut bench, _default, project, tree) = linked_home();
    ordinary_storage(&bench);
    let foreign = bench.core.root.join("foreign-sqlite");
    fs::create_dir(&foreign).unwrap();
    // Clear the config value so the actual login environment supplies the setting.
    let file = bench.home.join("config.toml");
    let mut settings: toml::Table = toml::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    settings.remove("sqlite_home");
    fs::write(file, settings.to_string()).unwrap();
    let mut profile = fs::OpenOptions::new()
        .append(true)
        .open(bench.core.root.join("home/.profile"))
        .unwrap();
    writeln!(
        profile,
        "export CODEX_SQLITE_HOME=\"{}\"",
        foreign.display()
    )
    .unwrap();
    bench.core.read("core.reload_environment", json!({}));
    let args = linked_start_args(&bench, &project, &tree);
    let error = refused(&bench.core, "agent.start", args);
    assert_eq!(error["code"], "spawn_failed", "{error}");
    assert_eq!(error["admitted"], false, "{error}");
    assert_eq!(error["details"]["what"], "codex_sandbox_storage", "{error}");
    assert_eq!(error["details"]["reason"], "setting", "{error}");
    assert_eq!(error["details"]["storage"], "CODEX_SQLITE_HOME", "{error}");
    assert_eq!(
        bench.core.read("terminal.list", json!({}))["terminals"],
        json!([])
    );
}

#[test]
#[ignore = "needs the official Codex build and Bubblewrap; ADE-1207 carrier runs it"]
fn codex_default_home_keeps_its_own_sqlite() {
    let (mut bench, default, project, tree) = linked_home();
    fs::copy(bench.home.join("config.toml"), default.join("config.toml")).unwrap();
    let external = std::mem::replace(&mut bench.home, default);
    bench.account = bench.core.write(
        "account.register",
        json!({"client": "codex", "path": bench.home, "kind": "subscription"}),
    )["account"]["id"]
        .clone();
    let started = linked_start(&mut bench, &project, &tree);
    let first = bench.turn(started, 1);
    assert!(sqlite_thread(&bench.home.join("state_5.sqlite"), &first.session).is_some());
    assert!(!external.join("state_5.sqlite").exists());
}

/// A role begins with full access, the person takes it back and has `own` in their settings. The
/// same session goes on with what a new one gets, and with every word of `held`.
fn goes_on_as_a_new_session_would(own: &str, held: &[&str]) {
    goes_on_after("", own, held);
}

/// The same for a session begun while the person had `before` in their settings.
fn goes_on_after(before: &str, own: &str, held: &[&str]) {
    let mut bench = Bench::start();
    bench.own_settings(before);
    let project = bench.core.project("one");
    let args = json!({"project_id": project, "role": {"key": "agent", "title": "Agent"},
        "client": "codex", "account_id": bench.account, "prompt": "Begin",
        "profile": {"permission": "full"}});
    let started = bench.core.write("agent.start", args);
    let full = bench.turn(started, 1);
    assert_eq!(full.rights["approval_policy"], "never");
    assert_eq!(full.rights["sandbox_policy"]["type"], "danger-full-access");

    bench.own_settings(own);
    let resumed = bench.again(&full, "resume", 2);
    assert_eq!(resumed.session, full.session, "the same session");
    let new = bench.again(&resumed, "new", 1);
    assert_ne!(new.session, full.session, "another session");
    let mut expected = new.rights;
    if own.is_empty() {
        // With no sandbox settings of the person's a new session has the name of Codex's own
        // profile, and one whose launch says a word on the sandbox has the same rights without it.
        // The name decides nothing in a session. Codex shows it, gives it to commands in
        // `CODEX_PERMISSION_PROFILE` and finds the profile by it when a launch says nothing.
        assert_eq!(expected[NAME]["id"], ":workspace");
        expected[NAME] = Value::Null;
    }
    assert_eq!(resumed.rights, expected, "resumed and new");
    assert_ne!(resumed.rights, full.rights, "no full access is left");
    let said = resumed.rights.to_string();
    for word in held {
        assert!(said.contains(word), "{word}: {said}");
    }
}

#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_person_with_no_settings_of_their_own_gets_what_codex_does_by_itself() {
    goes_on_as_a_new_session_would("", &["on-request", "workspace-write"]);
}

/// The folders and the network of the person's own sandbox come through too.
#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn the_persons_own_reviewer_and_workspace_come_through() {
    let own = "approval_policy = 'on-request'\napprovals_reviewer = 'auto_review'\n\
               sandbox_mode = 'workspace-write'\n[sandbox_workspace_write]\n\
               writable_roots = ['/var/made-up-folder']\nnetwork_access = true\n";
    let held = [
        "auto_review",
        "/var/made-up-folder",
        "\"network_access\":true",
    ];
    goes_on_as_a_new_session_would(own, &held);
}

/// Codex saves the folders in the session, so without a word on them it would go on writing there.
#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_folder_that_the_person_took_back_is_gone() {
    let sandbox = "sandbox_mode = 'workspace-write'\n[sandbox_workspace_write]\n";
    let before = format!("{sandbox}writable_roots = ['/var/made-up-folder']\n");
    goes_on_after(&before, sandbox, &["on-request", "workspace-write"]);
}

#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_policy_with_parts_comes_through() {
    let own = "sandbox_mode = 'read-only'\napprovals_reviewer = 'user'\n\
               [approval_policy.granular]\nsandbox_approval = true\nrules = false\n\
               mcp_elicitations = true\n";
    goes_on_as_a_new_session_would(own, &["granular", "\"rules\":false", "read-only"]);
}

#[test]
#[ignore = "needs the official Codex build; codex-real.yml runs it"]
fn a_named_permission_profile_comes_through() {
    let own = "approval_policy = 'never'\ndefault_permissions = ':read-only'\n";
    goes_on_as_a_new_session_would(own, &["\"never\"", ":read-only"]);
}
