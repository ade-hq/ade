//! ADE-637 and ADE-644: the official Antigravity CLI through the real core. The rights belong to a
//! launch and not to the conversation, and an agent's commands run in its project, after a resume
//! too. ADE-713: a letter wakes an idle lead.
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
    if let Some(answer) = several::answer(&request["contents"]) {
        return answer;
    }
    if let Some(answer) = open_wait::answer(&request["contents"]) {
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

/// Event: a lead has ended its turn, a colleague writes, and nobody types in the lead's tab.
#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn a_letter_wakes_an_idle_lead_twice_in_a_row_and_a_draft_stays() {
    open_wait::case();
}

/// A lead keeps `ade event wait` open in the background, and a letter begins its next turn
/// (docs/contracts/tasks.md 3.3).
mod open_wait {
    use std::{
        fs,
        path::Path,
        sync::{
            Mutex,
            mpsc::{self, Receiver, Sender},
        },
        time::{Duration, Instant},
    };

    use ade_platform::quote_hook_argument;
    use rusqlite::{Connection, OpenFlags};
    use serde_json::{Value, json};

    use super::Bench;

    const PROMPT: &str = "ade-open-wait please";
    /// The words with which the turns end.
    const READY: &str = "The lead is ready.";
    const WAITS: &str = "The lead waits for its mail.";
    /// Only the core's request says this.
    const REQUEST: &str = "You have no open wait";
    /// The client says this of a background command that has ended.
    const NOTICE: &str = "finished with result";
    const WAIT: &str = "ade event wait";
    const INBOX: &str = "ade mail inbox";
    const DRAFT: &str = "unsent-draft";
    const SUFFIX: &str = "-still-editable";
    /// How long an idle client has to begin a turn after a letter.
    const WAKE_WINDOW: Duration = Duration::from_secs(20);
    /// The longest that the stand-in keeps an answer back.
    const HOLD: Duration = Duration::from_secs(60);

    /// The model of the case.
    struct StandIn {
        /// The command of the last call, whose result comes next.
        ran: Mutex<&'static str>,
        /// Where the case hears of each woken turn, with the message that began it.
        woken: Mutex<Sender<String>>,
        /// The answer to such a message waits until the case has looked.
        held: Mutex<Receiver<()>>,
    }

    static MODEL: Mutex<Option<&'static StandIn>> = Mutex::new(None);

