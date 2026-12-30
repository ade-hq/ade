//! What whoever gave out the work hears when its worker stops (docs/contracts/tasks.md 2.4 and
//! 3.2), on a running core. The client's own reports go in; the record on the assignment, its
//! journal row and the notice come out.
use std::{
    slice,
    sync::atomic::{AtomicBool, Ordering},
};

use chrono::TimeZone;

use super::{account_plan::SAFE_CLAUDE_MANAGED_SETTINGS, *};
use crate::{
    agents::turn_end::{OwnWork, TurnOutcome},
    claude::Generation,
    ipc::{Caller, object},
    supervisor::timestamp,
    tasks::{wait, warnings::SILENT},
    wire::{
        accounts::{AccountMoveBlocked, parse_limit_timestamp},
        agents::{AdapterReportSource, ReportArgs},
        control::ControlSet,
        tasks::TaskMailDeliveryState,
    },
};

mod background;
mod compaction;
mod listening;
mod own_command;
mod raised;
mod reap_question;
mod unread;
mod warnings;

const MINUTE: i64 = 60_000;
/// What Claude Code begins a turn with when a background command of the agent has ended.
const NOTICE: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";

/// Somebody who gives out work, on the connection of its own tab.
pub(super) struct Lead {
    role: String,
    client: Client,
    project: String,
}

impl Lead {
    pub(super) async fn of(core: &Core, project: &str, started: &Value, launch: &Launch) -> Self {
        let (client, welcome) = core.capability(launch).await;
        assert_eq!(welcome["principal"]["kind"], "role");
        Self {
            role: text(&started["role"]["id"]),
            client,
            project: project.into(),
        }
    }

    async fn does(&mut self, op: &str, args: Value) -> Value {
        let response = self.client.mutation(op, args, Uuid::now_v7()).await;
        assert_eq!(response["ok"], true, "{op}: {response}");
        response["result"].clone()
    }

    /// A new task for this role.
    pub(super) async fn gives(&mut self, worker: &Value) -> Work {
        let args =
            json!({"project_id": self.project, "kind": "research", "title": "Count the rows"});
        let task = self.does("task.create", args).await["task"].clone();
        self.dispatches(&task, worker, "work").await
    }

    async fn dispatches(&mut self, task: &Value, worker: &Value, purpose: &str) -> Work {
        let to = json!({"kind": "role", "role_id": worker["role"]["id"]});
        let args = json!({"task_id": task["id"], "to": to, "purpose": purpose});
        let given = self.does("task.dispatch", args).await;
        Work {
            task: text(&task["id"]),
            key: text(&task["key"]),
            assignment: text(&given["assignment_id"]),
            to: self.role.clone(),
        }
    }

    async fn inbox(&mut self) -> Vec<Value> {
        let read = self.client.req("mail.inbox", json!({})).await;
        ok(&read)["messages"].as_array().unwrap().clone()
    }
}

/// One assignment, and who hears of it.
pub(super) struct Work {
    pub(super) task: String,
    pub(super) key: String,
    assignment: String,
    to: String,
}

impl Work {
    /// The stop that stands on the assignment.
    pub(super) fn ended(&self, core: &Core) -> Value {
        let ended: Option<String> = core
            .db()
            .query_row(
                "SELECT worker_ended FROM task_assignments WHERE id = ?1",
                [&self.assignment],
                |row| row.get(0),
            )
            .unwrap();
        ended.map_or(Value::Null, |ended| serde_json::from_str(&ended).unwrap())
    }

    /// The journal's copies of the stops, oldest first.
    pub(super) fn rows(&self, core: &Core) -> Vec<Value> {
        self.copies(core, "worker_ended", "worker_ended")
    }

    /// The same of the warnings.
    pub(super) fn warnings(&self, core: &Core) -> Vec<Value> {
        self.copies(core, "worker_warned", "worker_warning")
    }

    fn copies(&self, core: &Core, kind: &str, copy: &str) -> Vec<Value> {
        let db = core.db();
        let mut rows = db
            .prepare("SELECT data FROM task_events WHERE task_id = ?1 AND kind = ?2 ORDER BY n")
            .unwrap();
        let rows: Vec<String> = rows
            .query_map([self.task.as_str(), kind], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.iter()
            .map(|data| serde_json::from_str::<Value>(data).unwrap())
            .filter(|data| data["assignment_id"] == self.assignment.as_str())
            .map(|data| data[copy].clone())
            .collect()
    }

    /// The notices of the stops: what they are about and their text. All went to whoever gave out
    /// the work.
    pub(super) fn told(&self, core: &Core) -> Vec<(Value, String)> {
        self.notices(core, "worker_stopped")
    }

    pub(super) fn notices(&self, core: &Core, event: &str) -> Vec<(Value, String)> {
        let db = core.db();
        let mut rows = db
            .prepare(
                "SELECT to_role_id, notice, text FROM messages
                 WHERE task_id = ?1 AND kind = 'notice'
                     AND json_extract(notice, '$.event') = ?2 ORDER BY id",
            )
            .unwrap();
        let rows: Vec<(String, String, String)> = rows
            .query_map([self.task.as_str(), event], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.into_iter()
            .map(|(to, notice, text)| (to, serde_json::from_str::<Value>(&notice).unwrap(), text))
            .filter(|(_, notice, _)| notice["assignment_id"] == self.assignment.as_str())
            .map(|(to, notice, text)| {
                assert_eq!(to, self.to);
                (notice, text)
            })
            .collect()
    }

    /// A look ahead of the clock leaves a record from the future, and no turn can begin after that.
    /// Moves it to a time that has passed.
    fn recorded_at(&self, core: &Core, at: i64) {
        let moved = "UPDATE task_assignments SET worker_ended = json_set(worker_ended, '$.at', ?2)
                     WHERE id = ?1";
        let moved = core
            .db()
            .execute(moved, params![self.assignment, timestamp(at)]);
        assert_eq!(moved.unwrap(), 1);
    }

    /// One stop and nothing else: the record, a journal row with its copy, and this notice.
    #[track_caller]
    pub(super) fn told_once(&self, core: &Core, record: &Value, notice: &str) {
        assert_eq!(self.ended(core), *record);
        assert_eq!(self.rows(core), slice::from_ref(record));
        let told = self.told(core);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0["result"], record["reason"]);
        assert_eq!(told[0].1, notice);
    }

    /// One warning and nothing else: a journal row with its copy, and this notice.
    #[track_caller]
    fn warned_once(&self, core: &Core, record: &Value, notice: &str) {
        assert_eq!(self.warnings(core), slice::from_ref(record));
        let told = self.notices(core, "worker_warning");
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0["result"], record["kind"]);
        assert_eq!(told[0].1, notice);
    }

