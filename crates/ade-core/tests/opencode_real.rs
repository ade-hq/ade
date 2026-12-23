//! ADE-537: the official OpenCode 2 builds through the real core, with a local stand-in for the
//! model provider.
//!
//! The core here is the `ade-core` binary on the real Linux platform layer, and every step goes
//! through its IPC: the client is started, stopped, killed and resumed by ADE's own adapter, in a
//! real PTY. OpenCode is the vendor's release, unchanged. Only its provider is a stand-in: aimock,
//! which speaks the OpenAI Chat Completions protocol on loopback, plays the scripted answers below
//! and keeps every request, so a case can say what the client really sent. There is no account, no
//! sign-in and no key.
//!
//! `.github/workflows/opencode-real.yml` downloads both programs, checks their hashes and runs
//! these cases without a network, on Linux. They are ignored in every other run.
#![cfg(feature = "test-loopback")]

use std::{
    collections::BTreeSet,
    fs,
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use ade_platform::{IpcStream, Platform, PlatformConfig};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};
use uuid::Uuid;

/// One answer of the core. A start waits for the client's private server.
const IPC_BOUND: Duration = Duration::from_secs(60);
/// One step of the client: a turn, a dialog, an exit.
const BOUND: Duration = Duration::from_secs(60);
/// Longer than the monitor's 4 s reading and the 3 s it leaves to `--auto`.
const SETTLED: Duration = Duration::from_secs(10);
const OWNER_EMAIL: &str = "owner@example.invalid";
/// The managed policy the workflow installs for the release that has such policies.
const MANAGED_CONFIG: &str = "/etc/opencode/opencode.json";

fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is set by opencode-real.yml"))
}

/// Input, cache read, output (reasoning included) and reasoning tokens of one provider answer.
type Tokens = [u64; 4];

fn provider_usage([input, cached, output, reasoning]: Tokens) -> Value {
    json!({
        "prompt_tokens": input + cached,
        "completion_tokens": output,
        "total_tokens": input + cached + output,
        "prompt_tokens_details": {"cached_tokens": cached},
        "completion_tokens_details": {"reasoning_tokens": reasoning},
    })
}

const FEW: Tokens = [12, 0, 5, 0];

/// The model's answer in words, to a turn whose tools are done or that needs none.
fn says(prompt: &str, text: &str, tokens: Tokens) -> Value {
    json!({
        "match": {"userMessage": prompt},
        "response": {"content": text, "reasoning": "thinking", "usage": provider_usage(tokens)},
    })
}

/// The model's first answer to a turn: one tool call.
fn calls(prompt: &str, tool: &str, arguments: Value, tokens: Tokens) -> Value {
    json!({
        "match": {"userMessage": prompt, "hasToolResult": false},
        "response": {
            "toolCalls": [{"name": tool, "arguments": arguments.to_string()}],
            "usage": provider_usage(tokens),
        },
    })
}

/// An answer that starts and then stays open, so the turn is still running.
fn holds(prompt: &str) -> Value {
    json!({
        "match": {"userMessage": prompt},
        "response": {"content": "an answer that never ends", "usage": provider_usage(FEW)},
        "hold": {"afterFrames": 1, "timeoutMs": 600_000},
    })
}

/// One connection to the core.
struct Link {
    stream: Box<dyn IpcStream>,
    runtime: Runtime,
}

