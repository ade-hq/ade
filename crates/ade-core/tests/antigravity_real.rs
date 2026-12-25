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
use real_client::{Core, PROJECTS};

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
    if let Some(answer) = turns::answer(request) {
        return answer;
    }
    if let Some(answer) = background::answer(&request["contents"]) {
        return answer;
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
        let folder = core.root.join(PROJECTS).join("one");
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
        assert_eq!(Path::new(ran.trim_end()), self.folder);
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

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn background_command_completion_is_observed_at_an_empty_prompt() {
    background::probe(false);
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn background_command_completion_is_observed_with_an_unsent_draft() {
    background::probe(true);
}

mod background {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::{
            Mutex,
            mpsc::{self, RecvTimeoutError, Sender},
        },
        time::{Duration, Instant},
    };

    use ade_platform::quote_hook_argument;
    use serde_json::{Value, json};

    use super::Bench;

    const HELD_REPLY: &str = "The probe command is waiting.";
    const WAKE_REPLY: &str = "The probe received another request.";
    const DRAFT: &str = "unsent-probe-draft";
    const SUFFIX: &str = "-still-editable";
    const WAKE_WINDOW: Duration = Duration::from_secs(20);

    struct Request {
        at: Instant,
        contents: Value,
    }

    struct StandIn {
        prompt: String,
        folder: PathBuf,
        count: usize,
        requests: Sender<Request>,
    }

    static STAND_INS: Mutex<Vec<StandIn>> = Mutex::new(Vec::new());

    /// The command reports its PID before waiting, then leaves a receipt immediately before exit.
    /// The child deadline covers an early failure of the probe too.
    const COMMAND: &str = r#"
    set -eu
    printf '%s\n' "$$" > "$1/pid"
    while [ ! -f "$1/release" ]; do sleep 0.05; done
    touch "$1/done"
    printf 'background probe command completed\n'
    "#;

    pub(super) fn answer(contents: &Value) -> Option<Value> {
        let at = Instant::now();
        let sent = contents.to_string();
        let mut models = STAND_INS.lock().unwrap();
        let model = models
            .iter_mut()
            .find(|model| sent.contains(&model.prompt))?;
        let _ = model.requests.send(Request {
            at,
            contents: contents.clone(),
        });
        model.count += 1;
        Some(match model.count {
            1 => {
                let script = quote_hook_argument(COMMAND);
                let folder = quote_hook_argument(model.folder.to_str().unwrap());
                json!({"functionCall": {"name": "run_command", "args": {
                    "CommandLine": format!("timeout 180 bash -c {script} background-probe {folder}"),
                    "WaitMsBeforeAsync": 2000,
                    "toolSummary": "Wait for the probe to release the command"
                }}})
            }
            2 => json!({"text": HELD_REPLY}),
            _ => json!({"text": WAKE_REPLY}),
        })
    }

    /// This workspace plugin records a parallel copy of the vendor's Stop input. The core still
    /// installs and receives its own hooks normally. The recorder leaves stdout empty.
    fn record_stops(workspace: &Path, folder: &Path) {
        let plugin = workspace.join(".agents/plugins/background-probe");
        fs::create_dir_all(&plugin).unwrap();
        let manifest = json!({"name": "background-probe", "version": "1.0.0",
            "description": "Record the background probe's Stop hooks"});
        fs::write(plugin.join("plugin.json"), manifest.to_string()).unwrap();
        let template = quote_hook_argument(folder.join("stop.XXXXXX").to_str().unwrap());
        let command =
            format!(r#"event=$(mktemp {template}) && cat > "$event" && mv "$event" "$event.json""#);
        let hooks = json!({"background-probe": {"Stop": [{"type": "command",
            "command": command, "timeout": 5}]}});
        fs::write(plugin.join("hooks.json"), hooks.to_string()).unwrap();
    }

    fn stops(folder: &Path) -> Vec<Value> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
            .collect()
    }

    pub(super) fn probe(with_draft: bool) {
        let mut bench = Bench::start();
        let folder = bench.folder.join(".background-probe");
        fs::create_dir(&folder).unwrap();
        record_stops(&bench.folder, &folder);

        let prompt = format!("ade-background-probe {}", folder.display());
        let (tx, requests) = mpsc::channel();
        STAND_INS.lock().unwrap().push(StandIn {
            prompt: prompt.clone(),
            folder: folder.clone(),
            count: 0,
            requests: tx,
        });
        let started = bench.core.write(
            "agent.start",
            json!({"project_id": bench.project, "role": {"key": "agent", "title": "Agent"},
                "client": "antigravity", "account_id": bench.account, "prompt": prompt,
                "profile": {"permission": "full"}}),
        );
        let id = &started["terminal"]["id"];
        let pid = bench.core.until("the command started", |_| {
            fs::read_to_string(folder.join("pid"))
                .ok()?
                .trim()
                .parse::<u32>()
                .ok()
        });
        let process = PathBuf::from(format!("/proc/{pid}"));
        let stop = bench.core.until("the first answer's Stop hook", |core| {
            let reports = stops(&folder);
            assert!(
                reports.len() <= 1,
                "extra Stop hooks before release: {reports:?}"
            );
            reports
                .into_iter()
                .next()
                .filter(|_| core.screen(id).contains(HELD_REPLY))
        });
        let tab = bench.core.tab(id);
        println!(
            "background probe (draft={with_draft}) before release: {}",
            json!({
                "fullyIdle": stop.get("fullyIdle"), "terminationReason": stop.get("terminationReason"),
                "executionNum": stop.get("executionNum"), "continuationActive": stop.get("continuationActive"),
                "error": stop.get("error"), "coreState": tab["agent"]["state"],
                "commandRunning": process.exists(),
            })
        );
        assert_eq!(stop["hookEventName"], "Stop");
        assert_ne!(stop["terminationReason"], "ERROR");
        assert_eq!(tab["agent"]["session"]["verification"], "verified");
        assert_eq!(tab["agent"]["session"]["id"], stop["conversationId"]);
        requests.try_recv().expect("initial model request");
        let tool_result = requests
            .try_recv()
            .expect("model request with the tool result");
        println!(
            "background probe (draft={with_draft}) tool result: {}",
            json!(
                tool_result
                    .contents
                    .as_array()
                    .and_then(|messages| messages.last())
            )
        );

        if with_draft {
            bench.core.types(id, DRAFT);
            bench
                .core
                .until("the unsent draft in the terminal input", |core| {
                    core.screen(id).contains(DRAFT).then_some(())
                });
        }
        assert!(process.exists(), "command exited before release");
        assert!(
            !folder.join("done").exists(),
            "command finished before release"
        );
        assert!(
            requests.try_recv().is_err(),
            "unexpected model request before release"
        );
        let released = Instant::now();
        fs::write(folder.join("release"), []).unwrap();
        bench.core.until("the released command exited", |_| {
            (folder.join("done").exists() && !process.exists()).then_some(())
        });

        let mut after = Vec::new();
        match requests.recv_timeout(WAKE_WINDOW) {
            Ok(request) => {
                report_request(with_draft, released, &request);
                after.push(request);
                bench
                    .core
                    .until("the follow-up answer and its Stop hook", |core| {
                        (stops(&folder).len() > 1 && core.screen(id).contains(WAKE_REPLY))
                            .then_some(())
                    });
            }
            Err(RecvTimeoutError::Timeout) => println!(
                "background probe (draft={with_draft}) command exited with no model request within {} s",
                WAKE_WINDOW.as_secs()
            ),
            Err(RecvTimeoutError::Disconnected) => panic!("stand-in disconnected"),
        }
        for request in requests.try_iter() {
            report_request(with_draft, released, &request);
            after.push(request);
        }
        if with_draft {
            let submitted = after
                .iter()
                .any(|request| request.contents.to_string().contains(DRAFT));
            // Appending after the wake observation distinguishes an editable draft from scrollback.
            // Neither input sends Enter.
            bench.core.types(id, SUFFIX);
            let edited = bench.core.until("the edit after the observation", |core| {
                let screen = core.screen(id);
                screen.contains(SUFFIX).then_some(screen)
            });
            let retained = edited.contains(&format!("{DRAFT}{SUFFIX}"));
            println!(
                "background probe draft result: editable={retained} sent_to_model={submitted}"
            );
        }
    }

    fn report_request(with_draft: bool, released: Instant, request: &Request) {
        assert!(request.at >= released, "model request preceded the release");
        let messages = request.contents.as_array().expect("Gemini contents");
        let from = messages
            .iter()
            .rposition(|message| message.to_string().contains(HELD_REPLY))
            .map_or_else(|| messages.len().saturating_sub(3), |index| index + 1);
        println!(
            "background probe (draft={with_draft}) model request {} ms after release: {}",
            request.at.duration_since(released).as_millis(),
            json!(&messages[from..])
        );
    }
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn turn_end_beside_a_background_command() {
    turns::command();
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn turn_end_beside_a_subagent() {
    turns::subagent();
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn turn_end_under_a_question_and_a_dialog() {
    turns::questions();
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn turn_end_around_input_escape_and_a_stop() {
    turns::input();
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn turn_end_at_a_ceiling() {
    turns::ceiling();
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn turn_end_after_digits_and_a_draft_beside_an_approved_command() {
    turns::digits();
}

/// ADE-733, a probe that is never merged: what the client reports around the end of a turn, with
/// the time of each event. It asserts only that a scene gets to its next step; the timeline that it
/// prints is the result.
mod turns {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::{Arc, Mutex, PoisonError},
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use ade_platform::quote_hook_argument;
    use serde_json::{Value, json};

    use super::Bench;

    /// One step of the client.
    const STEP: Duration = Duration::from_secs(60);
    /// The stand-in answers a held request at the latest after this.
    const HOLD: Duration = Duration::from_secs(120);
    const QUESTION: &str = "Which way should the probe go?";
    const TOOL_EVENTS: [&str; 2] = ["PreToolUse", "PostToolUse"];
    const EVENTS: [&str; 4] = ["SessionStart", "PreInvocation", "PostInvocation", "Stop"];

    /// What the stand-in and the scene share.
    #[derive(Default)]
    struct Notes {
        lines: Mutex<Vec<(u128, String)>>,
        /// The order of each request that belongs to the agent's own conversation.
        asked: Mutex<Vec<String>>,
    }

    impl Notes {
        fn add(&self, text: impl Into<String>) {
            self.at(now(), text);
        }

        fn at(&self, at: u128, text: impl Into<String>) {
            let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
            lines.push((at, text.into()));
        }

        fn asked(&self, word: &str) -> usize {
            let asked = self.asked.lock().unwrap();
            asked.iter().filter(|asked| *asked == word).count()
        }
    }

    struct Model {
        id: String,
        folder: PathBuf,
        notes: Arc<Notes>,
    }

    static MODELS: Mutex<Vec<Model>> = Mutex::new(Vec::new());

    fn now() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }

    /// A message to the agent. Its last word tells the stand-in what to do.
    fn order(id: &str, word: &str) -> String {
        format!("ade-turn {id} {word}")
    }

    pub(super) fn answer(request: &Value) -> Option<Value> {
        let sent = request["contents"].to_string();
        let (id, folder, notes) = {
            let models = MODELS.lock().unwrap();
            // A subagent's request may name the scene only by its workspace.
            let whole = request.to_string();
            let model = models.iter().find(|model| {
                let workspace = model.folder.parent().unwrap().to_str().unwrap();
                sent.contains(&model.id) || whole.contains(workspace)
            })?;
            (model.id.clone(), model.folder.clone(), model.notes.clone())
        };
        let last = json!(request["contents"].as_array().and_then(|all| all.last()));
        let last: String = last.to_string().chars().take(700).collect();
        // A subagent does not get the conversation of its parent.
        let Some((_, after)) = sent.rsplit_once(&order(&id, "")) else {
            notes.add(format!("model: a request of the subagent: {last}"));
            if id == "probesubagent" {
                held(&folder, "child");
            }
            notes.add("model: the subagent gets its answer");
            return Some(json!({"text": "the subagent's answer"}));
        };
        let word: String = after
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        let before = notes.asked(&word);
        if notes.asked.lock().unwrap().is_empty() {
            notes.add(format!("model: {}", tools(request)));
        }
        if word == "resumed" {
            let first = sent.contains(&order(&id, "first"));
            notes.add(format!(
                "model: the resumed request has the first message: {first}"
            ));
        }
        notes.asked.lock().unwrap().push(word.clone());
        notes.add(format!("model: request {} of \"{word}\"", before + 1));
        if word == "subagent" && before > 0 {
            notes.add(format!("model: it ends with {last}"));
        }
        let run = |command: String| {
            json!({"functionCall": {"name": "run_command", "args": {
                "CommandLine": command, "WaitMsBeforeAsync": 2000, "toolSummary": "Probe a turn"}}})
        };
        let path = |name: &str| quote_hook_argument(folder.join(name).to_str().unwrap());
        Some(match (word.as_str(), before) {
            ("command", 0) => run(format!(
                "timeout 180 bash -c 'while [ ! -f \"$1\" ]; do sleep 0.05; done' probe {}",
                path("command")
            )),
            ("digits", 0 | 1) | ("skip" | "back", 0) => {
                json!({"functionCall": {"name": "ask_question", "args": {
                "questions": [{"question": QUESTION, "options": ["Left", "Right"],
                    "is_multi_select": false}]}}})
            }
            // It stays in the foreground, so that the turn goes on while it runs.
            ("digits", 2) => json!({"functionCall": {"name": "run_command", "args": {
                "CommandLine": format!(
                    "timeout 60 bash -c 'touch \"$1\"; while [ ! -f \"$2\" ]; do sleep 0.05; done' \
                     probe {} {}",
                    path("long-began"),
                    path("long")
                ),
                "WaitMsBeforeAsync": 10000, "toolSummary": "Probe a long command"}}}),
            ("subagent", 0) => json!({"functionCall": {"name": "invoke_subagent", "args": {
                "TypeName": "self", "Role": "Probe Reader",
                "Prompt": format!("ade-child {id}: answer in one line")}}}),
            ("ask", 0) => json!({"functionCall": {"name": "ask_question", "args": {
                "questions": [{"question": QUESTION, "options": ["Left", "Right"],
                    "is_multi_select": false}]}}}),
            ("ask", 1) => run(format!("pwd > {}", path("by-enter"))),
            ("ask", 2) => run(format!("pwd > {}", path("by-digit"))),
            (word, _) => {
                if word.starts_with("hold") {
                    held(&folder, word);
                    notes.add(format!("model: answers \"{word}\""));
                }
                json!({"text": format!("the answer to {word}")})
            }
        })
    }

    /// Waits until the scene lets this request go.
    fn held(folder: &Path, name: &str) {
        let end = Instant::now() + HOLD;
        while !folder.join(name).exists() && Instant::now() < end {
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The names of the tools on offer, and the declarations that the scenes rely on.
    fn tools(request: &Value) -> String {
        let groups = request["tools"].as_array().into_iter().flatten();
        let all: Vec<_> = groups
            .filter_map(|group| group["functionDeclarations"].as_array())
            .flatten()
            .collect();
        let names: Vec<_> = all
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        let used: Vec<_> = all
            .iter()
            .filter(|tool| tool["name"] == "invoke_subagent" || tool["name"] == "ask_question")
            .collect();
        format!("tools {names:?}; {}", json!(used))
    }

    /// A workspace plugin takes a copy of every hook, and the person's own status line, which the
    /// core calls after its own, one of every status line. Neither prints anything.
    fn record(bench: &Bench, folder: &Path) {
        let copy = |name: &str| {
            let file = quote_hook_argument(folder.join(name).to_str().unwrap());
            format!(
                r#"event=$(mktemp {file}) && {{ date +%s%N; cat; }} > "$event" && mv "$event" "$event.json""#
            )
        };
        let hook = json!({"type": "command", "command": copy("hook.XXXXXX"), "timeout": 5});
        let mut hooks = serde_json::Map::new();
        for event in EVENTS {
            hooks.insert(event.into(), json!([hook]));
        }
        for event in TOOL_EVENTS {
            hooks.insert(event.into(), json!([{"matcher": "", "hooks": [hook]}]));
        }
        let plugin = bench.folder.join(".agents/plugins/turn-probe");
        fs::create_dir_all(&plugin).unwrap();
        let manifest = json!({"name": "turn-probe", "version": "1.0.0",
            "description": "Record the hooks of a turn"});
        fs::write(plugin.join("plugin.json"), manifest.to_string()).unwrap();
        let hooks = json!({"turn-probe": hooks});
        fs::write(plugin.join("hooks.json"), hooks.to_string()).unwrap();

        let settings = bench
            .core
            .root
            .join("home/.gemini/antigravity-cli/settings.json");
        let mut own: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        own["statusLine"] = json!({"type": "command", "command": copy("line.XXXXXX")});
        fs::write(settings, own.to_string()).unwrap();
    }

    /// What a report says of the turn, without the rest.
    fn describe(report: &Value) -> String {
        let line = report.get("agent_state").is_some();
        let fields: &[&str] = if line {
            &[
                "agent_state",
                "tool_confirmation_pending",
                "task_count",
                "subagents",
            ]
        } else {
            &[
                "invocationNum",
                "executionNum",
                "terminationReason",
                "fullyIdle",
                "continuationActive",
                "error",
                "lastUserInput",
            ]
        };
        let mut said = serde_json::Map::new();
        for field in fields {
            if let Some(value) = report.get(*field).filter(|value| !value.is_null()) {
                said.insert((*field).into(), value.clone());
            }
        }
        if let Some(tool) = report["toolCall"]["name"].as_str() {
            said.insert("tool".into(), json!(tool));
        }
        let name = if line {
            "status line"
        } else {
            report["hookEventName"].as_str().unwrap_or("hook")
        };
        let whose = if own(report) { "" } else { " of a subagent" };
        format!("{name}{whose}: {}", Value::Object(said))
    }

    /// Whether a report comes from the agent's own conversation.
    fn own(report: &Value) -> bool {
        report["rootConversationId"].is_null()
            || report["conversationId"] == report["rootConversationId"]
    }

    /// Output that came with no pause of half a second in between.
    struct Burst {
        from: u128,
        last: u128,
        bytes: u64,
    }

    /// One agent and everything that was seen of it. The timeline is printed at the end, and after
    /// a failure too.
    struct Scene {
        bench: Bench,
        id: String,
        folder: PathBuf,
        notes: Arc<Notes>,
        started: Value,
        seen: Value,
        head: u64,
        burst: Option<Burst>,
    }

    impl Scene {
        fn start(id: &str, permission: &str, word: &str) -> Self {
            let mut bench = Bench::start();
            let folder = bench.folder.join(".turn-probe");
            fs::create_dir(&folder).unwrap();
            record(&bench, &folder);
            let notes = Arc::<Notes>::default();
            MODELS.lock().unwrap().push(Model {
                id: id.into(),
                folder: folder.clone(),
                notes: notes.clone(),
            });
            let args = json!({"project_id": bench.project,
                "role": {"key": "agent", "title": "Agent"}, "client": "antigravity",
                "account_id": bench.account, "prompt": order(id, word),
                "profile": {"permission": permission}});
            notes.add("start");
            let started = bench.core.write("agent.start", args);
            Self {
                bench,
                id: id.into(),
                folder,
                notes,
                started,
                seen: Value::Null,
                head: 0,
                burst: None,
            }
        }

        fn tab(&self) -> Value {
            self.started["terminal"]["id"].clone()
        }

        /// One look at the tab: the core's view of the agent, and how much the client has drawn.
        fn look(&mut self) -> Value {
            let id = self.tab();
            let tab = self.bench.core.tab(&id);
            let at = now();
            let agent = &tab["agent"];
            let seen = json!({"state": agent["state"], "since": agent["state_since"],
                "unsent_line": tab["unsent_line"], "tab": tab["state"],
                "waits_until": tab["gate_waits_until"]});
            if seen != self.seen {
                self.notes.at(at, format!("core: {seen}"));
                self.seen = seen;
            }
            let head = tab["seq_head"].as_u64().unwrap_or_default();
            if head != self.head {
                let bytes = head.saturating_sub(self.head);
                self.head = head;
                match &mut self.burst {
                    Some(burst) if at - burst.last < 500_000_000 => {
                        burst.last = at;
                        burst.bytes += bytes;
                    }
                    _ => {
                        self.end_burst();
                        self.burst = Some(Burst {
                            from: at,
                            last: at,
                            bytes,
                        });
                    }
                }
            }
            tab
        }

        fn end_burst(&mut self) {
            if let Some(burst) = self.burst.take() {
                let ms = (burst.last - burst.from) / 1_000_000;
                let text = format!("output: {} bytes in {ms} ms", burst.bytes);
                self.notes.at(burst.from, text);
            }
        }

        fn watch(&mut self, label: &str, seconds: u64) {
            self.notes.add(format!("--- {label}, {seconds} s"));
            let end = Instant::now() + Duration::from_secs(seconds);
            while Instant::now() < end {
                self.look();
                thread::sleep(Duration::from_millis(20));
            }
            self.notes.add("---");
        }

        fn wait(&mut self, label: &str, mut ready: impl FnMut(&mut Self, &Value) -> bool) {
            let end = Instant::now() + STEP;
            loop {
                let tab = self.look();
                if ready(self, &tab) {
                    return;
                }
                if Instant::now() >= end {
                    let screen = self.screen();
                    panic!("timed out waiting: {label}\n{screen}");
                }
                thread::sleep(Duration::from_millis(5));
            }
        }

        fn screen(&mut self) -> String {
            let id = self.tab();
            self.bench.core.screen(&id)
        }

        fn show(&mut self, label: &str) {
            let screen = self.screen();
            let lines: Vec<_> = screen
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            let end = lines[lines.len().saturating_sub(14)..].join("\n              | ");
            self.notes
                .add(format!("screen {label}:\n              | {end}"));
        }

        fn types(&mut self, label: &str, keys: &str) {
            let id = self.tab();
            self.notes.add(format!("person: {label}"));
            self.bench.core.types(&id, keys);
        }

        /// The message stands in the input and is not sent.
        fn drafts(&mut self, word: &str) {
            let message = order(&self.id, word);
            self.types(&format!("types \"{word}\""), &message);
            self.wait("the message in the input", |scene, _| {
                scene.screen().contains(&message)
            });
        }

        fn sends(&mut self, word: &str) {
            self.drafts(word);
            self.types("Enter", "\r");
        }

        fn asked(&mut self, word: &str, count: usize) {
            self.wait(&format!("request {count} of {word}"), |scene, _| {
                scene.notes.asked(word) >= count
            });
        }

        fn releases(&mut self, name: &str) {
            self.notes.add(format!("scene: lets \"{name}\" go"));
            fs::write(self.folder.join(name), []).unwrap();
        }

        fn reports(&self) -> Vec<(u128, Value)> {
            let Ok(files) = fs::read_dir(&self.folder) else {
                return Vec::new();
            };
            files
                .filter_map(|file| {
                    let path = file.ok()?.path();
                    path.extension().filter(|kind| *kind == "json")?;
                    let text = fs::read_to_string(path).ok()?;
                    let (at, report) = text.split_once('\n')?;
                    Some((at.parse().ok()?, serde_json::from_str(report).ok()?))
                })
                .collect()
        }

        /// How often the agent's own turn has ended with a `Stop`.
        fn stops(&self) -> usize {
            self.reports()
                .iter()
                .filter(|(_, report)| report["hookEventName"] == "Stop" && own(report))
                .count()
        }

        fn stopped(&mut self, count: usize) {
            self.wait(&format!("Stop {count}"), |scene, _| scene.stops() >= count);
        }

        /// The account becomes a subscription at its ceiling. It started with a key, since only so the
        /// client reaches the stand-in, and only a subscription has a ceiling. Nothing tells the core.
        fn reaches_the_ceiling(&mut self) {
            let state = self.bench.core.root.join("state/ade.sqlite3");
            let db = rusqlite::Connection::open(state).unwrap();
            db.busy_timeout(STEP).unwrap();
            let at = |later: u64| {
                let at = SystemTime::now() + Duration::from_secs(later);
                let at = chrono::DateTime::<chrono::Utc>::from(at);
                (
                    at.timestamp_millis(),
                    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                )
            };
            let (read, read_at) = at(0);
            let (_, resets_at) = at(3600);
            let reading = json!({"source": "agy_usage", "read_at": read_at, "verdict": "room",
                "windows": [{"name": "five_hour", "used_percent": 60, "resets_at": resets_at,
                    "window_minutes": 300, "reached": false}]});
            let account = self.bench.account.as_str().unwrap();
            db.execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(account_id) DO UPDATE SET reading = excluded.reading,
                     read_at = excluded.read_at",
                rusqlite::params![account, reading.to_string(), read],
            )
            .unwrap();
            let changed = db.execute(
                "UPDATE accounts SET kind = 'subscription', overage = 'none',
                     limit_ceiling_percent = 50 WHERE id = ?1",
                [account],
            );
            assert_eq!(changed.unwrap(), 1);
            self.notes.add("scene: the account is over its ceiling");
        }

        fn runs(&mut self, why: &str) {
            assert_eq!(self.look()["state"], "running", "{why}");
        }

        fn stopped_by_the_core(&mut self) {
            self.wait("the stop at the ceiling", |_, tab| {
                tab["state"] != "running"
            });
            self.watch("it is stopped", 2);
        }

        fn dialog(&mut self) {
            self.wait("a permission dialog", |_, tab| {
                tab["agent"]["state"] == "waiting_approval"
            });
        }
    }

    impl Drop for Scene {
        fn drop(&mut self) {
            self.end_burst();
            let lines = &self.notes.lines;
            let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner).clone();
            for (at, report) in self.reports() {
                lines.push((at, describe(&report)));
            }
            lines.sort();
            let zero = lines.first().map_or(0, |(at, _)| *at);
            let lines: Vec<_> = lines
                .iter()
                .map(|(at, line)| format!("{:>9.3} s  {line}", (at - zero) as f64 / 1e9))
                .collect();
            println!(
                "turn probe {}:\n{}\nend of {}",
                self.id,
                lines.join("\n"),
                self.id
            );
        }
    }

    pub(super) fn command() {
        let mut scene = Scene::start("probecommand", "full", "command");
        scene.stopped(1);
        scene.watch("the turn is over and its command runs", 30);
        scene.drafts("draft");
        scene.releases("command");
        scene.stopped(2);
        scene.watch("nothing runs, the draft stands", 5);
    }

    pub(super) fn subagent() {
        let mut scene = Scene::start("probesubagent", "full", "subagent");
        scene.stopped(1);
        scene.watch("the first Stop of the agent has come", 20);
        scene.show("beside the subagent");
        scene.releases("child");
        scene.watch("the subagent has its answer", 20);
        scene.show("after the subagent");
    }

    pub(super) fn questions() {
        let mut scene = Scene::start("probeask", "default", "ask");
        scene.wait("the question", |scene, _| scene.screen().contains(QUESTION));
        scene.watch("the question is open", 10);
        scene.show("with the question");
        for _ in 0..4 {
            if scene.notes.asked("ask") > 1 {
                break;
            }
            scene.types("Enter at the question", "\r");
            scene.watch("after Enter", 2);
        }
        scene.asked("ask", 2);
        scene.dialog();
        scene.watch("the first dialog is open", 10);
        scene.show("with the first dialog");
        scene.types("Enter at the dialog", "\r");
        scene.wait("the first command", |scene, _| {
            scene.folder.join("by-enter").exists()
        });
        scene.asked("ask", 3);
        scene.dialog();
        scene.watch("the second dialog is open", 2);
        scene.types("the digit 1 at the dialog", "1");
        scene.watch("after the digit", 3);
        if !scene.folder.join("by-digit").exists() {
            scene.show("the digit alone was no answer");
            scene.types("Enter at the dialog", "\r");
        }
        scene.stopped(1);
        scene.watch("the turn is over", 5);
    }

    pub(super) fn ceiling() {
        let mut scene = Scene::start("probeceiling", "full", "hold1");
        scene.asked("hold1", 1);
        scene.reaches_the_ceiling();
        scene.watch("a turn over the ceiling", 4);
        scene.runs("a turn is never cut");
        scene.releases("hold1");
        scene.stopped(1);
        scene.stopped_by_the_core();
        drop(scene);

        let mut scene = Scene::start("probebeside", "full", "command");
        scene.asked("command", 1);
        scene.reaches_the_ceiling();
        scene.stopped(1);
        scene.watch("the command holds the stop", 8);
        scene.runs("a command holds the stop");
        assert!(
            !scene.look()["gate_waits_until"].is_null(),
            "it says until when"
        );
        scene.releases("command");
        scene.stopped(2);
        scene.stopped_by_the_core();
    }

    pub(super) fn digits() {
        let mut scene = Scene::start("probedigits", "default", "digits");
        scene.wait("the question", |scene, _| scene.screen().contains(QUESTION));
        scene.watch("the question is open", 2);
        scene.types("the digit 2 at the question", "2");
        scene.watch("after the digit", 3);
        scene.show("after the digit at the question");
        for _ in 0..4 {
            if scene.notes.asked("digits") > 1 {
                break;
            }
            scene.types("Enter at the question", "\r");
            scene.watch("after Enter", 2);
        }
        scene.asked("digits", 2);
        scene.watch("the second question is open", 2);
        scene.types("the digit 3 at the second question", "3");
        scene.watch("after the digit 3", 2);
        scene.show("after the digit 3");
        scene.types("own words", "neither of them");
        scene.watch("own words stand in the question", 2);
        scene.show("with own words");
        for _ in 0..3 {
            if scene.notes.asked("digits") > 2 {
                break;
            }
            scene.types("Enter after own words", "\r");
            scene.watch("after own words", 2);
        }
        scene.asked("digits", 3);
        scene.dialog();
        scene.watch("the dialog is open", 2);
        scene.types("the digit 1 at the dialog", "1");
        scene.wait("the approved command", |scene, _| {
            scene.folder.join("long-began").exists()
        });
        scene.watch("the approved command runs", 2);
        scene.drafts("draft");
        scene.watch("a draft beside the approved command", 2);
        scene.releases("long");
        scene.stopped(1);
        scene.watch("the turn is over, the draft stands", 4);
        scene.show("with the draft");

        scene.types("Enter", "\r");
        scene.stopped(2);
        scene.sends("skip");
        scene.asked("skip", 1);
        scene.watch("a question to skip", 2);
        scene.types("Escape at the question", "\x1b");
        scene.watch("after Escape at the question", 6);
        scene.show("after Escape at the question");

        scene.stopped(3);
        scene.sends("back");
        scene.asked("back", 1);
        scene.watch("a question to go back in", 2);
        scene.types("the digit 3", "3");
        scene.watch("the field for own words", 1);
        scene.types("Escape in the field", "\x1b");
        scene.watch("after Escape in the field", 2);
        scene.show("after Escape in the field");
        scene.types("the digit 1 after it", "1");
        scene.watch("after the choice", 6);
        scene.show("after the choice");
    }

    pub(super) fn input() {
        let mut scene = Scene::start("probeinput", "full", "first");
        scene.stopped(1);
        scene.watch("an idle tab", 12);

        scene.drafts("second");
        scene.watch("a draft stands", 4);
        scene.types("Enter", "\r");
        scene.stopped(2);
        scene.watch("the turn of the sent draft is over", 4);

        scene.sends("hold1");
        scene.asked("hold1", 1);
        scene.watch("a turn runs", 2);
        scene.types("Escape", "\x1b");
        scene.watch("after Escape", 10);
        scene.show("after Escape");
        scene.releases("hold1");

        // The next message soon after Escape: can the `idle` of the cut turn come late? Text written
        // in the same moment as Escape loses its first letter: both arrive as one key with Alt.
        for (round, gap) in [100, 250, 600].into_iter().enumerate() {
            let (cut, next) = (format!("hold2{round}"), format!("hold3{round}"));
            scene.sends(&cut);
            scene.asked(&cut, 1);
            thread::sleep(Duration::from_millis(500));
            scene.types("Escape", "\x1b");
            thread::sleep(Duration::from_millis(gap));
            scene.sends(&next);
            scene.watch("just after Enter", 1);
            scene.releases(&cut);
            scene.asked(&next, 1);
            scene.watch("the turn after Escape runs", 3);
            let before = scene.stops();
            scene.releases(&next);
            scene.stopped(before + 1);
            scene.watch("it is over", 1);
        }

        // The next message soon after a Stop: the `idle` of the ended turn comes after its Stop.
        for (round, gap) in [0, 50, 150].into_iter().enumerate() {
            let (first, next) = (format!("hold4{round}"), format!("hold5{round}"));
            scene.sends(&first);
            scene.asked(&first, 1);
            scene.drafts(&next);
            let before = scene.stops();
            scene.releases(&first);
            scene.stopped(before + 1);
            thread::sleep(Duration::from_millis(gap));
            scene.types("Enter", "\r");
            scene.asked(&next, 1);
            scene.watch("the turn after a Stop runs", 3);
            scene.releases(&next);
            scene.stopped(before + 2);
            scene.watch("it is over", 1);
        }

        let session = scene.look()["agent"]["session"]["id"].clone();
        let role = scene.started["role"]["id"].clone();
        let generation = scene.started["terminal"]["generation"].clone();
        scene.notes.add("core: agent.stop begins");
        let args = json!({"role_id": role, "expect_generation": generation});
        let stopped = scene.bench.core.write("agent.stop", args);
        scene
            .notes
            .add(format!("core: agent.stop is done: {stopped}"));
        let before = scene.stops();
        let prompt = order(&scene.id, "resumed");
        let args = json!({"role_id": role, "expect_generation": generation, "session": "resume",
            "prompt": prompt, "profile": {"permission": "full"}});
        scene.started = scene.bench.core.write("agent.relaunch", args);
        scene.stopped(before + 1);
        scene.watch("the resumed turn is over", 5);
        let resumed = scene.look()["agent"]["session"]["id"].clone();
        scene
            .notes
            .add(format!("core: the same session: {}", resumed == session));
        assert_eq!(resumed, session);

        // Escape and Enter over a line that stands already: only seen, nothing depends on it.
        scene.sends("hold6");
        scene.asked("hold6", 1);
        scene.drafts("hold7");
        scene.types("Escape", "\x1b");
        thread::sleep(Duration::from_millis(60));
        scene.types("Enter", "\r");
        scene.watch("Enter 60 ms after Escape", 4);
        scene.show("Enter 60 ms after Escape");
        scene.releases("hold6");
        scene.releases("hold7");
        scene.watch("both let go", 2);
    }
}