    /// The notice of a warning: what looks wrong and since when, that nothing was stopped, and
    /// where to look.
    fn warning(&self, worker: &str, what: &str, since: i64, seen: i64) -> String {
        let key = &self.key;
        format!(
            "{key}: {what} adehq has stopped nothing.\nSince {}.\n\
             Look: ade task show {key}, ade dialogue {worker}",
            clock(since, seen)
        )
    }

    /// The notice of a stopped work: what happened, since when and until when, where to look.
    pub(super) fn notice(
        &self,
        worker: &str,
        what: &str,
        since: i64,
        until: Option<i64>,
        seen: i64,
    ) -> String {
        let key = &self.key;
        let until = until.map_or_else(String::new, |until| {
            format!(" Until {}.", clock(until, seen))
        });
        format!(
            "{key}: the work by {worker} stopped. {what}\nSince {}.{until}\n\
             Look: ade task show {key}, ade dialogue {worker}",
            clock(since, seen)
        )
    }
}

/// A time as a notice writes it: this machine's, with the day when that is not the notice's own.
fn clock(at: i64, seen: i64) -> String {
    let local = |at| chrono::Local.timestamp_millis_opt(at).unwrap();
    let (at, seen) = (local(at), local(seen));
    let same_day = at.date_naive() == seen.date_naive();
    at.format(if same_day { "%H:%M" } else { "%Y-%m-%d %H:%M" })
        .to_string()
}

pub(super) fn text(value: &Value) -> String {
    value.as_str().expect("a text").into()
}

pub(super) fn millis(value: &Value) -> i64 {
    parse_limit_timestamp(value.as_str().expect("a time")).unwrap()
}

pub(super) async fn until(what: &str, mut holds: impl FnMut() -> bool) {
    tokio::time::timeout(BOUND, async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waiting for {what}"));
}

/// Two facts of one millisecond have no order: the next one comes after this time.
async fn passed(at: i64) {
    until("the next millisecond", || now() > at).await;
}

/// The fixture's Claude, whose processes can end by themselves and can start a build.
#[derive(Default)]
pub(super) struct Mortal {
    /// A resumed session ends at once.
    pub(super) stays_down: AtomicBool,
    builds: AtomicBool,
    built: AtomicBool,
}

impl Mortal {
    /// `exit` in the tab ends the process with an error, and `build` starts a command that runs
    /// until it is `built`.
    pub(super) fn install(core: &mut Core) -> Arc<Self> {
        let mortal = Arc::new(Self::default());
        let build = mortal.clone();
        core.machine.register_program(
            "build",
            Arc::new(move |ctx: ProcCtx, _| {
                build.builds.store(true, Ordering::Release);
                while !build.built.load(Ordering::Acquire) {
                    if ctx.sleep(Duration::from_millis(20)).is_err() {
                        return;
                    }
                }
                ctx.exit(0);
            }),
        );
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let double = mortal.clone();
        let registrations = claude_answers::Registrations::default();
        core.machine.register_program(
            core.root.path().canonicalize().unwrap().join("bin/claude"),
            Arc::new(move |ctx: ProcCtx, args| {
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => {
                        ctx.write_out(b"2.1.357 (Claude Code)\n").unwrap();
                        return;
                    }
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                        registrations.status(&ctx);
                        let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                        let status = json!({"authMethod": "claude.ai", "subscriptionType": "pro",
                                            "configDirectory": home.map(PathBuf::from)});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                        return;
                    }
                    ["mcp", "serve"] => {
                        claude_answers::answer(&ctx);
                        return;
                    }
                    ["--safe-mode", ..] if registrations.open(&ctx) => {
                        claude_answers::answer(&ctx);
                        return;
                    }
                    ["--safe-mode", ..] => {
                        ctx.write_out(b"unreadable\n").unwrap();
                        return;
                    }
                    _ => {}
                }
                let session = args
                    .windows(2)
                    .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                    .unwrap()[1]
                    .clone();
                let resumed = args.iter().any(|arg| arg == "--resume");
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: Default::default(),
                })
                .unwrap();
                if resumed && double.stays_down.load(Ordering::Acquire) {
                    ctx.exit(1);
                    return;
                }
                loop {
                    match ctx.next_event(true, BOUND) {
                        Ok(Event::Input(bytes)) => {
                            match String::from_utf8_lossy(&bytes).trim() {
                                "exit" => {
                                    ctx.exit(1);
                                    return;
                                }
                                "build" => {
                                    ctx.spawn_child("build".into(), Vec::new(), false).unwrap();
                                }
                                _ => {}
                            };
                        }
                        Ok(Event::Tick | Event::Resize(_)) => {}
                        Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                    }
                }
            }),
        );
        mortal
    }
}

struct Team {
    owner: Client,
    project: String,
    account: String,
}

impl Team {
    async fn of(core: &Core) -> Self {
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = core.account(&mut owner).await;
        Self {
            owner,
            project,
            account,
        }
    }

    async fn lead(&mut self, core: &Core) -> Lead {
        let lead = self.launches(core, "lead", "lead").await;
        lead.leads(core, self).await
    }

    /// Claude Code in a terminal that has not reported its session yet.
    async fn launches(&mut self, core: &Core, key: &str, seat: &str) -> Agent {
        let (project, account) = (self.project.clone(), self.account.clone());
        let (started, launch) = core
            .launch(&mut self.owner, &project, &account, key, seat)
            .await;
        Agent { started, launch }
    }