impl Link {
    fn open(platform: &Platform) -> Result<Self, String> {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let connection = runtime
            .block_on(platform.ipc.connect(IPC_BOUND))
            .map_err(|error| error.to_string())?;
        let mut link = Self {
            stream: connection.stream,
            runtime,
        };
        let welcome = link.exchange(&json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "opencode-real", "version": "1"},
            "features": ["agents", "accounts"]
        }));
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        Ok(link)
    }

    /// Sends one frame and returns its answer, past any terminal output in between.
    fn exchange(&mut self, frame: &Value) -> Value {
        let body = serde_json::to_vec(frame).unwrap();
        let size = u32::try_from(body.len() + 1).unwrap();
        let stream = &mut self.stream;
        self.runtime.block_on(async {
            timeout(IPC_BOUND, async {
                stream.write_u32(size).await.unwrap();
                stream.write_u8(0).await.unwrap();
                stream.write_all(&body).await.unwrap();
                loop {
                    let size = stream.read_u32().await.unwrap() as usize;
                    let kind = stream.read_u8().await.unwrap();
                    let mut reply = vec![0; size - 1];
                    stream.read_exact(&mut reply).await.unwrap();
                    if kind != 0 {
                        continue;
                    }
                    let reply: Value = serde_json::from_slice(&reply).unwrap();
                    if reply["t"] == "res" || reply["t"] == "welcome" {
                        return reply;
                    }
                }
            })
            .await
            .expect("bounded local IPC")
        })
    }

    fn call(&mut self, op: &str, args: Value, op_id: Option<Uuid>) -> Value {
        let mut frame = json!({"t": "req", "id": 1, "op": op, "args": args});
        if let Some(op_id) = op_id {
            frame["op_id"] = json!(op_id);
        }
        let response = self.exchange(&frame);
        assert_eq!(response["ok"], true, "{op}: {response}");
        response["result"].clone()
    }

    fn read(&mut self, op: &str, args: Value) -> Value {
        self.call(op, args, None)
    }

    fn write(&mut self, op: &str, args: Value) -> Value {
        self.call(op, args, Some(Uuid::now_v7()))
    }
}

/// A project with its one agent.
struct Project {
    id: Value,
    path: PathBuf,
}

/// The core, the stand-in and one OpenCode account in a scratch home.
struct Bench {
    link: Link,
    platform: Platform,
    core: Child,
    provider: Child,
    provider_url: String,
    /// This bench's own name for the client, so its processes can be told from another's.
    client: PathBuf,
    root: PathBuf,
    home: PathBuf,
    account: Value,
    account_home: PathBuf,
    _scratch: TempDir,
}

