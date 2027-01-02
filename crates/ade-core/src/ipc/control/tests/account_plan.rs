//! Managed account plans through the role dispatcher and fake vendor processes.

mod adopted_codex_recovery;
mod all_accounts;
mod answer_letters;
mod choice;
mod client_prompts;
mod codex_rights;
mod codex_task_hook_wait;
mod dispatch_wake;
mod extra_usage;
mod failback_reset;
mod failed_answers;
mod forbidden;
mod held_conversation;
mod history;
mod holds;
mod introduction;
mod keep_model;
mod kept_client;
mod kept_reserve;
mod key_sign_in;
mod key_without_limit;
mod last_look;
mod late_codex_native;
mod late_or_never;
mod linked_key_roads;
mod mail_wake;
mod model_rows;
mod move_steps;
mod named_model;
mod never_numbered;
mod new_project;
mod new_roles;
mod old_numbers;
mod open_code;
mod open_code_start;
mod open_wait;
mod overloaded;
mod paid_sign_in;
mod past_sessions;
mod paused;
mod payer_files;
mod permission;
mod picked_client;
mod private_server;
mod reading_questions;
mod recovery_letters;
mod refused_writes;
mod role_profile;
mod room_wakes;
mod shared_codex_home;
mod slowdown;
mod spending;
mod standing;
mod team_dialogue;
mod unknown_cost;
mod unknown_limit;
mod unread_wait;
mod unseen_payer;
mod viewed_tab;
mod who_chose;
mod window_close;

use std::{
    cell::Cell,
    collections::HashMap,
    panic::Location,
    sync::{
        TryLockError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use crate::{
    homes::codex_process::{ProcessStamp, Recorded},
    ipc::Caller,
    pty::GateScope,
    store::account_plan::{AccountOverflowEntry, AccountPlan, AccountPlanEntry},
    supervisor::timestamp,
    wire::accounts::{AccountClient, AccountProjectEntry, MoveState, parse_limit_timestamp},
};

use super::*;

const FIVE_HOURS: i64 = 5 * 60 * 60 * 1000;

#[derive(Clone)]
pub(super) struct Account {
    pub(super) id: String,
    home: PathBuf,
    client: AccountClient,
}

impl Account {
    async fn register(
        core: &Core,
        owner: &mut Client,
        name: &str,
        client: AccountClient,
        metered: bool,
    ) -> Self {
        let path = core.root.path().join(name);
        fs::create_dir_all(&path).unwrap();
        let kind = if metered { "api_key" } else { "subscription" };
        let response = owner
            .mutation(
                "account.register",
                json!({"client":client, "kind":kind, "path":path, "label":name,
                   "overage": if metered { "unknown" } else { "none" }}),
                Uuid::now_v7(),
            )
            .await;
        Self::from_response(&response, client)
    }

    pub(super) async fn create_codex(owner: &mut Client, name: &str) -> Self {
        let response = owner
            .mutation(
                "account.create",
                json!({"client":"codex","kind":"subscription","label":name,"overage":"none"}),
                Uuid::now_v7(),
            )
            .await;
        Self::from_response(&response, AccountClient::Codex)
    }

    fn from_response(response: &Value, client: AccountClient) -> Self {
        let account = &ok(response)["account"];
        Self {
            id: account["id"].as_str().unwrap().into(),
            home: PathBuf::from(account["home"]["canonical_path"].as_str().unwrap()),
            client,
        }
    }

    #[track_caller]
    pub(super) fn reading(&self, core: &Core, percent: u8, reset: i64) {
        self.reading_at(core, percent, reset, now());
    }

    #[track_caller]
    fn reading_at(&self, core: &Core, percent: u8, reset: i64, at: i64) {
        under_lock(core, || self.write_reading(core, percent, reset, at));
    }

    /// For a caller that holds the store's lock itself.
    fn write_reading(&self, core: &Core, percent: u8, reset: i64, at: i64) {
        self.write_reading_to(&core.db(), percent, reset, at);
    }

    fn write_reading_to(&self, db: &Connection, percent: u8, reset: i64, at: i64) {
        let source = if self.client == AccountClient::Codex {
            "codex_app_server"
        } else {
            "claude_usage_control"
        };
        let window = if self.client == AccountClient::Codex {
            "codex.primary"
        } else {
            "five_hour"
        };
        let full = percent >= 100;
        let reading = json!({
            "source": source, "read_at": timestamp(at), "asked_at": at,
            "verdict": if full { "full" } else { "room" },
            "windows": [{"name":window, "used_percent":percent, "resets_at":timestamp(reset),
                         "window_minutes":300, "reached":full}],
        });
        db.execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
            params![self.id, reading.to_string(), at],
        ).unwrap();
    }

    pub(super) fn catalogue(&self, models: &[&str]) {
        let models: Vec<_> = models.iter().map(|model| json!({
            "slug":model, "visibility":"list", "supported_reasoning_levels":[{"effort":"high"}],
        })).collect();
        fs::write(
            self.home.join("fixture-models.json"),
            json!({"models":models}).to_string(),
        )
        .unwrap();
        fs::write(
            self.home.join("config.toml"),
            "model_catalog_json = 'fixture-models.json'\n",
        )
        .unwrap();
    }
}

const STORE_BOUND: Duration = Duration::from_secs(20);

/// Changes the store under the core's own lock. The core reads a generation, an account or a
/// recovery and saves it whole in one hold: a write beside the lock would be lost in that save.
/// One inside another belongs to the outer hold. A caller that has locked the store in another way
/// would wait for itself, so the wait is bounded and names it.
#[track_caller]
fn under_lock<T>(core: &Core, write: impl FnOnce() -> T) -> T {
    thread_local!(static HELD: Cell<bool> = const { Cell::new(false) });
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            HELD.set(false);
        }
    }
    if HELD.get() {
        return write();
    }
    let store = core.service().store_handle().unwrap();
    let (caller, bound) = (Location::caller(), Instant::now() + STORE_BOUND);
    let _held = loop {
        match store.try_lock() {
            Ok(held) => break held,
            Err(TryLockError::WouldBlock) => {
                assert!(Instant::now() < bound, "the store stays locked at {caller}");
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(TryLockError::Poisoned(_)) => panic!("store poisoned at {caller}"),
        }
    };
    HELD.set(true);
    let _release = Release;
    write()
}

fn set_project_threshold(core: &Core, project_id: &str, used_percent: u8) {
    let handle = core.service().store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let project = Some(project_id);
    let saved = store.limit_policy(project).unwrap();
    let policy = crate::store::limit_policy::LimitPolicy {
        used_percent,
        ..saved.effective
    };
    store
        .set_limit_policy(project, saved.revision, Some(policy))
        .unwrap();
}

fn plan(
    core: &Core,
    project: &str,
    primary: &[(&Account, Option<u8>)],
    overflow: &[&Account],
    auto_move: bool,
) {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let mut db = handle.lock().unwrap();
    let revision = db.project_account_plan(project).unwrap().revision;
    db.replace_account_plan(
        project,
        revision,
        AccountPlan {
            accounts: None,
            auto_move,
            allowed: primary
                .iter()
                .map(|(account, cap)| AccountPlanEntry {
                    account: AccountProjectEntry {
                        account_id: account.id.clone(),
                        client: Some(account.client),
                        spend_cap: None,
                    },
                    limit_share_percent: None,
                    five_hour_share_percent: *cap,
                })
                .collect(),
            overflow: overflow
                .iter()
                .map(|account| AccountOverflowEntry {
                    account_id: account.id.clone(),
                    client: Some(account.client),
                    maximum: None,
                })
                .collect(),
        },
    )
    .unwrap();
}

/// Seed the person's approval in these synthetic scenes before the event that can move the role.
pub(super) fn approve_claude_copy(core: &Core, project: &str, accounts: &[&Account]) {
    let mut db = core.db();
    let transaction = db.transaction().unwrap();
    for account in accounts {
        transaction
            .execute(
                "INSERT INTO project_claude_copy_accounts (project_id, account_id) VALUES (?1, ?2)",
                params![project, account.id],
            )
            .unwrap();
    }
    transaction.commit().unwrap();
}

/// Keep the current action while giving a 99% fixture the vendor's full window.
fn project_threshold_at_vendor_limit(core: &Core, project: &str) {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let saved = store.limit_policy(Some(project)).unwrap();
    let mut policy = saved.effective;
    policy.used_percent = 100;
    store
        .set_limit_policy(Some(project), saved.revision, Some(policy))
        .unwrap();
}

async fn start(owner: &mut Client, project: &str, key: &str) -> Value {
    owner
        .mutation(
            "agent.start",
            json!({"project_id":project, "role":{"key":key,"title":key}, "client":"claude_code",
               "cwd":{"kind":"project"}, "control":{"set":"worker"}}),
            Uuid::now_v7(),
        )
        .await
}

fn assert_account(result: &Value, account: &Account) {
    assert_eq!(result["role"]["client"], json!(account.client), "{result}");
    assert!(
        result["terminal"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|binding| { binding["account_id"] == account.id }),
        "{result}"
    );
}

fn assert_model(launch: &Launch, model: &str) {
    assert!(
        launch
            .args
            .windows(2)
            .any(|pair| pair == ["--model", model] || pair == ["-m", model]),
        "{:?}",
        launch.args
    );
}

/// A start that does not come within the bound fails the case. What the core decided is printed
/// then, and whether the start came late or never.
fn last_launch(core: &Core) -> Launch {
    let began = now();
    let launch = core.launches.recv_timeout(BOUND);
    if launch.is_err() {
        late_or_never::print(core, began);
    }
    launch.expect("the selected Claude generation started")
}

fn assert_no_launch(core: &Core) {
    assert!(core.launches.try_recv().is_err());
}

pub(super) fn fake_codex(core: &Core) -> mpsc::Receiver<Launch> {
    fake_codex_with_probe(core, |_| {})
}

fn fake_codex_with_probe(
    core: &Core,
    on_sign_in: impl Fn(&ProcCtx) + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    fake_codex_with_hooks(core, on_sign_in, |_, _| {})
}

fn fake_codex_with_requests(
    core: &Core,
    on_request: impl Fn(&ProcCtx, &str) + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    fake_codex_with(core, on_request, |_, _| {})
}

fn fake_codex_with_hooks(
    core: &Core,
    on_sign_in: impl Fn(&ProcCtx) + Send + Sync + 'static,
    on_launch: impl Fn(u32, bool) + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    let on_request = move |ctx: &ProcCtx, method: &str| {
        if method == "account/read" {
            on_sign_in(ctx);
        }
    };
    fake_codex_with(core, on_request, on_launch)
}

/// In the account's folder: this Codex ends before it says anything about its settings.
const SAYS_NOTHING: &str = "codex-says-nothing";

/// In the account's folder: this Codex ends before it says anything about its limits.
const TELLS_NO_LIMITS: &str = "codex-tells-no-limits";

/// In the account's folder: this Codex ends before it names the payer.
const TELLS_NO_PAYER: &str = "codex-tells-no-payer";

/// An override for the stand-in's answer to account/rateLimits/read.
const CODEX_LIMIT_ANSWER: &str = "codex-limit-answer.json";

/// An override for the stand-in's answer to account/read.
const CODEX_ACCOUNT_ANSWER: &str = "codex-account-answer.json";

/// In the account's folder: who this Codex says is signed in, instead of ChatGPT.
const SIGNED_IN_WITH: &str = "codex-signed-in-with";

/// Such a name in that file: nobody is signed in, or another provider works without an account.
const NOBODY: &str = "nobody";
const ANOTHER_PROVIDER: &str = "another provider";

/// What `account/read` answers.
fn codex_account(ctx: &ProcCtx) -> Value {
    let home = ctx.environment().get(OsStr::new("CODEX_HOME"));
    if let Some(answer) =
        home.and_then(|home| fs::read(Path::new(home).join(CODEX_ACCOUNT_ANSWER)).ok())
    {
        return serde_json::from_slice(&answer).unwrap();
    }
    let named = home.and_then(|home| fs::read_to_string(Path::new(home).join(SIGNED_IN_WITH)).ok());
    let account = match named.as_deref() {
        Some(NOBODY | ANOTHER_PROVIDER) => Value::Null,
        Some(method) => json!({"type": method}),
        None => json!({"type": "chatgpt", "planType": "plus"}),
    };
    json!({"requiresOpenaiAuth": named.as_deref() != Some(ANOTHER_PROVIDER), "account": account})
}

/// What `config/read` answers: the settings of the account's folder.
fn codex_settings(ctx: &ProcCtx) -> Option<Value> {
    let home = ctx
        .environment()
        .get(OsStr::new("CODEX_HOME"))
        .map(PathBuf::from);
    if home
        .as_ref()
        .is_some_and(|home| home.join(SAYS_NOTHING).exists())
    {
        return None;
    }
    let own = home.and_then(|home| fs::read_to_string(home.join("config.toml")).ok());
    let settings: Value = toml::from_str(&own.unwrap_or_default()).unwrap();
    Some(json!({"config":settings}))
}

fn fake_codex_with(
    core: &Core,
    on_request: impl Fn(&ProcCtx, &str) + Send + Sync + 'static,
    on_launch: impl Fn(u32, bool) + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    fake_codex_at_version(core, "0.177.0", on_request, on_launch)
}

fn fake_codex_at_version(
    core: &Core,
    version: &'static str,
    on_request: impl Fn(&ProcCtx, &str) + Send + Sync + 'static,
    on_launch: impl Fn(u32, bool) + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    fake_codex_with_version_and_limit(core, version, on_request, on_launch, || 20)
}

fn fake_codex_with_limit(
    core: &Core,
    on_request: impl Fn(&ProcCtx, &str) + Send + Sync + 'static,
    on_launch: impl Fn(u32, bool) + Send + Sync + 'static,
    used_percent: impl Fn() -> usize + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    fake_codex_with_version_and_limit(core, "0.177.0", on_request, on_launch, used_percent)
}

fn fake_codex_with_version_and_limit(
    core: &Core,
    version: &'static str,
    on_request: impl Fn(&ProcCtx, &str) + Send + Sync + 'static,
    on_launch: impl Fn(u32, bool) + Send + Sync + 'static,
    used_percent: impl Fn() -> usize + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    fake_codex_with_limit_reply(core, version, on_request, on_launch, move || {
        json!({"rateLimits":{"limitId":"codex","primary":{
            "usedPercent":used_percent(),"windowDurationMins":300,"resetsAt":now()/1000+3600,
        }}})
    })
}