    async fn starts(&mut self, core: &Core, key: &str, seat: &str) -> Agent {
        let agent = self.launches(core, key, seat).await;
        agent.begins_session(core, "startup");
        agent
    }

    async fn worker(&mut self, core: &Core, key: &str) -> Agent {
        self.starts(core, key, "worker").await
    }
}

struct Agent {
    started: Value,
    launch: Launch,
}

impl Agent {
    fn terminal(&self) -> &str {
        self.started["terminal"]["id"].as_str().unwrap()
    }

    fn generation(&self) -> u64 {
        self.started["terminal"]["generation"].as_u64().unwrap()
    }

    async fn leads(&self, core: &Core, team: &Team) -> Lead {
        Lead::of(core, &team.project, &self.started, &self.launch).await
    }

    fn transcript(&self) -> PathBuf {
        let home = self.launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"));
        let sessions = PathBuf::from(home.unwrap()).join("projects/team-fixture");
        sessions.join(format!("{}.jsonl", self.launch.session))
    }

    /// A line of the client in its session's record.
    fn records(&self, mut line: Value) {
        line["sessionId"] = json!(self.launch.session);
        line["timestamp"] = json!(timestamp(now()));
        let path = self.transcript();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let before = fs::read_to_string(&path).unwrap_or_default();
        fs::write(path, format!("{before}{line}\n")).unwrap();
    }

    fn begins_session(&self, core: &Core, source: &str) {
        self.records(json!({"type": "user", "uuid": Uuid::now_v7(),
            "message": {"role": "user", "content": "Read the rules"}}));
        let start = json!({"source": source, "transcript_path": self.transcript()});
        self.reports(core, "SessionStart", start);
    }

    fn reports(&self, core: &Core, event: &str, mut payload: Value) {
        payload["hook_event_name"] = json!(event);
        self.sends(core, AdapterReportSource::ClaudeHook, Some(event), payload);
    }

    /// The status line with a used-up window that resets at `reset`, in seconds.
    fn shows_limit(&self, core: &Core, reset: i64) {
        let window = json!({"used_percentage": 100, "resets_at": reset});
        let payload = json!({"rate_limits": {"five_hour": window}});
        self.sends(core, AdapterReportSource::ClaudeStatusline, None, payload);
    }

    fn sends(
        &self,
        core: &Core,
        source: AdapterReportSource,
        event: Option<&str>,
        mut payload: Value,
    ) {
        payload["session_id"] = json!(self.launch.session);
        let service = core.service();
        let report = ReportArgs {
            terminal_id: self.terminal().into(),
            generation: self.generation(),
            source,
            event: event.map(str::to_owned),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        };
        service.pty.adapter_report(&service, &report, None);
    }

    fn begins(&self, core: &Core, prompt: &str) {
        self.reports(core, "UserPromptSubmit", json!({"prompt": prompt}));
    }

    /// The client's own word that the turn is over and that nothing goes on.
    fn stops(&self, core: &Core) {
        let nothing = json!({"background_tasks": [], "session_crons": []});
        self.reports(core, "Stop", nothing);
    }

    fn types(&self, core: &Core, line: &str) {
        let line = format!("{line}\r");
        let service = core.service();
        service.pty.test_type(self.terminal(), line.as_bytes());
    }

    fn adapter(&self, core: &Core) -> Generation {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let adapter = store.claude_generation(self.terminal(), self.generation());
        adapter.unwrap().unwrap()
    }

    /// The project moves it to another account and finds none. Returns the block and its time.
    fn finds_no_account(&self, core: &Core, team: &Team) -> (String, i64) {
        let (block, at) = (Uuid::now_v7().to_string(), now());
        let role = text(&self.started["role"]["id"]);
        let refused = json!({"block_id": block, "terminal_id": self.terminal(), "role_id": role,
            "client": "claude_code", "from_account_id": team.account,
            "evidence": {"signal": "claude_stop_failure_rate_limit", "detail": "At its limit",
                         "reading": null},
            "skipped": [], "created_at": timestamp(at)});
        let refused: AccountMoveBlocked = serde_json::from_value(refused).unwrap();
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        store.record_move_block(&refused, &role, at).unwrap();
        (block, at)
    }

    /// Since when its turn is over, or else since when it has the state it shows.
    fn since(&self, core: &Core) -> i64 {
        let adapter = self.adapter(core);
        let shown = json!(adapter.binding.state_since);
        adapter
            .turn
            .end
            .map_or_else(|| millis(&shown), |end| end.at)
    }

    /// The core's look at the tab at this time. Returns when the tab last reported something.
    fn looks(&self, core: &Core, at: i64) -> i64 {
        let service = core.service();
        let terminal = self.terminal();
        service.pty.test_observe_task_turn(&service, terminal, at)
    }

    /// `ade event wait` with these conditions from this process of its tab, open once this returns.
    async fn hears(&self, core: &Core, pid: u32, conditions: &Value) -> Client {
        let proof = json!({"scheme": "role-capability", "proof": read_proof(&self.launch)});
        let (mut wait, _) = core.hello(pid, Some(proof), FEATURES).await;
        let args = |ms: u64| json!({"for": conditions, "wait_ms": ms});
        // What lies in its mailbox, such as the notice of the task itself, ends the first one.
        ok(&wait.req("event.wait", args(0)).await);
        let args = args(60_000);
        wait.send(&json!({"t": "req", "id": 100, "op": "event.wait", "args": args}))
            .await;
        let service = core.service();
        let waits = &service.mail.waits;
        until("the open wait", || {
            !waits.calls(self.terminal(), self.generation()).is_empty()
        })
        .await;
        wait
    }

    /// The owner stops the agent and starts it again.
    async fn comes_back(self, core: &Core, team: &mut Team, session: &str) -> Self {
        let next = self.relaunches(core, team, session).await;
        let source = if session == "resume" {
            "resume"
        } else {
            "startup"
        };
        next.begins_session(core, source);
        next
    }

