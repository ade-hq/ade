//! What the import carries besides the accounts (import.md): the role's model and effort, over the
//! owner's own connection, with fake clients and made-up names.
#[allow(dead_code)]
mod service_helpers;

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, UNIX_EPOCH},
};

use ade_platform::{
    BaseEnvironment, Environment, IpcStream, PlatformError, ShellInfo, Shells,
    fake::{self, Event, FakeConfig, ProcCtx},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use uuid::Uuid;

const BOUND: Duration = Duration::from_secs(4);
const MODEL: &str = "fixture-model";
const ABSENT: &str = "fixture-absent-model";

/// The fake clients are the only programs on the search path.
struct ShellPath {
    inner: Arc<dyn Shells>,
    bin: PathBuf,
}

impl Shells for ShellPath {
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.inner.base_environment(refresh)?;
        base.env.set("PATH", &self.bin);
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.inner.resolve_program(name, env)
    }

    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.inner.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.inner.available()
    }
}

struct Fixture {
    core: Core,
    stream: Box<dyn IpcStream>,
    root: tempfile::TempDir,
    db: PathBuf,
    trace: PathBuf,
    project: PathBuf,
    project_id: String,
    /// The Codex account that is in ADE before the import.
    work: Value,
    launches: mpsc::Receiver<Vec<String>>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (mut platform, machine) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let bin = root.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("codex"), "").unwrap();
        let (send, launches) = mpsc::channel();
        machine.register_program(
            bin.join("codex"),
            Arc::new(move |ctx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
                } else if args == ["app-server"] {
                    app_server(&ctx);
                } else {
                    send.send(args).unwrap();
                    while !matches!(ctx.next_event(true, BOUND), Ok(Event::Eof) | Err(_)) {}
                }
            }),
        );
        platform.shells = Arc::new(ShellPath {
            inner: platform.shells,
            bin,
        });
        let trace = root.path().join("trace");
        platform.trace = fake::file_trace(Box::new(fs::File::create(&trace).unwrap()))
            .unwrap()
            .into();
        let paths = platform.paths.clone();
        let db = paths.dirs().state.join("ade.sqlite3");
        let project = paths.projects_root_default().join("fixture");
        fs::create_dir_all(project.join(".git")).unwrap();
        let core = Core::start(platform, machine.another_instance());
        let mut stream = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents", "accounts", "account_plan", "control"]);
        core.write(&mut *stream, &greeting);
        assert_eq!(core.read(&mut *stream)["t"], "welcome");
        core.wait_initialized(&mut *stream);

        let project = paths
            .canonicalize(&project)
            .unwrap()
            .as_path()
            .to_path_buf();
        let git = paths.canonicalize(&project.join(".git")).unwrap();
        let project_id = Uuid::now_v7().to_string();
        Connection::open(&db)
            .unwrap()
            .execute(
                "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
                   common_dir_file_id, state, added_at, updated_at, agent_mode)
                 VALUES (?1, 'fixture', 'Fixture', ?2, ?2, ?3, ?4, ?5, 'ok', 1, 1, 'team')",
                params![
                    project_id,
                    project.to_str(),
                    paths.file_id(&project).unwrap().as_str(),
                    git.as_str(),
                    paths.file_id(git.as_path()).unwrap().as_str(),
                ],
            )
            .unwrap();
        let mut fixture = Self {
            core,
            stream,
            root,
            db,
            trace,
            project,
            project_id,
            work: Value::Null,
            launches,
        };
        let home = fixture.root.path().join("work");
        fs::create_dir(&home).unwrap();
        fs::write(
            home.join("config.toml"),
            "model_catalog_json = 'fixture-models.json'\n",
        )
        .unwrap();
        fs::write(
            home.join("fixture-models.json"),
            json!({"models":[{"slug":MODEL, "visibility":"list",
                "supported_reasoning_levels":[{"effort":"high"}]}]})
            .to_string(),
        )
        .unwrap();
        let registered = fixture.mutation(
            "account.register",
            json!({"client":"codex", "kind":"subscription", "label":"work", "overage":"none",
                "path":home}),
        );
        fixture.work = registered["account"]["id"].clone();
        fixture
    }

    fn request(&mut self, op: &str, args: Value) -> Value {
        self.core.request(&mut *self.stream, 2, op, args)
    }

    fn mutation(&mut self, op: &str, args: Value) -> Value {
        let message = json!({"t":"req", "id":3, "op":op, "op_id":Uuid::now_v7(), "args":args});
        self.core.write(&mut *self.stream, &message);
        let reply = self.core.read(&mut *self.stream);
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }

    /// The router's pair of files: one account, one session and, with `pinned`, the project's list.
    fn preview(&mut self, session: &Value, pinned: bool, role: &Value) -> Value {
        let accounts = self.root.path().join("accounts.json");
        let compact = self.root.path().join("compact.json");
        let pins = if pinned {
            json!([{"root":self.project, "name":"Fixture", "accounts":["work"]}])
        } else {
            json!([])
        };
        let home = self.root.path().join("work");
        fs::write(
            &accounts,
            json!({"accounts":[{"id":"work", "client":"codex", "codexHome":home}],
                "projects":pins})
            .to_string(),
        )
        .unwrap();
        let mut row = json!({"role":"Fixture PM", "project":self.project,
            "sessionId":"fixture-vendor-session"});
        merge(&mut row, session);
        fs::write(
            &compact,
            json!({"projects":[{"root":self.project}], "sessions":[row]}).to_string(),
        )
        .unwrap();
        let mut choice = json!({"key":"pm"});
        merge(&mut choice, role);
        let reply = self.request(
            "account.import.preview",
            json!({"accounts_path":accounts, "compact_path":compact, "choices":{
                "holds_reviewed":true, "accounts":[{}],
                "pins": if pinned { json!([{"apply":true}]) } else { json!([]) },
                "roles":[choice],
            }}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }

    fn confirm(&mut self, preview: &Value) -> Value {
        assert_eq!(preview["ready"], true, "{preview}");
        let reply = self.request(
            "account.import.confirm",
            json!({"preview_id":preview["preview_id"]}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }

    fn role(&mut self) -> Value {
        let roles = self.request("role.list", json!({"project_id":self.project_id}));
        roles["result"]["roles"][0].clone()
    }

    /// The account the person chose for the project's only role.
    fn choice(&self) -> Option<String> {
        Connection::open(&self.db)
            .unwrap()
            .query_row(
                "SELECT max(account_id) FROM role_accounts WHERE chosen_by = 'person'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// A Claude Code account that works by a key, as the store has it.
    fn api_account(&self) -> (String, PathBuf) {
        let home = self.root.path().join("metered");
        fs::create_dir(&home).unwrap();
        let settings = home.join("settings.json");
        fs::write(
            &settings,
            json!({"env":{"ANTHROPIC_API_KEY":"fixture-key"}}).to_string(),
        )
        .unwrap();
        let paths = &self.core.client.paths;
        let canonical = paths.canonicalize(&home).unwrap();
        let client = ade_core::wire::agents::AccountClient::ClaudeCode;
        let id = Uuid::now_v7().to_string();
        let sign_in = ade_core::wire::accounts::AccountSignIn::default();
        Connection::open(&self.db)
            .unwrap()
            .execute(
                "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical,
                   home_file_id, home_location, home_origin, is_default, projection, sign_in,
                   created_at, updated_at, adapter_version)
                 VALUES (?1, ?2, 'metered', 'api_key', ?3, ?3, ?4, 'elsewhere', 'adopted', 1,
                   'none', ?5, 0, 0, ?6)",
                params![
                    id,
                    client.slug(),
                    canonical.as_str(),
                    paths.file_id(canonical.as_path()).unwrap().as_str(),
                    serde_json::to_string(&sign_in).unwrap(),
                    client.definition().adapter.version(),
                ],
            )
            .unwrap();
        (id, settings)
    }
}

fn merge(into: &mut Value, fields: &Value) {
    let fields = fields.as_object().unwrap().clone();
    into.as_object_mut().unwrap().extend(fields);
}

/// Answer the questions about the sign-in and the limits until ADE closes the pipe.
fn app_server(ctx: &ProcCtx) {
    let mut buffer = Vec::new();
    while let Ok(Event::Input(bytes)) = ctx.next_event(true, BOUND) {
        buffer.extend(bytes);
        while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = buffer.drain(..=end).collect();
            let request: Value = serde_json::from_slice(&line).unwrap();
            let result = match request["method"].as_str() {
                Some("initialize") => json!({"userAgent":"fixture"}),
                Some("account/read") => json!({"requiresOpenaiAuth":true,
                    "account":{"type":"chatgpt", "planType":"plus"}}),
                Some("account/rateLimits/read") => json!({"rateLimits":{"limitId":"codex",
                    "primary":{"usedPercent":20, "windowDurationMins":300,
                        "resetsAt":chrono::Utc::now().timestamp() + 3600}}}),
                _ => continue,
            };
            let answer = json!({"id":request["id"], "result":result});
            if ctx.write_out(format!("{answer}\n").as_bytes()).is_err() {
                return;
            }
        }
    }
}

fn unread(path: &Path) -> std::time::SystemTime {
    let old = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_accessed(old))
        .unwrap();
    fs::metadata(path).unwrap().accessed().unwrap()
}

/// The event of ADE-553: a role of the router ran for the first time on a model nobody chose. In a
/// project with a plan the pick would replace it, so the named account is the person's choice.
#[test]
fn an_imported_role_starts_first_with_the_model_and_effort_it_showed() {
    for pinned in [false, true] {
        let mut fixture = Fixture::new();
        let session = json!({"model":MODEL, "effort":"high"});
        let account = json!({"account":fixture.work});
        let shown = fixture.preview(&session, pinned, &account);
        let role = &shown["roles"][0];
        assert_eq!(
            role["model"],
            json!({"model":MODEL, "effort":"high", "status":"listed", "effort_unsupported":false,
                "current_model":null, "current_effort":null, "outcome":"take"}),
            "{shown}"
        );
        // Without a plan there is nothing to leave the role to.
        assert_eq!(role.get("by_plan"), pinned.then_some(&json!(false)));
        assert_eq!(fixture.confirm(&shown)["roles"], 1);
        assert_eq!(fixture.choice().as_deref(), fixture.work.as_str());
        let saved = fixture.role();
        assert_eq!(saved["model"], MODEL, "{saved}");
        assert_eq!(saved["effort"], "high", "{saved}");

        let project = fixture.project_id.clone();
        let started = fixture.mutation(
            "agent.start",
            json!({"project_id":project, "role":{"key":"pm", "title":"Fixture PM"},
                "client":"codex"}),
        );
        assert_eq!(started["role"]["id"], saved["id"], "{started}");
        let args = fixture.launches.recv_timeout(BOUND).unwrap();
        assert!(
            args.windows(2).any(|pair| pair == ["--model", MODEL]),
            "{args:?}"
        );
        assert!(
            args.iter()
                .any(|arg| arg == "model_reasoning_effort=\"high\""),
            "{args:?}"
        );
    }
}

#[test]
fn a_model_the_client_does_not_list_waits_for_the_person() {
    let mut fixture = Fixture::new();
    let session = json!({"model":ABSENT, "effort":"high"});
    let account = fixture.work.clone();
    let answer = |take: Option<bool>| {
        let mut choice = json!({"account":account});
        if let Some(take) = take {
            choice["take_model"] = json!(take);
        }
        choice
    };
    let open = fixture.preview(&session, false, &answer(None));
    assert_eq!(open["ready"], false);
    assert_eq!(open["roles"][0]["issue"], "choose_role_model");
    assert_eq!(open["roles"][0]["model"]["status"], "not_listed");
    assert_eq!(open["roles"][0]["model"]["outcome"], "choose");
    let default = fixture.preview(&session, false, &answer(Some(false)));
    assert_eq!(default["ready"], true, "{default}");
    assert_eq!(default["roles"][0]["model"]["outcome"], "keep");
    let taken = fixture.preview(&session, false, &answer(Some(true)));
    fixture.confirm(&taken);
    assert_eq!(fixture.role()["model"], ABSENT);
    let trace = fs::read_to_string(&fixture.trace).unwrap();
    assert!(!trace.contains(ABSENT));

    // The role has a model now: another one in the file is a question, and no answer changes
    // nothing. An effort that model does not have is left out by name.
    let session = json!({"model":MODEL, "effort":"low"});
    let differs = fixture.preview(&session, false, &answer(None));
    assert_eq!(
        differs["roles"][0]["model"],
        json!({"model":MODEL, "effort":"low", "status":"listed", "effort_unsupported":true,
            "current_model":ABSENT, "current_effort":"high", "outcome":"choose"}),
        "{differs}"
    );
    assert_eq!(fixture.confirm(&differs)["roles"], 0);
    assert_eq!(fixture.role()["model"], ABSENT);
    let taken = fixture.preview(&session, false, &answer(Some(true)));
    assert_eq!(fixture.confirm(&taken)["roles"], 1);
    let saved = fixture.role();
    assert_eq!(saved["model"], MODEL, "{saved}");
    assert_eq!(saved.get("effort").unwrap_or(&Value::Null), &Value::Null);

    let again = fixture.preview(&session, false, &answer(Some(true)));
    assert_eq!(again["roles"][0]["model"]["outcome"], "unchanged");
    assert_eq!(
        fixture.confirm(&again),
        json!({"accounts":0, "pins":0, "roles":0})
    );
}

#[test]
fn a_role_left_to_the_plan_keeps_no_choice_and_no_model() {
    let mut fixture = Fixture::new();
    let session = json!({"model":MODEL, "effort":"high"});
    let by_plan = json!({"by_plan":true});
    let none = fixture.preview(&session, false, &by_plan);
    assert_eq!(none["roles"][0]["issue"], "choose_role_account", "{none}");
    assert!(none["roles"][0].get("by_plan").is_none());

    let shown = fixture.preview(&session, true, &by_plan);
    assert_eq!(shown["roles"][0]["by_plan"], true, "{shown}");
    assert_eq!(fixture.confirm(&shown)["roles"], 1);
    assert_eq!(fixture.choice(), None);
    let saved = fixture.role();
    assert_eq!(saved.get("model").unwrap_or(&Value::Null), &Value::Null);

    // A name given later is the person's choice, and the plan takes it back the same way.
    let account = json!({"account":fixture.work});
    let named = fixture.preview(&session, true, &account);
    assert_eq!(fixture.confirm(&named)["roles"], 1);
    assert_eq!(fixture.choice().as_deref(), fixture.work.as_str());
    let back = fixture.preview(&session, true, &by_plan);
    assert_eq!(fixture.confirm(&back)["roles"], 1);
    assert_eq!(fixture.choice(), None);
}

/// The list of a Claude Code API account takes its key, so the import says "not checked" there.
#[test]
fn the_import_reads_no_key_to_check_a_model() {
    let mut fixture = Fixture::new();
    let (metered, settings) = fixture.api_account();
    let before = unread(&settings);
    let session = json!({"model":"claude-fixture-1", "effort":"high"});
    let shown = fixture.preview(&session, false, &json!({"account":metered}));
    assert_eq!(fs::metadata(&settings).unwrap().accessed().unwrap(), before);
    assert_eq!(shown["ready"], true, "{shown}");
    assert_eq!(shown["roles"][0]["model"]["status"], "not_checked");
    assert_eq!(shown["roles"][0]["model"]["outcome"], "take");
}

#[test]
fn a_damaged_model_name_is_refused_without_naming_it() {
    let mut fixture = Fixture::new();
    let name = "--fixture model";
    let accounts = fixture.root.path().join("accounts.json");
    let compact = fixture.root.path().join("compact.json");
    fs::write(
        &accounts,
        json!({"accounts":[{"id":"work", "client":"codex",
            "codexHome":fixture.root.path().join("work")}]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        &compact,
        json!({"sessions":[{"role":"PM", "sessionId":"fixture", "model":name}]}).to_string(),
    )
    .unwrap();
    let reply = fixture.request(
        "account.import.preview",
        json!({"accounts_path":accounts, "compact_path":compact}),
    );
    assert_eq!(
        reply["error"]["details"],
        json!({"file":"compact.json", "field":"/sessions/0/model", "reason":"invalid_model"}),
        "{reply}"
    );
    assert!(!reply.to_string().contains(name));
}