fn fake_codex_with_limit_reply(
    core: &Core,
    version: &'static str,
    on_request: impl Fn(&ProcCtx, &str) + Send + Sync + 'static,
    on_launch: impl Fn(u32, bool) + Send + Sync + 'static,
    limits: impl Fn() -> Value + Send + Sync + 'static,
) -> mpsc::Receiver<Launch> {
    let program = core.root.path().join("bin/codex");
    // The fake process table runs this program. Give the launcher a native shape
    // so the test can supply its observation of the spawned Codex process.
    fs::write(&program, "fixture Codex executable").unwrap();
    let (send, receive) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("codex-cli {version}\n").as_bytes())
                    .unwrap();
            } else if args.last().is_some_and(|last| last == "app-server") {
                let mut buffer = Vec::new();
                while let Some(request) = protocol_line(&ctx, &mut buffer) {
                    let method = request["method"].as_str().unwrap_or_default();
                    on_request(&ctx, method);
                    let result = match method {
                        "initialize" => json!({"userAgent":"fixture"}),
                        "account/read"
                            if ctx.environment().get(OsStr::new("CODEX_HOME")).is_some_and(
                                |home| Path::new(home).join(TELLS_NO_PAYER).exists(),
                            ) =>
                        {
                            return;
                        }
                        "account/read" => codex_account(&ctx),
                        "account/rateLimits/read"
                            if ctx.environment().get(OsStr::new("CODEX_HOME")).is_some_and(
                                |home| Path::new(home).join(TELLS_NO_LIMITS).exists(),
                            ) =>
                        {
                            return;
                        }
                        "account/rateLimits/read" => ctx
                            .environment()
                            .get(OsStr::new("CODEX_HOME"))
                            .and_then(|home| {
                                fs::read(Path::new(home).join(CODEX_LIMIT_ANSWER)).ok()
                            })
                            .map_or_else(&limits, |answer| {
                                serde_json::from_slice(&answer).unwrap()
                            }),
                        "config/read" => match codex_settings(&ctx) {
                            Some(settings) => settings,
                            None => return,
                        },
                        _ => continue,
                    };
                    if ctx
                        .write_out(
                            format!("{}\n", json!({"id":request["id"],"result":result})).as_bytes(),
                        )
                        .is_err()
                    {
                        return;
                    }
                }
            } else {
                let resume = args.windows(2).find(|pair| pair[0] == "resume");
                let session =
                    resume.map_or_else(|| Uuid::now_v7().to_string(), |pair| pair[1].clone());
                on_launch(ctx.pid(), resume.is_some());
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    args,
                    session,
                    input_bytes: Default::default(),
                })
                .unwrap();
                loop {
                    match ctx.next_event(true, BOUND) {
                        Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) => {}
                        _ => return,
                    }
                }
            }
        }),
    );
    receive
}

fn protocol_line(ctx: &ProcCtx, buffer: &mut Vec<u8>) -> Option<Value> {
    loop {
        if let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = buffer.drain(..=end).collect();
            return serde_json::from_slice(&line).ok();
        }
        match ctx.next_event(true, BOUND) {
            Ok(Event::Input(bytes)) => buffer.extend(bytes),
            _ => return None,
        }
    }
}