    async fn relaunches(self, core: &Core, team: &mut Team, session: &str) -> Self {
        if session == "resume" {
            until("a session to resume", || {
                self.adapter(core).binding.session.resumable
            })
            .await;
        }
        let mut args = json!({"role_id": self.started["role"]["id"],
            "expect_generation": self.generation(), "grace_ms": 0});
        let stopped = team
            .owner
            .mutation("agent.stop", args.clone(), Uuid::now_v7());
        ok(&stopped.await);
        args["session"] = json!(session);
        let answer = team.owner.mutation("agent.relaunch", args, Uuid::now_v7());
        let terminal = ok(&answer.await)["terminal"].clone();
        Self {
            started: json!({"role": self.started["role"], "terminal": terminal}),
            launch: core.launches.recv_timeout(BOUND).unwrap(),
        }
    }
}

/// The vendor has just said that the account has room. Without that a person's press after a stop
/// at the limit gets a question (docs/contracts/accounts.md 4.4).
async fn has_room_again(core: &Core, account: &str) {
    passed(now()).await;
    let at = now();
    let reading = json!({"source": "claude_usage_control", "read_at": timestamp(at),
        "asked_at": at, "verdict": "room", "windows": [{"name": "five_hour", "used_percent": 20,
        "resets_at": timestamp(at + 60 * MINUTE), "window_minutes": 300, "reached": false}]});
    let sql = "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
               ON CONFLICT(account_id) DO UPDATE SET reading=excluded.reading,
                   read_at=excluded.read_at";
    assert_eq!(
        edits(core, sql, params![account, reading.to_string(), at]).unwrap(),
        1
    );
}