impl Bench {
    fn start(answers: Vec<Value>) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let home = root.join("home");
        let runtime_dir = root.join("xdg");
        let bin = root.join("bin");
        let suffix = Uuid::now_v7().simple().to_string()[16..].to_owned();
        let platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some(suffix.clone()),
            ..PlatformConfig::default()
        })
        .unwrap();
        for dir in [
            &home,
            &runtime_dir,
            &bin,
            &root.join("config"),
            &root.join("projects"),
        ] {
            platform.paths.ensure_private_dir(dir).unwrap();
        }
        fs::write(
            root.join("config/config.toml"),
            format!(
                "config_version = 1\nprojects_root = {}\n",
                json!(root.join("projects"))
            ),
        )
        .unwrap();
        // The owner's Git identity where only the owner's own XDG folder leads to it.
        fs::create_dir_all(home.join(".config/git")).unwrap();
        fs::write(
            home.join(".config/git/config"),
            format!("[user]\n\tname = Owner\n\temail = {OWNER_EMAIL}\n"),
        )
        .unwrap();
        let client = bin.join("opencode");
        let vendor = required("ADE_OPENCODE");
        if fs::hard_link(&vendor, &client).is_err() {
            fs::copy(&vendor, &client).unwrap();
        }
        fs::write(
            home.join(".profile"),
            format!("export PATH=\"{}:$PATH\"\n", bin.display()),
        )
        .unwrap();

        let (provider, provider_url) = start_provider(&root, answers);
        let path = std::env::join_paths(
            std::iter::once(bin.clone())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut core = Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args(["--service", "--test-loopback"])
            .arg(root.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(&root)
            .args(["--test-instance", &suffix])
            .env("HOME", &home)
            .env("PATH", path)
            .env("SHELL", "/bin/bash")
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let link = match Link::open(&platform) {
            Ok(link) => link,
            Err(error) => {
                let _ = core.kill();
                let _ = core.wait();
                panic!("the core did not bind its socket: {error}");
            }
        };
        let mut bench = Self {
            link,
            platform,
            core,
            provider,
            provider_url,
            client,
            root,
            home,
            account: Value::Null,
            account_home: PathBuf::new(),
            _scratch: scratch,
        };
        bench.until("the core is ready", |bench| {
            bench.link.read("core.status", json!({}))["core"]["state"] == "ready"
        });
        bench.add_account();
        bench
    }

    /// An account of ADE's own, with the stand-in as the only provider of its settings.
    fn add_account(&mut self) {
        let created = self.link.write(
            "account.create",
            json!({"client": "open_code2", "label": "Stand-in", "kind": "subscription"}),
        );
        self.account = created["account"]["id"].clone();
        self.account_home = PathBuf::from(created["account"]["home"]["path"].as_str().unwrap());
        let model = json!({
            "capabilities": {"tools": true, "input": ["text"], "output": ["text"]},
            "limit": {"context": 200_000, "output": 8_000},
            "variants": [{"id": "deep", "settings": {"reasoningEffort": "high"}}],
        });
        let settings = json!({
            "model": "standin/preset",
            "providers": {"standin": {
                "name": "Stand-in",
                "package": "@opencode/ai/providers/openai-compatible",
                // No `apiKey`: OpenCode sends a configured provider without one no key at all. `false`
                // passes its settings schema and then stops the client from listing any model.
                "settings": {"baseURL": format!("{}/v1", self.provider_url)},
                "models": {"preset": model.clone(), "chosen": model},
            }},
        });
        let dir = self.account_home.join("config/opencode");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("opencode.json"), settings.to_string()).unwrap();
    }

    fn project(&mut self, name: &str) -> Project {
        let path = self.root.join("projects").join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("README.md"), "A made-up project.\n").unwrap();
        fs::write(path.join(".env"), "COLOUR=green\n").unwrap();
        fs::write(path.join("guarded.txt"), "behind the policy\n").unwrap();
        for args in [
            &["init", "--quiet", "--initial-branch=main"][..],
            &["add", "README.md"],
            &["commit", "--quiet", "--message=Start"],
        ] {
            let status = Command::new("git")
                .current_dir(&path)
                .env("HOME", &self.home)
                .env("XDG_CONFIG_HOME", self.home.join(".config"))
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
        let registered = self.link.write("project.register", json!({"path": path}));
        Project {
            id: registered["project"]["id"].clone(),
            path,
        }
    }

    fn launch(&mut self, project: &Project, prompt: &str, more: Value) {
        let mut args = json!({
            "project_id": project.id, "role": {"key": "agent", "title": "Agent"},
            "client": "open_code2", "account_id": self.account, "prompt": prompt,
        });
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.link.write("agent.start", args);
    }

    fn resume(&mut self, project: &Project, prompt: &str, more: Value) {
        let mut args = json!({
            "role_id": self.role(project)["id"],
            "expect_generation": self.tab(project)["generation"],
            "session": "resume", "prompt": prompt,
        });
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.link.write("agent.relaunch", args);
    }

    fn stop(&mut self, project: &Project) {
        let args = json!({
            "role_id": self.role(project)["id"],
            "expect_generation": self.tab(project)["generation"],
        });
        self.link.write("agent.stop", args);
        self.until("the stopped tab has exited", |bench| {
            bench.tab(project)["state"] == "exited"
        });
    }

    fn role(&mut self, project: &Project) -> Value {
        self.link
            .read("role.list", json!({"project_id": project.id}))["roles"][0]
            .clone()
    }

    fn tab(&mut self, project: &Project) -> Value {
        self.link
            .read("terminal.list", json!({"project_id": project.id}))["terminals"][0]
            .clone()
    }

    fn state(&mut self, project: &Project) -> String {
        self.tab(project)["agent"]["state"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// The verified session of the running tab.
    fn session(&mut self, project: &Project) -> String {
        let mut id = String::new();
        self.until("the session is verified", |bench| {
            let session = bench.tab(project)["agent"]["session"].clone();
            id = session["id"].as_str().unwrap_or_default().to_owned();
            session["verification"] == "verified" && session["resumable"] == true
        });
        assert!(id.starts_with("ses_"), "{id}");
        id
    }

    /// Waits until the client has shown the whole answer and the tab waits for the next message.
    fn finished(&mut self, project: &Project, prompt: &str, requests: usize) {
        self.until(
            &format!("{prompt}: {requests} provider requests"),
            |bench| bench.requests(prompt).len() >= requests,
        );
        self.until(&format!("{prompt}: the turn is over"), |bench| {
            let agent = bench.tab(project)["agent"].clone();
            agent["state"] == "waiting_input" && agent["idle_confirmed_at"].is_string()
        });
        let tab = self.tab(project);
        assert_eq!(tab["agent"]["last_error"], Value::Null, "{prompt}: {tab}");
        assert_eq!(self.requests(prompt).len(), requests, "{prompt}");
    }

    /// Everything counted for the project's session, over all its launches.
    fn counted(&mut self, project: &Project) -> Tokens {
        let args = json!({"from": "2026-12-01T00:00:00.000Z", "project_id": project.id});
        let usage = self.link.read("agent.usage", args);
        let mut sum = Tokens::default();
        for bucket in usage["buckets"].as_array().unwrap() {
            let tokens = &bucket["tokens"];
            assert_eq!(tokens["cache_write_tokens"], 0, "{bucket}");
            for (total, name) in sum.iter_mut().zip([
                "input_tokens",
                "cache_read_tokens",
                "output_tokens",
                "reasoning_tokens",
            ]) {
                *total += tokens[name].as_u64().unwrap_or(0);
            }
        }
        sum
    }

    fn expect_counted(&mut self, project: &Project, expected: Tokens) {
        let deadline = Instant::now() + BOUND;
        while self.counted(project) != expected {
            assert!(
                Instant::now() < deadline,
                "counted {:?}, the provider reported {expected:?}",
                self.counted(project)
            );
            thread::sleep(Duration::from_millis(200));
        }
        // The next readings of the same history must not count it again.
        thread::sleep(SETTLED);
        assert_eq!(self.counted(project), expected);
        let notes = self.tab(project)["agent"]["notes"].clone();
        assert!(!notes.to_string().contains("usage_unreadable"), "{notes}");
    }

    /// The model requests whose newest user message holds `prompt`, as the client sent them. The
    /// requests that only name the conversation are left out.
    fn requests(&self, prompt: &str) -> Vec<Value> {
        let output = Command::new("curl")
            .args(["--silent", "--fail", "--max-time", "10"])
            .arg(format!("{}/v1/_requests", self.provider_url))
            .output()
            .unwrap();
        assert!(output.status.success(), "the stand-in's journal");
        let journal: Value = serde_json::from_slice(&output.stdout).unwrap();
        journal
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["method"] == "POST")
            .map(|entry| {
                let headers = entry["headers"].as_object().unwrap();
                assert!(
                    !headers.contains_key("authorization") && !headers.contains_key("x-api-key"),
                    "no request carries a key"
                );
                match &entry["requestBody"] {
                    Value::Null => entry["body"].clone(),
                    body => body.clone(),
                }
            })
            .filter(|body| {
                let messages = body["messages"].as_array().unwrap();
                let newest = messages.iter().rfind(|message| message["role"] == "user");
                newest.is_some_and(|message| message["content"].to_string().contains(prompt))
                    && !messages[0].to_string().contains("You name conversations")
            })
            .collect()
    }

    fn newest_request(&self, prompt: &str) -> String {
        self.requests(prompt).last().unwrap().to_string()
    }

    /// Types into the project's tab, as the person does.
    fn types(&mut self, project: &Project, keys: &str) {
        let tab = self.tab(project);
        let mut link = Link::open(&self.platform).unwrap();
        let attached = link.read(
            "terminal.attach",
            json!({
                "terminal_id": tab["id"], "mode": "control",
                "resume": {"epoch": tab["output_epoch"], "seq": tab["seq_head"]},
            }),
        );
        link.read(
            "terminal.input",
            json!({
                "stream": attached["stream"], "expect_generation": tab["generation"],
                "data": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, keys),
            }),
        );
    }

    /// Presses Enter on the open dialog until the tab stops waiting for the person.
    fn confirms(&mut self, project: &Project) {
        for _ in 0..5 {
            self.types(project, "\r");
            let deadline = Instant::now() + SETTLED;
            while Instant::now() < deadline {
                if self.state(project) != "waiting_approval" {
                    return;
                }
                thread::sleep(Duration::from_millis(200));
            }
        }
        panic!("the dialog did not take Enter: {}", self.tab(project));
    }

    /// The tab waits for the person, and goes on waiting: nothing answers in their place.
    fn waits_for_the_person(&mut self, project: &Project, prompt: &str) {
        self.until(
            &format!("{prompt}: the tab waits for the person"),
            |bench| bench.state(project) == "waiting_approval",
        );
        let until = Instant::now() + SETTLED;
        while Instant::now() < until {
            assert_eq!(self.state(project), "waiting_approval", "{prompt}");
            thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(self.requests(prompt).len(), 1, "{prompt}: no answer yet");
    }

    /// The turn ends without the tab ever waiting for the person.
    fn finishes_unasked(&mut self, project: &Project, prompt: &str) {
        let deadline = Instant::now() + BOUND;
        while self.requests(prompt).len() < 2 {
            assert_ne!(self.state(project), "waiting_approval", "{prompt}");
            assert!(Instant::now() < deadline, "{prompt}: no second request");
            thread::sleep(Duration::from_millis(100));
        }
        self.finished(project, prompt, 2);
    }

    /// The client's processes that work in `path`: its terminal client and its private server.
    fn processes(&self, path: &Path) -> BTreeSet<u32> {
        fs::read_dir("/proc")
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| {
                let link = |name: &str| fs::read_link(format!("/proc/{pid}/{name}")).ok();
                link("exe").is_some_and(|exe| exe == self.client)
                    && link("cwd").is_some_and(|cwd| cwd.starts_with(path))
            })
            .collect()
    }

    /// The port of the private server the tab's client talks to.
    fn port(&mut self, project: &Project) -> u16 {
        let pid = self.tab(project)["process"]["pid"].as_u64().unwrap();
        let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        let line = String::from_utf8(line).unwrap();
        let mut args = line.split('\0');
        args.find(|arg| *arg == "--server").unwrap();
        args.next()
            .and_then(|url| url.strip_prefix("http://127.0.0.1:"))
            .and_then(|port| port.trim_end_matches('/').parse().ok())
            .unwrap_or_else(|| panic!("a loopback server in {line:?}"))
    }

    fn nothing_left(&mut self, path: &Path, port: u16) {
        self.until("the client's processes are gone", |bench| {
            bench.processes(path).is_empty()
        });
        assert!(
            TcpStream::connect(("127.0.0.1", port)).is_err(),
            "the private server still answers"
        );
    }

    fn until(&mut self, label: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + BOUND;
        while !ready(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting: {label}\n{}",
                self.picture()
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// What a timeout is read by.
    fn picture(&mut self) -> String {
        let tabs = self.link.read("terminal.list", json!({}));
        format!("{tabs:#}\nprovider requests: {}", self.requests("").len())
    }
}

/// What a failed case leaves to be read by. All of it is made up, and nothing here may panic.
fn left_behind(account_home: &Path, provider_url: &str) {
    let journal = Command::new("curl")
        .args(["--silent", "--max-time", "10"])
        .arg(format!("{provider_url}/v1/_requests"))
        .output()
        .map(|output| output.stdout)
        .unwrap_or_default();
    let journal: Value = serde_json::from_slice(&journal).unwrap_or_default();
    for entry in journal.as_array().into_iter().flatten() {
        let body = match &entry["requestBody"] {
            Value::Null => &entry["body"],
            body => body,
        };
        let newest = body["messages"].as_array().and_then(|all| all.last());
        let newest: String = newest
            .map(Value::to_string)
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        eprintln!(
            "provider: {} {} {} {newest}",
            entry["method"], entry["path"], body["model"]
        );
    }
    let logs = fs::read_dir(account_home.join("data/opencode/log"));
    for file in logs.into_iter().flatten().flatten() {
        let bytes = fs::read(file.path()).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<_> = text.lines().collect();
        eprintln!("client log {}:", file.path().display());
        for line in &lines[lines.len().saturating_sub(60)..] {
            eprintln!("  {}", line.chars().take(400).collect::<String>());
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if thread::panicking() {
            left_behind(&self.account_home, &self.provider_url);
        }
        let _ = self.platform.lifetime.stop(Duration::from_secs(8));
        if self.core.try_wait().ok().flatten().is_none() {
            let _ = self.core.kill();
        }
        let _ = self.core.wait();
        let _ = self.provider.kill();
        let _ = self.provider.wait();
    }
}

fn start_provider(root: &Path, answers: Vec<Value>) -> (Child, String) {
    let mut fixtures = vec![json!({
        "match": {"systemMessage": "You name conversations"},
        "response": {"content": "A made-up title"},
    })];
    fixtures.extend(answers);
    let file = root.join("answers.json");
    fs::write(&file, json!({"fixtures": fixtures}).to_string()).unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut provider = Command::new("node")
        .arg(required("ADE_AIMOCK"))
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--strict", "--log-level", "warn", "--journal-body-cap", "0"])
        .arg("--fixtures")
        .arg(&file)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + BOUND;
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        if let Some(status) = provider.try_wait().unwrap() {
            panic!("the stand-in did not start: {status}");
        }
        assert!(Instant::now() < deadline, "the stand-in does not listen");
        thread::sleep(Duration::from_millis(50));
    }
    (provider, format!("http://127.0.0.1:{port}"))
}

fn add(left: Tokens, right: Tokens) -> Tokens {
    std::array::from_fn(|at| left[at] + right[at])
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_turn_uses_the_chosen_model_and_the_owners_tools_and_is_counted_once() {
    const CALL: Tokens = [60, 40, 30, 10];
    const ANSWER: Tokens = [120, 80, 50, 20];
    const LATER: Tokens = [7, 300, 11, 4];
    let command = "printf '%s\\n' \"$XDG_CONFIG_HOME\" > tool.txt; \
                   git config --get user.email >> tool.txt";
    let mut bench = Bench::start(vec![
        calls("ALPHA", "shell", json!({"command": command}), CALL),
        says("ALPHA", "the first answer", ANSWER),
        says("BRAVO", "the second answer", LATER),
    ]);
    let project = bench.project("one");
    bench.launch(
        &project,
        "ALPHA write down the environment",
        json!({"model": "standin/chosen", "effort": "deep"}),
    );
    bench.finished(&project, "ALPHA", 2);
    let session = bench.session(&project);
    for request in bench.requests("ALPHA") {
        assert_eq!(request["model"], "chosen", "not the account's preset model");
        assert_eq!(request["reasoning_effort"], "high", "the variant's setting");
    }
    bench.expect_counted(&project, add(CALL, ANSWER));

    // The tool has the owner's folders and identity, the client has the account's.
    let config = bench.home.join(".config");
    assert_eq!(
        fs::read_to_string(project.path.join("tool.txt")).unwrap(),
        format!("{}\n{OWNER_EMAIL}\n", config.display())
    );
    assert!(bench.account_home.join("data/opencode").is_dir());
    for own in [".config/opencode", ".local/share/opencode", ".opencode"] {
        assert!(!bench.home.join(own).exists(), "{own} in the owner's home");
    }

    // Nobody is signed in, so what is left of a plan is not known, and is not zero.
    let limits = bench.link.read(
        "account.read_limits",
        json!({"account_id": bench.account.clone()}),
    );
    assert_eq!(limits["reading"], Value::Null, "{limits}");

    let port = bench.port(&project);
    bench.stop(&project);
    bench.nothing_left(&project.path, port);
    bench.resume(&project, "BRAVO go on", json!({}));
    bench.finished(&project, "BRAVO", 1);
    assert_eq!(bench.session(&project), session, "the same session");
    let request = bench.newest_request("BRAVO");
    assert!(request.contains("the first answer"), "{request}");
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["model"], "chosen", "the model stays");
    assert_eq!(request["reasoning_effort"], "high", "the variant stays");
    bench.expect_counted(&project, add(add(CALL, ANSWER), LATER));
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_stop_in_the_middle_of_a_turn_leaves_nothing_running_and_the_session_whole() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        holds("BRAVO"),
        says("CHARLIE", "the third answer", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(&project, "ALPHA begin", json!({}));
    bench.finished(&project, "ALPHA", 1);
    let session = bench.session(&project);
    bench.stop(&project);

    bench.resume(&project, "BRAVO take long", json!({}));
    bench.until("the held turn runs", |bench| {
        bench.requests("BRAVO").len() == 1 && bench.state(&project) == "running"
    });
    assert!(
        bench.processes(&project.path).len() >= 2,
        "client and server"
    );
    let port = bench.port(&project);
    bench.stop(&project);
    bench.nothing_left(&project.path, port);

    bench.resume(&project, "CHARLIE go on", json!({}));
    bench.finished(&project, "CHARLIE", 1);
    assert_eq!(bench.session(&project), session, "the same session");
    let request = bench.newest_request("CHARLIE");
    for earlier in ["ALPHA begin", "the first answer", "BRAVO take long"] {
        assert!(request.contains(earlier), "{earlier} in {request}");
    }
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_killed_client_resumes_its_own_session_beside_a_living_neighbour() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the answer for one", FEW),
        says("BRAVO", "the answer for two", FEW),
        holds("CHARLIE"),
        says("DELTA", "two goes on", FEW),
        says("ECHO", "one is back", FEW),
    ]);
    let (one, two) = (bench.project("one"), bench.project("two"));
    bench.launch(&one, "ALPHA begin", json!({}));
    bench.launch(&two, "BRAVO begin", json!({}));
    bench.finished(&one, "ALPHA", 1);
    bench.finished(&two, "BRAVO", 1);
    let (first, second) = (bench.session(&one), bench.session(&two));
    assert_ne!(first, second, "each tab has its own session");
    assert_ne!(bench.port(&one), bench.port(&two), "and its own server");

    // One is killed in the middle of a turn.
    bench.stop(&one);
    bench.resume(&one, "CHARLIE take long", json!({}));
    bench.until("the held turn runs", |bench| {
        bench.requests("CHARLIE").len() == 1 && bench.state(&one) == "running"
    });
    let neighbour = bench.processes(&two.path);
    let port = bench.port(&one);
    let pid = bench.tab(&one)["process"]["pid"].to_string();
    let killed = Command::new("kill").args(["-9", &pid]).status().unwrap();
    assert!(killed.success());
    bench.until("the killed tab has exited", |bench| {
        bench.tab(&one)["state"] == "exited"
    });
    bench.nothing_left(&one.path, port);
    assert_eq!(bench.processes(&two.path), neighbour, "the neighbour lives");

    // The neighbour answers what the person types.
    bench.types(&two, "DELTA go on");
    thread::sleep(Duration::from_secs(1));
    bench.types(&two, "\r");
    bench.finished(&two, "DELTA", 1);
    assert_eq!(bench.session(&two), second);

    bench.resume(&one, "ECHO go on", json!({}));
    bench.finished(&one, "ECHO", 1);
    assert_eq!(bench.session(&one), first, "the same session");
    let request = bench.newest_request("ECHO");
    assert!(request.contains("the answer for one"), "{request}");
    assert!(!request.contains("the answer for two"), "{request}");
    assert_eq!(bench.processes(&two.path), neighbour, "the neighbour lives");
}

