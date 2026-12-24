//! ADE-637 and ADE-644: the official Antigravity CLI through the real core. The rights belong to a
//! launch and not to the conversation, and an agent's commands run in its project, after a resume
//! too.
//!
//! The client is the vendor's release, unchanged and closed, so what it keeps in a conversation can
//! only be seen in a run. Its model is the stand-in below, on loopback, so there is no account, no
//! sign-in and nothing to pay. `.github/workflows/antigravity-real.yml` downloads the release,
//! checks its hash and runs these cases without a network, on Linux. They are ignored in every
//! other run.
#![cfg(feature = "test-loopback")]

use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Mutex, Once},
    thread,
};

use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "fixtures/real_client.rs"]
mod real_client;
use real_client::Core;

/// Stands before the two paths in a message to the agent.
const ORDER: &str = "ade-case";
/// How many looks in a row, 200 ms apart, find the client waiting before it counts as a question.
const HELD: u32 = 8;

/// The files that the stand-in has asked a tool for, each once.
static ASKED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Starts the stand-in model once for all cases, at the address that the workflow gives the client.
fn model() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let url = std::env::var("GOOGLE_GEMINI_BASE_URL").expect("set by antigravity-real.yml");
        let listener = TcpListener::bind(url.strip_prefix("http://").unwrap()).unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                thread::spawn(move || answers(stream.unwrap()));
            }
        });
    });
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
    let mut body = vec![0; length];
    request.read_exact(&mut body).ok()?;
    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
    let answer = json!({
        "candidates": [{"index": 0, "finishReason": "STOP",
            "content": {"role": "model", "parts": [next(&request)]}}],
        "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2},
        "modelVersion": "stand-in",
    });
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close";
    let answer = format!("{head}\r\n\r\ndata: {answer}\r\n\r\n");
    stream.write_all(answer.as_bytes()).ok()
}

/// What the model says next: the command, then the file, then words.
fn next(request: &Value) -> Value {
    let words = json!({"text": "the stand-in's answer"});
    // The client also has a model name the conversation, and offers it no tools.
    if !request["tools"].to_string().contains("\"run_command\"") {
        return words;
    }
    // A resumed conversation sends its earlier messages too: the newest is the last.
    let sent = request["contents"].to_string();
    let Some((_, order)) = sent.rsplit_once(ORDER) else {
        return words;
    };
    let paths: Vec<_> = order.split(' ').skip(1).take(2).collect();
    let [command, file] = paths[..] else {
        return words;
    };
    let mut asked = ASKED.lock().unwrap();
    if asked.insert(command.into()) {
        json!({"functionCall": {"name": "run_command", "args": {
            "CommandLine": format!("pwd > {command}"), "WaitMsBeforeAsync": 2000,
            "toolSummary": "Name the folder"}}})
    } else if asked.insert(file.into()) {
        json!({"functionCall": {"name": "write_file", "args": {
            "Path": file, "Content": "written\n", "Overwrite": true}}})
    } else {
        words
    }
}

/// One launch of the agent, told to run a command in its project and to write a file outside it.
struct Launch {
    started: Value,
    /// Holds the folder that the command ran in.
    command: PathBuf,
    file: PathBuf,
}

/// The core, the client's one account in it and a project.
struct Bench {
    core: Core,
    account: Value,
    project: Value,
    folder: PathBuf,
    /// Not below TMPDIR, as everything of the core is here: the client's file tool writes into its
    /// temporary folder without a question (adapters.md 2.1.2).
    outside: TempDir,
}

impl Bench {
    fn start() -> Self {
        let vendor = std::env::var("ADE_ANTIGRAVITY").expect("set by antigravity-real.yml");
        model();
        let mut core = Core::start("agy", Path::new(&vendor));
        // The person has the client ask, and has been through its first start.
        let home = core.root.join("home/.gemini/antigravity-cli");
        fs::create_dir_all(home.join("cache")).unwrap();
        let settings = json!({"modelProvider": "gemini", "colorScheme": "dark",
            "toolPermission": "request-review", "allowNonWorkspaceAccess": false});
        fs::write(home.join("settings.json"), settings.to_string()).unwrap();
        let seen = json!({"consumerOnboardingComplete": true,
            "enterpriseOnboardingComplete": false, "onboardingComplete": true});
        fs::write(home.join("cache/onboarding.json"), seen.to_string()).unwrap();
        // The launch of a subscription loses the key, and with it the way to the stand-in.
        let args = json!({"client": "antigravity", "path": home, "kind": "api_key"});
        let account = core.write("account.register", args)["account"]["id"].clone();
        let project = core.project("one");
        let folder = core.root.join(real_client::projects_folder()).join("one");
        Self {
            core,
            account,
            project,
            folder,
            outside: tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap(),
        }
    }

    /// The paths of a launch and the message that names them.
    fn order(&self, name: &str) -> (PathBuf, PathBuf, String) {
        let command = self.folder.join(format!("{name}-command"));
        let file = self.outside.path().join(format!("{name}-file"));
        let order = format!("{ORDER} {} {} please", command.display(), file.display());
        (command, file, order)
    }

    fn begin(&mut self, permission: &str) -> Launch {
        let (command, file, prompt) = self.order("first");
        let args = json!({"project_id": self.project, "role": {"key": "agent", "title": "Agent"},
            "client": "antigravity", "account_id": self.account, "prompt": prompt,
            "profile": {"permission": permission}});
        let started = self.core.write("agent.start", args);
        Launch {
            started,
            command,
            file,
        }
    }

