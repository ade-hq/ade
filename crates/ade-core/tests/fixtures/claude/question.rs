//! How Claude Code answers the question about its limits (accounts.md 1.5 and 4.1, ADE-721), for
//! every fake `claude`. The core asks it before `claude auth status`, so a fake without an answer
//! cannot become an account.
//!
//! `question.json` holds what Claude Code 2.1.358 answered to a stand-in service on loopback, and
//! what it kept of that answer in its own state file. Only the times are set anew, since the core
//! goes by the time at which the service gave the numbers. After a change of the client this file
//! and its recording are the one place to mend.

// Each test binary uses its own part.
#![allow(dead_code)]

use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use ade_platform::fake::{Event, ProcCtx};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

const RECORDED: &str = include_str!("question.json");
const KEPT: &str = "cachedUsageUtilization";
const GIVEN: &str = "fetchedAtMs";

/// The numbers of an answer. A window is its used percent and the time of its reset.
#[derive(Clone, Copy)]
pub struct Limits {
    /// When the service gave them.
    pub given: i64,
    pub five_hour: (u64, i64),
    pub seven_day: Option<(u64, i64)>,
}

impl Limits {
    /// The recorded numbers, as if the service had given them at `given`.
    pub fn recorded(given: i64) -> Self {
        let kept = &recorded()["kept"];
        let window = |name: &str| {
            let window = &kept["utilization"][name];
            let reset = DateTime::parse_from_rfc3339(window["resets_at"].as_str().unwrap());
            let ahead = reset.unwrap().timestamp_millis() - kept[GIVEN].as_i64().unwrap();
            (window["utilization"].as_u64().unwrap(), given + ahead)
        };
        Self {
            given,
            five_hour: window("five_hour"),
            seven_day: Some(window("seven_day")),
        }
    }

    /// The answer, and what the client keeps of it.
    pub fn told(self) -> (Value, Value) {
        let mut recorded = recorded();
        let mut good = recorded["good"].take();
        let mut kept = recorded["kept"].take();
        kept[GIVEN] = json!(self.given);
        // Existing cases use this recording as a quota reply without an extra-charge answer.
        good["response"]["response"]["rate_limits"]
            .as_object_mut()
            .unwrap()
            .remove("extra_usage");
        self.put(&mut good["response"]["response"]["rate_limits"]);
        self.put(&mut kept["utilization"]);
        (good, kept)
    }

    fn put(self, limits: &mut Value) {
        let time = |at| {
            let at = DateTime::from_timestamp_millis(at).unwrap();
            at.to_rfc3339_opts(SecondsFormat::Millis, true)
        };
        let windows = [
            ("five_hour", "session", Some(self.five_hour)),
            ("seven_day", "weekly", self.seven_day),
        ];
        for (name, group, window) in windows {
            limits[name] = window.map_or(
                Value::Null,
                |(used, reset)| json!({"utilization": used, "resets_at": time(reset)}),
            );
            let rows = limits["limits"].as_array_mut().unwrap();
            match window {
                None => rows.retain(|row| row["group"] != group),
                Some((used, reset)) => {
                    for row in rows.iter_mut().filter(|row| row["group"] == group) {
                        row["percent"] = json!(used);
                        row["resets_at"] = json!(time(reset));
                    }
                }
            }
        }
    }
}

fn recorded() -> Value {
    serde_json::from_str(RECORDED).unwrap()
}

/// Whether the client was started for the question, or only to be introduced.
pub fn asked<S: AsRef<str>>(args: &[S]) -> bool {
    let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    matches!(
        args[..],
        ["--safe-mode", .., "--input-format", "stream-json"] | ["mcp", "serve"]
    )
}

/// The answer of a client with a good sign-in. Only the first question in a folder, which is the
/// one of its registration, gets numbers: later ones would come by themselves and speak against
/// the limits that a case has set. A case that wants numbers asks for them with `numbers` or
/// `answer_with`.
pub fn answer(ctx: &ProcCtx) {
    let state = fs::read(state_file(ctx)).unwrap_or_default();
    let state: Value = serde_json::from_slice(&state).unwrap_or_default();
    if state[KEPT].is_null() {
        numbers(ctx);
    } else {
        without_numbers(ctx);
    }
}

/// The recorded numbers, given at this moment.
pub fn numbers(ctx: &ProcCtx) {
    answer_with(ctx, Limits::recorded(Utc::now().timestamp_millis()));
}

pub fn answer_with(ctx: &ProcCtx, limits: Limits) {
    if let Some(request) = request(ctx) {
        answer_to(ctx, &request, limits);
    }
}

pub fn answer_to(ctx: &ProcCtx, request: &Value, limits: Limits) {
    let (good, kept) = limits.told();
    keep(ctx, kept);
    reply(ctx, request, good);
}

fn state_file(ctx: &ProcCtx) -> PathBuf {
    let env = ctx.environment();
    env.get(OsStr::new("CLAUDE_CONFIG_DIR"))
        .or_else(|| env.get(OsStr::new("HOME")))
        .map(PathBuf::from)
        .expect("the client has a folder")
        .join(".claude.json")
}

/// Saves what the client keeps of its last limits.
pub fn keep(ctx: &ProcCtx, kept: Value) {
    // The client writes here too what adehq and the person have in this file.
    let file = state_file(ctx);
    let mut state: Value =
        fs::read(&file).map_or_else(|_| json!({}), |text| serde_json::from_slice(&text).unwrap());
    state[KEPT] = kept;
    let new = file.with_file_name(format!(".claude.json.{}", ctx.pid()));
    fs::write(&new, state.to_string()).unwrap();
    fs::rename(new, file).unwrap();
}