fn transcript(launch: &Launch) -> PathBuf {
    let home = PathBuf::from(launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
    let dir = home.join("projects").join("team-fixture");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}.jsonl", launch.session));
    if !path.exists() {
        let at = timestamp(now());
        let lines = [
            json!({"type":"user","timestamp":at,"sessionId":launch.session,"uuid":Uuid::now_v7(),
                   "message":{"role":"user","content":"Fix the project build"}}),
            json!({"type":"assistant","timestamp":at,"sessionId":launch.session,"uuid":Uuid::now_v7(),
                   "message":{"role":"assistant","content":[{"type":"text","text":"I located the failing build step."}]}}),
        ];
        fs::write(&path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
    }
    path
}

// Supply the two pieces of organization proof only in scenes that opt in.
const CLAUDE_ORGANIZATION_FIXTURE: &str = "claude-organization-fixture";

fn claude_copy_organizations(launch: &Launch, target: &Account, source: Uuid, destination: Uuid) {
    use std::io::Write;

    let owner = json!({"type": "session-owner", "organizationUuid": source});
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(transcript(launch))
        .unwrap();
    writeln!(file, "{owner}").unwrap();
    fs::write(
        target.home.join(CLAUDE_ORGANIZATION_FIXTURE),
        destination.to_string(),
    )
    .unwrap();
}

pub(super) fn add_claude_organization(status: &mut Value, home: Option<&Path>) {
    if let Some(organization) =
        home.and_then(|path| fs::read_to_string(path.join(CLAUDE_ORGANIZATION_FIXTURE)).ok())
    {
        status["email"] = json!("claude-fixture@example.invalid");
        status["orgId"] = json!(organization);
    }
}

pub(super) async fn verified_claude(
    core: &Core,
    terminal: &Value,
    launch: &Launch,
    resume: bool,
) -> Client {
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    let envelope = json!({"terminal": terminal});
    let mut proof = report(&envelope, &launch.session, &transcript(launch));
    if resume {
        proof["args"]["payload"]["source"] = json!("resume");
        proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
    }
    peer.send(&proof).await;
    wait("verified session", || {
        let adapter = adapter(core, terminal)?;
        (adapter["binding"]["session"]["verification"] == "verified"
            && adapter["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
    peer
}

fn adapter(core: &Core, terminal: &Value) -> Option<Value> {
    let state: String = core.db().query_row(
        "SELECT json_extract(launch, '$.adapter') FROM generations WHERE terminal_id=?1 AND n=?2",
        params![terminal["id"].as_str(), terminal["generation"].as_i64()],
        |row| row.get(0),
    ).ok()?;
    Some(serde_json::from_str(&state).unwrap())
}

async fn wait<T>(message: impl std::fmt::Display, mut state: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + BOUND;
    loop {
        if let Some(value) = state() {
            return value;
        }
        assert!(Instant::now() < until, "waiting for {message}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn wait_blocking(message: &str, mut state: impl FnMut() -> bool) {
    let until = Instant::now() + BOUND;
    while !state() {
        assert!(Instant::now() < until, "waiting for {message}");
        thread::sleep(Duration::from_millis(20));
    }
}

async fn hook(peer: &mut Client, terminal: &Value, event: &str, payload: Value) {
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_hook", "event":event, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }}))
    .await;
}

async fn report_idle(peer: &mut Client, terminal: &Value, launch: &Launch) {
    hook(peer, terminal, "Notification", json!({
        "hook_event_name":"Notification", "notification_type":"idle_prompt","session_id":launch.session,
    })).await;
}

async fn idle(core: &Core, peer: &mut Client, terminal: &Value, launch: &Launch) {
    report_idle(peer, terminal, launch).await;
    wait("idle prompt", || {
        (!adapter(core, terminal)?["binding"]["idle_confirmed_at"].is_null()).then_some(())
    })
    .await;
}

fn check_gates(core: &Core, project: &str) {
    let service = core.service();
    service
        .pty
        .check_gates(&service, GateScope::Project(project.into()));
}

fn terminal_generation(core: &Core, terminal: &Value, generation: u64) -> Option<Value> {
    let committed: i64 = core
        .db()
        .query_row(
            "SELECT generation FROM terminals WHERE id=?1 AND state='running'",
            [terminal["id"].as_str()],
            |row| row.get(0),
        )
        .ok()?;
    (u64::try_from(committed) == Ok(generation))
        .then(|| json!({"id":terminal["id"],"generation":generation}))
}

fn move_states(core: &Core, terminal: &Value) -> Vec<String> {
    let db = core.db();
    let mut rows = db
        .prepare(
            "SELECT state FROM account_moves WHERE terminal_id=?1 ORDER BY generation, move_id",
        )
        .unwrap();
    rows.query_map([terminal["id"].as_str()], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_start_applies_tuple_order_account_order_and_pool_order() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let first = Account::register(&core, &mut owner, "first", AccountClient::Codex, false).await;
    let second = Account::register(&core, &mut owner, "second", AccountClient::Codex, false).await;
    for account in [&first, &second] {
        account.catalogue(&["gpt-6.2-sol", "gpt-6.1-terra"]);
        account.reading(&core, 20, now() + 3_600_000);
    }
    claude.reading(&core, 20, now() + 3_600_000);
    let defaults = crate::pick::ActivePolicy::release();
    let mut policy = serde_json::to_value(&*defaults).unwrap();
    policy["kinds"]["implementation"]
        .as_array_mut()
        .unwrap()
        .insert(
            1,
            json!({"client":"codex","model":"gpt-6.1-terra","tier":2,"effort":"high"}),
        );
    let config = core.service().platform.paths.dirs().config.clone();
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join(crate::pick::POLICY_FILE), policy.to_string()).unwrap();

    for (name, primary, expected) in [
        (
            "claude-first",
            [(&claude, None), (&first, None), (&second, None)],
            &first,
        ),
        (
            "codex-first",
            [(&second, None), (&first, None), (&claude, None)],
            &second,
        ),
        (
            "account-cap",
            [(&first, Some(0)), (&second, None), (&claude, None)],
            &second,
        ),
    ] {
        plan(&core, &project, &primary, &[], false);
        let response = start(&mut owner, &project, name).await;
        assert_account(ok(&response), expected);
        let launch = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(
            launch.env.get(OsStr::new("CODEX_HOME")),
            Some(expected.home.as_os_str())
        );
        assert_model(&launch, "gpt-6.2-sol");
    }

    plan(&core, &project, &[(&first, Some(0))], &[], false);
    let refused = start(&mut owner, &project, "capped-on-both-models").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    let reasons = refused["error"]["details"]["candidates"]
        .as_array()
        .unwrap();
    for model in ["gpt-6.2-sol", "gpt-6.1-terra"] {
        assert!(
            reasons
                .iter()
                .any(|candidate| candidate["account_id"] == first.id
                    && candidate["model"] == model
                    && candidate["reasons"].as_array().is_some_and(|reasons| {
                        reasons.iter().any(|reason| reason == "share_reached")
                    })),
            "{refused}"
        );
    }

    plan(&core, &project, &[(&claude, None)], &[&first], false);
    let response = start(&mut owner, &project, "primary-pool").await;
    assert_account(ok(&response), &claude);
    assert_model(&last_launch(&core), "claude-sonnet-5-5");
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_codex_checks_the_launch_checkout_on_start_and_preview() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (tree, linked) = linked_checkout(&core, &project);
    let main = core.root.path().join("team");
    let account = directory_test_account(&core, &mut owner, &project).await;
    let mut picker = directory_test_picker(&core).await;
    let main_layer = main.join(".codex/config.toml");
    let linked_layer = linked.join(".codex/config.toml");
    fs::create_dir_all(main_layer.parent().unwrap()).unwrap();
    fs::create_dir_all(linked_layer.parent().unwrap()).unwrap();
    fs::write(&main_layer, "model = 'workspace-model'\n").unwrap();

    let main_preview = json!({"project_id":project,"target":"new_agent"});
    let preview = picker
        .req("account.plan.preview", main_preview.clone())
        .await;
    assert!(ok(&preview)["next"].is_null(), "{preview}");

    let mut args = json!({
        "project_id":project, "role":{"key":"worker","title":"Worker"},
        "client":"codex", "cwd":{"kind":"worktree","worktree_id":tree}
    });
    let response = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let started = ok(&response);
    assert_account(started, &account);
    assert_eq!(started["terminal"]["worktree_id"], tree);
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert_model(&launch, "gpt-6.2-sol");
    let role_preview = json!({"project_id":project,"role_id":started["role"]["id"]});
    let preview = picker
        .req("account.plan.preview", role_preview.clone())
        .await;
    assert_eq!(ok(&preview)["next"]["account_id"], account.id, "{preview}");

    let stopped = owner
        .mutation("agent.stop", stop(started), Uuid::now_v7())
        .await;
    ok(&stopped);
    wait("the linked generation stops", || {
        let state: String = core
            .db()
            .query_row(
                "SELECT state FROM terminals WHERE id=?1",
                [started["terminal"]["id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        (state == "exited").then_some(())
    })
    .await;
    args.as_object_mut().unwrap().remove("cwd");
    let response = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_account(ok(&response), &account);
    assert_eq!(ok(&response)["terminal"]["worktree_id"], tree);
    assert_model(&launches.recv_timeout(BOUND).unwrap(), "gpt-6.2-sol");

    fs::remove_file(main_layer).unwrap();
    fs::write(linked_layer, "model = 'workspace-model'\n").unwrap();
    let preview = picker.req("account.plan.preview", role_preview).await;
    assert!(ok(&preview)["next"].is_null(), "{preview}");
    let preview = picker.req("account.plan.preview", main_preview).await;
    assert_eq!(ok(&preview)["next"]["account_id"], account.id, "{preview}");
    assert_eq!(ok(&preview)["next"]["model"], "gpt-6.2-sol");

    args["role"]["key"] = json!("another-worker");
    args["cwd"] = json!({"kind":"worktree","worktree_id":tree});
    let refused = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert!(
        refused["error"]["details"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|candidate| {
                candidate["account_id"] == account.id
                    && candidate["reasons"]
                        .as_array()
                        .unwrap()
                        .contains(&json!("account_model_unavailable"))
            }),
        "{refused}"
    );
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_managed_worktree_loses_its_hint_and_preview_but_keeps_history() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (tree, _) = linked_checkout(&core, &project);
    let account = directory_test_account(&core, &mut owner, &project).await;
    let mut picker = directory_test_picker(&core).await;
    let role = Uuid::now_v7().to_string();
    core.db().execute(
        "INSERT INTO roles (id, project_id, key, title, client, worktree_id, state, created_at, updated_at)
         VALUES (?1, ?2, 'worker', 'Worker', 'codex', ?3, 'never_started', ?4, ?4)",
        params![role, project, tree, now()],
    ).unwrap();

    let history_id = Uuid::now_v7().to_string();
    let sessions = account.home.join("sessions/2026/12/22");
    fs::create_dir_all(&sessions).unwrap();
    let cwd = core.root.path().join("team").canonicalize().unwrap();
    let entry = json!({"type":"session_meta","payload":{
        "id":history_id, "cwd":cwd, "model_provider":"openai"
    }});
    fs::write(
        sessions.join(format!("rollout-fixture-{history_id}.jsonl")),
        format!("{entry}\n"),
    )
    .unwrap();
    let role_preview = json!({"project_id":project,"role_id":role});
    let list = json!({"project_id":project,"past_sessions":{"client":"codex","role_key":"worker"}});
    let preview = picker
        .req("account.plan.preview", role_preview.clone())
        .await;
    assert_eq!(ok(&preview)["next"]["account_id"], account.id);
    let history = owner.req("terminal.list", list.clone()).await;
    assert_eq!(ok(&history)["past_sessions"]["plan_account_id"], account.id);
    assert_eq!(
        ok(&history)["past_sessions"]["sessions"][0]["session_id"],
        history_id
    );

    for (update, error) in [
        ("file_id='fixture-prior-worktree-id'", "conflict"),
        ("canonical_path=NULL, state='missing'", "cwd_invalid"),
    ] {
        assert_eq!(
            core.db()
                .execute(
                    &format!("UPDATE worktrees SET {update} WHERE id=?1"),
                    [&tree]
                )
                .unwrap(),
            1
        );
        let preview = picker
            .req("account.plan.preview", role_preview.clone())
            .await;
        assert_eq!(preview["error"]["code"], error, "{preview}");
        let history = owner.req("terminal.list", list.clone()).await;
        let past = &ok(&history)["past_sessions"];
        assert!(past["plan_account_id"].is_null(), "{history}");
        assert_eq!(past["sessions"][0]["session_id"], history_id);
    }
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);
}

/// ADE-809: the row of a waiting role asks for an account by these reasons
/// (`ui/src/core/waiting-launch.ts`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_preview_tells_a_plan_with_nobody_from_an_account_without_a_sign_in() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let project = &pair.project;
    let role = Uuid::now_v7().to_string();
    core.db()
        .execute(
            "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
         VALUES (?1, ?2, 'worker', 'Worker', 'claude_code', 'never_started', ?3, ?3)",
            params![role, project, now()],
        )
        .unwrap();
    let mut picker = directory_test_picker(&core).await;
    let asked = json!({"project_id":project, "role_id":role, "session":"new"});

    plan(&core, project, &[], &[], true);
    let shown = picker.req("account.plan.preview", asked.clone()).await;
    assert!(ok(&shown)["next"].is_null(), "{shown}");
    assert!(ok(&shown)["choice"].is_null(), "{shown}");
    assert_eq!(ok(&shown)["reason"], "no_eligible_option", "{shown}");
    let mut chosen = asked.clone();
    chosen["client"] = json!("claude_code");
    let shown = picker.req("account.plan.preview", chosen).await;
    assert_eq!(ok(&shown)["reason"], "no_account_in_plan", "{shown}");

    // Without a sign-in an account offers no models. The reason told is still its sign-in.
    let _launches = fake_codex(&core);
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.catalogue(&["gpt-6.2-sol"]);
    codex.reading(&core, 20, now() + 3_600_000);
    // The check that the registration asked for ends first, or its answer would come over the states.
    let checked = json!({"account_id":codex.id});
    ok(&owner.req("account.check_sign_in", checked).await);
    let stored = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2";
    for account in [&pair.first, &codex] {
        plan(&core, project, &[(account, None)], &[], true);
        for state in ["signed_out", "expired", "unknown"] {
            let changed = core.db().execute(stored, params![state, account.id]);
            assert_eq!(changed.unwrap(), 1);
            let shown = picker.req("account.plan.preview", asked.clone()).await;
            assert!(ok(&shown)["next"].is_null(), "{shown}");
            let reason = ok(&shown)["reason"].as_str().unwrap();
            if state == "unknown" {
                let unchecked = ["vendor_limit_unknown", "billing_unverified"];
                assert!(unchecked.contains(&reason), "{shown}");
            } else {
                assert_eq!(reason, state, "{shown}");
            }
        }
    }

    // Signed in, and its list has none of the models the plan could run.
    let signed = "UPDATE accounts SET
        sign_in = json_set(sign_in, '$.state', 'signed_in', '$.method', 'chatgpt') WHERE id = ?1";
    assert_eq!(core.db().execute(signed, params![codex.id]).unwrap(), 1);
    codex.catalogue(&["gpt-fixture-other"]);
    let shown = picker.req("account.plan.preview", asked).await;
    assert!(ok(&shown)["next"].is_null(), "{shown}");
    assert_eq!(ok(&shown)["reason"], "model_unsupported", "{shown}");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_codex_recovery_resumes_on_a_successor_in_the_linked_checkout() {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
    let processes = Arc::new(RebootCodexProcesses {
        machine: core.machine.clone(),
        program: core.root.path().canonicalize().unwrap().join("bin/codex"),
        interactive: Mutex::default(),
    });
    core.service().set_test_codex_processes(processes.clone());
    let launches = fake_codex_with_hooks(&core, |_| {}, {
        let processes = Arc::downgrade(&processes);
        move |pid, _| {
            let processes = processes.upgrade().unwrap();
            let stamp = processes.live_stamp(pid).unwrap();
            processes
                .interactive
                .lock()
                .unwrap()
                .insert(pid, stamp.start);
        }
    });
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (tree, _) = linked_checkout(&core, &project);
    let source_account = Account::create_codex(&mut owner, "codex-source").await;
    let successor = Account::create_codex(&mut owner, "codex-successor").await;
    for account in [&source_account, &successor] {
        account.catalogue(&["gpt-6.2-sol"]);
        account.reading(&core, 20, now() + 3_600_000);
    }
    plan(
        &core,
        &project,
        &[(&source_account, None), (&successor, None)],
        &[],
        true,
    );
    let response = owner
        .mutation(
            "agent.start",
            json!({"project_id":project,"role":{"key":"worker","title":"Worker"},"client":"codex",
               "cwd":{"kind":"worktree","worktree_id":tree}}),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&response);
    assert_account(started, &source_account);
    let source = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&source_account, &source);
    let source_terminal = &started["terminal"];
    let source_generation = source_terminal["generation"].as_u64().unwrap();
    wait("the running Codex generation", || {
        terminal_generation(&core, source_terminal, source_generation)
    })
    .await;
    let source_host = processes.live_stamp(source.pid).unwrap();
    report_codex(&core, source_terminal, &source, source_host, false).await;
    reboot_policy(&mut owner, started).await;
    source_account.reading(&core, 100, now() + 3_600_000);
    let main_layer = core.root.path().join("team/.codex");
    fs::create_dir_all(&main_layer).unwrap();
    fs::write(
        main_layer.join("config.toml"),
        "model = 'workspace-model'\n",
    )
    .unwrap();
    tokio::time::timeout(BOUND, async {
        owner.stream.shutdown().await?;
        tokio::io::copy(&mut owner.stream, &mut tokio::io::sink()).await
    })
    .await
    .unwrap()
    .unwrap();
    drop(owner);
    core.restart_with_codex_processes(Some(processes.clone()));
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        resumed.env.get(OsStr::new("CODEX_HOME")),
        Some(successor.home.as_os_str())
    );
    assert_eq!(
        resumed.env.get(OsStr::new("ADE_WORKTREE_ID")),
        Some(OsStr::new(&tree))
    );
    assert!(
        resumed
            .args
            .windows(2)
            .any(|pair| pair[0] == "resume" && pair[1] == source.session)
    );
    assert_model(&resumed, "gpt-6.2-sol");
    let terminal = json!({"id":started["terminal"]["id"], "generation":2});
    wait("the running resumed Codex generation", || {
        terminal_generation(&core, &terminal, 2)
    })
    .await;
    let resumed_host = processes.live_stamp(resumed.pid).unwrap();
    report_codex(&core, &terminal, &resumed, resumed_host, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &project, started, "recovered").await;
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);
}

async fn directory_test_account(core: &Core, owner: &mut Client, project: &str) -> Account {
    let account =
        Account::register(core, owner, "fixture-codex", AccountClient::Codex, false).await;
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(core, 20, now() + 3_600_000);
    plan(core, project, &[(&account, None)], &[], false);
    account
}

async fn directory_test_picker(core: &Core) -> Client {
    let features = FEATURES
        .iter()
        .copied()
        .chain(["account_plan"])
        .collect::<Vec<_>>();
    let (picker, welcome) = core.hello(core.owner_pid, None, &features).await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("account_plan"))
    );
    picker
}

fn linked_checkout(core: &Core, project: &str) -> (String, PathBuf) {
    let root = core.root.path().canonicalize().unwrap();
    let main = root.join("team");
    let linked = root.join("linked");
    let config = core.root.path().join("fixture-gitconfig");
    fs::write(&config, "").unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&main)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet", "--template="]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "Fixture",
    ]);
    git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        "../linked",
        "HEAD",
    ]);
    assert!(linked.join(".git").is_file());

    let service = core.service();
    let paths = service.platform.paths.as_ref();
    let id = Uuid::now_v7().to_string();
    let canonical = paths.canonicalize(&linked).unwrap();
    let file = paths.file_id(&linked).unwrap();
    core.db().execute(
        "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, location, origin,
         state, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'sibling', 'discovered', 'ready', ?6, ?6)",
        params![id, project, canonical.as_str(), canonical.as_str(), file.as_str(), now()],
    ).unwrap();
    (id, linked)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exhausted_plan_refuses_without_starting_a_metered_process() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let full = Account::register(&core, &mut owner, "full", AccountClient::ClaudeCode, false).await;
    let capped = Account::register(
        &core,
        &mut owner,
        "capped",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let metered = Account::register(
        &core,
        &mut owner,
        "metered",
        AccountClient::ClaudeCode,
        true,
    )
    .await;
    full.reading(&core, 100, now() + 3_600_000);
    capped.reading(&core, 100, now() + 3_600_000);
    plan(
        &core,
        &project,
        &[(&full, None)],
        &[&capped, &metered],
        true,
    );
    let response = start(&mut owner, &project, "refused").await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    let candidates = response["error"]["details"]["candidates"]
        .as_array()
        .unwrap();
    for (account, reason) in [
        (&full, "vendor_limit_reached"),
        (&capped, "vendor_limit_reached"),
        (&metered, "metered"),
    ] {
        assert!(
            candidates.iter().any(|candidate| {
                candidate["account_id"] == account.id
                    && candidate["reasons"]
                        .as_array()
                        .is_some_and(|reasons| reasons.iter().any(|item| item == reason))
            }),
            "{response}"
        );
    }
    assert_no_launch(&core);
    assert_eq!(
        core.db()
            .query_row("SELECT COUNT(*) FROM generations", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

pub(super) struct Pair {
    pub(super) project: String,
    pub(super) first: Account,
    pub(super) second: Account,
}

pub(super) const SAFE_CLAUDE_MANAGED_SETTINGS: &str = r#"{"disableAllHooks":false}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continuation_without_a_saved_model_uses_the_destination_catalogue() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let model = "claude-opus-5-6";
    {
        let service = core.service();
        let handle = service.store_handle().unwrap();
        let row = handle
            .lock()
            .unwrap()
            .account(&pair.second.id)
            .unwrap()
            .unwrap();
        let directory = service.platform.paths.dirs().cache.join("model-lists");
        fs::create_dir_all(&directory).unwrap();
        let list = json!({
            "home": row.file_id,
            "path": row.canonical.as_path(),
            "read_at": now(),
            "default": model,
            "models": [{
                "id": "opus",
                "resolved_id": model,
                "display_name": "Opus",
                "efforts": ["low", "medium", "high", "xhigh"],
                "output_micros_per_mtok": null
            }]
        });
        fs::write(
            directory.join(format!("{}.json", pair.second.id)),
            list.to_string(),
        )
        .unwrap();
    }
    core.restart();
    owner = core.owner().await;
    core.service().pty.test_queue_turn_gates();
    let (mut catalog, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    let response = catalog
        .req(
            "account.model_options",
            json!({
                "client": "claude_code", "account_id": pair.second.id, "project_id": pair.project
            }),
        )
        .await;
    let options = ok(&response);
    // Windows cannot ask Claude for its models. Even a saved list must stay unused there.
    let policy = crate::pick::ActivePolicy::release();
    let expected = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        assert_eq!(options["catalog"]["source"], "documented");
        assert_eq!(options["catalog"]["refreshable"], false);
        assert_eq!(options["models"][0]["id"], "opus");
        assert!(options["models"][0]["resolved_id"].is_null());
        policy.kinds[&crate::pick::Kind::Standing]
            .iter()
            .find(|entry| entry.client == AccountClient::ClaudeCode)
            .unwrap()
            .model
            .as_str()
    } else {
        assert_eq!(options["catalog"]["source"], "vendor_client");
        assert_eq!(options["models"][0]["resolved_id"], model);
        model
    };

    let started = owner
        .mutation(
            "agent.start",
            json!({
                "project_id": pair.project, "role": {"key": "pm", "title": "PM"},
                "client": "claude_code", "account_id": pair.first.id,
                "cwd": {"kind": "project"}, "control": {"set": "pm"}
            }),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&started);
    let role = started["role"]["id"].as_str().unwrap();
    assert!(started["role"]["model"].is_null());
    let source = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    idle(&core, &mut peer, terminal, &source).await;
    let org = Uuid::now_v7();
    claude_copy_organizations(&source, &pair.second, org, org);
    let handle = core.service().store_handle().unwrap();
    handle
        .lock()
        .unwrap()
        .apply(&[Change::ClearRoleAccounts(role)])
        .unwrap();
    pair.first.reading(&core, 100, now() + 3_600_000);

    let args = json!({
        "role_id": role, "expect_generation": 1, "session": "resume",
        "expect_account_id": pair.second.id, "model": null, "grace_ms": 0
    });
    let pressed =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.second, &source);
    let next = json!({"id": terminal["id"], "generation": 2});
    let _peer = verified_claude(&core, &next, &resumed, true).await;
    ok(&pressed.await.unwrap());
    assert_model(&resumed, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_claude_start_keeps_policy_models_and_checks_each_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (mut picker, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    fs::write(pair.first.home.join("remote-settings.json"), "{}").unwrap();
    let options = picker
        .req(
            "account.model_options",
            json!({"client":"claude_code","account_id":pair.first.id,"project_id":pair.project}),
        )
        .await;
    let options = ok(&options);
    assert_eq!(options["models"], json!([]));
    assert_eq!(options["catalog"]["error"], "unsupported");
    fs::remove_file(pair.first.home.join("remote-settings.json")).unwrap();

    let settings = pair.first.home.join("settings.json");
    fs::write(
        &settings,
        r#"{"env":{"ANTHROPIC_BASE_URL":"https://fixture.invalid"}}"#,
    )
    .unwrap();
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let response = start(&mut owner, &pair.project, "billing-refused").await;
    assert_eq!(response["error"]["code"], "no_account");
    let has_blocker = |response: &Value, account: &Account, reason: &str| {
        response["error"]["details"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|candidate| {
                candidate["account_id"] == account.id
                    && candidate["model"] == "claude-sonnet-5-5"
                    && candidate["reasons"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(reason))
            })
    };
    assert!(
        has_blocker(&response, &pair.first, "billing_unverified"),
        "{response}"
    );
    assert_no_launch(&core);

    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let response = start(&mut owner, &pair.project, "eligible-fallback").await;
    assert_account(ok(&response), &pair.second);
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    assert_model(&launch, "claude-sonnet-5-5");
    assert_eq!(
        launch.env.get(OsStr::new("ProgramFiles")),
        Some(core.program_files.as_deref().unwrap().as_os_str())
    );

    fs::remove_file(settings).unwrap();
    assert_eq!(
        core.db()
            .execute(
                "UPDATE accounts SET home_file_id = ?1 WHERE id = ?2",
                params!["fixture-prior-home-id", pair.first.id],
            )
            .unwrap(),
        1
    );
    pair.second.reading(&core, 100, now() + 3_600_000);
    let response = start(&mut owner, &pair.project, "changed-profile").await;
    assert_eq!(response["error"]["code"], "no_account");
    assert!(
        has_blocker(&response, &pair.first, "home_changed"),
        "{response}"
    );
    assert!(
        has_blocker(&response, &pair.second, "vendor_limit_reached"),
        "{response}"
    );
    assert_no_launch(&core);

    if std::env::consts::OS == "windows" {
        for (case, settings) in [
            ("missing-managed-root", None),
            (
                "unsafe-managed-settings",
                Some(r#"{"env":{"ANTHROPIC_BASE_URL":"https://fixture.invalid"}}"#),
            ),
        ] {
            let core = match settings {
                Some(settings) => Core::start_with_claude_managed_settings(settings),
                None => Core::start_without_program_files(),
            };
            let mut owner = core.owner().await;
            let base = core
                .service()
                .platform
                .shells
                .base_environment(false)
                .unwrap();
            assert_eq!(
                base.env.get(OsStr::new("ProgramFiles")),
                core.program_files.as_deref().map(Path::as_os_str),
                "{case}"
            );
            let pair = Pair::claude(&core, &mut owner, false).await;
            let response = start(&mut owner, &pair.project, case).await;
            assert_eq!(
                response["error"]["code"], "no_account",
                "{case}: {response}"
            );
            for account in [&pair.first, &pair.second] {
                assert!(
                    has_blocker(&response, account, "billing_unverified"),
                    "{case}: {response}"
                );
            }
            assert_no_launch(&core);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_missing_account_folder_is_the_first_reason_in_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    fs::remove_dir_all(&pair.first.home).unwrap();
    let refused = start(&mut owner, &pair.project, "missing-profile").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert_first_account_reason(&refused, &pair.first, "home_missing");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_codex_sign_in_explains_the_unread_catalogue_even_when_billing_is_unverified() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let account =
        Account::register(&core, &mut owner, "unanswered", AccountClient::Codex, false).await;
    let project = core.project("unknown-sign-in");
    // A provider cannot use an account variable as its key. Without a configured catalogue,
    // Codex also needs a known sign-in to read the account's own model list.
    fs::write(
        account.home.join("config.toml"),
        "[model_providers.fixture]\nname = 'Fixture'\nbase_url = 'https://billing-fixture.invalid/v1'\nwire_api = 'responses'\nenv_key = 'CODEX_HOME'\n",
    )
    .unwrap();
    core.db()
        .execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'unknown') WHERE id = ?1",
            [&account.id],
        )
        .unwrap();
    plan(&core, &project, &[(&account, None)], &[], false);
    let refused = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project,"role":{"key":"worker","title":"Worker"},"client":"codex",
                "cwd":{"kind":"project"},"control":{"set":"worker"}
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    let reasons = assert_first_account_reason(&refused, &account, "vendor_limit_unknown");
    assert!(reasons.contains(&json!("billing_unverified")), "{refused}");
    assert!(launches.try_recv().is_err());
}

fn assert_first_account_reason<'a>(
    refused: &'a Value,
    account: &Account,
    reason: &str,
) -> &'a [Value] {
    let mut rows = refused["error"]["details"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["account_id"] == account.id);
    let first = rows
        .next()
        .unwrap_or_else(|| panic!("no candidate for account: {refused}"));
    let check = |row: &'a Value| {
        let reasons = row["reasons"].as_array().unwrap();
        assert_eq!(reasons.first(), Some(&json!(reason)), "{row}");
        assert_eq!(
            reasons.iter().filter(|value| *value == reason).count(),
            1,
            "{row}"
        );
        assert!(
            !reasons.contains(&json!("model_unsupported"))
                && !reasons.contains(&json!("account_model_unavailable")),
            "{row}"
        );
        reasons.as_slice()
    };
    let reasons = check(first);
    for row in rows {
        check(row);
    }
    reasons
}

impl Pair {
    pub(super) async fn claude(core: &Core, owner: &mut Client, prefer_second: bool) -> Self {
        let project = core.project("team");
        let first = Account::register(core, owner, "first", AccountClient::ClaudeCode, false).await;
        let second =
            Account::register(core, owner, "second", AccountClient::ClaudeCode, false).await;
        first.reading(core, 20, now() + 3_600_000);
        second.reading(core, 20, now() + 3_600_000);
        let primary = if prefer_second {
            [(&second, None), (&first, None)]
        } else {
            [(&first, None), (&second, None)]
        };
        plan(core, &project, &primary, &[], true);
        Self {
            project,
            first,
            second,
        }
    }
}

/// A role as a run on a server of the person's own leaves it, the ID of its history included.
fn kept_on_server(core: &Core, started: &Value, local: &Value) {
    let mut local = local.clone();
    local["id"] = json!(Uuid::now_v7());
    let model = format!("ade-local/{}", local["model"].as_str().unwrap());
    let kept = "UPDATE roles SET client = 'open_code2', model = ?1, local = ?2 WHERE id = ?3";
    let role = started["role"]["id"].as_str();
    let changed = core
        .db()
        .execute(kept, params![model, local.to_string(), role]);
    assert_eq!(changed.unwrap(), 1);
}

pub(super) fn assert_home(launch: &Launch, account: &Account) {
    assert_eq!(
        launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(account.home.as_os_str())
    );
}

fn assert_resume(launch: &Launch, account: &Account, source: &Launch) {
    assert_home(launch, account);
    assert_eq!(launch.session, source.session);
    assert!(
        launch
            .args
            .windows(2)
            .any(|pair| pair[0] == "--resume" && pair[1] == source.session)
    );
}

async fn move_at_gate(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    reset: i64,
) -> (Value, Launch, Client) {
    // Pin the source for this launch so the reorder case can start on a lower
    // preference without editing the plan mid-turn.
    let (started, source) = core
        .launch(owner, &pair.project, &pair.first.id, "worker", "worker")
        .await;
    let terminal = &started["terminal"];
    assert_home(&source, &pair.first);
    let mut peer = verified_claude(core, terminal, &source, false).await;
    idle(core, &mut peer, terminal, &source).await;
    pair.first.reading(core, 100, reset);
    check_gates(core, &pair.project);
    let destination = last_launch(core);
    assert_resume(&destination, &pair.second, &source);
    let current = json!({"id":terminal["id"],"generation":2});
    let peer = verified_claude(core, &current, &destination, true).await;
    wait("the first move to settle", || {
        (move_states(core, terminal) == ["done"]).then_some(())
    })
    .await;
    (started, destination, peer)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_status_does_not_stop_or_move_a_running_agent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let terminal = &started["terminal"];
    assert_home(&launch, &pair.first);
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;

    fail_one_status(&core, &mut owner, &pair.first).await;
    let service = core.service();
    service
        .pty
        .test_enforce_gate_scope(&service, GateScope::Account(pair.first.id.clone()));
    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert!(core.machine.identity_of(launch.pid).is_some());
    assert!(move_states(&core, terminal).is_empty());
    assert!(adapter(&core, terminal).unwrap()["binding"]["gate_stop"].is_null());
    assert_no_launch(&core);
}

/// Replace just the client used for the check. A new answer to the question lets the core
/// ask for the status, which ends with 1 and no JSON. The launch uses the normal fixture.
async fn fail_one_status(core: &Core, owner: &mut Client, account: &Account) {
    let program = core.root.path().canonicalize().unwrap().join("bin/claude");
    let saved = program.with_extension("saved");
    core.machine.move_program(&program, &saved);
    fs::write(&program, "").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if claude_answers::asked(&args) {
                claude_answers::numbers(&ctx);
            } else {
                assert_eq!(args, ["auth", "status"]);
                counted.fetch_add(1, Ordering::SeqCst);
                ctx.exit(1);
            }
        }),
    );
    let checked = owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await;
    ok(&checked);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    core.machine.move_program(&saved, &program);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_managed_start_still_chooses_the_account_after_one_failed_status() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fail_one_status(&core, &mut owner, &pair.first).await;
    let response = start(&mut owner, &pair.project, "after-check").await;
    assert_account(ok(&response), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reached_gate_moves_the_verified_session_once() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, launch, _peer) = move_at_gate(&core, &mut owner, &pair, now() + 3_600_000).await;
    let terminal = &first["terminal"];
    assert_home(&launch, &pair.second);
    assert!(terminal_generation(&core, terminal, 2).is_some());
    assert_eq!(move_states(&core, terminal), ["done"]);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_replaces_a_blocked_exact_account_using_the_same_session() {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + 3_600_000);
    drop(peer);
    core.restart();
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.second, &source);
    let terminal = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &terminal, &successor, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
    assert_no_launch(&core);
}