/// OpenCode asks before it reads an `.env` file. `--auto` belongs to a launch, not to the session.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn full_access_answers_on_a_start_and_on_a_resume_and_a_launch_without_it_asks() {
    let env = json!({"path": ".env"});
    let mut bench = Bench::start(vec![
        calls("ALPHA", "read", env.clone(), FEW),
        says("ALPHA", "read on the start", FEW),
        calls("BRAVO", "read", env.clone(), FEW),
        says("BRAVO", "read on the resume", FEW),
        calls("CHARLIE", "read", env, FEW),
        says("CHARLIE", "read with a yes", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(
        &project,
        "ALPHA read the settings",
        json!({"profile": {"permission": "full"}}),
    );
    bench.finishes_unasked(&project, "ALPHA");
    let session = bench.session(&project);
    assert!(bench.newest_request("ALPHA").contains("COLOUR=green"));
    bench.stop(&project);

    // The saved profile goes with the resume; the request names none.
    bench.resume(&project, "BRAVO read them again", json!({}));
    bench.finishes_unasked(&project, "BRAVO");
    bench.stop(&project);

    bench.resume(
        &project,
        "CHARLIE read them once more",
        json!({"profile": {"permission": "default"}}),
    );
    bench.waits_for_the_person(&project, "CHARLIE");
    bench.confirms(&project);
    bench.finished(&project, "CHARLIE", 2);
    assert_eq!(bench.session(&project), session, "the same session");
    let request = bench.requests("CHARLIE").pop().unwrap();
    let result = request["messages"].as_array().unwrap().last().unwrap();
    assert!(result.to_string().contains("COLOUR=green"), "{result}");
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_question_of_the_model_waits_for_the_person_with_full_access_too() {
    let question = json!({"questions": [{
        "question": "Which colour?", "header": "Colour",
        "options": [
            {"label": "Blue", "description": "The first one"},
            {"label": "Red", "description": "The second one"},
        ],
    }]});
    for permission in ["default", "full"] {
        let mut bench = Bench::start(vec![
            calls("ALPHA", "question", question.clone(), FEW),
            says("ALPHA", "blue it is", FEW),
        ]);
        let project = bench.project("one");
        bench.launch(
            &project,
            "ALPHA ask me",
            json!({"profile": {"permission": permission}}),
        );
        bench.waits_for_the_person(&project, "ALPHA");
        bench.confirms(&project);
        bench.finished(&project, "ALPHA", 2);
        let request = bench.newest_request("ALPHA");
        assert!(
            request.contains("User has answered your questions") && request.contains("Blue"),
            "{permission}: {request}"
        );
    }
}

/// 2.5.1 lets an organization keep a request from `--auto`. 2.4.1 has no such policy.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_request_the_organization_keeps_for_the_person_waits_with_full_access() {
    if required("ADE_OPENCODE_VERSION") == "2.4.1" {
        eprintln!("2.4.1 has no policy that holds a request back from --auto");
        return;
    }
    assert!(Path::new(MANAGED_CONFIG).is_file(), "the workflow's policy");
    let mut bench = Bench::start(vec![
        calls("ALPHA", "read", json!({"path": "guarded.txt"}), FEW),
        says("ALPHA", "read with a yes", FEW),
    ]);
    let project = bench.project("one");
    bench.launch(
        &project,
        "ALPHA read the guarded file",
        json!({"profile": {"permission": "full"}}),
    );
    bench.waits_for_the_person(&project, "ALPHA");
    bench.confirms(&project);
    bench.finished(&project, "ALPHA", 2);
    assert!(bench.newest_request("ALPHA").contains("behind the policy"));
}

#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn the_answer_language_reaches_the_model_on_a_start_and_on_a_resume() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says("BRAVO", "the second answer", FEW),
        says("CHARLIE", "the third answer", FEW),
    ]);
    let project = bench.project("one");
    // The person's own instructions stay beside ADE's line.
    fs::write(project.path.join("AGENTS.md"), "Keep answers short.\n").unwrap();
    bench.launch(
        &project,
        "ALPHA begin",
        json!({"profile": {"answer_language": "ru"}}),
    );
    bench.finished(&project, "ALPHA", 1);
    let notes = bench.tab(&project)["agent"]["notes"].clone();
    assert!(
        !notes.to_string().contains("language_not_applied"),
        "{notes}"
    );
    let request = bench.newest_request("ALPHA");
    for line in ["Always answer in Russian.", "Keep answers short."] {
        assert!(request.contains(line), "{line} in {request}");
    }
    bench.stop(&project);

    bench.resume(&project, "BRAVO go on", json!({}));
    bench.finished(&project, "BRAVO", 1);
    let request = bench.newest_request("BRAVO");
    assert!(request.contains("Always answer in Russian."), "{request}");
    bench.stop(&project);

    bench.resume(
        &project,
        "CHARLIE go on",
        json!({"profile": {"answer_language": "en"}}),
    );
    bench.finished(&project, "CHARLIE", 1);
    let request = bench.newest_request("CHARLIE");
    assert!(request.contains("Always answer in English."), "{request}");
}