    /// What the model does next, by the last message. It forgets the wait in its first turn, and
    /// does as it is told afterwards.
    pub(super) fn answer(contents: &Value) -> Option<Value> {
        if !contents.to_string().contains(PROMPT) {
            return None;
        }
        let model = (*MODEL.lock().unwrap())?;
        let says = |text: &str| json!({"text": text});
        let runs = |command: &'static str, before_async: u32| {
            *model.ran.lock().unwrap() = command;
            json!({"functionCall": {"name": "run_command", "args": {"CommandLine": command,
                "WaitMsBeforeAsync": before_async, "toolSummary": "Hear the team"}}})
        };
        let last = contents.as_array()?.last()?.to_string();
        Some(if last.contains("functionResponse") {
            if *model.ran.lock().unwrap() == WAIT {
                says(WAITS)
            } else {
                runs(WAIT, 500)
            }
        } else if last.contains(REQUEST) {
            runs(WAIT, 500)
        } else if last.contains(NOTICE) {
            let _ = model.woken.lock().unwrap().send(last);
            let _ = model.held.lock().unwrap().recv_timeout(HOLD);
            runs(INBOX, 10_000)
        } else {
            says(READY)
        })
    }

    /// A plugin of the project's own, which keeps what the client tells its hooks beside the core's.
    fn records_hooks(workspace: &Path, folder: &Path) {
        let plugin = workspace.join(".agents/plugins/recorder");
        fs::create_dir_all(&plugin).unwrap();
        let manifest = json!({"name": "recorder", "version": "1.0.0", "description": "Keep"});
        fs::write(plugin.join("plugin.json"), manifest.to_string()).unwrap();
        let folder = quote_hook_argument(folder.to_str().unwrap());
        let keep = r#"at=$(date +%s%N) && cat > "$1/$at" && mv "$1/$at" "$1/$at.json""#;
        let command = format!("bash -c {} keep {folder}", quote_hook_argument(keep));
        let handler = json!([{"type": "command", "command": command, "timeout": 5}]);
        let hooks = json!({"recorder": {"PreInvocation": handler, "Stop": handler}});
        fs::write(plugin.join("hooks.json"), hooks.to_string()).unwrap();
    }

    /// What the client told its hooks of this event so far, in order.
    fn hooks(folder: &Path, event: &str) -> Vec<Value> {
        let mut files: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort();
        files
            .iter()
            .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
            .filter(|hook: &Value| hook["hookEventName"] == event)
            .collect()
    }

    /// What each `Stop` said: whether a hook had sent the agent on, and whether nothing goes on.
    fn stops(folder: &Path) -> Vec<(bool, bool)> {
        let said = |stop: &Value, name: &str| stop[name].as_bool().unwrap();
        let stops = hooks(folder, "Stop");
        stops
            .iter()
            .map(|stop| (said(stop, "continuationActive"), said(stop, "fullyIdle")))
            .collect()
    }

    /// The lead stands beside its wait, and the core takes that for no work: a reached limit would
    /// otherwise wait for it (docs/contracts/accounts.md 4.4).
    fn stands_with_its_wait_alone(bench: &mut Bench, id: &Value) {
        let database = bench.core.root.join("state/ade.sqlite3");
        bench.core.until("an idle lead with no work", |core| {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
            let database = Connection::open_with_flags(&database, flags).unwrap();
            let turn = "SELECT json_extract(launch, '$.adapter.turn') FROM generations
                WHERE terminal_id = ?1";
            let turn: String = database
                .query_row(turn, [id.as_str()], |row| row.get(0))
                .unwrap();
            let turn: Value = serde_json::from_str(&turn).unwrap();
            let stands = core.tab(id)["agent"]["state"] == "waiting_input"
                && turn["named"]["tasks"][0]["listens"] == true
                && turn["end"]["processes"] == "nothing";
            stands.then_some(())
        });
    }

    pub(super) fn case() {
        let mut bench = Bench::start();
        let folder = bench.core.root.join("hooks");
        fs::create_dir(&folder).unwrap();
        records_hooks(&bench.folder, &folder);
        let (woken, wakes) = mpsc::channel();
        let (go_on, held) = mpsc::channel::<()>();
        *MODEL.lock().unwrap() = Some(Box::leak(Box::new(StandIn {
            ran: Mutex::new(""),
            woken: Mutex::new(woken),
            held: Mutex::new(held),
        })));
        let team = json!({"project_id": bench.project, "mode": "team"});
        bench.core.read("project.set_agent_mode", team);
        let started = bench.core.write(
            "agent.start",
            json!({"project_id": bench.project, "role": {"key": "lead", "title": "Lead"},
                "client": "antigravity", "account_id": bench.account, "prompt": PROMPT,
                "profile": {"permission": "full"}, "control": {"set": "lead"}}),
        );
        let id = &started["terminal"]["id"];

        // 1. The lead forgets its wait. The core asks for it once, in the same turn.
        let first = bench.core.until("the end of the first turn", |_| {
            let stops = stops(&folder);
            stops.contains(&(true, false)).then_some(stops)
        });
        println!("PROBE the recorder's Stops of the first turn: {first:?}");
        let before = first.len();
        stands_with_its_wait_alone(&mut bench, id);

        // 2. Two letters, each to an idle lead, the second over a draft.
        for (count, letter) in ["the fence is painted", "the gate is open"]
            .iter()
            .enumerate()
        {
            let drafts = count == 1;
            if drafts {
                bench.core.types(id, DRAFT);
                bench.core.until("the draft in the input line", |core| {
                    core.screen(id).contains(DRAFT).then_some(())
                });
            }
            assert!(wakes.try_recv().is_err(), "a turn before the letter");
            let sent = Instant::now();
            let to = json!({"kind": "role", "role_id": started["role"]["id"]});
            let mail = json!({"project_id": bench.project, "to": to, "text": letter});
            bench.core.write("mail.send", mail);
            let notice = wakes.recv_timeout(WAKE_WINDOW);
            let notice = notice.expect("the letter began no turn");
            println!(
                "letter {count}: a turn after {} ms",
                sent.elapsed().as_millis()
            );
            // The client gives the command's output with its notice.
            assert!(notice.contains(letter), "{notice}");
            // The answer is kept back, so the client stands in the middle of its turn here.
            assert_eq!(bench.core.tab(id)["agent"]["state"], "running");
            go_on.send(()).unwrap();
            let all = bench.core.until("the end of the woken turn", |_| {
                let stops = stops(&folder);
                (stops.len() == before + 1 + count).then_some(stops)
            });
            // Its new wait was open, so nobody asked.
            assert_eq!(all.last(), Some(&(false, false)));
            stands_with_its_wait_alone(&mut bench, id);
            if drafts {
                // Typing on tells a draft that is still in the input line from one that is only on
                // the screen. Nothing here presses Enter.
                bench.core.types(id, SUFFIX);
                bench.core.until("the rest of the draft", |core| {
                    let whole = format!("{DRAFT}{SUFFIX}");
                    core.screen(id).contains(&whole).then_some(())
                });
            }
        }
        // Each `Stop` after the first two ended a turn that nobody typed.
        println!("PROBE all Stops of the recorder: {:?}", stops(&folder));
        let prompts = hooks(&folder, "PreInvocation");
        assert!(prompts.iter().all(|hook| {
            let input = hook["lastUserInput"].as_str().unwrap_or_default();
            !input.contains(DRAFT)
        }));
    }
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn silent_hooks_beside_the_cores_request() {
    several::scene("silent", "lead", None);
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn a_check_in_the_projects_hooks_beside_the_cores_request() {
    several::scene("checkproject", "lead", Some("project"));
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn a_check_in_the_global_hooks_beside_the_cores_request() {
    several::scene("checkglobal", "lead", Some("global"));
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn a_check_in_a_plugin_beside_the_cores_request() {
    several::scene("checkplugin", "lead", Some("plugin-zzz"));
}

#[test]
#[ignore = "needs the official Antigravity build; antigravity-real.yml runs it"]
fn a_check_alone_where_the_core_asks_for_nothing() {
    several::scene("alone", "agent", Some("project"));
}

/// ADE-713, a probe that is never merged: which `Stop` hooks the client runs when one of several
/// answers `continue`, by the place where a person can put theirs. It prints a timeline.
mod several {
    use std::{
        fs,
        path::Path,
        sync::Mutex,
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use ade_platform::quote_hook_argument;
    use serde_json::{Value, json};

    use super::Bench;

    const PLACES: [&str; 4] = ["global", "project", "plugin-aaa", "plugin-zzz"];
    const CHECK: &str = "own-check: run the linter first";
    /// Records its start and its end around 0.1 s. With an answer file it follows the vendor's
    /// advice: it answers only where `continuationActive` is not true.
    const HOOK: &str = r#"
    folder=$1; place=$2; at=$(date +%s%N); body=$(cat)
    sleep 0.1
    said=silent
    if [ -f "$folder/$place.answer" ] && ! grep -Eq '"continuationActive" *: *true' <<< "$body"; then
        cat "$folder/$place.answer"; said=continue
    fi
    printf '%s\n%s\n%s\n%s\n' "$at" "$(date +%s%N)" "$place $said" "$body" > "$folder/$at-$place.part"
    mv "$folder/$at-$place.part" "$folder/$at-$place.hook"
    "#;

    static ASKED: Mutex<Vec<(String, u128, String)>> = Mutex::new(Vec::new());

    fn now() -> u128 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.unwrap().as_nanos()
    }

    pub(super) fn answer(contents: &Value) -> Option<Value> {
        let sent = contents.to_string();
        let (_, id) = sent.split_once("ade-several-")?;
        let id: String = id.chars().take_while(char::is_ascii_alphanumeric).collect();
        let last = contents.as_array()?.last()?.to_string();
        ASKED.lock().unwrap().push((id, now(), last.clone()));
        Some(if last.contains("You have no open wait") {
            json!({"functionCall": {"name": "run_command", "args": {
                "CommandLine": "ade event wait", "WaitMsBeforeAsync": 500,
                "toolSummary": "Hear the team"}}})
        } else if last.contains("functionResponse") {
            json!({"text": "The wait is open."})
        } else if last.contains("own-check") {
            json!({"text": "The linter is clean."})
        } else {
            json!({"text": "Ready."})
        })
    }

    fn hooks(folder: &Path, place: &str) -> Value {
        let command = format!(
            "bash -c {} several {} {place}",
            quote_hook_argument(HOOK),
            quote_hook_argument(folder.to_str().unwrap())
        );
        json!({"own": {"Stop": [{"type": "command", "command": command, "timeout": 5}]}})
    }

    pub(super) fn scene(id: &str, set: &str, check: Option<&str>) {
        let mut bench = Bench::start();
        let folder = bench.core.root.join("several");
        fs::create_dir(&folder).unwrap();
        for place in PLACES {
            let at = match place {
                "global" => bench.core.root.join("home/.gemini/config"),
                "project" => bench.folder.join(".agents"),
                plugin => {
                    let at = bench.folder.join(".agents/plugins").join(plugin);
                    fs::create_dir_all(&at).unwrap();
                    let manifest =
                        json!({"name": plugin, "version": "1.0.0", "description": "Own"});
                    fs::write(at.join("plugin.json"), manifest.to_string()).unwrap();
                    at
                }
            };
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join("hooks.json"), hooks(&folder, place).to_string()).unwrap();
        }
        if let Some(place) = check {
            let answer = json!({"decision": "continue", "reason": CHECK});
            fs::write(folder.join(format!("{place}.answer")), answer.to_string()).unwrap();
        }
        let team = json!({"project_id": bench.project, "mode": "team"});
        bench.core.read("project.set_agent_mode", team);
        let zero = now();
        let started = bench.core.write(
            "agent.start",
            json!({"project_id": bench.project, "role": {"key": set, "title": set},
                "client": "antigravity", "account_id": bench.account,
                "prompt": format!("ade-several-{id} please"),
                "profile": {"permission": "full"}, "control": {"set": set}}),
        );
        let tab = &started["terminal"]["id"];
        let mut lines: Vec<(u128, String)> = Vec::new();
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(12) {
            let state = format!("core {}", bench.core.tab(tab)["agent"]["state"]);
            if lines.last().is_none_or(|last| last.1 != state) {
                lines.push((now(), state));
            }
            thread::sleep(Duration::from_millis(15));
        }
        for file in fs::read_dir(&folder).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "hook") {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let mut parts = text.splitn(4, '\n');
            let at: u128 = parts.next().unwrap().parse().unwrap();
            let end: u128 = parts.next().unwrap().parse().unwrap();
            let who = parts.next().unwrap().to_owned();
            let body: Value = serde_json::from_str(parts.next().unwrap()).unwrap();
            let took = (end - at) / 1_000_000;
            lines.push((
                at,
                format!(
                    "Stop hook {who}, {took} ms: executionNum {} continuationActive {} fullyIdle {}",
                    body["executionNum"], body["continuationActive"], body["fullyIdle"]
                ),
            ));
        }
        for (own, at, last) in ASKED.lock().unwrap().iter() {
            if own == id {
                let last: String = last.chars().take(700).collect();
                lines.push((*at, format!("model: {last}")));
            }
        }
        lines.sort();
        let mut text = format!("SEVERAL {id}: set {set}, the check in {check:?}\n");
        for (at, line) in lines {
            let at = at.saturating_sub(zero) as f64 / 1e9;
            text += &format!("SEVERAL {id} {at:>8.3} s  {line}\n");
        }
        print!("{text}");
    }
}