/// A case's own edit of a launch record. The core reads a record and saves it under one hold of its
/// store, so with the store held it cannot write an earlier copy over the edit.
fn edits(core: &Core, sql: &str, values: impl rusqlite::Params) -> rusqlite::Result<usize> {
    let shared = core.service().store_handle().unwrap();
    let _held = shared.lock().unwrap();
    core.db().execute(sql, values)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_told_once_with_its_reason_its_time_and_where_to_look() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let nothing_left = json!({"background_tasks": [], "session_crons": []});
    let ask = |tool: &str| json!({"tool_name": tool, "tool_input": {"questions": []}});
    let fail = |error: &str| json!({"error": error});
    for (key, event, payload, reason, evidence, what) in [
        (
            "done",
            "Stop",
            nothing_left,
            "turn_ended",
            "turn_report",
            "It ended its turn and did not hand in the task.",
        ),
        (
            "question",
            "PermissionRequest",
            ask("AskUserQuestion"),
            "needs_answer",
            "adapter_state",
            "It waits for an answer in its own tab. Only the person can give it there.",
        ),
        (
            "permission",
            "PermissionRequest",
            ask("Bash"),
            "needs_approval",
            "adapter_state",
            "It waits for a permission in its own tab. Only the person can give it there.",
        ),
        (
            "signed-out",
            "StopFailure",
            fail("authentication_failed"),
            "signed_out",
            "turn_error",
            "Its account needs a new sign-in (authentication_failed). Only the person can do it.",
        ),
        (
            "failed",
            "StopFailure",
            fail("server_error"),
            "turn_failed",
            "turn_error",
            "Its answer broke off with an error (server_error).",
        ),
    ] {
        let worker = team.worker(&core, key).await;
        let work = lead.gives(&worker.started).await;
        worker.begins(&core, "Count the rows");
        worker.reports(&core, event, payload.clone());
        let since = worker.since(&core);
        let due = since + MINUTE;
        worker.looks(&core, due - 1);
        assert!(work.rows(&core).is_empty(), "{key}: a person has a minute");
        for at in [due, due + 1, due + 10 * MINUTE] {
            worker.looks(&core, at);
        }
        let mut record = json!({"reason": reason, "evidence": evidence, "at": timestamp(due)});
        if event == "PermissionRequest" {
            record["wait"] = json!(format!("permission:1:{since}"));
        }
        if let Some(code) = payload.get("error") {
            record["error"] = code.clone();
        }
        work.told_once(&core, &record, &work.notice(key, what, since, None, due));

        // The agent works again: the stop is over, and the next one is told anew.
        work.recorded_at(&core, since);
        passed(since).await;
        worker.begins(&core, "Go on");
        // The core's next look at the tab sees it, not the report itself.
        until("the end of the stop", || work.ended(&core).is_null()).await;
        worker.stops(&core);
        worker.looks(&core, worker.since(&core) + MINUTE);
        assert_eq!(work.rows(&core).len(), 2, "{key}");
        assert_eq!(work.told(&core)[1].0["result"], "turn_ended", "{key}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_nothing_confirms_is_told_as_its_wait_begins_and_ends_with_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let worker = team.launches(&core, "worker", "worker").await;
    let work = lead.gives(&worker.started).await;
    worker.looks(&core, worker.since(&core) + MINUTE - 1);
    assert!(work.rows(&core).is_empty());
    // The core looks at the tab by itself too, so the minute has to be over by its clock.
    let since = now() - MINUTE - 1000;
    let moved = "UPDATE generations
                 SET launch = json_set(launch, '$.adapter.binding.state_since', ?2)
                 WHERE terminal_id = ?1";
    let moved = edits(&core, moved, params![worker.terminal(), timestamp(since)]);
    assert_eq!(moved.unwrap(), 1);
    worker.looks(&core, now());
    let at = millis(&work.ended(&core)["at"]);
    let record = json!({"reason": "start_unconfirmed", "evidence": "adapter_state",
        "at": timestamp(at), "wait": format!("start_unconfirmed:1:{since}")});
    let what =
        "Its start is not confirmed. It may still be running: look before you start another.";
    let notice = work.notice("worker", what, since, None, at);
    work.told_once(&core, &record, &notice);
    worker.looks(&core, now());
    work.told_once(&core, &record, &notice);

    worker.begins_session(&core, "startup");
    worker.looks(&core, now());
    assert_eq!(work.ended(&core), Value::Null);
    assert_eq!(work.rows(&core), [record]);
    assert_eq!(work.told(&core).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_that_ends_and_a_stop_by_the_owner_are_each_told_once() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    Mortal::install(&mut core);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let stopped = team.worker(&core, "stopped").await;
    let ordered = lead.gives(&stopped.started).await;
    let args = stop(&stopped.started);
    ok(&team
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await);

    let worker = team.worker(&core, "worker").await;
    let work = lead.gives(&worker.started).await;
    worker.types(&core, "exit");
    until("the end of the process", || !work.told(&core).is_empty()).await;
    let at = millis(&work.ended(&core)["at"]);
    let record = json!({"reason": "exited", "evidence": "process_exit", "at": timestamp(at)});
    let what = "Its process ended and the task is not handed in.";
    work.told_once(&core, &record, &work.notice("worker", what, at, None, at));

    let at = millis(&ordered.ended(&core)["at"]);
    let record =
        json!({"reason": "stopped_by_person", "evidence": "process_exit", "at": timestamp(at)});
    let notice = ordered.notice("stopped", "The person stopped it.", at, None, at);
    ordered.told_once(&core, &record, &notice);
}

/// A window hears that the task changed, reads it as it does after every such event, and finds this
/// stop. Nobody gets a message meanwhile.
async fn is_shown(window: &mut Client, reads: &mut Client, work: &Work, stop: &Value) {
    loop {
        let event = window.read().await;
        assert_ne!(event["name"], "mail.updated", "{event}");
        if event["name"] != "task.updated" || event["data"]["task"]["id"] != work.task.as_str() {
            continue;
        }
        assert!(event["data"]["event"].is_null(), "{event}");
        let task = json!({"task": {"task_id": work.task}});
        let read = reads.req("task.get", task).await;
        // The lead holds the task too, by an assignment of its own.
        let assignments = ok(&read)["task"]["assignments"].as_array().unwrap();
        let given = assignments
            .iter()
            .find(|given| given["id"] == work.assignment.as_str())
            .expect("the worker's assignment");
        if given["worker_ended"] == *stop {
            return;
        }
    }
}

/// The reset of a limit becomes known later. Claude Code can go on by itself after it, and nothing
/// that it reports says whether it will.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_is_told_at_once_and_what_is_learned_later_reaches_only_the_windows() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let worker = team.worker(&core, "worker").await;
    let work = lead.gives(&worker.started).await;
    worker.begins(&core, "Count the rows");
    worker.reports(&core, "StopFailure", json!({"error": "rate_limit"}));
    worker.looks(&core, now());
    assert!(work.rows(&core).is_empty(), "a rate limit can pass at once");
    let first = now() / 1000 + 3600;
    worker.shows_limit(&core, first);
    until("the limit", || !work.told(&core).is_empty()).await;
    let shown = json!(worker.adapter(&core).binding.state_since);
    let at = millis(&work.ended(&core)["at"]);
    let record = json!({"reason": "at_limit", "evidence": "adapter_state", "at": timestamp(at),
        "until": timestamp(first * 1000)});
    let what = "Its usage limit is used up.";
    let notice = work.notice("worker", what, millis(&shown), Some(first * 1000), at);
    work.told_once(&core, &record, &notice);

    let (mut window, _) = core.hello(core.owner_pid, None, FEATURES).await;
    let topics = json!({"topics": ["tasks"]});
    ok(&window.req("events.subscribe", topics).await);
    let second = first + 3600;
    let mut known = record.clone();
    known["until"] = json!(timestamp(second * 1000));
    worker.shows_limit(&core, second);
    is_shown(&mut window, &mut team.owner, &work, &known).await;
    let idle = json!({"notification_type": "idle_prompt"});
    worker.reports(&core, "Notification", idle);
    until("the idle report", || {
        worker.adapter(&core).binding.idle_confirmed_at.is_some()
    })
    .await;
    worker.looks(&core, now());
    assert_eq!(work.ended(&core), known);
    worker.looks(&core, now() + 10 * MINUTE);
    assert_eq!(work.ended(&core), known);
    assert_eq!(work.rows(&core), [record]);
    assert_eq!(work.told(&core).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_says_when_the_decision_left_no_reason() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let spare = core.root.path().join("spare");
    fs::create_dir_all(&spare).unwrap();
    let answer = team
        .owner
        .mutation(
            "account.register",
            json!({"client": "claude_code", "kind": "subscription", "path": spare}),
            Uuid::now_v7(),
        )
        .await;
    ok(&answer);
    let mut lead = team.lead(&core).await;
    let worker = team.worker(&core, "worker").await;
    let work = lead.gives(&worker.started).await;
    worker.begins(&core, "Count the rows");
    worker.reports(&core, "StopFailure", json!({"error": "rate_limit"}));
    let (_, at) = worker.finds_no_account(&core, &team);
    worker.looks(&core, at);

    let told = work.told(&core);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].1.contains(
            "Its usage limit is used up. The reason why no other account took it is not known."
        ),
        "the letter must say the reason is unknown: {told:?}"
    );
    assert!(!told[0].1.contains("no other account has room"), "{told:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_uses_the_generic_billing_reason_of_an_old_block() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let spare = core.root.path().join("spare");
    fs::create_dir_all(&spare).unwrap();
    let registered = team
        .owner
        .mutation(
            "account.register",
            json!({"client": "claude_code", "kind": "subscription", "path": spare}),
            Uuid::now_v7(),
        )
        .await;
    let spare = &ok(&registered)["account"]["id"];
    let mut lead = team.lead(&core).await;
    let worker = team.worker(&core, "worker").await;
    let work = lead.gives(&worker.started).await;
    worker.begins(&core, "Count the rows");
    worker.reports(&core, "StopFailure", json!({"error": "rate_limit"}));
    let (block, at) = worker.finds_no_account(&core, &team);
    let evidence = json!({
        "signal": "claude_stop_failure_rate_limit", "detail": "At its limit", "reading": null,
    });
    let skipped = json!([{"account_id": spare, "reason": "metered"}]);
    assert_eq!(
        core.db()
            .execute(
                "UPDATE account_move_blocks SET evidence = ?2, skipped = ?3 WHERE block_id = ?1",
                params![block, evidence.to_string(), skipped.to_string()],
            )
            .unwrap(),
        1
    );
    worker.looks(&core, at);

    assert_eq!(work.ended(&core)["wait"], block);
    let told = work.told(&core);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].1.contains("Work on this account can cost money."),
        "{told:?}"
    );
}