/// recovery.md, account eligibility: a recovery passes over an account that the role left at a
/// limit, also one that the plan prefers and that shows room again within a quarter of an hour of
/// the leave. It goes on the account that has room and was not left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_passes_over_the_account_left_on_a_limit_for_another_with_room() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(&core, 40, now() + 3_600_000);
    let accounts = [(&pair.first, None), (&pair.second, None), (&third, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    let reset = now() + 3_600_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (started, source, peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    reboot_policy(&mut owner, &started).await;
    pair.first.reading(&core, 5, reset);
    pair.second.reading(&core, 100, now() + 7_200_000);
    drop(peer);
    approve_claude_copy(&core, &pair.project, &[&third]);
    core.restart();
    let successor = last_launch(&core);
    assert_resume(&successor, &third, &source);
    let terminal = json!({"id":started["terminal"]["id"], "generation":3});
    let _proof = verified_claude(&core, &terminal, &successor, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
    assert_no_launch(&core);
}

/// The reset that the role's first account was left on.
fn departure_reset(core: &Core, account: &Account) -> i64 {
    let left = "SELECT until FROM account_departures WHERE account_id = ?1";
    (core.db())
        .query_row(left, params![account.id], |row| row.get(0))
        .unwrap()
}

/// Restarts adehq while the role works on the second account of the pair, then at its limit until
/// `own`, the first account left until its reset and showing room again. What the open episode
/// then waits for: the time, the account and the start of a count towards its end.
async fn waits_with_the_left_account(
    core: &mut Core,
    pair: &Pair,
    moved: (Value, Client),
    own: i64,
) -> (Option<i64>, Option<String>, Option<i64>) {
    let (started, peer) = moved;
    let mut owner = core.owner().await;
    reboot_policy(&mut owner, &started).await;
    pair.second.reading(core, 100, own);
    drop(peer);
    core.restart();
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let listed = owner
            .req("role.list", json!({"project_id":pair.project}))
            .await;
        let roles = ok(&listed)["roles"].as_array().unwrap();
        let role = (roles.iter())
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        if role["recovery"]["waiting"] == "limit" {
            break;
        }
        assert_no_launch(core);
        assert!(Instant::now() < until, "waiting for the recovery: {role}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_no_launch(core);
    let waits = "SELECT wait_due_at, account_id, wait_started_at FROM recovery_episodes
                 WHERE closed_at IS NULL";
    (core.db())
        .query_row(waits, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
}

/// A core whose recovery looks again at once, with a role moved off its first account at a limit
/// that is announced to end at `reset`.
async fn moved_off_the_first(
    reset: i64,
    approve_copy_to_second: bool,
) -> (Core, Pair, Value, Client) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_retry_ms = 10\nrecovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    if approve_copy_to_second {
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
    }
    let (started, _, peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    pair.first.reading(&core, 5, reset);
    (core, pair, started, peer)
}

/// recovery.md, account eligibility: where the account left on a limit is the only other one, the
/// recovery waits for its reset, although the session's own account opens later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_whose_only_other_account_was_left_waits_for_that_reset() {
    let reset = now() + 3_600_000;
    let (mut core, pair, started, peer) =
        moved_off_the_first(reset, /* approve_copy_to_second */ true).await;
    let moved = (started, peer);
    let waits = waits_with_the_left_account(&mut core, &pair, moved, now() + 7_200_000).await;
    let left = departure_reset(&core, &pair.first);
    // No start of a count towards an end: the wait is a dated one.
    assert_eq!(waits, (Some(left), Some(pair.first.id.clone()), None));
}

/// Nothing can start on a left account that nobody is signed in to: its reset is no hour to wait
/// for, and the recovery waits for its own account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_does_not_wait_for_a_left_account_that_nobody_is_signed_in_to() {
    let reset = now() + 3_600_000;
    let (mut core, pair, started, peer) =
        moved_off_the_first(reset, /* approve_copy_to_second */ true).await;
    let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out')
               WHERE id = ?1";
    assert_eq!(core.db().execute(out, params![pair.first.id]).unwrap(), 1);
    let own = now() + 7_200_000;
    let moved = (started, peer);
    let (due, account, _) = waits_with_the_left_account(&mut core, &pair, moved, own).await;
    assert_eq!(account, Some(pair.second.id.clone()));
    assert!(due.is_some_and(|due| due > departure_reset(&core, &pair.first)));
}

/// Extra charges are on for the left account: adehq never takes it by itself, so its reset is no
/// hour to wait for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_does_not_wait_for_a_left_account_whose_extra_charges_are_on() {
    let reset = now() + 3_600_000;
    let (mut core, pair, started, peer) =
        moved_off_the_first(reset, /* approve_copy_to_second */ true).await;
    let paid = "UPDATE accounts SET overage = 'possible' WHERE id = ?1";
    assert_eq!(core.db().execute(paid, params![pair.first.id]).unwrap(), 1);
    let own = now() + 7_200_000;
    let moved = (started, peer);
    let (due, account, _) = waits_with_the_left_account(&mut core, &pair, moved, own).await;
    assert_eq!(account, Some(pair.second.id.clone()));
    assert!(due.is_some_and(|due| due > departure_reset(&core, &pair.first)));
}

/// The session's own account cannot take it any more and the only other one was left on a limit:
/// the recovery does not end, it waits for that account's reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_its_own_account_would_end_waits_for_the_left_one() {
    let reset = now() + 3_600_000;
    let (mut core, pair, started, peer) =
        moved_off_the_first(reset, /* approve_copy_to_second */ true).await;
    let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out')
               WHERE id = ?1";
    assert_eq!(core.db().execute(out, params![pair.second.id]).unwrap(), 1);
    let moved = (started, peer);
    let waits = waits_with_the_left_account(&mut core, &pair, moved, now() + 7_200_000).await;
    let left = departure_reset(&core, &pair.first);
    assert_eq!(waits, (Some(left), Some(pair.first.id.clone()), None));
}

/// A hold on the left account that lasts past its reset is what the recovery waits for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_waits_past_the_reset_for_the_end_of_a_hold_on_the_left_account() {
    let reset = now() + 1_800_000;
    let (mut core, pair, started, peer) =
        moved_off_the_first(reset, /* approve_copy_to_second */ true).await;
    let held = holds::hold(&core, &pair.project, &pair.first).await;
    let moved = (started, peer);
    let waits = waits_with_the_left_account(&mut core, &pair, moved, now() + 7_200_000).await;
    let until = parse_limit_timestamp(held["until"].as_str().unwrap()).unwrap();
    assert!(until > departure_reset(&core, &pair.first));
    assert_eq!(waits, (Some(until), Some(pair.first.id.clone()), None));
}

