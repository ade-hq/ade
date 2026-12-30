//! What the import carries besides the accounts (import.md): the role's model and effort, the
//! router's selection rules and the files a role rereads after a compaction, over the owner's own
//! connection, with fake clients and made-up names.
#[allow(dead_code)]
mod service_helpers;

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, UNIX_EPOCH},
};

use ade_core::pick::{ActivePolicy, Effort, Policy};
use ade_platform::{
    AdeDirs, BaseEnvironment, CanonicalPath, CaseSensitivity, Environment, FileId, IpcStream,
    LongPathSupport, NameProblem, Paths, PlatformError, Rendezvous, ShellInfo, Shells,
    fake::{self, Event, FakeConfig, ProcCtx},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use uuid::Uuid;

const BOUND: Duration = Duration::from_secs(4);
const MODEL: &str = "fixture-model";
const ABSENT: &str = "fixture-absent-model";
const PRIVATE_MARKER: &str = "FIXTURE_PRIVATE_VALUE";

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

type Step = Box<dyn FnOnce(&Path) -> Result<(), PlatformError> + Send>;

/// Runs a step with the new policy file when it is there, which in a confirmation is before the
/// store commits. Other files are written meanwhile, such as the daily backup of a core that
/// starts.
struct OnStage {
    paths: Arc<dyn Paths>,
    step: Arc<Mutex<Option<Step>>>,
}

impl Paths for OnStage {
    fn home(&self) -> &Path {
        self.paths.home()
    }

    fn dirs(&self) -> &AdeDirs {
        self.paths.dirs()
    }

    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        self.paths.rendezvous()
    }

    fn projects_root_default(&self) -> PathBuf {
        self.paths.projects_root_default()
    }

    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        self.paths.ensure_private_dir(dir)
    }

    fn ensure_private_file(&self, file: &File) -> Result<(), PlatformError> {
        self.paths.ensure_private_file(file)
    }

    fn empty_dir(&self) -> Result<PathBuf, PlatformError> {
        self.paths.empty_dir()
    }

    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError> {
        self.paths.canonicalize(path)
    }

    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool {
        self.paths.is_within(root, path)
    }

    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError> {
        self.paths.file_id(path)
    }

    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError> {
        self.paths.case_sensitivity(dir)
    }

    fn check_slug(&self, name: &str) -> Result<(), NameProblem> {
        self.paths.check_slug(name)
    }

    fn sync_file(&self, file: &File) -> Result<(), PlatformError> {
        self.paths.sync_file(file)
    }

    fn create_private_file(&self, path: &Path) -> Result<File, PlatformError> {
        let file = self.paths.create_private_file(path)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with(".pick-policy-")
            && let Some(step) = self.step.lock().unwrap().take()
        {
            step(path)?;
        }
        Ok(file)
    }

    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        self.paths.durable_rename(from, to)
    }

    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        self.paths.sync_dir(dir)
    }

    fn long_paths(&self) -> LongPathSupport {
        self.paths.long_paths()
    }

    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        self.paths.bundled_exe(name)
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
    /// The pick policy file.
    policy: PathBuf,
    on_stage: Arc<Mutex<Option<Step>>>,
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
        let on_stage = Arc::new(Mutex::new(None));
        platform.paths = Arc::new(OnStage {
            paths: paths.clone(),
            step: on_stage.clone(),
        });
        let policy = paths.dirs().config.join("pick-policy.json");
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
            policy,
            on_stage,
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

    /// The router's rules beside one account, one paused project and one role, with the answers
    /// about them.
    fn rules(&mut self, rules: &Value, account: &Value, answers: &Value) -> Value {
        let accounts = self.root.path().join("accounts.json");
        let compact = self.root.path().join("compact.json");
        let mut row = json!({"id":"work", "client":"codex",
            "codexHome":self.root.path().join("work")});
        merge(&mut row, account);
        let mut source = json!({"accounts":[row], "projects":[{"root":self.project,
            "name":"Fixture", "accounts":["work"], "paused":PRIVATE_MARKER}]});
        merge(&mut source, rules);
        let pinned = !source["projects"].as_array().unwrap().is_empty();
        let pins = if pinned {
            json!([{"apply":true}])
        } else {
            json!([])
        };
        fs::write(&accounts, source.to_string()).unwrap();
        fs::write(
            &compact,
            json!({"projects":[{"root":self.project}], "sessions":[{"role":"Fixture PM",
                "project":self.project, "sessionId":"fixture-vendor-session"}]})
            .to_string(),
        )
        .unwrap();
        let reply = self.request(
            "account.import.preview",
            json!({"accounts_path":accounts, "compact_path":compact, "choices":{
                "holds_reviewed":true, "pins":pins,
                "accounts":[{"kind":"subscription", "overage":"none"}],
                "roles":[{"key":"pm", "account":"source:0"}], "rules":answers,
            }}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(!reply.to_string().contains(PRIVATE_MARKER));
        reply["result"].clone()
    }

    /// One role with these files to read, and this row of the project it belongs to.
    fn rereads(&mut self, read: &Value, project: &Value, choices: &Value) -> Value {
        let accounts = self.root.path().join("accounts.json");
        let compact = self.root.path().join("compact.json");
        fs::write(
            &accounts,
            json!({"accounts":[{"id":"work", "client":"codex",
                "codexHome":self.root.path().join("work")}]})
            .to_string(),
        )
        .unwrap();
        let mut row = json!({"root":self.project});
        merge(&mut row, project);
        fs::write(
            &compact,
            json!({"projects":[row], "sessions":[{"role":"Fixture PM", "project":self.project,
                "sessionId":"fixture-vendor-session", "read":read}]})
            .to_string(),
        )
        .unwrap();
        let mut answers = json!({"holds_reviewed":true, "accounts":[{}]});
        merge(&mut answers, choices);
        let reply = self.request(
            "account.import.preview",
            json!({"accounts_path":accounts, "compact_path":compact, "choices":answers}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(!reply.to_string().contains(PRIVATE_MARKER));
        reply["result"].clone()
    }

    /// Files of the project, each with text that must not leave it.
    fn write_files(&self, names: &[&str]) -> Vec<PathBuf> {
        let files = names.iter().map(|name| self.project.join(name));
        files
            .inspect(|file| fs::write(file, PRIVATE_MARKER).unwrap())
            .collect()
    }

    /// The project's saved rule files and decisions.
    fn project_files(&self) -> Option<(String, Option<String>)> {
        use rusqlite::OptionalExtension;
        Connection::open(&self.db)
            .unwrap()
            .query_row(
                "SELECT rule_paths, decisions_path FROM project_compaction_settings",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .unwrap()
    }

    /// The policy as the window writes it.
    fn replace_policy(&mut self, edit: impl FnOnce(&mut Value)) {
        let mut current = self.request("pick.policy.get", json!({}))["result"].clone();
        edit(&mut current["policy"]);
        self.mutation(
            "pick.policy.replace",
            json!({"policy":current["policy"], "expected_revision":current["revision"]}),
        );
    }

    fn save_policy(&self, bytes: &[u8]) {
        fs::create_dir_all(self.policy.parent().unwrap()).unwrap();
        fs::write(&self.policy, bytes).unwrap();
    }

    fn saved_policy(&self) -> Policy {
        let policy = ActivePolicy::parse(&fs::read(&self.policy).unwrap()).unwrap();
        (*policy).clone()
    }

    fn on_stage(&self, step: impl FnOnce(&Path) -> Result<(), PlatformError> + Send + 'static) {
        *self.on_stage.lock().unwrap() = Some(Box::new(step));
    }

    /// Everything the import must leave empty after a refusal.
    fn written(&self) -> (u32, u32, Vec<std::ffi::OsString>) {
        let (roles, receipts) = Connection::open(&self.db)
            .unwrap()
            .query_row(
                "SELECT (SELECT count(*) FROM roles), (SELECT count(*) FROM account_import_receipts)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let files = fs::read_dir(self.policy.parent().unwrap()).unwrap();
        let mut files: Vec<_> = files
            .map(|file| file.unwrap().file_name())
            .filter(|name| name.to_string_lossy().contains("pick-policy"))
            .collect();
        files.sort();
        (roles, receipts, files)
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
    accessed(path)
}

fn accessed(path: &Path) -> std::time::SystemTime {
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
    let pair = |role: Value| [role["model"].clone(), role["effort"].clone()];
    let none = fixture.preview(&session, false, &by_plan);
    assert_eq!(none["roles"][0]["issue"], "choose_role_account", "{none}");
    assert!(none["roles"][0].get("by_plan").is_none());

    let shown = fixture.preview(&session, true, &by_plan);
    assert_eq!(shown["roles"][0]["by_plan"], true, "{shown}");
    assert_eq!(fixture.confirm(&shown)["roles"], 1);
    assert_eq!(fixture.choice(), None);
    assert_eq!(pair(fixture.role()), [Value::Null, Value::Null]);

    // A name and a pair given later are the person's choice, and the plan takes back all three.
    let account = json!({"account":fixture.work, "take_model":true});
    let named = fixture.preview(&session, true, &account);
    assert_eq!(fixture.confirm(&named)["roles"], 1);
    assert_eq!(fixture.choice().as_deref(), fixture.work.as_str());
    assert_eq!(pair(fixture.role()), [json!(MODEL), json!("high")]);
    let back = fixture.preview(&session, true, &by_plan);
    assert_eq!(fixture.confirm(&back)["roles"], 1);
    assert_eq!(fixture.choice(), None);
    assert_eq!(pair(fixture.role()), [Value::Null, Value::Null]);
}

/// A ceiling that can never be measured is not set anew by an import either (accounts.md 4.4).
#[test]
fn an_import_takes_no_new_ceiling_for_qwen_and_takes_its_pause() {
    let mut fixture = Fixture::new();
    // The import reads files of these two names only.
    let files = fixture.root.path().join("qwen-import");
    fs::create_dir(&files).unwrap();
    let accounts = files.join("accounts.json");
    let compact = files.join("compact.json");
    let home = fixture.root.path().join("qwen");
    fs::create_dir(&home).unwrap();
    let source = json!({"accounts":[{"id":"quill", "client":"qwen", "qwenHome":home}],
        "projects":[]});
    fs::write(&accounts, source.to_string()).unwrap();
    fs::write(&compact, r#"{"projects":[], "sessions":[]}"#).unwrap();
    let mut issue = |ceiling: u8| {
        let choice = json!({"kind":"subscription", "overage":"none", "ceiling":ceiling});
        let reply = fixture.request(
            "account.import.preview",
            json!({"accounts_path":accounts, "compact_path":compact,
                "choices":{"accounts":[choice]}}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"]["accounts"][0]["issue"].clone()
    };
    assert_eq!(issue(50), "invalid_ceiling");
    assert_eq!(issue(0), Value::Null);
}

/// The list of a Claude Code API account takes its key, so the import says "not checked" there.
#[test]
fn the_import_reads_no_key_to_check_a_model() {
    let mut fixture = Fixture::new();
    let (metered, settings) = fixture.api_account();
    // Whether this file system moves the access time at a read, asked of a file nobody else opens.
    let probe = fixture.root.path().join("access-time");
    fs::write(&probe, "fixture").unwrap();
    let untouched = unread(&probe);
    fs::read(&probe).unwrap();
    let shows_reads = accessed(&probe) != untouched;

    let before = unread(&settings);
    let session = json!({"model":"claude-fixture-1", "effort":"high"});
    let shown = fixture.preview(&session, false, &json!({"account":metered}));
    assert_eq!(accessed(&settings), before);
    assert_eq!(shown["ready"], true, "{shown}");
    assert_eq!(shown["roles"][0]["model"]["status"], "not_checked");
    assert_eq!(shown["roles"][0]["model"]["outcome"], "take");
    assert_eq!(fixture.confirm(&shown)["roles"], 1);
    assert_eq!(accessed(&settings), before);

    if !shows_reads {
        // Past the test harness, which shows no output of a case that passed.
        let line = "\nnot checked: the_import_reads_no_key_to_check_a_model: this file system \
            keeps no access times, so a read of the key would not show here\n";
        std::io::stderr().write_all(line.as_bytes()).unwrap();
        return;
    }
    // Where the file system keeps no access times, the checks above would see no read at all.
    fs::read(&settings).unwrap();
    assert_ne!(accessed(&settings), before);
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

/// A policy as the owner's own hand would write it: valid, and not the bytes ADE writes.
fn own_policy(ceiling: Effort) -> Vec<u8> {
    let mut policy = (*ActivePolicy::release()).clone();
    policy.owner.effort_ceiling = ceiling;
    let mut bytes = serde_json::to_vec_pretty(&policy).unwrap();
    bytes.extend(b"\n\n");
    bytes
}

fn take(ids: &[&str]) -> Value {
    ids.iter().map(|id| json!({"id":id, "take":true})).collect()
}

/// One rule of every kind, none as in the release's policy.
fn router_rules() -> Value {
    json!({
        "ownerPolicy": {"fable":true, "noClaudeReviews":true, "maxEffort":{
            "claude":"high", "codex":"ultra", "standingAstra":"max", "fixture-model":"low"}},
        "burstMax": 11.5,
        "claudeReserve": true,
        "claudeReserveStays": ["design", "critical"],
    })
}

/// The event of ADE-552: the owner moves to ADE, and the budgets and bans of the router stay
/// behind without a word. Each one is shown beside the rule in force, and only the taken ones are
/// written.
#[test]
fn shows_both_rules_and_writes_only_the_taken_ones() {
    let mut fixture = Fixture::new();
    let project = fixture.project_id.clone();
    let reserve = json!({"reservePct":5.5});
    let shown = fixture.rules(&router_rules(), &reserve, &json!([]));
    let pause = format!("project_pause:{project}");
    assert_eq!(
        shown["rules"],
        json!({"damaged":false, "creates_file":true, "rows":[
            {"id":"fable", "rule":"fable", "current":false, "router":true},
            {"id":"effort", "rule":"effort", "efforts":[
                {"client":"claude_code", "current":"xhigh", "router":"high"},
                {"client":"codex", "current":"xhigh", "router":"max", "router_level":"ultra"},
            ]},
            {"id":"claude_reserve", "rule":"claude_reserve",
                "current":{"enabled":true, "stay_kinds":["design"]},
                "router":{"enabled":true, "stay_kinds":["critical", "design"]}},
            {"id":"burst", "rule":"burst", "current":[8], "router":12},
            {"id":"account_reserve:work", "rule":"account_reserve", "source_id":"work",
                "label":"work", "current":0, "router":6},
            {"id":pause, "rule":"project_pause", "project_id":project, "name":"Fixture",
                "current":false, "router":true},
        ]}),
        "{shown}"
    );
    for name in [
        "noClaudeReviews",
        "maxEffort/standingAstra",
        "maxEffort/fixture-model",
    ] {
        let field = json!(format!("accounts.json/ownerPolicy/{name}"));
        assert!(
            shown["without_effect"].as_array().unwrap().contains(&field),
            "{shown}"
        );
    }
    // The router's pause is a question of its own and holds back neither the list nor the role.
    assert_eq!(shown["ready"], true, "{shown}");
    assert_eq!(shown["pins"][0]["disposition"], "update");

    // No answer is "keep".
    let done = fixture.confirm(&shown);
    assert_eq!(done["roles"], 1, "{done}");
    assert!(done.get("rules").is_none(), "{done}");
    assert!(!fixture.policy.exists());

    let answers = take(&["fable", "effort", "burst"]);
    let taken = fixture.rules(&router_rules(), &reserve, &answers);
    assert_eq!(
        fixture.confirm(&taken)["rules"],
        json!({"count":3, "state":"saved"})
    );
    let work = fixture.work.as_str().unwrap().to_owned();
    let saved = fixture.saved_policy();
    let mut expected = (*ActivePolicy::release()).clone();
    expected.owner.allow_fable = true;
    expected.owner.effort_ceiling = Effort::Max;
    expected.owner.effort_by_client = serde_json::from_value(json!({"claude_code":"high",
        "qwen_code":"xhigh", "antigravity":"xhigh", "open_code2":"xhigh"}))
    .unwrap();
    expected
        .account_rules
        .entry(work.clone())
        .or_default()
        .burst_max = 12;
    assert_eq!(saved, expected);

    // What was taken is no longer a difference, and the rest still is.
    let again = fixture.rules(&router_rules(), &reserve, &json!([]));
    assert_eq!(again["rules"]["creates_file"], false);
    let rows = again["rules"]["rows"].as_array().unwrap().iter();
    let ids: Vec<_> = rows.map(|row| row["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        ["claude_reserve", "account_reserve:work", pause.as_str()]
    );

    let answers = take(&["claude_reserve", "account_reserve:work", &pause]);
    let rest = fixture.rules(&router_rules(), &reserve, &answers);
    assert_eq!(fixture.confirm(&rest)["rules"]["count"], 3);
    let saved = fixture.saved_policy();
    assert_eq!(saved.account_rules[&work].reserve_pct, 6);
    assert_eq!(saved.account_rules[&work].burst_max, 12);
    assert!(saved.projects[&project].paused);
    let last = fixture.rules(&router_rules(), &reserve, &json!([]));
    assert!(last.get("rules").is_none(), "{last}");

    // A reason, a ceiling's own name or any other text of the files reaches nothing that stays.
    for kept in [
        &fixture.trace,
        &fixture.db,
        &fixture.db.with_extension("sqlite3-wal"),
    ] {
        let bytes = fs::read(kept).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(PRIVATE_MARKER), "{}", kept.display());
    }
    let policy = fs::read_to_string(&fixture.policy).unwrap();
    assert!(!policy.contains(PRIVATE_MARKER));
}

/// The event of ADE-549: a project that the policy pauses looked like any other, and the person
/// waited for agents that do not start.
#[test]
fn a_pause_of_the_policy_is_on_the_project_and_its_change_is_told() {
    let mut fixture = Fixture::new();
    let project = fixture.project_id.clone();
    let work = fixture.work.as_str().unwrap().to_owned();
    let mut screen = fixture.core.connect();
    fixture.core.greet(&mut *screen);
    let subscribe = json!({"topics":["projects"], "snapshot":true});
    let shown = fixture
        .core
        .request(&mut *screen, 2, "events.subscribe", subscribe.clone());
    let first = &shown["result"]["snapshot"]["projects"][0];
    assert_eq!(first["id"], project.as_str(), "{shown}");
    assert!(first.get("paused").is_none(), "{shown}");
    let listed = |fixture: &mut Fixture| {
        let list = fixture.request("project.list", json!({}));
        assert_eq!(list["result"]["projects"][0]["id"], project.as_str());
        list["result"]["projects"][0].get("paused").cloned()
    };
    let mut told = |fixture: &Fixture| {
        let event = fixture.core.read(&mut *screen);
        assert_eq!(event["name"], "project.updated", "{event}");
        assert_eq!(event["data"]["project"]["id"], project.as_str(), "{event}");
        event["data"]["project"].get("paused").cloned()
    };
    assert_eq!(listed(&mut fixture), None);

    fixture.replace_policy(|policy| policy["projects"][&project] = json!({"paused":true}));
    assert_eq!(told(&fixture), Some(json!(true)));
    assert_eq!(listed(&mut fixture), Some(json!(true)));

    // Another rule tells nothing: the next event is that of the pause that ends.
    fixture.replace_policy(|policy| policy["account_rules"][&work] = json!({"burst_max":3}));
    assert_eq!(listed(&mut fixture), Some(json!(true)));
    fixture.replace_policy(|policy| policy["projects"][&project] = json!({"paused":false}));
    assert_eq!(told(&fixture), None);
    assert_eq!(listed(&mut fixture), None);

    // The router's pause, taken over with its files.
    let pause = format!("project_pause:{project}");
    let taken = fixture.rules(&router_rules(), &json!({}), &take(&[pause.as_str()]));
    assert_eq!(
        fixture.confirm(&taken)["rules"],
        json!({"count":1, "state":"saved"})
    );
    assert_eq!(told(&fixture), Some(json!(true)));
    let mut late = fixture.core.connect();
    fixture.core.greet(&mut *late);
    let shown = fixture
        .core
        .request(&mut *late, 2, "events.subscribe", subscribe);
    assert_eq!(shown["result"]["snapshot"]["projects"][0]["paused"], true);

    // A file that cannot be read shows no pause.
    fixture.save_policy(b"{");
    assert_eq!(listed(&mut fixture), None);
}

#[test]
fn a_rule_that_is_kept_leaves_the_policy_file_byte_for_byte() {
    let mut fixture = Fixture::new();
    let own = own_policy(Effort::High);
    fixture.save_policy(&own);
    let keep = json!([{"id":"fable", "take":false}, {"id":"effort", "take":false},
        {"id":"no-such-rule", "take":true}]);
    let shown = fixture.rules(&router_rules(), &json!({"reservePct":20}), &keep);
    assert_eq!(shown["rules"]["creates_file"], false, "{shown}");
    let done = fixture.confirm(&shown);
    assert_eq!(done["roles"], 1, "{done}");
    assert!(done.get("rules").is_none(), "{done}");
    assert_eq!(fs::read(&fixture.policy).unwrap(), own);
}

/// The policy may name only accounts the store has, and a wrong name stops every routed start.
#[test]
fn a_rule_of_an_account_the_import_adds_is_written_after_the_account() {
    let mut fixture = Fixture::new();
    let home = fixture.root.path().join("second");
    fs::create_dir(&home).unwrap();
    let account = json!({"id":"second", "codexHome":home, "reservePct":10});
    let rules = json!({"projects":[]});
    let answers = take(&["account_reserve:second"]);
    let shown = fixture.rules(&rules, &account, &answers);
    assert_eq!(shown["accounts"][0]["disposition"], "new", "{shown}");
    assert_eq!(fixture.confirm(&shown)["rules"]["state"], "saved");
    let saved = fixture.saved_policy();
    let (id, rule) = saved.account_rules.iter().next().unwrap();
    assert_ne!(Some(id.as_str()), fixture.work.as_str());
    assert_eq!(rule.reserve_pct, 10);
    let read = fixture.rules(&rules, &account, &json!([]));
    assert!(read.get("rules").is_none(), "{read}");
}

#[test]
fn a_rule_the_policy_cannot_hold_is_named_and_not_written() {
    let mut fixture = Fixture::new();
    let rules = json!({"burstMax":0, "projects":[]});
    let shown = fixture.rules(&rules, &json!({}), &take(&["burst"]));
    assert_eq!(
        shown["rules"]["rows"],
        json!([{"id":"burst", "rule":"burst", "current":[8], "router":null}]),
        "{shown}"
    );
    assert!(fixture.confirm(&shown).get("rules").is_none());
    assert!(!fixture.policy.exists());

    // The router refuses a word that is no effort level, so its rule is not guessed here.
    let rules = json!({"ownerPolicy":{"maxEffort":PRIVATE_MARKER}, "projects":[]});
    let shown = fixture.rules(&rules, &json!({}), &json!([]));
    assert!(shown.get("rules").is_none(), "{shown}");
    assert_eq!(
        shown["without_effect"],
        json!(["accounts.json/ownerPolicy/maxEffort"])
    );
}

#[test]
fn a_damaged_policy_file_takes_no_rule() {
    let mut fixture = Fixture::new();
    fixture.save_policy(b"{");
    let shown = fixture.rules(&router_rules(), &json!({}), &take(&["fable"]));
    assert_eq!(
        shown["rules"],
        json!({"damaged":true, "creates_file":false, "rows":[]}),
        "{shown}"
    );
    assert_eq!(fs::read(&fixture.policy).unwrap(), b"{");
}

/// The disk is full or the folder is closed: the new file is written first, so nothing is saved.
#[test]
fn a_policy_file_that_cannot_be_written_stops_the_whole_import() {
    let mut fixture = Fixture::new();
    let shown = fixture.rules(&router_rules(), &json!({}), &take(&["fable"]));
    fixture.on_stage(|_| {
        Err(PlatformError::Io {
            op: "write a file",
            source: std::io::Error::other("full"),
        })
    });
    let id = json!({"preview_id":shown["preview_id"]});
    let refused = fixture.request("account.import.confirm", id);
    assert_eq!(
        refused["error"]["details"],
        json!({"reason":"rules_not_written"}),
        "{refused}"
    );
    assert_eq!(fixture.written(), (0, 0, vec![]));

    let done = fixture.confirm(&shown);
    assert_eq!(done["rules"]["state"], "saved", "{done}");
    assert_eq!(fixture.written(), (1, 1, vec!["pick-policy.json".into()]));
}

/// The release's tables are not stored with a rule, so the models of the next one arrive.
#[test]
fn the_policy_file_holds_only_the_taken_rules() {
    let mut fixture = Fixture::new();
    let project = fixture.project_id.clone();
    let pause = format!("project_pause:{project}");
    let answers = take(&["fable", &pause]);
    let shown = fixture.rules(&router_rules(), &json!({}), &answers);
    assert_eq!(fixture.confirm(&shown)["rules"]["state"], "saved");
    let file: Value = serde_json::from_slice(&fs::read(&fixture.policy).unwrap()).unwrap();
    assert_eq!(
        file,
        json!({"version":2, "owner":{"allow_fable":true}, "projects":{project:{"paused":true}}})
    );
}

/// The one gap between the two writes: the store has committed and the file is not in place.
#[test]
fn the_same_confirmation_writes_the_rules_that_were_left_out() {
    let mut fixture = Fixture::new();
    let own = own_policy(Effort::Low);
    fixture.save_policy(&own);
    let shown = fixture.rules(&router_rules(), &json!({}), &take(&["fable"]));
    let taken = fixture.root.path().join("taken");
    for _ in 0..2 {
        let to = taken.clone();
        fixture.on_stage(move |file| {
            fs::rename(file, to).unwrap();
            Ok(())
        });
        let done = fixture.confirm(&shown);
        assert_eq!(done["roles"], 1, "{done}");
        // An edited policy would be `changed`, and the new file was whole: the rename failed.
        assert_eq!(done["rules"], json!({"count":1, "state":"not_saved"}));
        let whole = ActivePolicy::parse(&fs::read(&taken).unwrap()).unwrap();
        assert!(whole.owner.allow_fable);
        fs::remove_file(&taken).unwrap();
        assert_eq!(fs::read(&fixture.policy).unwrap(), own);
    }
    assert_eq!(fixture.written().0, 1);
    for _ in 0..2 {
        assert_eq!(fixture.confirm(&shown)["rules"]["state"], "saved");
        let saved = fixture.saved_policy();
        assert!(saved.owner.allow_fable);
        assert_eq!(saved.owner.effort_ceiling, Effort::Low);
    }
    assert_eq!(fixture.written(), (1, 1, vec!["pick-policy.json".into()]));
}

#[test]
fn a_policy_file_edited_meanwhile_keeps_its_bytes() {
    let mut fixture = Fixture::new();
    let shown = fixture.rules(&router_rules(), &json!({}), &take(&["fable"]));
    let own = own_policy(Effort::Low);
    fixture.save_policy(&own);
    let id = json!({"preview_id":shown["preview_id"]});
    let refused = fixture.request("account.import.confirm", id);
    assert_eq!(
        refused["error"]["details"]["reason"], "destination_changed",
        "{refused}"
    );
    assert_eq!(fs::read(&fixture.policy).unwrap(), own);

    let shown = fixture.rules(&router_rules(), &json!({}), &take(&["fable"]));
    let edited = own_policy(Effort::Medium);
    let (target, bytes) = (fixture.policy.clone(), edited.clone());
    fixture.on_stage(move |_| {
        fs::write(target, bytes).unwrap();
        Ok(())
    });
    let done = fixture.confirm(&shown);
    assert_eq!(done["roles"], 1, "{done}");
    assert_eq!(done["rules"]["state"], "changed", "{done}");
    assert_eq!(fs::read(&fixture.policy).unwrap(), edited);

    // Without the preview there is nothing to write again; a new one compares the rules.
    let id = json!({"preview_id":shown["preview_id"]});
    fixture.request("account.import.cancel", id);
    assert_eq!(fixture.confirm(&shown)["rules"]["state"], "expired");
}

/// What the role's settings say about the reread: the switch, the state and the corrections.
fn reread(role: &Value) -> [Value; 3] {
    let control = &role["control"];
    let on = control.get("idle_compaction").unwrap_or(&json!(false));
    [
        on.clone(),
        control["restart_path"].clone(),
        control["corrections_path"].clone(),
    ]
}

/// The event of ADE-554: the moved lead compacted its context and went on without the team's
/// rules and corrections. What became of each file is shown before the confirmation.
#[test]
fn the_routers_read_list_becomes_the_files_a_role_rereads() {
    let mut fixture = Fixture::new();
    let (claude, _) = fixture.api_account();
    let project = fixture.project_id.clone();
    let files = fixture.write_files(&[
        "CORRECTIONS.md",
        "RESTART.md",
        "PLAN.md",
        "CLAUDE.md",
        "TEAM.md",
        "DECISIONS.md",
    ]);
    let outside = fixture.root.path().join("NOTES.md");
    fs::write(&outside, PRIVATE_MARKER).unwrap();
    let gone = fixture.project.join("GONE.md");
    let read = json!([files[2], files[0], {"path":files[1], "note":PRIVATE_MARKER}, files[3],
        outside, gone, files[0]]);
    let rules = json!({"rules":[{"path":files[4], "headings":["## Rules"]}],
        "decisions":files[5]});
    let role = json!([{"key":"pm", "account":claude}]);
    let shown = fixture.rereads(&read, &rules, &json!({"roles":role}));
    assert_eq!(shown["ready"], true, "{shown}");
    assert_eq!(
        shown["roles"][0]["reread"],
        json!({"status":"enabled", "client":"claude_code",
        "files":["PLAN.md", "CORRECTIONS.md", "RESTART.md"],
        "corrections":"CORRECTIONS.md", "restart":"RESTART.md",
        "refused":[
            {"file":files[3], "reason":"native"},
            {"file":outside, "reason":"outside"},
            {"file":gone, "reason":"missing"},
        ]}),
        "{shown}"
    );
    assert_eq!(
        shown["rereads"],
        json!([{"project_id":project, "name":"Fixture", "current_rules":[], "rules":["TEAM.md"],
            "current_decisions":null, "decisions":"DECISIONS.md", "differs":true,
            "refused":[]}])
    );
    let left_out = shown["not_imported"].as_array().unwrap();
    assert!(left_out.contains(&json!("compact.json/projects[]/rules[]/headings")));
    assert!(!left_out.contains(&json!("compact.json/projects[]/rules")));

    // The project's files are for all its roles, so they wait for the owner's own answer.
    assert_eq!(fixture.confirm(&shown)["roles"], 1);
    let enabled = [json!(true), json!("RESTART.md"), json!("CORRECTIONS.md")];
    assert_eq!(reread(&fixture.role()), enabled);
    assert_eq!(fixture.project_files(), None);

    let choices = json!({"roles":role, "rereads":[{"id":project, "take":true}]});
    let taken = fixture.rereads(&read, &rules, &choices);
    assert_eq!(taken["roles"][0]["reread"]["status"], "kept", "{taken}");
    assert_eq!(
        fixture.confirm(&taken),
        json!({"accounts":0, "pins":1, "roles":0})
    );
    let saved = (
        json!(["TEAM.md"]).to_string(),
        Some("DECISIONS.md".to_owned()),
    );
    assert_eq!(fixture.project_files(), Some(saved));
    let again = fixture.rereads(&read, &rules, &choices);
    assert!(again.get("rereads").is_none(), "{again}");
    assert_eq!(again["roles"][0]["disposition"], "unchanged");

    for kept in [
        &fixture.trace,
        &fixture.db,
        &fixture.db.with_extension("sqlite3-wal"),
    ] {
        let bytes = fs::read(kept).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(PRIVATE_MARKER), "{}", kept.display());
    }
    let trace = fs::read_to_string(&fixture.trace).unwrap();
    assert!(!trace.contains("CORRECTIONS.md"));
}

#[test]
fn the_person_chooses_which_two_files_a_role_rereads() {
    let mut fixture = Fixture::new();
    let (claude, _) = fixture.api_account();
    let files = fixture.write_files(&["CORRECTIONS.md", "lead-session-state.md", "PLAN.md"]);
    let none = json!({});
    let mut preview = |choice: Value| {
        let mut role = json!({"key":"pm", "account":claude});
        merge(&mut role, &choice);
        let shown = fixture.rereads(&json!(files), &none, &json!({"roles":[role]}));
        assert_eq!(shown["ready"], true, "{shown}");
        (shown["roles"][0]["reread"].clone(), shown)
    };
    let (proposed, _) = preview(json!({}));
    assert_eq!(proposed["restart"], "lead-session-state.md");

    // A name that is not in the list is no answer.
    let (open, _) = preview(json!({"reread":{"corrections":"PLAN.md", "restart":"../other.md"}}));
    assert_eq!(open["status"], "incomplete", "{open}");
    assert_eq!(open["corrections"], "PLAN.md");
    assert_eq!(open["restart"], Value::Null);

    let (_, one) = preview(json!({"reread":{"corrections":"PLAN.md", "restart":null}}));
    fixture.confirm(&one);
    let half = [json!(false), Value::Null, json!("PLAN.md")];
    assert_eq!(reread(&fixture.role()), half);

    // The rest of the role is as in the file, and it gets the second file alone.
    let role = json!([{"key":"pm", "account":claude}]);
    let second = fixture.rereads(&json!(files), &none, &json!({"roles":role}));
    assert_eq!(second["roles"][0]["disposition"], "reuse", "{second}");
    assert_eq!(fixture.confirm(&second)["roles"], 1);
    let both = [
        json!(true),
        json!("lead-session-state.md"),
        json!("PLAN.md"),
    ];
    assert_eq!(reread(&fixture.role()), both);

    // A switch the owner turned off in ADE stays off.
    let id = fixture.role()["id"].clone();
    let off = fixture.request(
        "role.set_control",
        json!({"role_id":id, "idle_compaction":false}),
    );
    assert_eq!(off["ok"], true, "{off}");
    let kept = fixture.rereads(&json!(files), &none, &json!({"roles":role}));
    assert_eq!(kept["roles"][0]["reread"]["status"], "kept", "{kept}");
    assert_eq!(fixture.confirm(&kept)["roles"], 0);
    assert_eq!(reread(&fixture.role())[0], false);
}

/// Only Claude Code brings files back, and only to a standing role (control.md 7.4).
#[test]
fn a_role_that_gets_no_files_back_is_named_and_left_alone() {
    let mut fixture = Fixture::new();
    let (claude, _) = fixture.api_account();
    let work = fixture.work.clone();
    let files = fixture.write_files(&["CORRECTIONS.md", "RESTART.md"]);
    let mut preview = |role: Value| {
        let shown = fixture.rereads(&json!(files), &json!({}), &json!({"roles":[role]}));
        assert_eq!(shown["ready"], true, "{shown}");
        shown
    };
    let codex = preview(json!({"key":"pm", "account":work}));
    let status = &codex["roles"][0]["reread"]["status"];
    assert_eq!(status, "client_unavailable", "{codex}");
    let worker = preview(json!({"key":"design", "account":claude, "standing":false}));
    let status = &worker["roles"][0]["reread"]["status"];
    assert_eq!(status, "seat_unavailable", "{worker}");
    fixture.confirm(&worker);
    let none = [json!(false), Value::Null, Value::Null];
    assert_eq!(reread(&fixture.role()), none);
}

/// The router's designer and coordinator are standing roles there. As plain workers they would
/// stop after a returned task and lose their files after a compaction.
#[test]
fn a_role_of_the_router_becomes_a_standing_one_unless_the_person_says_no() {
    let mut fixture = Fixture::new();
    let (claude, _) = fixture.api_account();
    let files = fixture.write_files(&["CORRECTIONS.md", "RESTART.md"]);
    let none = json!({});
    let role = |key: &str, standing: Option<bool>| {
        let mut role = json!({"key":key, "account":claude});
        if let Some(standing) = standing {
            role["standing"] = json!(standing);
        }
        json!({"roles":[role]})
    };
    let pm = fixture.rereads(&json!(files), &none, &role("pm", None));
    assert!(pm["roles"][0].get("standing").is_none(), "{pm}");

    let left = fixture.rereads(&json!(files), &none, &role("design", Some(false)));
    assert_eq!(left["roles"][0]["standing"], false, "{left}");
    fixture.confirm(&left);
    assert!(fixture.role().get("standing").is_none());

    // The role is in ADE now, so silence changes nothing.
    let silent = fixture.rereads(&json!(files), &none, &role("design", None));
    assert_eq!(silent["roles"][0]["standing"], false, "{silent}");
    assert_eq!(silent["roles"][0]["disposition"], "unchanged");
    assert_eq!(fixture.confirm(&silent)["roles"], 0);
    assert!(fixture.role().get("standing").is_none());

    let taken = fixture.rereads(&json!(files), &none, &role("design", Some(true)));
    assert_eq!(taken["roles"][0]["reread"]["status"], "enabled", "{taken}");
    assert_eq!(fixture.confirm(&taken)["roles"], 1);
    let saved = fixture.role();
    let record = json!({"area":"design", "reason":"router"});
    assert_eq!(saved["standing"], record, "{saved}");
    assert_eq!(saved["control"]["set"], "worker");
    assert_eq!(reread(&saved)[0], true);

    let again = fixture.rereads(&json!(files), &none, &role("design", None));
    assert!(again["roles"][0].get("standing").is_none(), "{again}");
}

#[test]
fn a_new_role_of_the_router_stands_from_its_first_start() {
    let mut fixture = Fixture::new();
    let (claude, _) = fixture.api_account();
    let role = json!({"roles":[{"key":"talks", "account":claude}]});
    let shown = fixture.rereads(&json!([]), &json!({}), &role);
    assert_eq!(shown["roles"][0]["standing"], true, "{shown}");
    fixture.confirm(&shown);
    let saved = fixture.role();
    let record = json!({"area":"other", "reason":"router"});
    assert_eq!(saved["standing"], record, "{saved}");
}

#[test]
fn project_files_that_cannot_be_taken_are_named() {
    let mut fixture = Fixture::new();
    let project = fixture.project_id.clone();
    let files = fixture.write_files(&["TEAM.md", "log.jsonl"]);
    let take = json!({"roles":[{"skip":true}], "rereads":[{"id":project, "take":true}]});
    let rules = json!({"rules":[{"path":files[0], "headings":["## Rules"]}],
        "decisions":files[1]});
    let shown = fixture.rereads(&json!([]), &rules, &take);
    let row = &shown["rereads"][0];
    assert_eq!(row["decisions"], Value::Null, "{shown}");
    assert_eq!(
        row["refused"],
        json!([{"file":files[1], "reason":"not_markdown"}])
    );
    fixture.confirm(&shown);
    let saved = (json!(["TEAM.md"]).to_string(), None);
    assert_eq!(fixture.project_files(), Some(saved.clone()));

    // The names alone would fill what a role gets.
    let names: Vec<_> = (0..40).map(|n| format!("RULE-{n}.md")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let many: Vec<_> = fixture
        .write_files(&names)
        .into_iter()
        .map(|file| json!({"path":file, "headings":["## Rules"]}))
        .collect();
    let shown = fixture.rereads(&json!([]), &json!({"rules":many}), &take);
    let limit = shown["rereads"][0]["limit"].as_u64().unwrap();
    assert!((1..40).contains(&limit), "{shown}");
    fixture.confirm(&shown);
    assert_eq!(fixture.project_files(), Some(saved));
}

#[test]
fn account_import_prunes_the_source_of_a_replaced_project_rule() {
    let mut fixture = Fixture::new();
    let project = fixture.project_id.clone();
    let files = fixture.write_files(&["TEAM.md", "IMPORTED-RULE.md"]);
    let mut stream = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts", "control", "project_memory_discovery"]);
    fixture.core.write(&mut *stream, &greeting);
    let welcome = fixture.core.read(&mut *stream);
    assert_eq!(welcome["t"], "welcome");
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("project_memory_discovery"))
    );
    let confirmed = fixture.core.request(
        &mut *stream,
        2,
        "project.memory_confirm",
        json!({"scope": {"project_id": project}, "paths": ["TEAM.md"]}),
    );
    assert_eq!(confirmed["ok"], true, "{confirmed}");
    let db = Connection::open(&fixture.db).unwrap();
    let source_count = || {
        db.query_row(
            "SELECT count(*) FROM project_memory_sources WHERE project_id = ?1 AND role_id IS NULL",
            [&project],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(source_count(), 1);

    let take = json!({"roles": [{"skip": true}], "rereads": [{"id": project, "take": true}]});
    let rules = json!({"rules": [{"path": files[1]}]});
    let shown = fixture.rereads(&json!([]), &rules, &take);
    assert_eq!(shown["ready"], true, "{shown}");
    assert_eq!(shown["rereads"][0]["current_rules"], json!(["TEAM.md"]));
    assert_eq!(shown["rereads"][0]["rules"], json!(["IMPORTED-RULE.md"]));
    assert_eq!(fixture.confirm(&shown)["pins"], 1);
    assert_eq!(
        fixture.project_files(),
        Some((json!(["IMPORTED-RULE.md"]).to_string(), None))
    );
    assert_eq!(source_count(), 0);
}