/// The order of the table, where two reasons hold at the same time. An account move that was
/// refused is told at once, and it is the lower one beside a lost sign-in, whose minute still runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn of_two_reasons_that_hold_at_once_only_the_higher_one_is_told() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    // Both start before the first stop: after it a start on the account gets a question.
    let no_account = team.worker(&core, "no-account").await;
    let signed_out = team.worker(&core, "signed-out").await;
    for (key, error, worker) in [
        ("no-account", "rate_limit", no_account),
        ("signed-out", "authentication_failed", signed_out),
    ] {
        let work = lead.gives(&worker.started).await;
        worker.begins(&core, "Count the rows");
        worker.reports(&core, "StopFailure", json!({"error": error}));
        let since = worker.since(&core);
        let due = since + MINUTE;
        let (block, refused) = worker.finds_no_account(&core, &team);
        worker.looks(&core, due - 1);
        let (record, notice) = if key == "no-account" {
            let at = millis(&work.ended(&core)["at"]);
            let record = json!({"reason": "no_account", "evidence": "adapter_state",
                "at": timestamp(at), "wait": block});
            let what = "Its limit is used up and no other account has room.";
            (record, work.notice(key, what, refused, None, at))
        } else {
            assert!(work.rows(&core).is_empty(), "not under the weaker name");
            let record = json!({"reason": "signed_out", "evidence": "turn_error",
                "at": timestamp(due), "error": error});
            let what = "Its account needs a new sign-in (authentication_failed). Only the person \
                        can do it.";
            (record, work.notice(key, what, since, None, due))
        };
        for at in [due, due + 10 * MINUTE] {
            worker.looks(&core, at);
            work.told_once(&core, &record, &notice);
        }
    }
}

/// F17.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_refused_for_its_content_is_told_once_also_over_a_restart_and_nothing_is_done() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let project = json!({"project_id": team.project});
    let policy = team.owner.req("task.policy.get", project).await;
    let mut policy = ok(&policy)["policy"].clone();
    policy["independence"] = json!("role");
    let args = json!({"project_id": team.project, "policy": policy});
    ok(&team.owner.req("task.policy.set", args).await);
    let writer = team.worker(&core, "writer").await;
    let work = lead.gives(&writer.started).await;
    let returned = json!({"task_id": work.task, "result": "ready", "summary": "Counted",
        "report": "There are seven rows."});
    let (mut client, _) = core.capability(&writer.launch).await;
    let returned = client
        .mutation("task.return", returned, Uuid::now_v7())
        .await;
    let task = ok(&returned)["task"].clone();
    let reader = team.starts(&core, "reader", "reviewer").await;
    let review = lead.dispatches(&task, &reader.started, "review").await;

    reader.begins(&core, "Check the count");
    reader.records(
        json!({"type": "system", "subtype": "model_refusal_no_fallback",
        "apiRefusalCategory": "cyber"}),
    );
    reader.reports(&core, "StopFailure", json!({"error": "invalid_request"}));
    until("the refusal in the record", || {
        let end = reader.adapter(&core).turn.end;
        end.is_some_and(|end| end.outcome == TurnOutcome::Refused)
    })
    .await;
    let since = reader.since(&core);
    let due = since + MINUTE;
    reader.looks(&core, due - 1);
    assert!(review.rows(&core).is_empty());
    reader.looks(&core, due);
    let record = json!({"reason": "refused", "evidence": "turn_error", "at": timestamp(due),
        "error": "cyber"});
    let key = &review.key;
    let notice = format!(
        "{key}: the review by reader stopped. The model's provider refused the request because of \
         its content (cyber). Review round 1 of the report is not finished.\n\
         Since {}. adehq will not send it again. A message to the same session may be refused \
         again.\nLook: ade task show {key}, ade dialogue reader",
        clock(since, due)
    );
    review.told_once(&core, &record, &notice);
    let subject = json!({"kind": "report", "report_id": task["report_id"]});
    assert_eq!(review.told(&core)[0].0["subject"], subject);
    let typed = &reader.launch.input_bytes;
    assert_eq!(typed.load(Ordering::Relaxed), 0);

    drop((client, lead, team));
    core.restart();
    // The core is ready once its start-up has settled the agents of the run before. An agent that
    // is to come back is then started by the next pass of the recovery.
    drop(core.owner().await);
    crate::supervisor::duty::tick(&core.service());
    review.told_once(&core, &record, &notice);
    let generations = "SELECT count(*), count(ended_at) FROM generations WHERE terminal_id = ?1";
    let generations: (i64, i64) = core
        .db()
        .query_row(generations, [reader.terminal()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(generations, (1, 1), "it has ended, and nothing is started");
    assert!(core.launches.try_recv().is_err(), "nothing is started");
}

/// F16, the part of this card: the client names the work, or only the tab's processes show it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_left_work_running_is_no_stop_until_that_work_ends() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mortal = Mortal::install(&mut core);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let named = team.worker(&core, "named").await;
    let first = lead.gives(&named.started).await;
    named.begins(&core, "Test it");
    let command = json!({"id": "b1", "type": "shell", "status": "running", "command": "npm test"});
    let still = json!({"background_tasks": [command], "session_crons": []});
    named.reports(&core, "Stop", still);
    let seen = team.worker(&core, "seen").await;
    let second = lead.gives(&seen.started).await;
    seen.begins(&core, "Build it");
    seen.types(&core, "build");
    let work = |agent: &Agent| agent.adapter(&core).turn.own_work();
    until("the build", || mortal.builds.load(Ordering::Acquire)).await;
    seen.reports(&core, "Stop", json!({}));
    until("the running build", || work(&seen) == OwnWork::GoesOn).await;
    for (agent, given) in [(&named, &first), (&seen, &second)] {
        agent.looks(&core, now() + 60 * MINUTE);
        assert_eq!(given.ended(&core), Value::Null);
        assert!(given.rows(&core).is_empty() && given.told(&core).is_empty());
    }

    mortal.built.store(true, Ordering::Release);
    until("the end of the build", || work(&seen) == OwnWork::Nothing).await;
    let quiet = core.service().worker_ended_quiet_ms;
    let since = seen.since(&core);
    seen.looks(&core, since + quiet - 1);
    assert!(
        second.rows(&core).is_empty(),
        "this end is not the client's word"
    );
    let at = now() + quiet;
    seen.looks(&core, at);
    let record = json!({"reason": "turn_ended", "evidence": "turn_report", "at": timestamp(at)});
    let what = "It ended its turn and did not hand in the task.";
    second.told_once(
        &core,
        &record,
        &second.notice("seen", what, since, None, at),
    );
}