/// recovery.md, account eligibility: adehq is restarted while an agent runs on an account that has
/// never given a number. Nothing is started on it again: the recovery waits for a reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reboot_starts_nobody_on_an_account_that_never_gave_a_number() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_retry_ms = 10\nrecovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let (started, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    // The numbers that the registration gave are gone, from adehq and from the client's own file.
    let gone = "DELETE FROM account_readings WHERE account_id = ?1";
    core.db().execute(gone, params![pair.first.id]).unwrap();
    let file = pair.first.home.join(".claude.json");
    let kept = fs::read(&file).map_or_else(
        |_| json!({}),
        |text| serde_json::from_slice::<Value>(&text).unwrap(),
    );
    let mut kept = kept;
    kept["cachedUsageUtilization"] = json!({});
    fs::write(&file, kept.to_string()).unwrap();
    drop(peer);
    core.restart();
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    let waits = loop {
        let listed = owner
            .req("role.list", json!({"project_id":pair.project}))
            .await;
        let roles = ok(&listed)["roles"].as_array().unwrap();
        let role = (roles.iter())
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        if let Some(waits) = role["recovery"]["waiting"].as_str() {
            break waits.to_owned();
        }
        assert_no_launch(&core);
        assert!(Instant::now() < until, "waiting for the recovery: {role}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(waits, "reading");
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
}

/// The first message a launch carries.
fn first_message(launch: &Launch) -> Option<&str> {
    let at = launch.args.iter().position(|arg| arg == "--")?;
    Some(&launch.args[at + 1])
}

/// The line that tells a role brought back after a restart to go on.
fn restart_line(_core: &Core) -> String {
    crate::agents::continuation::line(
        crate::wire::agents::RecoveryCause::Reboot,
        crate::notifications::Language::English,
    )
}

/// recovery.md, going on with the work: another account of the plan takes the same session over,
/// and its launch carries the line as the exact one would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reboot_successor_tells_the_same_session_to_go_on_once() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + 3_600_000);
    drop(peer);
    core.restart();
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.second, &source);
    let line = format!("{} {}", restart_line(&core), open_wait::addition(&core));
    assert_eq!(first_message(&successor), Some(line.as_str()));

    // Claude Code writes the message into the session, and the history says that it arrived.
    let row = json!({"type":"user","timestamp":timestamp(now()),"sessionId":source.session,
        "uuid":Uuid::now_v7(),"message":{"role":"user","content":line}});
    let mut record = fs::OpenOptions::new()
        .append(true)
        .open(transcript(&successor))
        .unwrap();
    std::io::Write::write_all(&mut record, format!("{row}\n").as_bytes()).unwrap();
    let terminal = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &terminal, &successor, true).await;
    let role = started["role"]["id"].as_str().unwrap().to_owned();
    let reasons = wait("the delivered line", || {
        let db = core.db();
        let mut rows = db
            .prepare(
                "SELECT reason FROM recovery_history
                 WHERE role_id = ?1 AND kind = 'continuation' ORDER BY seq",
            )
            .unwrap();
        let reasons: Vec<String> = rows
            .query_map([&role], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        (reasons.len() == 2).then_some(reasons)
    })
    .await;
    assert_eq!(reasons, ["sent", "delivered"]);
    assert_no_launch(&core);
}

async fn reboot_policy(owner: &mut Client, started: &Value) {
    let response = owner.req("role.recovery.set", json!({
        "role_id":started["role"]["id"], "on_reboot":true, "on_crash":false, "on_reset":false,
        "authority":"ade", "expect_revision":0,
    })).await;
    ok(&response);
}

async fn wait_recovery(owner: &mut Client, project: &str, started: &Value, outcome: &str) -> Value {
    let until = Instant::now() + BOUND;
    loop {
        let response = owner.req("role.list", json!({"project_id":project})).await;
        let roles = ok(&response)["roles"].as_array().unwrap();
        let role = roles
            .iter()
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        let last = &role["recovery"]["last"];
        if last["outcome"] == outcome {
            return last.clone();
        }
        assert!(
            Instant::now() < until,
            "waiting for recovery {outcome}: {role}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct RebootCodexProcesses {
    machine: Arc<FakeHandle>,
    program: PathBuf,
    interactive: Mutex<HashMap<u32, u64>>,
}

impl RebootCodexProcesses {
    // A real observer must see the exact executable and start stamp even when
    // the scene deliberately leaves a launched tab pending before its hook.
    fn observe(core: &Core) -> Arc<Self> {
        let processes = Arc::new(Self {
            machine: core.machine.clone(),
            program: core.root.path().canonicalize().unwrap().join("bin/codex"),
            interactive: Mutex::default(),
        });
        core.service().set_test_codex_processes(processes.clone());
        processes
    }

    fn on_launch(self: &Arc<Self>) -> impl Fn(u32, bool) + Send + Sync + 'static {
        let processes = Arc::downgrade(self);
        move |pid, _| {
            let processes = processes.upgrade().unwrap();
            let stamp = processes.live_stamp(pid).unwrap();
            processes
                .interactive
                .lock()
                .unwrap()
                .insert(pid, stamp.start);
        }
    }

    fn live_stamp(&self, pid: u32) -> Option<ProcessStamp> {
        let identity = self.machine.identity_of(pid)?;
        Some(ProcessStamp {
            pid,
            start: identity.started.parse().ok()?,
        })
    }
}

impl Procs for RebootCodexProcesses {
    fn exe(&self, pid: u32) -> Option<PathBuf> {
        let interactive = self.interactive.lock().unwrap();
        let start = *interactive.get(&pid)?;
        (self.live_stamp(pid)?.start == start).then(|| self.program.clone())
    }

    fn children(&self, _: u32) -> Vec<u32> {
        Vec::new()
    }

    fn start_time(&self, pid: u32) -> Option<u64> {
        let interactive = self.interactive.lock().unwrap();
        interactive.get(&pid)?;
        Some(self.live_stamp(pid)?.start)
    }
}

#[derive(Clone, Copy)]
enum RebootCodexProof {
    Hook,
    Idle,
    WrongPid,
    StaleStart,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_resumes_the_exact_codex_overflow_binding_after_primary_has_room() {
    codex_overflow_reboot(RebootCodexProof::Hook).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_proves_codex_overflow_recovery_before_the_session_hook() {
    codex_overflow_reboot(RebootCodexProof::Idle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_rejects_the_prior_codex_pid_as_the_resumed_process() {
    codex_overflow_reboot(RebootCodexProof::WrongPid).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_rejects_a_stale_codex_start_time_for_the_resumed_pid() {
    codex_overflow_reboot(RebootCodexProof::StaleStart).await;
}

async fn codex_overflow_reboot(proof: RebootCodexProof) {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
    let processes = Arc::new(RebootCodexProcesses {
        machine: core.machine.clone(),
        program: core.root.path().canonicalize().unwrap().join("bin/codex"),
        interactive: Mutex::default(),
    });
    core.service().set_test_codex_processes(processes.clone());
    let mismatched = matches!(
        proof,
        RebootCodexProof::WrongPid | RebootCodexProof::StaleStart
    );
    let launches = fake_codex_with_hooks(&core, |_| {}, {
        let processes = Arc::downgrade(&processes);
        move |pid, resume| {
            if !resume || !mismatched {
                let processes = processes.upgrade().unwrap();
                let stamp = processes.live_stamp(pid).unwrap();
                processes
                    .interactive
                    .lock()
                    .unwrap()
                    .insert(pid, stamp.start);
            }
        }
    });
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first = Account::create_codex(&mut owner, "codex-one").await;
    let second = Account::create_codex(&mut owner, "codex-two").await;
    for account in [&first, &second] {
        account.catalogue(&["gpt-6.2-sol"]);
    }
    plan(&core, &project, &[(&first, None)], &[&second], true);
    first.reading(&core, 100, now() + 3_600_000);
    second.reading(&core, 20, now() + 3_600_000);
    let response = start(&mut owner, &project, "worker").await;
    let started = ok(&response);
    assert_account(started, &second);
    let source = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&second, &source);
    let source_terminal = &started["terminal"];
    let source_generation = source_terminal["generation"].as_u64().unwrap();
    wait("the running Codex generation", || {
        terminal_generation(&core, source_terminal, source_generation)
    })
    .await;
    let source_host = processes.live_stamp(source.pid).unwrap();
    report_codex(&core, source_terminal, &source, source_host, false).await;
    wait("the exact Codex binding", || {
        let adapter = adapter(&core, &started["terminal"])?;
        (adapter["binding"]["session"]["verification"] == "verified"
            && adapter["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
    reboot_policy(&mut owner, started).await;
    first.reading(&core, 20, now() + 3_600_000);
    // The in-memory owner connection runs outside the core's client task set.
    tokio::time::timeout(BOUND, async {
        owner.stream.shutdown().await?;
        tokio::io::copy(&mut owner.stream, &mut tokio::io::sink()).await
    })
    .await
    .expect("the old owner disconnects")
    .unwrap();
    drop(owner);
    core.restart_with_codex_processes(Some(processes.clone()));
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        resumed.env.get(OsStr::new("CODEX_HOME")),
        Some(second.home.as_os_str())
    );
    assert!(
        resumed
            .args
            .windows(2)
            .any(|pair| pair[0] == "resume" && pair[1] == source.session)
    );
    let line = restart_line(&core);
    assert_eq!(first_message(&resumed), Some(line.as_str()));
    assert_model(&resumed, "gpt-6.2-sol");
    let terminal = json!({"id":started["terminal"]["id"], "generation":2});
    let resumed_host = processes.live_stamp(resumed.pid).unwrap();
    match proof {
        RebootCodexProof::Hook => {
            wait("the running resumed Codex generation", || {
                terminal_generation(&core, &terminal, 2)
            })
            .await;
            report_codex(&core, &terminal, &resumed, resumed_host, true).await;
        }
        RebootCodexProof::Idle => {}
        RebootCodexProof::WrongPid | RebootCodexProof::StaleStart => {
            assert_ne!(source_host.pid, resumed_host.pid);
            assert_ne!(source_host.start, resumed_host.start);
            assert!(processes.live_stamp(source_host.pid).is_none());
            let incorrect = match proof {
                RebootCodexProof::WrongPid => source_host,
                _ => ProcessStamp {
                    start: source_host.start,
                    ..resumed_host
                },
            };
            // Publish the live resumed process and the bad recorded stamp together.
            // Until then the launch observer sees no native process for this control.
            wait(
                "the running Codex generation with a mismatched native stamp",
                || {
                    terminal_generation(&core, &terminal, 2)?;
                    let binding = &adapter(&core, &terminal)?["binding"]["session"];
                    assert_eq!(binding["verification"], "pending");
                    assert_eq!(binding["id"], resumed.session);
                    let mut interactive = processes.interactive.lock().unwrap();
                    core.service()
                        .pty
                        .test_set_prompt_codex_host(
                            terminal["id"].as_str().unwrap(),
                            Recorded::Native(incorrect),
                        )
                        .then(|| {
                            interactive.insert(resumed_host.pid, resumed_host.start);
                        })
                },
            )
            .await;
        }
    }
    let mut owner = core.owner().await;
    if mismatched {
        let last = wait_recovery(&mut owner, &project, started, "failed").await;
        assert_eq!(last["cause"], "reboot");
        assert_eq!(last["reason"], "identity_mismatch");
    } else {
        wait_recovery(&mut owner, &project, started, "recovered").await;
        if matches!(proof, RebootCodexProof::Idle) {
            let adapter = adapter(&core, &terminal).unwrap();
            assert_eq!(adapter["binding"]["session"]["verification"], "pending");
            assert_eq!(adapter["binding"]["session"]["id"], resumed.session);
        }
    }
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);
}

fn write_codex_rollout(account: &Account, launch: &Launch) {
    let dir = account.home.join("sessions/2026/12/18");
    fs::create_dir_all(&dir).unwrap();
    let meta =
        json!({"type":"session_meta","payload":{"id":launch.session,"model_provider":"openai"}});
    fs::write(
        dir.join(format!(
            "rollout-2026-12-18T00-00-00-{}.jsonl",
            launch.session
        )),
        format!("{meta}\n"),
    )
    .unwrap();
}

async fn reset_window(core: &Core, account: &Account, reset: i64) {
    wait("the recorded window reset", || {
        (now() > reset).then_some(())
    })
    .await;
    account.reading(core, 20, reset + FIVE_HOURS);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_reset_gives_one_idle_failback_to_the_preferred_account() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 5_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let current = json!({"id":first["terminal"]["id"], "generation":2});
    reset_window(&core, &pair.first, reset).await;
    observe_clear(&core, &pair).await;
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(250))
            .is_err()
    );
    approve_claude_copy(&core, &pair.project, &[&pair.first]);
    // The idle report can trigger failback before the test observes the old
    // generation's idle state. Verify the resumed process and settled move.
    report_idle(&mut peer, &current, &second).await;
    wait("the idle boundary or successor admission", || {
        let idle = adapter(&core, &current)
            .is_some_and(|state| !state["binding"]["idle_confirmed_at"].is_null());
        (idle || move_states(&core, &current).len() == 2).then_some(())
    })
    .await;
    check_gates(&core, &pair.project);
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &second);
    let terminal = json!({"id":first["terminal"]["id"], "generation":3});
    let _proof = verified_claude(&core, &terminal, &resumed, true).await;
    wait("the failback to settle", || {
        (move_states(&core, &terminal) == ["done", "done"]).then_some(())
    })
    .await;
}

/// As if the role had left the account `by` earlier.
fn left_ago(core: &Core, account: &Account, by: i64) {
    let moved =
        "UPDATE account_moves SET finished_at = finished_at - ?1 WHERE from_account_id = ?2";
    let ended = "UPDATE generations SET ended_at = ended_at - ?1
                 WHERE json_extract(launch, '$.account_id') = ?2";
    let mut changed = 0;
    for statement in [moved, ended] {
        changed += core
            .db()
            .execute(statement, params![by, account.id])
            .unwrap();
    }
    assert!(changed > 0, "the role never left this account");
}

/// Before the announced reset the account that was left takes the agent back only on its own
/// reading, made a quarter of an hour or more after the leave and well under the bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_early_reset_gives_the_idle_failback_on_room_to_spare_a_quarter_of_an_hour_on() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 3_600_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first]);
    let current = json!({"id":first["terminal"]["id"], "generation":2});
    let stays = |why: &str| {
        let launch = core.launches.recv_timeout(Duration::from_millis(500));
        assert!(launch.is_err(), "{why}");
    };
    pair.first.reading(&core, 20, reset);
    idle(&core, &mut peer, &current, &second).await;
    observe_clear(&core, &pair).await;
    stays("room right after the leave");
    left_ago(&core, &pair.first, 16 * 60_000);
    pair.first.reading(&core, 85, reset);
    observe_clear(&core, &pair).await;
    stays("room with nothing to spare");
    pair.first.reading(&core, 20, reset);
    check_gates(&core, &pair.project);
    let resumed = core
        .launches
        .recv_timeout(BOUND)
        .expect("the idle failback started on the early reset");
    assert_resume(&resumed, &pair.first, &second);
    let terminal = json!({"id":first["terminal"]["id"], "generation":3});
    let _proof = verified_claude(&core, &terminal, &resumed, true).await;
    wait("the failback to settle", || {
        (move_states(&core, &terminal) == ["done", "done"]).then_some(())
    })
    .await;
    let mut picker = directory_test_picker(&core).await;
    let asked = json!({"project_id":pair.project, "role_id":first["role"]["id"]});
    let preview = picker.req("account.plan.preview", asked).await;
    let outcome = &ok(&preview)["outcome"];
    assert_eq!(outcome["early_return"], true, "{preview}");
}

/// From here on the client answers the question about the limits of the account in `folder` with
/// `five_hour`, its used percent and reset, or not at all. Who is signed in it still says.
fn answers_about(core: &Core, folder: &Path, five_hour: Option<(u64, i64)>) {
    let program = core.root.path().canonicalize().unwrap().join("bin/claude");
    core.machine
        .move_program(&program, program.with_extension("saved"));
    fs::write(&program, "").unwrap();
    let folder = folder.canonicalize().unwrap();
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args| {
            let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
            let home = home.map(PathBuf::from);
            let asked_of_it = home
                .as_ref()
                .is_some_and(|home| home.canonicalize().unwrap() == folder);
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if claude_answers::asked(&args) {
                if !asked_of_it {
                    claude_answers::numbers(&ctx);
                } else if let Some(five_hour) = five_hour {
                    let limits = claude_answers::Limits {
                        given: now(),
                        five_hour,
                        seven_day: None,
                    };
                    claude_answers::answer_with(&ctx, limits);
                }
            } else {
                assert_eq!(args, ["auth", "status"]);
                let status = json!({"authMethod":"claude.ai", "configDirectory":home});
                ctx.write_out(status.to_string().as_bytes()).unwrap();
            }
        }),
    );
}

/// Puts `account` at `percent` as read two minutes ago: older than the reading interval, so that
/// a press asks again, and young enough to count as current.
fn read_two_minutes_ago(core: &Core, account: &Account, percent: u8, reset: i64) {
    account.reading_at(core, percent, reset, now() - 120_000);
    let service = core.service();
    let store = service.store_handle().unwrap();
    let row = store.lock().unwrap().account(&account.id).unwrap().unwrap();
    assert!(service.own_answer(row.account.limits.as_ref()).is_some());
}

/// Brings the moved session to the limit prompt of its account, the one state a person's move is
/// admitted in. adehq does not move by itself from here on, so the press is the next move.
async fn stands_at_limit(
    core: &Core,
    pair: &Pair,
    peer: &mut Client,
    terminal: &Value,
    launch: &Launch,
    reset: i64,
) {
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(core, &pair.project, &accounts, &[], false);
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":launch.session});
    hook(peer, terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(core, terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    // Without a prompt id the line is no new answer: the account's reading keeps its room, and no
    // gate ends the session before the press.
    let window = json!({"used_percentage":100, "resets_at":reset / 1000});
    let payload = json!({"session_id":launch.session, "rate_limits":{"five_hour":window}});
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len()
    }}))
    .await;
    wait("the window at its limit", || {
        (adapter(core, terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    idle(core, peer, terminal, launch).await;
}

/// The person's move to the account that the role left is refused, and says what came of asking.
async fn refused_as_left(owner: &mut Client, terminal: &Value, to: &Account, asked: &str) {
    let args = json!({"terminal_id":terminal["id"], "expect_generation":terminal["generation"],
        "to_account_id":to.id});
    let refused = owner.mutation("account.move", args, Uuid::now_v7()).await;
    let skipped = &refused["error"]["details"]["skipped"];
    assert_eq!(skipped["reason"], "left_on_limit", "{refused}");
    assert_eq!(skipped["asked"], asked, "{refused}");
    assert!(skipped["until"].is_string(), "{refused}");
}

/// Room that was read before the role left says nothing of an early reset, also where it was read
/// within the reading interval of the press: the move by hand is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hand_move_does_not_go_by_room_that_was_read_before_the_leave() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 3_600_000;
    let before = now();
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let current = json!({"id":first["terminal"]["id"], "generation":2});
    stands_at_limit(&core, &pair, &mut peer, &current, &second, reset).await;
    answers_about(&core, &pair.first.home, None);
    pair.first.reading_at(&core, 50, reset, before);
    refused_as_left(&mut owner, &current, &pair.first, "no_answer").await;
}

/// Room that was read after the leave, but not for this press: with the account silent at the
/// press, the move by hand is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hand_move_does_not_go_by_room_that_the_press_did_not_get() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 3_600_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let current = json!({"id":first["terminal"]["id"], "generation":2});
    stands_at_limit(&core, &pair, &mut peer, &current, &second, reset).await;
    answers_about(&core, &pair.first.home, None);
    left_ago(&core, &pair.first, 3 * 60_000);
    read_two_minutes_ago(&core, &pair.first, 50, reset);
    refused_as_left(&mut owner, &current, &pair.first, "no_answer").await;
}

/// The account answers the press in full and shows no room: the refusal says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hand_move_to_an_account_that_still_shows_no_room_says_that_it_was_checked() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 3_600_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let current = json!({"id":first["terminal"]["id"], "generation":2});
    stands_at_limit(&core, &pair, &mut peer, &current, &second, reset).await;
    answers_about(&core, &pair.first.home, Some((100, reset)));
    // What is kept shows room, so only the answer to the press can say that there is none.
    read_two_minutes_ago(&core, &pair.first, 50, reset);
    // Claude Code cannot be asked about its limits on Windows until ADE-473, so the press gets no
    // answer there.
    let asked = match ade_platform::host_os() {
        ade_platform::HostOs::Windows => "no_answer",
        _ => "no_room",
    };
    refused_as_left(&mut owner, &current, &pair.first, asked).await;
}