/// The answer of a client with which nobody is signed in.
pub fn nobody(ctx: &ProcCtx) {
    if let Some(request) = request(ctx) {
        reply(ctx, &request, recorded()["nobody"].take());
    }
}

/// The answer of a signed-in client to which the service gives no numbers: it names the plan only.
pub fn without_numbers(ctx: &ProcCtx) {
    if let Some(request) = request(ctx) {
        reply(ctx, &request, named());
    }
}

fn named() -> Value {
    let mut named = recorded()["good"].take();
    named["response"]["response"]["rate_limits"] = Value::Null;
    named
}

/// The question, or `None` when the client is stopped before it. A client that is only introduced
/// says so here, stays until its input is closed as the real one does, and has no question for the
/// case either.
pub fn request(ctx: &ProcCtx) -> Option<Value> {
    request_until(ctx, || false)
}

/// The same for a case that lets its clients go itself: the introduced one also leaves once `goes`.
pub fn request_until(ctx: &ProcCtx, goes: impl Fn() -> bool) -> Option<Value> {
    let mut line = Vec::new();
    while !line.contains(&b'\n') {
        match ctx.next_event(true, Duration::from_secs(10)) {
            Ok(Event::Input(bytes)) => line.extend(bytes),
            Ok(Event::Resize(_)) => {}
            _ => return None,
        }
    }
    let request: Value = serde_json::from_slice(&line).unwrap();
    if introduces(&request) {
        let folder = folder(ctx).map(|folder| real(Path::new(&folder)));
        *introductions().entry(folder).or_default() += 1;
        introduced(ctx, &request);
        while !goes()
            && !matches!(
                ctx.next_event(true, Duration::from_millis(20)),
                Ok(Event::Eof | Event::Signal(_)) | Err(_)
            )
        {}
        return None;
    }
    assert_eq!(request["request"]["subtype"], "get_usage", "{request}");
    Some(request)
}

/// The clients that were only introduced, by their account's folder. They are no question and no
/// status, so no case that counts those counts them.
static INTRODUCTIONS: Mutex<BTreeMap<Option<PathBuf>, usize>> = Mutex::new(BTreeMap::new());

fn introductions() -> MutexGuard<'static, BTreeMap<Option<PathBuf>, usize>> {
    INTRODUCTIONS.lock().unwrap()
}

/// How many clients were introduced in `folder`.
pub fn introduced_in(folder: &Path) -> usize {
    let folder = Some(real(folder));
    introductions().get(&folder).copied().unwrap_or_default()
}

/// One folder has one name here, whichever way a case and the core came to it.
fn real(folder: &Path) -> PathBuf {
    fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned())
}

fn folder(ctx: &ProcCtx) -> Option<OsString> {
    let folder = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
    folder.map(Into::into)
}

pub fn introduces(request: &Value) -> bool {
    request["method"] == "initialize"
}

pub fn introduced(ctx: &ProcCtx, request: &Value) {
    let line = format!("{}\n", introduction(&request["id"]));
    let _ = ctx.write_out(line.as_bytes());
}

fn introduction(id: &Value) -> Value {
    json!({"result": {"protocolVersion": "2025-06-18", "capabilities": {"tools": {"listChanged": true}},
                      "serverInfo": {"name": "claude/tengu", "version": "2.1.358"}},
           "jsonrpc": "2.0", "id": id})
}

/// Whether the core still took the answer.
pub fn reply(ctx: &ProcCtx, request: &Value, mut answer: Value) -> bool {
    answer["response"]["request_id"] = request["request_id"].clone();
    ctx.write_out(format!("{answer}\n").as_bytes()).is_ok()
}

/// For a fake whose case says itself what a reading gives: the question before the first
/// `claude auth status` of a folder belongs to its registration, and is answered as recorded.
#[derive(Default)]
pub struct Registrations(Mutex<HashSet<Option<OsString>>>);

impl Registrations {
    pub fn status(&self, ctx: &ProcCtx) {
        self.0.lock().unwrap().insert(folder(ctx));
    }

    pub fn open(&self, ctx: &ProcCtx) -> bool {
        !self.0.lock().unwrap().contains(&folder(ctx))
    }
}

/// The same answer in a client that is a shell script, for a core that runs real processes. It
/// ends the script when the client was started for the question. It gives numbers when `answer`
/// does.
pub fn script() -> String {
    let (good, mut kept) = Limits::recorded(Utc::now().timestamp_millis()).told();
    kept[GIVEN] = json!(0);
    let kept = json!({KEPT: kept}).to_string();
    let (named, introduced) = (named(), introduction(&json!(1)));
    let (before, after) = kept.split_once(&format!("\"{GIVEN}\":0")).unwrap();
    let after = after.strip_suffix('}').unwrap();
    format!(
        r#"if [ "$1" = mcp ]; then
  read -r request
  printf '%s\n' '{introduced}'
  sleep 2
  exit 0
fi
if [ "$1" = --safe-mode ]; then
  read -r request
  file="${{CLAUDE_CONFIG_DIR:-$HOME}}/.claude.json"
  if grep -q '"{GIVEN}"' "$file" 2>/dev/null; then
    printf '%s\n' '{named}'
    exit 0
  fi
  # The time has whole seconds here, and must not be before the question.
  sleep 1
  given="$(date +%s)000"
  rest=$(sed '1s/^{{//' "$file" 2>/dev/null)
  case $rest in ''|'}}') rest='}}' ;; *) rest=",$rest" ;; esac
  printf '%s' '{before}"{GIVEN}":' "$given" '{after}' "$rest" > "$file.new"
  mv "$file.new" "$file"
  printf '%s\n' '{good}'
  exit 0
fi
"#
    )
}

/// The answer of a client with which nobody is signed in, for a shell script that has its own rule
/// for it.
pub fn nobody_line() -> String {
    recorded()["nobody"].to_string()
}