/// Neither an end nor work is proved, and the notice claims neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_without_any_sign_is_told_as_silent_and_not_as_stopped() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let worker = team.worker(&core, "worker").await;
    let work = lead.gives(&worker.started).await;
    worker.begins(&core, "Count the rows");
    worker.reports(&core, "PostToolUse", json!({"tool_name": "Bash"}));
    let last = worker.looks(&core, now());
    let due = last + SILENT;
    for at in [last + core.service().worker_ended_quiet_ms, due - 1] {
        worker.looks(&core, at);
        assert!(work.warnings(&core).is_empty());
    }
    worker.looks(&core, due);
    worker.looks(&core, due + 60 * MINUTE);
    let record = json!({"kind": "silent", "since": timestamp(last), "at": timestamp(due)});
    let what = "no sign of work from worker for 30 minutes. It may still be working.";
    work.warned_once(&core, &record, &work.warning("worker", what, last, due));
    assert_eq!(work.ended(&core), Value::Null);
    assert!(work.rows(&core).is_empty() && work.told(&core).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_question_and_a_person_at_the_tab_give_a_stop_its_time_again() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let asks = team.worker(&core, "asks").await;
    let work = lead.gives(&asks.started).await;
    let to = |role: &Value| json!({"kind": "role", "role_id": role});
    let question = json!({"project_id": team.project, "to": to(&json!(lead.role)),
        "kind": "question", "task_id": work.task, "text": "Which table?"});
    let (mut client, _) = core.capability(&asks.launch).await;
    let question = client.mutation("mail.send", question, Uuid::now_v7()).await;
    let question = ok(&question)["message"]["id"].clone();
    asks.begins(&core, "Count the rows");
    asks.stops(&core);
    asks.looks(&core, now() + 60 * MINUTE);
    assert!(work.rows(&core).is_empty(), "it waits for its answer");
    let answer = json!({"project_id": team.project, "to": to(&asks.started["role"]["id"]),
        "kind": "answer", "reply_to": question, "text": "The second one."});
    lead.does("mail.send", answer).await;
    let answered: i64 = core
        .db()
        .query_row(
            "SELECT answered_at FROM messages WHERE id = ?1",
            [question.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    asks.looks(&core, answered + MINUTE - 1);
    assert!(work.rows(&core).is_empty());
    asks.looks(&core, answered + MINUTE);
    assert_eq!(work.rows(&core).len(), 1, "it has not read the answer");
    assert_eq!(work.ended(&core)["reason"], "turn_ended");

    let helped = team.worker(&core, "helped").await;
    let work = lead.gives(&helped.started).await;
    helped.begins(&core, "Count the rows");
    helped.reports(&core, "StopFailure", json!({"error": "server_error"}));
    passed(helped.since(&core)).await;
    helped.types(&core, "Try again");
    let typed = || helped.adapter(&core).last_input();
    until("the person's input", || typed().is_some()).await;
    let typed = typed().unwrap();
    helped.looks(&core, typed + MINUTE - 1);
    assert!(work.rows(&core).is_empty(), "a person has just written");
    helped.looks(&core, typed + MINUTE);
    assert_eq!(work.ended(&core)["reason"], "turn_failed");
    assert_eq!(work.rows(&core).len(), 1);
}

/// A worker of this lead at its task.
async fn at_work(core: &Core, team: &mut Team, lead: &mut Lead, key: &str) -> (Agent, Work) {
    let worker = team.worker(core, key).await;
    let work = lead.gives(&worker.started).await;
    worker.begins(core, "Count the rows");
    (worker, work)
}

/// The worker ends its turn, and the lead is told. Returns the notice's id.
fn one_stop(core: &Core, worker: &Agent, work: &Work) -> String {
    worker.stops(core);
    worker.looks(core, worker.since(core) + MINUTE);
    assert_eq!(work.told(core).len(), 1);
    let id = "SELECT id FROM messages WHERE task_id = ?1
              AND json_extract(notice, '$.event') = 'worker_stopped'";
    let db = core.db();
    db.query_row(id, [&work.task], |row| row.get(0)).unwrap()
}

fn ids(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .map(|message| text(&message["id"]))
        .collect()
}

/// The core records what an answer brought once it is written, so the reader is ahead of it. A stop
/// of the agent before that leaves the notice unread.
async fn until_acked(core: &Core, notice: &str) {
    let read = "SELECT state FROM messages WHERE id = ?1";
    until("the delivery", || {
        let db = core.db();
        let state: String = db.query_row(read, [notice], |row| row.get(0)).unwrap();
        state == "acked"
    })
    .await;
}

/// F20, a notice that the lead read in its own turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_session_gets_a_notice_read_just_before_its_start_again_and_only_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    for (key, session, long_ago, again) in [
        ("fresh", "new", false, true),
        ("late", "new", true, false),
        ("resumed", "resume", false, false),
    ] {
        let agent = team.starts(&core, key, "lead").await;
        let mut lead = agent.leads(&core, &team).await;
        agent.begins(&core, "Give out the work");
        let (worker, work) = at_work(&core, &mut team, &mut lead, &format!("{key}-worker")).await;
        let notice = one_stop(&core, &worker, &work);
        assert_eq!(ids(&lead.inbox().await), slice::from_ref(&notice), "{key}");
        assert!(
            lead.inbox().await.is_empty(),
            "{key}: a notice is read once"
        );
        if long_ago {
            let lease = core.service().mail.lease_ms;
            let moved = "UPDATE messages SET delivered_at = delivered_at - ?2 WHERE id = ?1";
            let moved = core.db().execute(moved, params![notice, lease + MINUTE]);
            assert_eq!(moved.unwrap(), 1);
        }
        let agent = agent.comes_back(&core, &mut team, session).await;
        let read = agent.leads(&core, &team).await.inbox().await;
        let expected = if again {
            vec![notice.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(ids(&read), expected, "{key}");
        until_acked(&core, &notice).await;

        let agent = agent.comes_back(&core, &mut team, "new").await;
        let read = agent.leads(&core, &team).await.inbox().await;
        assert!(read.is_empty(), "{key}: twice is enough, {read:?}");
    }
}

/// F20, a notice that ended the wait of a lead between its turns: its conversation has only the
/// word that the wait is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_that_a_wait_took_comes_again_unless_a_whole_turn_followed() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    for (key, whole) in [("cut", false), ("whole", true)] {
        let agent = team.starts(&core, key, "lead").await;
        let mut lead = agent.leads(&core, &team).await;
        agent.begins(&core, "Give out the work");
        let (worker, work) = at_work(&core, &mut team, &mut lead, &format!("{key}-worker")).await;
        agent.stops(&core);
        let (mut wait, _) = core.capability(&agent.launch).await;
        let args = json!({"for": [{"kind": "mail"}], "wait_ms": 9_000});
        wait.send(&json!({"t": "req", "id": 1, "op": "event.wait", "args": args}))
            .await;
        until("the open wait", || {
            let service = core.service();
            let waits = &service.mail.waits;
            waits.takes_mail_now(&lead.role, agent.terminal(), agent.generation())
        })
        .await;
        let notice = one_stop(&core, &worker, &work);
        let answer = wait.read().await;
        let brought = ok(&answer)["messages"].as_array().unwrap().clone();
        assert_eq!(ids(&brought), slice::from_ref(&notice), "{key}");
        let state = || -> String {
            let state = "SELECT state FROM messages WHERE id = ?1";
            let db = core.db();
            db.query_row(state, [&notice], |row| row.get(0)).unwrap()
        };
        until("the delivery", || state() == "delivered").await;
        // Its lease does not run out.
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let later = now() + 2 * service.mail.lease_ms;
        crate::tasks::mail::tick(&service, &mut shared.lock().unwrap(), later);
        assert_eq!(state(), "delivered", "{key}");
        drop((shared, service));
        passed(now()).await;

        agent.begins(&core, NOTICE);
        if whole {
            agent.stops(&core);
            until("the confirmation", || state() == "acked").await;
        } else {
            agent.reports(&core, "StopFailure", json!({"error": "rate_limit"}));
            assert_eq!(state(), "delivered");
            has_room_again(&core, &team.account).await;
        }
        let agent = agent.comes_back(&core, &mut team, "resume").await;
        let mut lead = agent.leads(&core, &team).await;
        let expected = if whole {
            Vec::new()
        } else {
            vec![notice.clone()]
        };
        assert_eq!(ids(&lead.inbox().await), expected, "{key}");
        assert!(
            lead.inbox().await.is_empty(),
            "{key}: a notice is read once"
        );
        // The cut delivery does not count, so a fresh session hears it as any other notice.
        let agent = agent.comes_back(&core, &mut team, "new").await;
        let read = agent.leads(&core, &team).await.inbox().await;
        assert_eq!(ids(&read), expected, "{key}: a fresh session");
        until_acked(&core, &notice).await;
        let agent = agent.comes_back(&core, &mut team, "new").await;
        let read = agent.leads(&core, &team).await.inbox().await;
        assert!(read.is_empty(), "{key}: twice is enough, {read:?}");
    }
}