fn pending_failback(core: &Core, started: &Value) -> bool {
    adapter(core, &started["terminal"]).is_some_and(|adapter| !adapter["failback_plan"].is_null())
}

fn gate_checks(core: &Core, account: &Account) -> usize {
    core.trace
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|event| {
            event.stage == Stage::Core("account.gate_clear")
                && serde_json::from_str::<Value>(&event.tag)
                    .is_ok_and(|tag| tag["account_id"] == account.id)
        })
        .count()
}

async fn observe_clear(core: &Core, pair: &Pair) {
    let previous = gate_checks(core, &pair.second);
    check_gates(core, &pair.project);
    wait("the destination's clear gate check", || {
        (gate_checks(core, &pair.second) > previous).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reordering_after_the_departure_does_not_create_a_failback() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, true).await;
    let reset = now() + 5_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let terminal = json!({"id":first["terminal"]["id"], "generation":2});
    reset_window(&core, &pair.first, reset).await;
    idle(&core, &mut peer, &terminal, &second).await;
    observe_clear(&core, &pair).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        true,
    );
    observe_clear(&core, &pair).await;
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    assert_eq!(move_states(&core, &terminal), ["done"]);
    assert!(terminal_generation(&core, &terminal, 2).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_failback_preflight_is_not_retried_on_idle_ticks() {
    let core = Core::start(FakeContainment::Cgroup);
    let pack_checks = pack_git(&core, false);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 5_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let terminal = json!({"id":first["terminal"]["id"], "generation":2});
    let destination = pair
        .first
        .home
        .join("projects/team-fixture")
        .join(format!("{}.jsonl", second.session));
    let saved = fs::read(&destination).unwrap();
    // Diverged target history blocks same-session carry. The fixture's git
    // also refuses the fresh handover's ignore check, before it stops the tab.
    fs::write(&destination, b"diverged history\n").unwrap();
    reset_window(&core, &pair.first, reset).await;
    idle(&core, &mut peer, &terminal, &second).await;
    observe_clear(&core, &pair).await;
    wait("the failed fresh preflight", || {
        (pack_checks.load(Ordering::Acquire) == 1).then_some(())
    })
    .await;
    assert!(!pending_failback(&core, &first));
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );

    fs::write(&destination, saved).unwrap();
    observe_clear(&core, &pair).await;
    observe_clear(&core, &pair).await;
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    assert_eq!(pack_checks.load(Ordering::Acquire), 1);
    assert_eq!(move_states(&core, &terminal), ["done"]);
    assert!(terminal_generation(&core, &terminal, 2).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_window_with_room_does_not_prove_the_departure_reset() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 5_000;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let terminal = json!({"id":first["terminal"]["id"], "generation":2});
    wait("the recorded window reset", || {
        (now() > reset).then_some(())
    })
    .await;
    pair.first.reading(&core, 20, reset + 2 * FIVE_HOURS);
    idle(&core, &mut peer, &terminal, &second).await;
    observe_clear(&core, &pair).await;
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    assert_eq!(move_states(&core, &terminal), ["done"]);
    assert!(terminal_generation(&core, &terminal, 2).is_some());
}

pub(super) fn pack_git(core: &Core, allow: bool) -> Arc<AtomicUsize> {
    pack_git_on_check(core, allow, || {})
}

fn pack_git_on_check(
    core: &Core,
    allow: bool,
    on_check: impl Fn() + Send + Sync + 'static,
) -> Arc<AtomicUsize> {
    let checks = Arc::new(AtomicUsize::new(0));
    let observed = checks.clone();
    let project = core.root.path().canonicalize().unwrap().join("team");
    core.machine.register_program(
        core.root.path().join("bin/git"),
        Arc::new(move |ctx: ProcCtx, args| {
            let response = match args.last().map(String::as_str) {
                Some("--version") => "git version 2.49.0\n".into(),
                Some("--show-toplevel") => format!("{}\n", project.display()),
                Some("--git-common-dir") => format!("{}\n", project.join(".git").display()),
                Some("origin") => "https://github.com/example/team.git\n".into(),
                _ if args.iter().any(|arg| arg == "check-ignore") => {
                    observed.fetch_add(1, Ordering::AcqRel);
                    on_check();
                    ctx.exit(if allow { 0 } else { 1 });
                    return;
                }
                _ if args.iter().any(|arg| arg == "ls-files" || arg == "status") => String::new(),
                _ => {
                    ctx.exit(1);
                    return;
                }
            };
            ctx.write_out(response.as_bytes()).unwrap();
            ctx.exit(0);
        }),
    );
    checks
}

async fn prove_codex(core: &Core, terminal: &Value, launch: &Launch, resume: bool) {
    // The fake process can announce its launch before the core installs the
    // running generation. The hook's parent is observed after that boundary.
    let id = terminal["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    let stage = Cell::new("running terminal in store");
    let message =
        std::fmt::from_fn(|f| write!(f, "Codex generation {generation}: missing {}", stage.get()));
    let host = wait(message, || {
        stage.set("running terminal in store");
        terminal_generation(core, terminal, generation)?;
        stage.set("live session or vacant native host slot");
        let service = core.service();
        if let Some(processes) = service.test_codex_processes() {
            let host = ProcessStamp {
                pid: launch.pid,
                start: processes.start_time(launch.pid)?,
            };
            return (service.pty.test_prompt_codex_host(id) == Some(Recorded::Native(host)))
                .then_some(host);
        }
        let host = ProcessStamp {
            pid: launch.pid,
            start: 1,
        };
        service
            .pty
            .test_set_prompt_codex_host(id, Recorded::Native(host))
            .then_some(host)
    })
    .await;
    report_codex(core, terminal, launch, host, resume).await;
}

async fn report_codex(
    core: &Core,
    terminal: &Value,
    launch: &Launch,
    host: ProcessStamp,
    resume: bool,
) {
    let (client, server) = tokio::io::duplex(65_536);
    let mut peer = Client::new(client);
    let connection = tokio::spawn(ipc::connection(
        core.service(),
        Local::new(server),
        Authentication::LocalPeer {
            pid: Some(launch.pid),
            parent: Some(host),
        },
        BOUND,
    ));
    peer.send(&json!({
        "t":"hello", "protocol":{"versions":[1]}, "client":{"name":"ade-hook","version":"1"},
        "features":["agents"], "auth":{"scheme":"peer"},
    }))
    .await;
    assert_eq!(peer.read().await["principal"]["kind"], "role");
    let payload =
        json!({"session_id":launch.session,"source":if resume {"resume"} else {"startup"}});
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"codex_hook", "event":"SessionStart", "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
        "host":{"pid":host.pid,"start":host.start},
    }}))
    .await;
    wait("the authenticated Codex session report", || {
        let state = adapter(core, terminal)?;
        (state["binding"]["session"]["verification"] == "verified"
            && state["binding"]["session"]["id"] == launch.session)
            .then_some(())
    })
    .await;
    // The hook is a one-shot forwarder. Its server owns a Service reference
    // until disconnect finishes, including any in-flight report work.
    drop(peer);
    tokio::time::timeout(BOUND, connection)
        .await
        .expect("the Codex hook disconnects")
        .unwrap();
}

async fn start_codex(owner: &mut Client, project: &str, account: &Account, key: &str) -> Value {
    ok(&owner
        .mutation(
            "agent.start",
            json!({"project_id":project, "role":{"key":key,"title":key}, "client":"codex",
                "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high",
                "cwd":{"kind":"project"}, "control":{"set":"worker"}, "prompt":"Fixture brief"}),
            Uuid::now_v7(),
        )
        .await)
    .clone()
}

async fn codex_wait(owner: &mut Client, terminal: &Value, conditions: Value) -> Value {
    ok(&owner
        .req(
            "terminal.wait",
            json!({
                "watch":[{"terminal_id":terminal["id"],"generation":terminal["generation"]}],
                "until":conditions,"wait_ms":0,
            }),
        )
        .await)
    .clone()
}

async fn codex_notify(owner: &mut Client, terminal: &Value, thread: &str) -> Value {
    let payload = json!({"type":"agent-turn-complete","thread-id":thread,"turn-id":Uuid::now_v7()});
    owner
        .send(&json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":terminal["id"], "generation":terminal["generation"],
            "source":"codex_notify","event":null,"payload":payload,
            "truncated":false,"payload_bytes":payload.to_string().len(),
        }}))
        .await;
    // The same connection awaits notification handling before reading this request.
    codex_wait(owner, terminal, json!(["turn_ended", "brief_running"])).await
}

