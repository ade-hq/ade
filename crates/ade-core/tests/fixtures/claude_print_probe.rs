//! PROBE of ADE-741, never to be merged: what an agent in the dialogue view says at a limit and
//! beside it, and whether a question stands at the computer while its hook is held (ADE-724).
//! It prints what came and judges nothing.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use chrono::{TimeDelta, Utc};
use serde_json::{Value, json};

use super::{
    Core, KEPT, PROJECTS, Request, StandIn, account, core, greeting, news, processes, refusal,
    rests, saved, stand_in, start, team, whole_answer,
};

/// With these words in a message the model runs the command of its account's fault.
pub const RUN: &str = "Run it";
/// The seconds after which the window of one scene begins anew.
const RESET: u64 = 40;

#[derive(Clone, Default)]
pub struct Fault {
    pub kind: &'static str,
    pub command: Option<String>,
}

/// The headers of an account whose windows are neither free nor used up as a whole.
pub fn windows(service: &StandIn, account: &str) -> Option<String> {
    // The limit of one model is told only where that model is asked.
    let kind = service.fault(account).kind;
    (kind != "model").then(|| rows(service, account, kind))?
}

fn rows(service: &StandIn, account: &str, kind: &str) -> Option<String> {
    let reset = service.reset_of(account).timestamp();
    let week = reset + TimeDelta::days(5).num_seconds();
    let (reset, week) = (reset.to_string(), week.to_string());
    let (reset, week) = (reset.as_str(), week.as_str());
    let rows: Vec<(&str, &str)> = match kind {
        "model" => vec![
            ("status", "rejected"),
            ("reset", week),
            ("representative-claim", "seven_day_opus"),
            ("5h-status", "allowed"),
            ("5h-reset", reset),
            ("5h-utilization", "0.4"),
            ("7d-status", "allowed"),
            ("7d-reset", week),
            ("7d-utilization", "0.5"),
            ("7d_opus-status", "rejected"),
            ("7d_opus-reset", week),
            ("7d_opus-utilization", "1.0"),
            ("overage-status", "rejected"),
            ("overage-disabled-reason", "org_level_disabled"),
        ],
        "overage" => vec![
            ("status", "rejected"),
            ("reset", reset),
            ("representative-claim", "five_hour"),
            ("5h-status", "rejected"),
            ("5h-reset", reset),
            ("5h-utilization", "1.0"),
            ("7d-status", "allowed"),
            ("7d-reset", week),
            ("7d-utilization", "0.5"),
            ("overage-status", "allowed"),
            ("overage-reset", week),
            ("overage-in-use", "true"),
        ],
        "warning" => vec![
            ("status", "allowed_warning"),
            ("reset", reset),
            ("representative-claim", "five_hour"),
            ("5h-status", "allowed_warning"),
            ("5h-reset", reset),
            ("5h-utilization", "0.95"),
            ("5h-surpassed-threshold", "0.9"),
            ("7d-status", "allowed"),
            ("7d-reset", week),
            ("7d-utilization", "0.5"),
            ("overage-status", "rejected"),
            ("overage-disabled-reason", "org_level_disabled"),
        ],
        _ => return None,
    };
    let rows = rows.into_iter();
    Some(
        rows.map(|(name, value)| format!("anthropic-ratelimit-unified-{name}: {value}\r\n"))
            .collect(),
    )
}

/// The refusal of a turn, other than that of a used-up window.
pub fn refuses(service: &StandIn, request: &Request, fault: &Fault) -> Option<String> {
    let model = request.body["model"].as_str().unwrap_or_default();
    let limited = |headers: &str| {
        let error = json!({"type": "error", "error": {"type": "rate_limit_error",
            "message": "This request would exceed a rate limit."}});
        let status = "429 Too Many Requests";
        whole_answer(status, "application/json", headers, &error.to_string())
    };
    match fault.kind {
        "model" if model.contains("opus") => {
            rows(service, &request.account, "model").map(|headers| limited(&headers))
        }
        "plain_429" => Some(limited("")),
        "allowed_429" => Some(limited(&service.windows(&request.account))),
        "overloaded" => Some(refusal("529 Overloaded", "overloaded_error")),
        _ => None,
    }
}

fn dir() -> PathBuf {
    PathBuf::from(std::env::var("ADE_PROBE_DIR").expect("set by claude-real.yml"))
}

fn note(who: &str, what: &str, value: &Value) {
    let at = Utc::now().timestamp_millis();
    println!("ADE741 {at} {who} {what} {value}");
}

struct Scene {
    word: &'static str,
    kind: &'static str,
    id: Value,
    account: Value,
    home: PathBuf,
    session: String,
    last: Value,
    /// When the turn under watch was over, and how often the limits were asked since.
    settled: Option<Instant>,
    asked: u8,
    sent_again: bool,
}