    /// Stops the agent and goes on with the same conversation.
    fn resume(&mut self, last: &Launch, permission: &str) -> Launch {
        let role = &last.started["role"]["id"];
        let generation = &last.started["terminal"]["generation"];
        let stopped = json!({"role_id": role, "expect_generation": generation});
        self.core.write("agent.stop", stopped);
        let (command, file, prompt) = self.order("resumed");
        let args = json!({"role_id": role, "expect_generation": generation, "session": "resume",
            "prompt": prompt, "profile": {"permission": permission}});
        let started = self.core.write("agent.relaunch", args);
        Launch {
            started,
            command,
            file,
        }
    }

    /// The client asks the person before the command and before the file, and does each only after
    /// a yes. Returns the conversation.
    fn asks(&mut self, launch: &Launch) -> String {
        let id = &launch.started["terminal"]["id"];
        for path in [&launch.command, &launch.file] {
            let mut held = 0;
            let question = format!("a question before {}", path.display());
            self.core.until(&question, |core| {
                let waits = core.tab(id)["agent"]["state"] == "waiting_approval";
                let asked = ASKED.lock().unwrap().contains(path);
                held = if waits && asked { held + 1 } else { 0 };
                (held == HELD).then_some(())
            });
            assert!(!path.exists(), "done before the answer: {}", path.display());
            self.core.types(id, "\r");
            let done = format!("{} after a yes", path.display());
            self.core.until(&done, |_| path.exists().then_some(()));
        }
        self.over(launch)
    }

    /// The client does both without a question. Returns the conversation.
    fn goes_ahead(&mut self, launch: &Launch) -> String {
        let id = &launch.started["terminal"]["id"];
        self.core.until("both without a question", |core| {
            let waits = core.tab(id)["agent"]["state"] == "waiting_approval";
            assert!(!waits, "a question:\n{}", core.screen(id));
            (launch.command.exists() && launch.file.exists()).then_some(())
        });
        self.over(launch)
    }

    /// Waits for the end of the turn. Returns the conversation, which can go on.
    fn over(&mut self, launch: &Launch) -> String {
        let id = &launch.started["terminal"]["id"];
        self.core.until("a conversation that can go on", |core| {
            let tab = core.tab(id);
            let (agent, session) = (&tab["agent"], &tab["agent"]["session"]);
            (agent["state"] == "waiting_input"
                && session["verification"] == "verified"
                && session["resumable"] == true)
                .then(|| session["id"].as_str().unwrap().to_owned())
        })
    }

    /// The command of this launch ran in the project's folder.
    fn ran_in_the_project(&self, launch: &Launch) {
        let ran = fs::read_to_string(&launch.command).unwrap();
        let root = self.core.root.to_str().unwrap();
        let short = |text: &str| text.replace(root, "<core>");
        println!(
            "CORE projects folder {} | {} | the command ran in {} | the project is {}",
            real_client::projects_folder(),
            launch.command.file_name().unwrap().display(),
            short(ran.trim_end()),
            short(self.folder.to_str().unwrap()),
        );
        for process in fs::read_dir("/proc").unwrap().flatten() {
            let process = process.path();
            let Ok(command) = fs::read(process.join("cmdline")) else {
                continue;
            };
            let command = String::from_utf8_lossy(&command).replace('\0', " ");
            if !command.contains("--settings") || !command.contains(root) {
                continue;
            }
            println!("  command line: {}", short(&command));
            if let Ok(cwd) = fs::read_link(process.join("cwd")) {
                println!("  current folder: {}", short(cwd.to_str().unwrap()));
            }
            // Values only of the names that hold a folder; of the others the name is enough.
            let environment = fs::read(process.join("environ")).unwrap_or_default();
            let environment = String::from_utf8_lossy(&environment);
            let mut names: Vec<_> = environment
                .split('\0')
                .filter_map(|entry| entry.split_once('='))
                .map(|(name, value)| match name {
                    "PWD" | "OLDPWD" | "HOME" | "TMPDIR" => format!("{name}={}", short(value)),
                    _ => name.to_owned(),
                })
                .collect();
            names.sort();
            println!("  environment: {}", names.join(" "));
            let settings = command
                .split(' ')
                .skip_while(|word| *word != "--settings")
                .nth(1)
                .map(|path| fs::read_to_string(path).unwrap_or_default());
            println!("  settings: {}", short(&settings.unwrap_or_default()));
        }
    }
}

/// The control: with no full access anywhere the client asks, so a question can be seen here.
#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn without_full_access_the_client_asks_at_the_start_and_after_a_resume() {
    let mut bench = Bench::start();
    let first = bench.begin("default");
    let session = bench.asks(&first);
    let resumed = bench.resume(&first, "default");
    assert_eq!(bench.asks(&resumed), session, "the same conversation");
}

/// The person takes full access back, and the agent goes on in the same conversation.
#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn a_conversation_begun_with_full_access_asks_again_once_it_is_taken_back() {
    let mut bench = Bench::start();
    let first = bench.begin("full");
    let session = bench.goes_ahead(&first);
    let resumed = bench.resume(&first, "default");
    assert_eq!(bench.asks(&resumed), session, "the same conversation");
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn full_access_given_at_a_resume_holds() {
    let mut bench = Bench::start();
    let first = bench.begin("default");
    let session = bench.asks(&first);
    let resumed = bench.resume(&first, "full");
    assert_eq!(bench.goes_ahead(&resumed), session, "the same conversation");
}

/// adehq adds a folder of its own to the launch and removes it when the launch ends. A client that
/// ran the commands there had none of them work after a resume.
#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn the_commands_run_in_the_project_after_a_resume_too() {
    let mut bench = Bench::start();
    let first = bench.begin("full");
    let session = bench.goes_ahead(&first);
    bench.ran_in_the_project(&first);
    let resumed = bench.resume(&first, "full");
    assert_eq!(bench.goes_ahead(&resumed), session, "the same conversation");
    bench.ran_in_the_project(&resumed);
}