/// ADE-655: the turn that the end of the wait begins reads the inbox before the core has recorded
/// what the wait brought.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_that_an_idle_wait_took_is_in_the_inbox_before_its_record() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let agent = team.starts(&core, "lead", "lead").await;
    let mut lead = agent.leads(&core, &team).await;
    agent.begins(&core, "Give out the work");
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    agent.stops(&core);
    let service = core.service();
    let caller = Caller::Role {
        role_id: lead.role.clone(),
        terminal_id: agent.terminal().into(),
        generation: agent.generation(),
        seat: ControlSet::Lead,
    };
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": 9_000});
    let args = serde_json::from_value(args).unwrap();
    let wait = wait::prepare(&service, &caller, &args).unwrap();
    let notice = one_stop(&core, &worker, &work);
    let (connection, _abort) = service.hub.attach();
    let (answer, record) = wait.finish(connection).await.unwrap();
    let brought = &answer.messages[0];
    assert_eq!(brought.id, notice);
    assert_eq!(brought.delivery.state, TaskMailDeliveryState::Delivered);

    agent.begins(&core, NOTICE);
    let read = lead.inbox().await;
    assert_eq!(ids(&read), slice::from_ref(&notice));
    until_acked(&core, &notice).await;
    record.unwrap().after_write(&service)();
    let row = "SELECT state, deliveries FROM messages WHERE id = ?1";
    let row: (String, i64) = core
        .db()
        .query_row(row, [&notice], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!(row, ("acked".into(), 1));
    assert!(lead.inbox().await.is_empty(), "a notice is read once");
}