impl Scene {
    fn command(&self, line: &str) {
        fs::write(dir().join(format!("{}.command", self.session)), line).unwrap();
    }

    fn says(&self, core: &mut Core, text: &str) {
        let id = uuid::Uuid::now_v7().into_bytes();
        let id = uuid::Builder::from_random_bytes(id).into_uuid();
        let args = json!({"terminal_id": self.id, "expect_generation": 1,
            "action": {"kind": "submit", "id": id, "text": text}});
        let answer = core.ask("dialogue.turn", args);
        note(
            self.word,
            "submitted",
            &json!({"text": text, "answer": answer}),
        );
    }

    /// The state of the last turn; what the core shows is noted when it changes.
    fn look(&mut self, core: &mut Core) -> String {
        let tab = core.tab(&self.id);
        let args = json!({"terminal_id": self.id, "expect_generation": tab["generation"],
            "action": {"kind": "status"}});
        let turn = core.ask("dialogue.turn", args);
        let turn = json!({"online": turn["result"]["online"], "queued": turn["result"]["queued"],
            "current": turn["result"]["current"], "error": turn["error"]});
        let agent = &tab["agent"];
        let view = json!({"tab": tab["state"], "exit": tab["exit"],
            "generation": tab["generation"], "account": tab["accounts"][0]["account_id"],
            "state": agent["state"], "limit": agent["limit"], "last_error": agent["last_error"],
            "idle_confirmed_at": agent["idle_confirmed_at"], "wait": tab["wait"],
            "limit_move": tab["limit_move"], "turn": turn});
        if view != self.last {
            note(self.word, "core", &view);
            self.last = view;
        }
        self.last["turn"]["current"]["state"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn kept(&self) -> Value {
        saved(&self.home.join(".claude.json"))[KEPT].clone()
    }

    /// The limits as the agent's own client tells them, then as a client beside it does.
    fn asks(&mut self, core: &mut Core) {
        self.asked += 1;
        let name = format!("probe-usage-{}", self.asked);
        note(self.word, "kept before the questions", &self.kept());
        let question = json!({"type": "control_request", "request_id": name,
            "request": {"subtype": "get_usage", "skip_behaviors": true}});
        self.command(&question.to_string());
        let file = dir().join(format!("{}.jsonl", self.session));
        let since = Instant::now();
        let reply = loop {
            let text = fs::read_to_string(&file).unwrap_or_default();
            let found = text
                .lines()
                .find(|line| line.contains("control_response") && line.contains(&name));
            if let Some(found) = found {
                break json!(found);
            }
            if since.elapsed() > Duration::from_secs(20) {
                break Value::Null;
            }
            thread::sleep(Duration::from_millis(50));
        };
        let took = since.elapsed().as_millis();
        note(
            self.word,
            "asked in the session",
            &json!({"ms": took, "line": reply}),
        );
        note(self.word, "kept after it", &self.kept());
        let since = Instant::now();
        let answer = core.ask("account.read_limits", json!({"account_id": self.account}));
        let took = since.elapsed().as_millis();
        note(
            self.word,
            "asked beside it",
            &json!({"ms": took, "answer": answer}),
        );
        note(self.word, "kept after both", &self.kept());
    }
}

fn copy(from: &Path, to: &str) {
    if let Ok(text) = fs::read(from) {
        fs::write(dir().join(to), text).unwrap();
    }
}

fn shown(file: &str) {
    let text = fs::read_to_string(dir().join(file)).unwrap_or_default();
    for line in text.lines() {
        println!(
            "ADE741 file {file} {}",
            line.chars().take(2500).collect::<String>()
        );
    }
}

/// The record that the client keeps of the session, without its own bookkeeping.
fn transcript(home: &Path, session: &str, word: &str) {
    let Ok(folders) = fs::read_dir(home.join("projects")) else {
        return;
    };
    for folder in folders.flatten() {
        let file = folder.path().join(format!("{session}.jsonl"));
        let text = fs::read_to_string(file).unwrap_or_default();
        let kept: Vec<&str> = (text.lines())
            .filter(|line| {
                serde_json::from_str::<Value>(line).is_ok_and(|row| {
                    matches!(row["type"].as_str(), Some("user" | "assistant" | "system"))
                })
            })
            .collect();
        if !kept.is_empty() {
            fs::write(
                dir().join(format!("{word}.transcript.jsonl")),
                kept.join("\n"),
            )
            .unwrap();
        }
    }
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn probe_what_a_dialogue_says_at_a_limit_and_beside_it() {
    let service = stand_in();
    let mut core = core();
    let (spare, _) = account(&mut core, "spare");
    let settings = json!({"permissions": {"allow": ["Bash(echo:*)"], "defaultMode": "default"}});
    let fault = |kind: &'static str| Fault {
        kind,
        command: Some("echo middle".into()),
    };
    let set = |word: &str, kind: &'static str| {
        let mut faults = service.faults.lock().unwrap();
        faults.insert(word.to_owned(), fault(kind));
    };
    let kinds = [
        "mid",
        "before",
        "model",
        "resets",
        "plain_429",
        "allowed_429",
        "overloaded",
        "refused",
        "network",
        "overage",
        "warning",
    ];
    let mut scenes: Vec<Scene> = kinds
        .into_iter()
        .map(|kind| {
            let word = match kind {
                "plain_429" => "plain-429",
                "allowed_429" => "allowed-429",
                kind => kind,
            };
            let (id, home) = account(&mut core, word);
            let project = team(&mut core, word, &[&id, &spare], &settings);
            if kind == "before" {
                service.uses_up_window(word);
            }
            let args = json!({"project_id": project, "client": "claude_code", "managed": true,
                "role": {"key": "worker", "title": "worker"}, "account_id": id,
                "cwd": {"kind": "project"}, "control": {"set": "worker"}, "model": "opus",
                "prompt": greeting("worker")});
            let tab = core.write("agent.start", args)["terminal"].clone();
            let session = tab["agent"]["session"]["id"].as_str().unwrap().to_owned();
            let ids = json!({"tab": tab["id"], "session": session, "account": id});
            note(word, "started", &ids);
            Scene {
                word,
                kind,
                id: tab["id"].clone(),
                account: id,
                home,
                session,
                last: Value::Null,
                settled: None,
                asked: 0,
                sent_again: false,
            }
        })
        .collect();
    for scene in &mut scenes {
        core.until("the first turn is over", |core| {
            matches!(scene.look(core).as_str(), "complete" | "failed").then_some(())
        });
    }
    for scene in &scenes {
        let word = scene.word;
        match scene.kind {
            "before" => continue,
            "resets" => {
                let reset = Utc::now() + TimeDelta::seconds(RESET as i64);
                let mut resets = service.resets.lock().unwrap();
                resets.insert(word.to_owned(), reset);
                drop(resets);
                service.uses_up_window(word);
            }
            "refused" => {
                service.ran_out.lock().unwrap().push(word.to_owned());
                service.uses_up(word);
            }
            kind => set(word, kind),
        }
        note(word, "goes wrong from here", &json!(scene.kind));
        let text = if scene.kind == "mid" { RUN } else { "Go on" };
        scene.says(&mut core, text);
    }
    // Up to the client's own number of retries, which takes about three minutes.
    let since = Instant::now();
    let mut open = true;
    while open && since.elapsed() < Duration::from_secs(300) {
        open = false;
        for scene in &mut scenes {
            let turn = scene.look(&mut core);
            let over = matches!(turn.as_str(), "complete" | "failed");
            if scene.settled.is_none() && over {
                note(scene.word, "settled", &json!(turn));
                scene.settled = Some(Instant::now());
                scene.asks(&mut core);
                let args = json!({"terminal_id": scene.id, "expect_generation": 1,
                    "to_account_id": spare});
                let preview = core.ask("account.move.preview", args);
                note(scene.word, "account.move.preview", &preview);
            }
            let stood = scene.settled.map(|at| at.elapsed()).unwrap_or_default();
            // The client answers from its own copy for up to 65 s.
            let twice = matches!(scene.kind, "mid" | "before");
            if twice && scene.asked == 1 && stood > Duration::from_secs(70) {
                scene.asks(&mut core);
            }
            // At the limit still, and for `resets` a minute after the reset.
            let again = match scene.kind {
                "mid" => Some(Duration::from_secs(72)),
                "resets" => Some(Duration::from_secs(RESET + 60)),
                _ => None,
            };
            if !scene.sent_again && again.is_some_and(|again| stood > again) {
                scene.sent_again = true;
                scene.says(&mut core, "Go on once more");
                // Two more that stand in the core's queue: does each meet the limit for itself?
                if scene.kind == "mid" {
                    scene.says(&mut core, "The second in the queue");
                    scene.says(&mut core, "The third in the queue");
                }
                open = true;
                continue;
            }
            open |= scene.settled.is_none()
                || !over
                || twice && scene.asked < 2
                || again.is_some() && !scene.sent_again;
        }
        thread::sleep(Duration::from_millis(200));
    }
    note("all", "watched for", &json!(since.elapsed().as_secs()));
    for scene in &mut scenes {
        let folder = format!("CLAUDE_CONFIG_DIR={}\0", scene.home.display());
        let alive = processes("--permission-prompt-tool\0stdio", &folder);
        note(scene.word, "processes at the end", &json!(alive));
        scene.command("close");
    }
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(8) {
        for scene in &mut scenes {
            scene.look(&mut core);
        }
        thread::sleep(Duration::from_millis(200));
    }
    for scene in &scenes {
        let word = scene.word;
        let tab = scene.id.as_str().unwrap();
        copy(
            &dir().join(format!("{}.jsonl", scene.session)),
            &format!("{word}.frames.jsonl"),
        );
        copy(
            &dir().join(format!("{tab}.jsonl")),
            &format!("{word}.hooks.jsonl"),
        );
        transcript(&scene.home, &scene.session, word);
        for kind in ["frames", "hooks", "transcript"] {
            shown(&format!("{word}.{kind}.jsonl"));
        }
    }
}

struct Held<'a> {
    name: &'a str,
    ms: u64,
    answer: Value,
    key: Option<&'a str>,
}