fn codex_native_event(core: &Core, terminal: &Value, launch: &Launch, event: &str, payload: Value) {
    use crate::{agents::ReportOutcome, wire::agents::ReportArgs};
    let id = terminal["id"].as_str().unwrap();
    let Some(Recorded::Native(host)) = core.service().pty.test_prompt_codex_host(id) else {
        panic!("missing authenticated Codex host");
    };
    assert_eq!(host.pid, launch.pid);
    let report: ReportArgs = serde_json::from_value(json!({
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"codex_hook", "event":event, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
        "host":{"pid":host.pid,"start":host.start},
    }))
    .unwrap();
    let service = core.service();
    assert!(matches!(
        service.pty.adapter_report(&service, &report, Some(host)),
        ReportOutcome::Accepted
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_notify_uses_the_current_verified_thread_and_rechecks_return_stop() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    prove_codex(&core, terminal, &launch, false).await;

    let display = codex_wait(&mut owner, terminal, json!(["turn_ended"])).await;
    assert_eq!(display["tabs"][0]["agent_state"], "waiting_input");
    assert_eq!(display["met"][0]["condition"], "turn_ended");
    assert!(display["tabs"][0]["at_rest"].is_null());

    // Approval replaces WaitingInput, giving the callback an independent
    // observation path and retaining a pending return during the retry.
    codex_native_event(
        &core,
        terminal,
        &launch,
        "PermissionRequest",
        json!({"session_id":launch.session}),
    );
    let conflict = codex_notify(&mut owner, terminal, "another-thread").await;
    assert_eq!(conflict["tabs"][0]["agent_state"], "waiting_approval");
    assert_eq!(conflict["met"], json!([]), "{conflict}");
    let service = core.service();
    let id = terminal["id"].as_str().unwrap();
    let caller = Caller::Role {
        role_id: started["role"]["id"].as_str().unwrap().into(),
        terminal_id: id.into(),
        generation: 1,
        seat: crate::wire::control::ControlSet::Worker,
    };
    // Seed the durable action written by task.return. Intake, arming and
    // both retries go through the production paths.
    core.db().execute(
        "INSERT INTO task_return_stops (terminal_id, generation, owner_input, observation) VALUES (?1, 1, 0, 0)",
        [id],
    ).unwrap();
    service.pty.arm_return_stop(&service, &caller);
    let matching = codex_notify(&mut owner, terminal, &launch.session).await;
    assert_eq!(matching["met"].as_array().unwrap().len(), 2, "{matching}");
    assert!(!service.pty.test_retry_return_stop(&service, id));
    write_codex_rollout(&account, &launch);
    wait("the bound rollout becomes resumable", || {
        (adapter(&core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    let persisted = codex_wait(&mut owner, terminal, json!(["turn_ended"])).await;
    assert_eq!(persisted["met"][0]["condition"], "turn_ended");

    codex_native_event(
        &core,
        terminal,
        &launch,
        "SessionStart",
        json!({
            "session_id":"another-thread","source":"startup",
        }),
    );
    assert_eq!(
        adapter(&core, terminal).unwrap()["binding"]["session"]["verification"],
        "unverified"
    );
    assert!(!service.pty.test_retry_return_stop(&service, id));
    let unverified = codex_notify(&mut owner, terminal, &launch.session).await;
    assert_eq!(unverified["tabs"][0]["agent_state"], "unknown");
    assert!(
        !unverified["met"]
            .as_array()
            .unwrap()
            .iter()
            .any(|met| met["condition"] == "turn_ended")
    );
    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert!(move_states(&core, terminal).is_empty());
    assert!(
        service
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .return_stop(id, 1)
            .unwrap()
            .is_some()
    );
    let close = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    let close = ok(&close);
    assert_eq!(close["stopped"], json!([]), "{close}");
    assert_eq!(close["failures"][0]["role_id"], started["role"]["id"]);
    assert_eq!(close["failures"][0]["reason"], "not_idle");
    assert_eq!(close["failures"][0]["interrupted"], false);
    assert!(terminal_generation(&core, terminal, 1).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_codex_resume_requires_its_expected_thread_without_promoting_the_turn() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with(
        &core,
        |_, _| {},
        RebootCodexProcesses::observe(&core).on_launch(),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let first = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &first);
    prove_codex(&core, &started["terminal"], &first, false).await;
    wait("the original Codex rollout is available for resume", || {
        (adapter(&core, &started["terminal"])?["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
    let stopped = owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    ok(&stopped);
    let mut args = stop(&started);
    args["session"] = json!("resume");
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let terminal = &ok(&response)["terminal"];
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(terminal["id"], started["terminal"]["id"]);
    assert_eq!(terminal["generation"], 2);
    assert_eq!(resumed.session, first.session);
    let binding = adapter(&core, terminal).unwrap();
    assert_eq!(binding["binding"]["session"]["verification"], "pending");
    assert_eq!(binding["binding"]["session"]["id"], first.session);
    let conflict = codex_notify(&mut owner, terminal, "other-thread").await;
    assert_eq!(conflict["met"], json!([]));
    let matching = codex_notify(&mut owner, terminal, &resumed.session).await;
    assert_eq!(matching["met"][0]["condition"], "turn_ended");
    assert!(matching["tabs"][0]["at_rest"].is_null());

    prove_codex(&core, terminal, &resumed, true).await;
    codex_native_event(
        &core,
        terminal,
        &resumed,
        "PermissionRequest",
        json!({"session_id":resumed.session}),
    );
    let observed = codex_wait(&mut owner, terminal, json!(["turn_ended"])).await;
    assert_eq!(observed["tabs"][0]["agent_state"], "waiting_approval");
    assert_eq!(observed["met"], json!([]), "{observed}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_turn_gate_does_not_check_a_replacement_before_or_after_a_read() {
    let core = Core::start(FakeContainment::Cgroup);
    let reads = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let launches = fake_codex_with_requests(&core, {
        let reads = reads.clone();
        let release = release.clone();
        move |ctx, method| {
            if method == "account/rateLimits/read" && reads.fetch_add(1, Ordering::AcqRel) == 0 {
                let deadline = Instant::now() + BOUND;
                while !release.load(Ordering::Acquire) && Instant::now() < deadline {
                    if ctx.sleep(Duration::from_millis(10)).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let _first = launches.recv_timeout(BOUND).unwrap();
    let terminal = &started["terminal"];
    assert_eq!(
        codex_notify(&mut owner, terminal, "thread-a").await["met"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut queued = service.pty.test_take_turn_gates();
    assert_eq!(queued.len(), 1);
    let origin = queued.pop().unwrap();

    let configure_ceiling = |value: Option<u8>| {
        core.db()
            .execute(
                "UPDATE accounts SET limit_ceiling_percent=?1 WHERE id=?2",
                params![value, account.id],
            )
            .unwrap();
    };
    configure_ceiling(Some(90));
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id=?1",
            [&account.id],
        )
        .unwrap();
    let check = tokio::task::spawn_blocking({
        let service = service.clone();
        let origin = origin.clone();
        move || service.pty.test_enforce_gate_scope(&service, origin)
    });
    wait("the old generation's rate-limit read entered", || {
        (reads.load(Ordering::Acquire) == 1).then_some(())
    })
    .await;
    configure_ceiling(None);
    let stopped = owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    ok(&stopped);
    let mut args = stop(&started);
    args["session"] = json!("new");
    let replacement = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let current = &ok(&replacement)["terminal"];
    let _next = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(current["id"], terminal["id"]);
    assert_eq!(current["generation"], 2);
    let observed = codex_notify(&mut owner, current, "thread-a").await;
    assert_eq!(observed["met"][0]["condition"], "turn_ended");
    let mut queued = service.pty.test_take_turn_gates();
    assert_eq!(queued.len(), 1);
    let current_turn = queued.pop().unwrap();
    configure_ceiling(Some(90));
    let clear = || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| {
                matches!(event.stage, Stage::Core("account.gate_clear"))
                    && serde_json::from_str::<Value>(&event.tag)
                        .is_ok_and(|tag| tag["terminal_id"] == current["id"])
            })
            .count()
    };
    let before = clear();
    release.store(true, Ordering::Release);
    tokio::time::timeout(BOUND, check).await.unwrap().unwrap();
    assert_eq!(
        clear(),
        before,
        "the completed read must not check the replacement"
    );

    // Replaying the queued scope now also covers staleness before account
    // selection. The fallback must keep the same generation fence.
    service.pty.test_enforce_gate_scope(&service, origin);
    assert_eq!(clear(), before);
    assert_eq!(reads.load(Ordering::Acquire), 1);
    service.pty.test_enforce_gate_scope(&service, current_turn);
    assert_eq!(clear(), before + 1);
    assert!(terminal_generation(&core, current, 2).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_task_activity_counts_arrival_and_requires_verified_turn_evidence() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let claude = core.account(&mut owner).await;
    let (pm, _) = core.launch(&mut owner, &project, &claude, "pm", "pm").await;
    let (lead, lead_launch) = core
        .launch(&mut owner, &project, &claude, "planner", "lead")
        .await;
    let (mut dispatcher, _) = core.capability(&lead_launch).await;
    let service = core.service();
    for (key, verified, matching, expected) in [
        ("pending", false, true, "silent"),
        ("conflicting", true, false, "silent"),
        ("matching", true, true, "turn_report"),
    ] {
        let started = start_codex(&mut owner, &project, &account, key).await;
        let terminal = &started["terminal"];
        let id = terminal["id"].as_str().unwrap();
        let launch = launches.recv_timeout(BOUND).unwrap();
        if verified {
            prove_codex(&core, terminal, &launch, false).await;
        } else {
            wait("the pending adapter has completed startup", || {
                (adapter(&core, terminal)?["binding"]["state"] == "unknown").then_some(())
            })
            .await;
        }
        let created = owner
            .mutation(
                "task.create",
                json!({"project_id":project,"title":key,"kind":"routine"}),
                Uuid::now_v7(),
            )
            .await;
        let created = ok(&created);
        assert_eq!(
            created["task"]["holder"],
            json!({
                "holder":{"kind":"role", "role_id":pm["role"]["id"]},
                "assignment_id":created["assignment_id"],
                "purpose":"plan",
            }),
            "{key}"
        );
        let task = &created["task"]["id"];
        ok(&owner.mutation(
            "task.dispatch", json!({"task_id":task,"to":{"kind":"role","role_id":lead["role"]["id"]},"purpose":"lead"}), Uuid::now_v7()
        ).await);
        let dispatch = dispatcher.mutation(
            "task.dispatch", json!({"task_id":task,"to":{"kind":"role","role_id":started["role"]["id"]},"purpose":"work"}), Uuid::now_v7()
        ).await;
        let assignment = &ok(&dispatch)["assignment_id"];
        let before = service.pty.test_observe_task_turn(&service, id, now());
        wait("the callback has a distinct arrival time", || {
            (now() > before).then_some(())
        })
        .await;
        let thread = if matching {
            &launch.session
        } else {
            "another-thread"
        };
        codex_notify(&mut owner, terminal, thread).await;
        let arrival = service.pty.test_observe_task_turn(&service, id, now());
        assert!(arrival > before, "{key}");
        let quiet = service.worker_ended_quiet_ms;
        let read_assignment = || {
            let store = service.store_handle().unwrap();
            let list = store
                .lock()
                .unwrap()
                .task_assignments(task.as_str().unwrap())
                .unwrap();
            let record = list
                .into_iter()
                .find(|record| record.id == assignment.as_str().unwrap())
                .unwrap();
            serde_json::to_value(record).unwrap()
        };
        // Without a verified end five minutes are no stop, and thirty give one warning.
        let warned = expected == "silent";
        let due = if warned {
            service
                .pty
                .test_observe_task_turn(&service, id, arrival + quiet);
            arrival + crate::tasks::warnings::SILENT
        } else {
            arrival + quiet
        };
        service.pty.test_observe_task_turn(&service, id, due - 1);
        assert!(read_assignment()["worker_ended"].is_null(), "{key}");
        service.pty.test_observe_task_turn(&service, id, due);
        let ended = read_assignment();
        if warned {
            assert!(ended["worker_ended"].is_null(), "{ended}");
        } else {
            assert_eq!(ended["worker_ended"]["reason"], "turn_ended", "{ended}");
            assert_eq!(ended["worker_ended"]["evidence"], expected, "{ended}");
        }
        assert_eq!(ended["state"], "open");
        assert_eq!(ended["holder"]["role_id"], started["role"]["id"]);
        assert!(ended["end"].is_null());
        service.pty.test_observe_task_turn(&service, id, due + 1);
        assert_eq!(read_assignment(), ended);
        let (row, notice) = if warned {
            ("worker_warned", "worker_warning")
        } else {
            ("worker_ended", "worker_stopped")
        };
        let events: i64 = core
            .db()
            .query_row(
                "SELECT count(*) FROM task_events WHERE task_id=?1 AND kind=?2",
                [task.as_str().unwrap(), row],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 1);
        let notices: i64 = core.db().query_row(
            "SELECT count(*) FROM messages WHERE task_id=?1 AND to_role_id=?2 AND json_extract(notice, '$.event')=?3",
            params![task.as_str().unwrap(), lead["role"]["id"].as_str().unwrap(), notice], |row| row.get(0),
        ).unwrap();
        assert_eq!(notices, 1);
    }
}

/// Nothing wakes Codex, so a worker there listens by waiting in front (tasks.md 2.4, point 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_worker_that_waits_for_its_mail_is_not_silent_until_the_wait_is_over() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let claude = core.account(&mut owner).await;
    let (lead, launch) = core
        .launch(&mut owner, &project, &claude, "lead", "lead")
        .await;
    let mut lead = super::stop_reasons::Lead::of(&core, &project, &lead, &launch).await;
    let worker = start_codex(&mut owner, &project, &account, "worker").await;
    let (role, terminal) = (worker["role"]["id"].as_str().unwrap(), &worker["terminal"]);
    let id = terminal["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    let launch = launches.recv_timeout(BOUND).unwrap();
    prove_codex(&core, terminal, &launch, false).await;
    let work = lead.gives(&worker).await;

    let service = core.service();
    let waits = &service.mail.waits;
    let mail = |ms: u64| json!({"for": [{"kind": "mail"}], "wait_ms": ms});
    let (mut listening, _) = core.capability(&launch).await;
    // The notice of the task itself ends the first one.
    ok(&listening.req("event.wait", mail(0)).await);
    let request = json!({"t": "req", "id": 100, "op": "event.wait", "args": mail(60_000)});
    listening.send(&request).await;
    wait("the open wait", || {
        (!waits.calls(id, generation).is_empty()).then_some(())
    })
    .await;
    let silent = crate::tasks::warnings::SILENT;
    let looks = |at: i64| service.pty.test_observe_task_turn(&service, id, at);
    looks(now() + silent);
    assert!(work.warnings(&core).is_empty());

    drop(listening);
    let closed = wait("the end of the wait", || {
        let (work, _) = waits.quiet_activity(role, id, generation);
        work.last_end.filter(|_| work.open == 0)
    })
    .await;
    looks(closed + silent - 1);
    assert!(work.warnings(&core).is_empty());
    looks(closed + silent);
    let warning = json!({"kind": "silent", "since": timestamp(closed),
        "at": timestamp(closed + silent)});
    assert_eq!(work.warnings(&core), [warning]);
}

fn finished_handover(core: &Core, started: &Value) -> Option<(String, i64)> {
    core.db()
        .query_row(
            "SELECT kind, pack_kept FROM role_handovers WHERE role_id=?1 AND phase='done'",
            [started["role"]["id"].as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reached_gate_hands_the_role_across_clients_with_saved_context() {
    let core = Core::start(FakeContainment::Cgroup);
    let codex = fake_codex(&core);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let source = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let target = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    target.catalogue(&["gpt-6.2-sol"]);
    for account in [&source, &target] {
        account.reading(&core, 20, now() + 3_600_000);
    }
    plan(&core, &project, &[(&source, None)], &[&target], true);
    let response = start(&mut owner, &project, "worker").await;
    let started = ok(&response);
    assert_account(started, &source);
    let first = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &first, false).await;
    idle(&core, &mut peer, terminal, &first).await;
    source.reading(&core, 100, now() + 3_600_000);
    check_gates(&core, &project);
    let next = codex
        .recv_timeout(BOUND)
        .expect("the cross-client successor launched");
    assert_eq!(
        next.env.get(OsStr::new("CODEX_HOME")),
        Some(target.home.as_os_str())
    );
    assert_model(&next, "gpt-6.2-sol");
    assert!(
        next.args
            .iter()
            .all(|arg| arg != "resume" && arg != "--resume")
    );
    let next_terminal = json!({"id":terminal["id"],"generation":2});
    prove_codex(&core, &next_terminal, &next, false).await;
    assert_eq!(
        wait("the cross-client handover", || finished_handover(
            &core, started
        ))
        .await,
        ("other_client".into(), 1)
    );
    assert_eq!(
        first.input_bytes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_resume_can_use_a_fresh_session_with_the_verified_conversation() {
    let core = Core::start(FakeContainment::Cgroup);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.first);
    let first = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &first, false).await;
    let conflicting = pair
        .second
        .home
        .join("projects/team-fixture")
        .join(format!("{}.jsonl", first.session));
    fs::create_dir_all(conflicting.parent().unwrap()).unwrap();
    fs::write(conflicting, b"another history\n").unwrap();
    idle(&core, &mut peer, terminal, &first).await;
    pair.first.reading(&core, 100, now() + 3_600_000);
    check_gates(&core, &pair.project);
    let next = last_launch(&core);
    assert_home(&next, &pair.second);
    assert_ne!(next.session, first.session);
    assert!(!next.args.iter().any(|arg| arg == "--resume"));
    let next_terminal = json!({"id":terminal["id"],"generation":2});
    let _proof = verified_claude(&core, &next_terminal, &next, false).await;
    assert_eq!(
        wait("the fresh-session handover", || finished_handover(
            &core, started
        ))
        .await,
        ("fresh_session".into(), 1)
    );
    assert_eq!(
        first.input_bytes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_edit_after_admission_refuses_without_a_process() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let service = core.service();
    let launch_lock = service.before_launch(&pair.first.id);
    let project = pair.project.clone();
    let response;
    {
        let hold = launch_lock.lock().unwrap();
        response = tokio::spawn(async move { start(&mut owner, &project, "worker").await });
        // The account's projection lock is acquired after the durable
        // admission and before the spawn's gate and plan recheck.
        wait_blocking("the initial spawn intent", || {
            let count: i64 = core
                .db()
                .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
                .unwrap();
            count == 1
        });
        plan(&core, &pair.project, &[(&pair.second, None)], &[], true);
        drop(hold);
    }
    let refused = response.await.unwrap();
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "pick_state_changed",
        "{refused}"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_gated_after_move_admission_creates_no_successor_process() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    let first = last_launch(&core);
    assert_account(started, &pair.first);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &first, false).await;
    idle(&core, &mut peer, terminal, &first).await;
    let service = core.service();
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let launch_lock = service.before_launch(&pair.second.id);
    {
        let hold = launch_lock.lock().unwrap();
        pair.first.reading(&core, 100, now() + 3_600_000);
        check_gates(&core, &pair.project);
        wait_blocking("the successor spawn intent", || {
            let count: i64 = core
                .db()
                .query_row(
                    "SELECT COUNT(*) FROM generations WHERE terminal_id=?1 AND n=2",
                    [terminal["id"].as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            count == 1
        });
        pair.second.reading(&core, 100, now() + 3_600_000);
        drop(hold);
    }
    wait("the refused move to settle", || {
        (move_states(&core, terminal) == ["failed"]).then_some(())
    })
    .await;
    assert_no_launch(&core);
    assert!(terminal_generation(&core, terminal, 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_with_both_pools_exhausted_records_the_wait_without_attempting_spawn() {
    let mut core = Core::start_with_config(FakeContainment::Cgroup, "recovery_retry_ms = 10\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None)],
        &[&pair.second],
        true,
    );
    pair.first.reading(&core, 100, now() + 3_600_000);
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.second);
    let launched = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &launched, false).await;
    reboot_policy(&mut owner, started).await;
    pair.second.reading(&core, 100, now() + 3_600_000);
    drop(peer);
    core.restart();
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let response = owner
            .req("role.list", json!({"project_id":pair.project}))
            .await;
        let role = &ok(&response)["roles"][0];
        if role["recovery"]["waiting"] == "limit" {
            break;
        }
        assert!(
            Instant::now() < until,
            "waiting for the reached-limit recovery reason: {role}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let history = owner
        .req(
            "role.recovery.history",
            json!({"role_id":started["role"]["id"]}),
        )
        .await;
    assert!(
        ok(&history)["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["kind"] != "attempt")
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_stop_takes_precedence_over_reboot_recovery() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None)],
        &[&pair.second],
        true,
    );
    pair.first.reading(&core, 100, now() + 3_600_000);
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.second);
    let launched = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &launched, false).await;
    reboot_policy(&mut owner, started).await;
    let stopped = owner
        .mutation("agent.stop", stop(started), Uuid::now_v7())
        .await;
    ok(&stopped);
    drop(peer);
    core.restart();
    let mut owner = core.owner().await;
    let response = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    let role = &ok(&response)["roles"][0];
    assert_ne!(role["recovery"]["state"], "starting", "{role}");
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restarting_before_successor_proof_settles_the_move_once() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.first);
    let source = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    idle(&core, &mut peer, terminal, &source).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + 3_600_000);
    check_gates(&core, &pair.project);
    let pending = last_launch(&core);
    assert_resume(&pending, &pair.second, &source);
    assert_ne!(move_states(&core, terminal), ["done"]);
    drop(peer);
    drop(owner);
    core.restart();
    // The endpoint binds before SQLite opens. Wait for startup recovery before
    // reading the move through the reopened core's store.
    let _owner = core.owner().await;
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    let terminal_id = terminal["id"].as_str().unwrap();
    let store = core.service().store_handle().unwrap();
    let store = store.lock().unwrap();
    let moves = store.moves_of(terminal_id).unwrap();
    let [moved] = moves.as_slice() else {
        panic!("expected one interrupted move, got {moves:?}");
    };
    assert_eq!(moved.state, MoveState::Failed);
    assert_eq!(moved.failure.as_ref().unwrap().code, "interrupted");
    assert!(moved.finished_at.is_some());
    assert!(moved.outcome.is_none());
    assert!(store.generation(terminal_id, 3).unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verified_limit_with_both_pools_exhausted_stops_and_notifies_once() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None)],
        &[&pair.second],
        true,
    );
    let reset = now() / 1000 + 3600;
    pair.first.reading(&core, 100, reset * 1000);
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    let launch = last_launch(&core);
    assert_account(started, &pair.second);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    hook(
        &mut peer,
        terminal,
        "StopFailure",
        json!({
            "hook_event_name":"StopFailure", "error":"rate_limit", "session_id":launch.session,
        }),
    )
    .await;
    wait("the verified rate-limit failure", || {
        (adapter(&core, terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let payload = json!({"session_id":launch.session,"prompt_id":"fixture-limit",
        "rate_limits":{"five_hour":{"used_percentage":100,"resets_at":reset}}});
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len()
    }}))
    .await;
    wait("the corroborating full window", || {
        (adapter(&core, terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    pair.second.reading(&core, 100, reset * 1000);
    hook(&mut peer, terminal, "Notification", json!({
        "hook_event_name":"Notification", "notification_type":"idle_prompt", "session_id":launch.session,
    })).await;
    let notices = || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| {
                event.stage == Stage::Core("notifications.gate_stop") && terminal["id"] == event.tag
            })
            .count()
    };
    wait("the limit stop notification", || {
        (notices() == 1).then_some(())
    })
    .await;
    let ended = adapter(&core, terminal).unwrap();
    assert_eq!(ended["binding"]["gate_stop"]["gate"], "vendor_limit");
    assert_eq!(
        ended["binding"]["gate_stop"]["resets_at"],
        timestamp(reset * 1000)
    );
    let refused = start(&mut owner, &pair.project, "second-worker").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    for account in [&pair.first, &pair.second] {
        assert!(
            refused["error"]["details"]["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|candidate| candidate["account_id"] == account.id
                    && candidate["reasons"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|reason| reason == "vendor_limit_reached")),
            "{refused}"
        );
    }
    check_gates(&core, &pair.project);
    assert!(
        core.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    assert_eq!(notices(), 1);
    assert!(terminal_generation(&core, terminal, 1).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_edit_during_billing_preflight_refuses_before_admission() {
    let core = Core::start(FakeContainment::Cgroup);
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(true));
    let codex = fake_codex_with_probe(&core, {
        let entered = entered.clone();
        let release = release.clone();
        move |ctx| {
            if !release.load(Ordering::Acquire) {
                entered.store(true, Ordering::Release);
                let started = Instant::now();
                while !release.load(Ordering::Acquire) && started.elapsed() < BOUND {
                    if ctx.sleep(Duration::from_millis(10)).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    let second = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    first.catalogue(&["gpt-6.2-sol"]);
    for account in [&first, &second] {
        account.reading(&core, 20, now() + 3_600_000);
    }
    plan(
        &core,
        &project,
        &[(&first, None), (&second, None)],
        &[],
        true,
    );
    release.store(false, Ordering::Release);
    let started = tokio::spawn({
        let project = project.clone();
        async move { start(&mut owner, &project, "worker").await }
    });
    wait("the selected billing preflight", || {
        entered.load(Ordering::Acquire).then_some(())
    })
    .await;
    plan(&core, &project, &[(&second, None)], &[], true);
    release.store(true, Ordering::Release);
    let response = started.await.unwrap();
    assert_eq!(response["error"]["code"], "conflict", "{response}");
    assert_eq!(
        response["error"]["details"]["reason"], "pick_state_changed",
        "{response}"
    );
    assert!(codex.try_recv().is_err());
    assert_no_launch(&core);
    let generations: i64 = core
        .db()
        .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(generations, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_launch_confirms_on_counted_usage_but_a_resume_cannot_use_old_tokens() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let first = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &first);
    prove_codex(&core, &started["terminal"], &first, false).await;

    let append_usage = |response, tokens| {
        let row = json!({
            "type": "token_usage_record",
            "payload": {
                "thread_id": first.session,
                "response_id": response,
                "model": "gpt-6.2-sol",
                "usage": {
                    "input_tokens": tokens, "cached_input_tokens": 0,
                    "output_tokens": 0, "reasoning_output_tokens": 0,
                }
            }
        });
        append_launch_record(&account, &first, row);
    };
    append_usage("response-first", 5);
    let launch = wait_for_launch_evidence(&mut owner, &started["terminal"]).await;
    assert_eq!(launch["evidence"], "usage");

    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    let mut args = stop(&started);
    args["session"] = json!("resume");
    args["prompt"] = json!("Fixture resumed brief");
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let terminal = &ok(&response)["terminal"];
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(terminal["generation"], 2);
    assert_eq!(resumed.session, first.session);
    prove_codex(&core, terminal, &resumed, true).await;

    append_usage("response-zero", 0);
    let response = owner
        .req(
            "terminal.wait",
            json!({
                "watch": [{"terminal_id":terminal["id"], "generation":terminal["generation"]}],
                "until": ["brief_running"], "wait_ms": 1000,
            }),
        )
        .await;
    let outcome = ok(&response);
    assert_eq!(outcome["met"], json!([]));
    assert_eq!(outcome["tabs"][0]["launch"]["state"], "unverified");
    assert_eq!(outcome["tabs"][0]["launch"]["reason"], "no_source");

    append_usage("response-resumed", 3);
    let launch = wait_for_launch_evidence(&mut owner, terminal).await;
    assert_eq!(launch["evidence"], "usage");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_launch_confirms_on_its_own_turn_start_before_the_first_answer() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-one").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let first = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &first);
    append_launch_record(
        &account,
        &first,
        json!({
            "timestamp": "2026-01-01T00:00:00.000Z", "type":"event_msg",
            "payload":{"type":"task_started","turn_id":"older"},
        }),
    );
    prove_codex(&core, terminal, &first, false).await;

    let response = owner
        .req(
            "terminal.wait",
            json!({
                "watch": [{"terminal_id":terminal["id"], "generation":terminal["generation"]}],
                "until": ["brief_running"], "wait_ms": 1000,
            }),
        )
        .await;
    let outcome = ok(&response);
    assert_eq!(outcome["met"], json!([]));
    assert_eq!(outcome["tabs"][0]["launch"]["reason"], "no_source");

    append_launch_record(
        &account,
        &first,
        json!({
            "timestamp": timestamp(now()),
            "type":"event_msg", "payload":{"type":"task_started","turn_id":"first"},
        }),
    );
    let launch = wait_for_launch_evidence(&mut owner, terminal).await;
    assert_eq!(launch["evidence"], "turn_start");
}

fn append_launch_record(account: &Account, launch: &Launch, record: Value) {
    use std::io::Write as _;
    let path = account.home.join(format!(
        "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{record}").unwrap();
}

async fn wait_for_launch_evidence(owner: &mut Client, terminal: &Value) -> Value {
    let response = owner
        .req(
            "terminal.wait",
            json!({
                "watch": [{"terminal_id":terminal["id"], "generation":terminal["generation"]}],
                "until": ["brief_running"], "wait_ms": 4000,
            }),
        )
        .await;
    let outcome = ok(&response);
    assert_eq!(outcome["met"][0]["condition"], "brief_running", "{outcome}");
    outcome["tabs"][0]["launch"].clone()
}
