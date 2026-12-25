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
    if let Some(answer) = continues::answer(&request["contents"]) {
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
fn a_stop_hook_sends_the_agent_on_once_a_turn() {
    continues::probe();
}

/// ADE-713, a probe that is never merged: what the client does when a `Stop` hook answers
/// `{"decision": "continue", "reason": ...}` (https://antigravity.google/docs/hooks). The hook is one
/// of the project's own, beside the core's. It answers so at every `Stop` that does not say
/// `continuationActive: true`. The timeline that it prints is the result.
mod continues {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::Mutex,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use ade_platform::quote_hook_argument;
    use serde_json::{Value, json};

    use super::Bench;

    /// The core's own words, to see what the client makes of `<` and `>`.
    const REASON: &str = "You have 1 unread message. Read it: ade mail inbox. Confirm it: ade mail ack <id>. Then start your wait in the background: ade event wait";
    const SECOND: &str = "ade-continue-second";
    const STEP: Duration = Duration::from_secs(60);
    /// Long enough to see a `Stop` or a request that should not come.
    const QUIET: Duration = Duration::from_secs(4);
    /// No more answers than this, should the client never say that a turn was sent on.
    const HOOK: &str = r#"
    folder=$1; event=$2; at=$(date +%s%N)
    cat > "$folder/$at.part"
    if [ "$event" = Stop ] && ! grep -Eq '"continuationActive" *: *true' "$folder/$at.part" &&
        [ "$(ls "$folder" | grep -c '\.answered$')" -lt 8 ]; then
        touch "$folder/$at.answered"
        cat "$folder/answer"
    fi
    mv "$folder/$at.part" "$folder/$at-$event.json"
    "#;
    const COMMAND: &str = r#"
    while [ ! -f "$1/release" ]; do sleep 0.05; done
    printf 'the held command is over\n'
    "#;

    /// The folder of the scene and what the model was asked, with the time.
    static SCENE: Mutex<Option<(PathBuf, Vec<(u128, String)>)>> = Mutex::new(None);

    fn now() -> u128 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.unwrap().as_nanos()
    }

    pub(super) fn answer(contents: &Value) -> Option<Value> {
        let mut scene = SCENE.lock().unwrap();
        let (folder, asked) = scene.as_mut()?;
        if !contents.to_string().contains(&*folder.to_string_lossy()) {
            return None;
        }
        let last = contents.as_array()?.last()?;
        let text = last.to_string();
        asked.push((now(), text.clone()));
        // The last part alone: the client can put several messages into one.
        let part = last["parts"].as_array()?.last()?.to_string();
        if part.contains(SECOND) {
            let script = quote_hook_argument(COMMAND);
            let folder = quote_hook_argument(folder.to_str().unwrap());
            return Some(json!({"functionCall": {"name": "run_command", "args": {
                "CommandLine": format!("timeout 180 bash -c {script} held {folder}"),
                "WaitMsBeforeAsync": 500, "toolSummary": "Hold the command"}}}));
        }
        Some(json!({"text": format!("answer {}", asked.len())}))
    }

    fn records_hooks(workspace: &Path, folder: &Path) {
        let plugin = workspace.join(".agents/plugins/continue-probe");
        fs::create_dir_all(&plugin).unwrap();
        let manifest = json!({"name": "continue-probe", "version": "1.0.0",
            "description": "Send the agent on at its Stop"});
        fs::write(plugin.join("plugin.json"), manifest.to_string()).unwrap();
        let script = quote_hook_argument(HOOK);
        let place = quote_hook_argument(folder.to_str().unwrap());
        let handler = |event: &str| {
            json!([{"type": "command", "timeout": 5,
                "command": format!("bash -c {script} probe {place} {event}")}])
        };
        let hooks = json!({"continue-probe": {"PreInvocation": handler("PreInvocation"),
            "PostInvocation": handler("PostInvocation"), "Stop": handler("Stop")}});
        fs::write(plugin.join("hooks.json"), hooks.to_string()).unwrap();
        let answer = json!({"decision": "continue", "reason": REASON});
        fs::write(folder.join("answer"), answer.to_string()).unwrap();
    }

    fn hooks(folder: &Path) -> Vec<(u128, String, Value)> {
        let files = fs::read_dir(folder).unwrap();
        let mut hooks: Vec<_> = files
            .filter_map(|file| {
                let path = file.unwrap().path();
                let name = path
                    .file_name()?
                    .to_str()?
                    .strip_suffix(".json")?
                    .to_owned();
                let (at, event) = name.split_once('-')?;
                let body = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                Some((at.parse().unwrap(), event.to_owned(), body))
            })
            .collect();
        hooks.sort_by_key(|hook| hook.0);
        hooks
    }

    fn count(folder: &Path) -> usize {
        let hooks = hooks(folder).into_iter();
        hooks.filter(|hook| hook.1 == "Stop").count()
    }

    /// Follows the core's state until `stops` more hooks of that name and a quiet time have passed.
    fn follow(
        bench: &mut Bench,
        id: &Value,
        folder: &Path,
        stops: usize,
        states: &mut Vec<(u128, String)>,
    ) {
        let began = Instant::now();
        let mut reached = None;
        loop {
            let state = bench.core.tab(id)["agent"]["state"].to_string();
            if states.last().is_none_or(|last| last.1 != state) {
                states.push((now(), state));
            }
            if reached.is_none() && count(folder) >= stops {
                reached = Some(Instant::now());
            }
            if reached.is_some_and(|at| at.elapsed() > QUIET) {
                return;
            }
            if began.elapsed() > STEP {
                println!("NOT REACHED: {stops} Stop hooks, {} came", count(folder));
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(super) fn probe() {
        let mut bench = Bench::start();
        let folder = bench.core.root.join("continue-probe");
        fs::create_dir(&folder).unwrap();
        records_hooks(&bench.folder, &folder);
        *SCENE.lock().unwrap() = Some((folder.clone(), Vec::new()));
        let zero = now();
        let prompt = format!("ade-continue-first {}", folder.display());
        let started = bench.core.write(
            "agent.start",
            json!({"project_id": bench.project, "role": {"key": "agent", "title": "Agent"},
                "client": "antigravity", "account_id": bench.account, "prompt": prompt,
                "profile": {"permission": "full"}}),
        );
        let id = started["terminal"]["id"].clone();
        let mut states = Vec::new();
        let mut marks = vec![(
            now(),
            "the first message, nothing in the background".to_owned(),
        )];
        follow(&mut bench, &id, &folder, 2, &mut states);
        let first = count(&folder);
        marks.push((
            now(),
            "the second message, with a command that runs on".into(),
        ));
        bench.core.types(&id, SECOND);
        bench.core.until("the message in the input line", |core| {
            core.screen(&id).contains(SECOND).then_some(())
        });
        bench.core.types(&id, "\r");
        follow(&mut bench, &id, &folder, first + 2, &mut states);
        let second = count(&folder);
        marks.push((now(), "the command ends".into()));
        fs::write(folder.join("release"), []).unwrap();
        follow(&mut bench, &id, &folder, second + 2, &mut states);
        let all = count(&folder);

        let asked = SCENE.lock().unwrap().take().unwrap().1;
        let mut lines: Vec<(u128, String)> = Vec::new();
        for (at, event, body) in hooks(&folder) {
            let keys = [
                "invocationNum",
                "initialNumSteps",
                "executionNum",
                "continuationActive",
                "fullyIdle",
                "terminationReason",
                "error",
                "lastUserInput",
            ];
            let kept: serde_json::Map<_, _> = keys
                .iter()
                .filter_map(|key| Some(((*key).to_owned(), body.get(key)?.clone())))
                .collect();
            let same = body["conversationId"] == body["rootConversationId"];
            lines.push((
                at,
                format!("hook {event} (root: {same}): {}", Value::Object(kept)),
            ));
        }
        lines.extend(
            states
                .into_iter()
                .map(|(at, state)| (at, format!("core {state}"))),
        );
        lines.extend(
            marks
                .into_iter()
                .map(|(at, mark)| (at, format!("--- {mark}"))),
        );
        for (at, text) in &asked {
            let text: String = text.chars().take(1_200).collect();
            lines.push((*at, format!("model: {text}")));
        }
        lines.sort();
        println!("continue probe:");
        for (at, line) in lines {
            println!("{:>9.3} s  {line}", at.saturating_sub(zero) as f64 / 1e9);
        }
        println!(
            "Stop hooks by turn: {first}, {}, {}",
            second - first,
            all - second
        );
        println!("screen:\n{}", bench.core.screen(&id));
        assert!(
            asked
                .iter()
                .any(|(_, text)| text.contains("You have 1 unread message")),
            "the reason never reached the model"
        );
    }
}