/// The lines of the held hook: when it began and, unless it was ended from outside, when it ended.
fn hold_log(core: &Core, name: &str) -> Vec<Value> {
    let text = fs::read_to_string(core.root.join("hold.log")).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["name"] == name)
        .collect()
}

fn holds(core: &mut Core, id: &Value, made: &Path, held: &Held) {
    let Held { name, ms, .. } = held;
    let plan = json!({"name": name, "ms": ms, "answer": held.answer});
    fs::write(core.root.join("hold.json"), plan.to_string()).unwrap();
    let fault = Fault {
        kind: "runs",
        command: Some(format!("touch {}", made.display())),
    };
    let mut faults = stand_in().faults.lock().unwrap();
    faults.insert("held".into(), fault);
    drop(faults);
    core.types(id, RUN);
    thread::sleep(Duration::from_secs(1));
    core.types(id, "\r");
    let begins = core.until("the hook is held", |core| {
        hold_log(core, name).first().cloned()
    });
    let since = Instant::now();
    let state = |core: &mut Core| {
        let screen = core.screen(id);
        let log = hold_log(core, name);
        let tab = core.tab(id);
        let hook = processes("--ade-hook\0claude_hook\0PermissionRequest", "").len();
        let view = json!({"question on the screen": screen.contains("Do you want"),
            "command has run": made.exists(), "hook": log.last().unwrap()["hold"],
            "hook processes": hook, "agent": tab["agent"]["state"]});
        (view, screen)
    };
    note(name, "the hook is held", &begins);
    let (mut last, mut key, mut pressed) = (Value::Null, held.key, None);
    let bound = Duration::from_millis(ms + 5_000);
    while since.elapsed() < bound {
        let (view, screen) = state(core);
        if view != last {
            note(name, "state", &view);
            println!("ADE741 screen of {name}:\n{screen}\nADE741 end of the screen");
            last = view;
        }
        let shown = last["question on the screen"] == true;
        if shown && since.elapsed() > Duration::from_secs(3) {
            if let Some(key) = key.take() {
                note(
                    name,
                    "key",
                    &json!({"key": key, "log": hold_log(core, name)}),
                );
                core.types(id, key);
                pressed = Some(Instant::now());
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    let ended = json!({"pressed": pressed.is_some(), "log": hold_log(core, name),
        "command has run": made.exists()});
    note(name, "over", &ended);
    if let Some(turn) = stand_in().turns("held", RUN).last() {
        note(name, "the model was told", &json!(news(turn)));
    }
}

#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn probe_a_question_whose_hook_is_held() {
    stand_in();
    let mut core = core();
    let (id, _) = account(&mut core, "held");
    let settings = json!({"permissions": {"defaultMode": "default"}});
    let project = team(&mut core, "held", &[&id], &settings);
    let tab = start(&mut core, &project, &id, "worker");
    core.until("the first turn is over", |core| rests(core, &tab, 1));
    let allow = json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest",
        "decision": {"behavior": "allow"}}});
    let cases = [
        // The first answer in the menu, while the hook is held.
        Held {
            name: "yes-by-key",
            ms: 9_000,
            answer: Value::Null,
            key: Some("1"),
        },
        Held {
            name: "allow-by-hook",
            ms: 5_000,
            answer: allow.clone(),
            key: None,
        },
        // The last: after Esc the client tells the refusal and the next message as one, which the
        // stand-in takes for a command that has run.
        // No at the computer, and an allow of the hook that comes after it.
        Held {
            name: "no-by-key",
            ms: 9_000,
            answer: allow,
            key: Some("\x1b"),
        },
    ];
    for held in &cases {
        let made = core.root.join(PROJECTS).join("held").join(held.name);
        holds(&mut core, &tab, &made, held);
    }
    let file = dir().join(format!("{}.jsonl", tab.as_str().unwrap()));
    copy(&file, "held.hooks.jsonl");
    shown("held.hooks.jsonl");
}
