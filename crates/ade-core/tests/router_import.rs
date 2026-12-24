//! C1 runs the ordinary local peer IPC against synthetic source files and an isolated store.
#[allow(dead_code)]
mod service_helpers;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use ade_platform::{
    IpcStream,
    fake::{self, FakeConfig, FakeHandle},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use uuid::Uuid;

const PRIVATE_MARKER: &str = "synthetic-private-marker";
const FIRST_SESSION: &str = "fixture-vendor-session-full-001";

struct Fixture {
    core: Core,
    machine: FakeHandle,
    control: Box<dyn IpcStream>,
    _root: tempfile::TempDir,
    db: PathBuf,
    accounts: PathBuf,
    compact: PathBuf,
    project: PathBuf,
    project_id: String,
    trace: PathBuf,
    read_path: PathBuf,
    home: PathBuf,
    invocations: Arc<AtomicUsize>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let (mut platform, machine) = fake::platform(FakeConfig::new(dir)).unwrap();
        let client = machine.another_instance();
        let project = dir.join("project");
        let home = dir.join("codex-home");
        let read_path = dir.join("never-open-role-document");
        let trace = dir.join("trace");
        for path in [&project, &project.join(".git"), &home] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(&read_path, PRIVATE_MARKER).unwrap();
        fs::write(home.join("auth.json"), PRIVATE_MARKER).unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let invocations = Arc::new(AtomicUsize::new(0));
        for name in ["codex", "claude", "qwen", "agy", "never-run-source-command"] {
            let program = bin.join(name);
            fs::write(&program, "").unwrap();
            let count = invocations.clone();
            machine.register_program(
                program,
                Arc::new(move |_, _| {
                    count.fetch_add(1, Ordering::SeqCst);
                }),
            );
        }
        platform.trace = fake::file_trace(Box::new(fs::File::create(&trace).unwrap()))
            .unwrap()
            .into();
        let db = platform.paths.dirs().state.join("ade.sqlite3");
        let project_id = Uuid::now_v7().to_string();
        let canonical = platform.paths.canonicalize(&project).unwrap();
        let common = platform.paths.canonicalize(&project.join(".git")).unwrap();
        let project_file_id = platform.paths.file_id(canonical.as_path()).unwrap();
        let common_file_id = platform.paths.file_id(common.as_path()).unwrap();
        let core = Core::start(platform, client);
        let mut control = Self::connect(&core);
        assert_eq!(
            core.wait_initialized(control.as_mut())["result"]["core"]["state"],
            "ready"
        );
        let database = Connection::open(&db).unwrap();
        database.execute(
            "INSERT INTO projects
            (id, key, name, path, canonical_path, file_id, common_dir, common_dir_file_id, state, added_at, updated_at)
            VALUES (?1, 'fixture', 'Fixture', ?2, ?3, ?4, ?5, ?6, 'ok', 1, 1)",
            params![project_id, lossy(&project), canonical.as_str(), project_file_id.as_str(), common.as_str(), common_file_id.as_str()],
        ).unwrap();
        let accounts = dir.join("accounts.json");
        let compact = dir.join("compact.json");
        let mut fixture = Self {
            core,
            machine,
            control,
            _root: root,
            db,
            accounts,
            compact,
            project,
            project_id,
            trace,
            read_path,
            home,
            invocations,
        };
        fixture.write_sources();
        fixture
    }

    fn connect(core: &Core) -> Box<dyn IpcStream> {
        let mut stream = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents", "accounts", "create_project", "control"]);
        core.write(stream.as_mut(), &greeting);
        assert_eq!(core.read(stream.as_mut())["t"], "welcome");
        stream
    }

    fn write_sources(&mut self) {
        fs::write(&self.accounts, json!({
            "claudeReserve": false,
            "alertCommand": ["never-run-source-command"],
            "codexBin": self.home.join("auth.json"),
            "wtClean": {"otherTeams": false},
            "randomLane": {"enabled": false, "weights": {"codex": 1}},
            "newWorkerRoomPct": 2,
            "limits": {
                "journalBytes": 67108864, "journalRows": 1000000,
                "archiveManifestBytes": 4194304, "etaSnapshotBytes": 2097152,
                "limitsSummaryBytes": 262144, "waitReportBytes": 4194304,
                "waitReportLineChars": 2000, "failoverScanBytes": 33554432,
                "failoverLineBytes": 4194304, "failoverRanScanBytes": 268435456,
                "failoverRanLineChars": 16777216, "failoverPrecloseBytes": 1048576,
                "failoverStopTailBytes": 524288, "citeReportBytes": 1048576,
                "mergeGuardFlagBytes": 1048576, "taskFileBytes": 1048576,
                "taskIssuesBytes": 16777216, "ownerStateBytes": 1048576,
                "digestLineBytes": 1048576, "unitMemory": {"model-route-eta.service": "4G"}
            },
            "accounts": [
                {"id":"work","client":"codex","codexHome":self.home,"reservePct":5.5,
                 "weeklyUnits":20,"hours":{"from":"08:00","to":"20:00","utcOffset":"+07:00"},
                 "owner":PRIVATE_MARKER,"note":PRIVATE_MARKER,"credits":{"note":PRIVATE_MARKER}},
                {"id":"metered","client":"openai-api","api":{"keyFile":self.home.join("auth.json"),"paused":false}},
                {"id":"missing","client":"claude","configDir":self.home.join("missing-home")}
            ],
            "projects":[{"root":self.project,"name":"Fixture","accounts":["metered","work","absent","missing"]}]
        }).to_string()).unwrap();
        fs::write(&self.compact, json!({
            "projects":[{"root":self.project,"decisions":false}],
            "sessions":[
                {"role":"Fixture PM seat","project":self.project,"sessionId":FIRST_SESSION,
                 "read":[self.read_path,{"path":self.home.join("absent-document"),"note":PRIVATE_MARKER}],
                 "language":"en","effort":"high"},
                {"role":"Lead Fixture","project":self.project,"sessionId":"fixture-vendor-session-full-002"},
                {"role":"Fixture Design","sessionId":"fixture-vendor-session-full-003"}
            ],
        }).to_string()).unwrap();
    }

    fn args(&self) -> Value {
        json!({"accounts_path":self.accounts,"compact_path":self.compact})
    }

    fn choices(&self) -> Value {
        let mut args = self.args();
        args["choices"] = json!({
            "holds_reviewed": true,
            "accounts":[{"kind":"subscription","overage":"none","ceiling":94,"reviewed":true},{},{"skip":true}],
            "pins":[{"apply":true,"reduced":true,"share":60}],
            "roles":[{"key":"pm","account":"source:0"},{"key":"lead","account":"source:0"},
                {"project_id":self.project_id,"key":"fixture-design","account":"source:0"}],
        });
        args
    }

    fn request(&mut self, op: &str, args: Value) -> Value {
        self.core.request(self.control.as_mut(), 2, op, args)
    }

    fn preview(&mut self, args: Value) -> Value {
        let reply = self.request("account.import.preview", args);
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(!reply.to_string().contains(PRIVATE_MARKER));
        reply["result"].clone()
    }

    fn confirm(&mut self, preview: &Value) -> Value {
        self.request(
            "account.import.confirm",
            json!({"preview_id":preview["preview_id"]}),
        )
    }

    fn role(&mut self, key: &str) -> Value {
        let roles = self.request("role.list", json!({"project_id":self.project_id}));
        let rows = roles["result"]["roles"].as_array().unwrap();
        rows.iter().find(|row| row["key"] == key).unwrap().clone()
    }

    /// Give the source's first sessions these languages, `null` for a value of null.
    fn languages(&self, languages: &[&Value]) {
        let mut source: Value = serde_json::from_slice(&fs::read(&self.compact).unwrap()).unwrap();
        for (session, language) in source["sessions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .zip(languages)
        {
            session["language"] = (*language).clone();
        }
        fs::write(&self.compact, source.to_string()).unwrap();
    }

    fn database(&self) -> Connection {
        Connection::open(&self.db).unwrap()
    }

    fn counts(&self) -> (u32, u32, u32, u32, u32) {
        self.database()
            .query_row(
                "SELECT (SELECT count(*) FROM accounts), (SELECT count(*) FROM project_accounts),
                    (SELECT count(*) FROM roles), (SELECT count(*) FROM account_import_roles),
                    (SELECT count(*) FROM account_import_receipts)",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap()
    }

    fn timestamps(&self) -> String {
        self.database().query_row(
            "SELECT (SELECT group_concat(id || ':' || created_at || ':' || updated_at) FROM accounts)
             || (SELECT group_concat(id || ':' || created_at || ':' || updated_at) FROM roles)",
            [], |row| row.get(0),
        ).unwrap()
    }
}

fn mark_unused_paths(fixture: &Fixture) -> Vec<(PathBuf, std::time::SystemTime)> {
    use std::time::{Duration, UNIX_EPOCH};
    let old = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    [fixture.read_path.clone(), fixture.home.join("auth.json")]
        .into_iter()
        .map(|path| {
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(fs::FileTimes::new().set_accessed(old))
                .unwrap();
            let marked = fs::metadata(&path).unwrap().accessed().unwrap();
            (path, marked)
        })
        .collect()
}

fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn previews_and_commits_confirmed_choices_once() {
    let mut fixture = Fixture::new();
    let unused_inputs = mark_unused_paths(&fixture);
    let initial = fixture.preview(fixture.args());
    assert_eq!(initial["ready"], false);
    assert_eq!(
        initial["not_imported"],
        json!([
            "accounts.json/accounts[]/api",
            "accounts.json/accounts[]/credits",
            "accounts.json/accounts[]/hours",
            "accounts.json/accounts[]/note",
            "accounts.json/accounts[]/owner",
            "accounts.json/accounts[]/weeklyUnits",
            "accounts.json/alertCommand",
            "accounts.json/codexBin",
            "accounts.json/limits",
            "accounts.json/newWorkerRoomPct",
            "accounts.json/randomLane",
            "accounts.json/wtClean",
            "compact.json/projects[]/decisions",
            "compact.json/sessions[]/read[]/note",
        ])
    );
    assert!(!initial.to_string().contains("auth.json"));
    assert_eq!(initial["accounts"][1]["disposition"], "deferred");
    assert_eq!(initial["accounts"][2]["issue"], "home_unavailable");
    assert_eq!(initial["roles"][0]["session_id"], FIRST_SESSION);
    assert_eq!(initial["roles"][0]["seat"], "pm");
    assert_eq!(initial["roles"][1]["seat"], "lead");
    assert_eq!(fixture.counts(), (0, 0, 0, 0, 0));
    assert_eq!(
        fixture.confirm(&initial)["error"]["details"]["reason"],
        "choices_required"
    );
    assert_eq!(
        fixture.request(
            "account.import.cancel",
            json!({"preview_id":initial["preview_id"]})
        )["ok"],
        true
    );
    assert_eq!(
        fixture.confirm(&initial)["error"]["details"]["reason"],
        "preview_expired"
    );
    let plan = fixture.preview(fixture.choices());
    assert_eq!(plan["ready"], true, "{plan}");
    assert_eq!(plan["accounts"][0]["is_default"], true);
    assert_eq!(plan["pins"][0]["reduced"], json!(["work"]));
    assert_eq!(plan["pins"][0]["share"], 60);
    assert_eq!(fixture.counts(), (0, 0, 0, 0, 0));

    let mut second = Fixture::connect(&fixture.core);
    let request = json!({"t":"req","id":3,"op":"account.import.confirm",
                        "args":{"preview_id":plan["preview_id"]}});
    fixture.core.write(second.as_mut(), &request);
    let first = fixture.confirm(&plan);
    let parallel = fixture.core.read(second.as_mut());
    let pm = fixture.role("pm");
    let permissions = ["pm", "lead", "fixture-design"].map(|key| {
        let role = fixture.role(key);
        json!({"role_id":role["id"],"title":role["title"],"permission":"default"})
    });
    assert_eq!(
        first["result"],
        json!({"accounts":1,"pins":1,"roles":3,
               "languages":[{"role_id":pm["id"],"title":pm["title"],"answer_language":"en"}],
               "permissions":permissions}),
        "{first}"
    );
    assert_eq!(parallel["result"], first["result"]);
    assert_eq!(fixture.counts(), (1, 1, 3, 3, 1));

    let roles = fixture.request("role.list", json!({"project_id":fixture.project_id}));
    assert!(!roles.to_string().contains(FIRST_SESSION));
    assert!(!roles.to_string().contains("never-open-role-document"));
    let rows = roles["result"]["roles"].as_array().unwrap();
    for (key, set) in [("pm", "pm"), ("lead", "lead"), ("fixture-design", "worker")] {
        let row = rows.iter().find(|row| row["key"] == key).unwrap();
        assert_eq!(row["control"]["set"], set);
        assert_eq!(row["state"], "never_started");
        assert_eq!(row["session"], Value::Null);
    }

    let timestamps = fixture.timestamps();
    let again = fixture.preview(fixture.choices());
    assert_eq!(again["ready"], true, "{again}");
    assert_eq!(again["accounts"][0]["disposition"], "reuse");
    assert_eq!(
        fixture.confirm(&again)["result"],
        json!({"accounts":0,"pins":0,"roles":0})
    );
    assert_eq!(fixture.counts(), (1, 1, 3, 3, 1));
    assert_eq!(fixture.timestamps(), timestamps);
    assert_eq!(fixture.invocations.load(Ordering::SeqCst), 0);
    for (path, marked) in unused_inputs {
        assert_eq!(fs::metadata(path).unwrap().accessed().unwrap(), marked);
    }

    let _ = fixture.core.stop(fixture.control.as_mut());
    fixture.core = Core::start(
        fixture.machine.another_instance(),
        fixture.machine.another_instance(),
    );
    fixture.control = Fixture::connect(&fixture.core);
    fixture.core.wait_initialized(fixture.control.as_mut());
    assert_eq!(fixture.confirm(&plan)["result"], first["result"]);
    assert_eq!(fixture.counts(), (1, 1, 3, 3, 1));
    let stored: (String, String, String) = fixture.database().query_row(
        "SELECT session_id, language, read_paths FROM account_import_roles WHERE session_id = ?1",
        [FIRST_SESSION], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(stored.0, FIRST_SESSION);
    assert_eq!(stored.1, "en");
    assert_eq!(
        serde_json::from_str::<Value>(&stored.2).unwrap(),
        json!([fixture.read_path, fixture.home.join("absent-document")])
    );
    assert!(
        !fs::read_to_string(&fixture.trace)
            .unwrap()
            .contains(PRIVATE_MARKER)
    );
}

#[test]
fn the_import_copies_a_language_it_knows_and_warns_about_another() {
    let mut fixture = Fixture::new();
    fixture.languages(&[&json!(" Russian "), &json!("English"), &json!("Klingon")]);
    let plan = fixture.preview(fixture.choices());
    assert_eq!(plan["ready"], true, "{plan}");
    let language = |plan: &Value, role: usize| plan["roles"][role]["language"].clone();
    let copied = |code: &str| json!({"status":"copied","answer_language":code});
    assert_eq!(language(&plan, 0), copied("ru"));
    assert_eq!(language(&plan, 1), copied("en"));
    // The word itself stays in the file.
    assert_eq!(
        language(&plan, 2),
        json!({"status":"unknown","answer_language":null})
    );
    assert!(!plan.to_string().contains("Klingon"));

    let reply = fixture.confirm(&plan);
    let written: Vec<_> = reply["result"]["languages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["answer_language"].as_str().unwrap())
        .collect();
    assert_eq!(written, ["ru", "en"], "{reply}");
    assert_eq!(
        fixture.role("pm")["profile"],
        json!({"answer_language":"ru"})
    );
    assert_eq!(
        fixture.role("lead")["profile"],
        json!({"answer_language":"en"})
    );
    assert!(fixture.role("fixture-design").get("profile").is_none());
}

#[test]
fn every_spelling_of_the_two_languages_is_known() {
    let mut fixture = Fixture::new();
    for (word, code) in [
        ("ru", Some("ru")),
        ("RUSSIAN", Some("ru")),
        ("Русский", Some("ru")),
        ("en", Some("en")),
        ("english", Some("en")),
        ("de", None),
    ] {
        fixture.languages(&[&json!(word)]);
        let plan = fixture.preview(fixture.choices());
        assert_eq!(plan["ready"], true, "{word}");
        assert_eq!(
            plan["roles"][0]["language"]["answer_language"].as_str(),
            code,
            "{word}"
        );
    }
    // A role without the key, and one whose key is empty, have nothing to say.
    for nothing in [json!(null), json!("")] {
        fixture.languages(&[&nothing]);
        let plan = fixture.preview(fixture.choices());
        assert_eq!(plan["ready"], true, "{plan}");
        assert!(plan["roles"][0].get("language").is_none(), "{plan}");
    }
}

#[test]
fn another_import_fills_a_missing_language_and_keeps_a_set_one() {
    let mut fixture = Fixture::new();
    let plan = fixture.preview(fixture.choices());
    assert_eq!(fixture.confirm(&plan)["ok"], true);
    let lead = fixture.role("lead")["id"].clone();
    let set = json!({"role_id":lead,"answer_language":"ru"});
    assert_eq!(fixture.request("role.set_profile", set)["ok"], true);
    let design = fixture.role("fixture-design")["id"].clone();
    let clear = json!({"role_id":fixture.role("pm")["id"],"answer_language":null});
    assert_eq!(fixture.request("role.set_profile", clear)["ok"], true);

    fixture.languages(&[&json!("en"), &json!("en"), &json!("ru")]);
    let again = fixture.preview(fixture.choices());
    assert_eq!(again["ready"], true, "{again}");
    assert_eq!(
        again["roles"][1]["language"],
        json!({"status":"kept","answer_language":"ru"})
    );
    let reply = fixture.confirm(&again);
    let written = reply["result"]["languages"].as_array().unwrap();
    let ids: Vec<_> = written.iter().map(|row| row["role_id"].clone()).collect();
    assert_eq!(ids, [fixture.role("pm")["id"].clone(), design], "{reply}");
    assert_eq!(
        fixture.role("lead")["profile"],
        json!({"answer_language":"ru"})
    );
    // The same confirmation answers the same again.
    assert_eq!(fixture.confirm(&again)["result"], reply["result"]);
}

/// The file holds no permission: a new role works as its client does, and one that already has
/// full access keeps it, also when the import writes its language.
#[test]
fn the_import_names_the_permission_each_role_has() {
    let mut fixture = Fixture::new();
    let plan = fixture.preview(fixture.choices());
    let shown = |plan: &Value| -> Vec<Value> {
        let rows = plan["roles"].as_array().unwrap().iter();
        rows.map(|row| row["permission"].clone()).collect()
    };
    assert_eq!(shown(&plan), ["default", "default", "default"], "{plan}");
    let reply = fixture.confirm(&plan);
    let got = |reply: &Value| -> Vec<(Value, Value)> {
        let rows = reply["result"]["permissions"].as_array().unwrap().iter();
        rows.map(|row| (row["role_id"].clone(), row["permission"].clone()))
            .collect()
    };
    let ids = ["pm", "lead", "fixture-design"].map(|key| fixture.role(key)["id"].clone());
    let named = ids.clone().map(|id| (id, json!("default")));
    assert_eq!(got(&reply), named, "{reply}");

    let full = json!({"role_id":ids[1],"permission":"full"});
    assert_eq!(fixture.request("role.set_profile", full)["ok"], true);
    fixture.languages(&[&json!("en"), &json!("ru")]);
    let again = fixture.preview(fixture.choices());
    assert_eq!(shown(&again), ["default", "full", "default"], "{again}");
    let reply = fixture.confirm(&again);
    assert!(
        got(&reply).contains(&(ids[1].clone(), json!("full"))),
        "{reply}"
    );
    assert_eq!(
        fixture.role("lead")["profile"],
        json!({"answer_language":"ru","permission":"full"})
    );
}

/// Event: the source's own setup starts a session without prompts. Only the owner gives a role that
/// here, so the import leaves the source's words out, by name, and says what the role got.
#[test]
fn a_source_that_allows_a_role_more_still_gives_it_the_default() {
    let mut fixture = Fixture::new();
    let mut source: Value = serde_json::from_slice(&fs::read(&fixture.compact).unwrap()).unwrap();
    let words = [
        ("permission", json!("full")),
        ("permissionMode", json!("bypassPermissions")),
        ("args", json!(["--dangerously-skip-permissions"])),
    ];
    for session in source["sessions"].as_array_mut().unwrap() {
        for (key, value) in &words {
            session[*key] = value.clone();
        }
    }
    fs::write(&fixture.compact, source.to_string()).unwrap();

    let plan = fixture.preview(fixture.choices());
    assert_eq!(plan["ready"], true, "{plan}");
    let left_out = plan["not_imported"].as_array().unwrap();
    for (key, _) in &words {
        let name = json!(format!("compact.json/sessions[]/{key}"));
        assert!(left_out.contains(&name), "{plan}");
    }
    let rows = plan["roles"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["permission"] == "default"));

    let reply = fixture.confirm(&plan);
    let written = reply["result"]["permissions"].as_array().unwrap();
    assert_eq!(written.len(), 3, "{reply}");
    assert!(written.iter().all(|row| row["permission"] == "default"));
    for key in ["pm", "lead", "fixture-design"] {
        let role = fixture.role(key);
        assert!(role["profile"].get("permission").is_none(), "{role}");
    }
}

#[test]
fn a_word_the_import_does_not_know_shows_the_language_the_role_keeps() {
    let mut fixture = Fixture::new();
    let plan = fixture.preview(fixture.choices());
    assert_eq!(fixture.confirm(&plan)["ok"], true);
    let en = json!({"answer_language":"en"});
    assert_eq!(fixture.role("pm")["profile"], en);

    fixture.languages(&[&json!("Klingon"), &json!("Klingon")]);
    let again = fixture.preview(fixture.choices());
    assert_eq!(again["ready"], true, "{again}");
    let unknown = |kept: Value| json!({"status":"unknown","answer_language":kept});
    assert_eq!(again["roles"][0]["language"], unknown(json!("en")));
    assert_eq!(again["roles"][1]["language"], unknown(json!(null)));
    let reply = fixture.confirm(&again);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["result"].get("languages").is_none(), "{reply}");
    assert_eq!(fixture.role("pm")["profile"], en);
    assert!(fixture.role("lead").get("profile").is_none());
}

#[test]
fn an_opencode_role_keeps_its_language_or_takes_the_one_of_the_file() {
    let mut fixture = Fixture::new();
    let home = fixture._root.path().join("opencode-home");
    fs::create_dir(&home).unwrap();
    let paths = fixture.machine.another_instance().paths;
    let canonical = paths.canonicalize(&home).unwrap();
    let file_id = paths.file_id(canonical.as_path()).unwrap();
    let account = Uuid::now_v7().to_string();
    let role = Uuid::now_v7().to_string();
    let database = fixture.database();
    database
        .execute(
            "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical, home_file_id,
               home_location, home_origin, projection, sign_in, created_at, updated_at)
             VALUES (?1, 'open_code2', 'OpenCode', 'subscription', ?2, ?3, ?4,
               'elsewhere', 'adopted', 'none', '{\"state\":\"unknown\",\"source\":\"none\"}', 1, 1)",
            params![
                account,
                lossy(&home),
                canonical.as_str(),
                file_id.as_str()
            ],
        )
        .unwrap();
    database
        .execute(
            "INSERT INTO roles (id, project_id, key, title, client, state, seat, created_at, updated_at)
             VALUES (?1, ?2, 'pm', 'Existing PM', 'open_code2', 'never_started', 'pm', 1, 1)",
            params![role, fixture.project_id],
        )
        .unwrap();
    database
        .execute(
            "INSERT INTO role_profiles (role_id, answer_language) VALUES (?1, 'ru')",
            [&role],
        )
        .unwrap();

    fixture.languages(&[&json!("en"), &json!("en")]);
    let mut choices = fixture.choices();
    for index in [0, 1] {
        choices["choices"]["roles"][index]["account"] = json!(account);
    }
    let plan = fixture.preview(choices);
    assert_eq!(plan["ready"], true, "{plan}");
    let shown = |status: &str, language: &str| json!({"status":status,"answer_language":language});
    assert_eq!(plan["roles"][0]["language"], shown("kept", "ru"));
    assert_eq!(plan["roles"][1]["language"], shown("copied", "en"));
    let reply = fixture.confirm(&plan);
    assert_eq!(reply["ok"], true, "{reply}");
    let copied = reply["result"]["languages"].as_array().unwrap();
    assert_eq!(copied.len(), 1, "{reply}");
    assert_eq!(copied[0]["answer_language"], "en", "{reply}");
    for (key, language) in [("pm", "ru"), ("lead", "en")] {
        assert_eq!(
            fixture.role(key)["profile"],
            json!({"answer_language":language})
        );
    }
}

/// The value of the moment of the commit, not the one the owner read in the preview.
#[test]
fn a_role_the_import_creates_takes_the_setting_at_the_commit() {
    let mut fixture = Fixture::new();
    let home = fixture._root.path().join("opencode-home");
    fs::create_dir(&home).unwrap();
    let paths = fixture.machine.another_instance().paths;
    let canonical = paths.canonicalize(&home).unwrap();
    let file_id = paths.file_id(canonical.as_path()).unwrap();
    let account = Uuid::now_v7().to_string();
    fixture
        .database()
        .execute(
            "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical, home_file_id,
               home_location, home_origin, projection, sign_in, created_at, updated_at)
             VALUES (?1, 'open_code2', 'OpenCode', 'subscription', ?2, ?3, ?4,
               'elsewhere', 'adopted', 'none', '{\"state\":\"unknown\",\"source\":\"none\"}', 1, 1)",
            params![account, lossy(&home), canonical.as_str(), file_id.as_str()],
        )
        .unwrap();
    fixture.languages(&[&json!("en"), &json!("en")]);
    let mut choices = fixture.choices();
    choices["choices"]["roles"][1]["account"] = json!(account);
    let shown = |plan: &Value| -> Vec<Value> {
        let rows = plan["roles"].as_array().unwrap().iter();
        rows.map(|row| row["permission"].clone()).collect()
    };
    let plan = fixture.preview(choices.clone());
    assert_eq!(plan["ready"], true, "{plan}");
    assert_eq!(shown(&plan), ["default", "default", "default"], "{plan}");

    let full = json!({"id":"new_roles_permission","value":"full"});
    assert_eq!(fixture.request("settings.set", full)["ok"], true);
    // A preview made now shows the new value, for the role on OpenCode too.
    let fresh = fixture.preview(choices.clone());
    assert_eq!(shown(&fresh), ["full", "full", "full"], "{fresh}");
    let reply = fixture.confirm(&plan);
    assert_eq!(reply["ok"], true, "{reply}");
    let written = reply["result"]["permissions"].as_array().unwrap().iter();
    let got: Vec<_> = written.map(|row| row["permission"].clone()).collect();
    assert_eq!(got, ["full", "full", "full"], "{reply}");
    for key in ["pm", "lead"] {
        assert_eq!(
            fixture.role(key)["profile"],
            json!({"answer_language":"en","permission":"full"})
        );
    }

    // A role the import finds keeps its own value, whatever the setting is by then.
    let back = json!({"id":"new_roles_permission","value":"default"});
    assert_eq!(fixture.request("settings.set", back)["ok"], true);
    let again = fixture.preview(choices);
    assert_eq!(shown(&again), ["full", "full", "full"], "{again}");
}

#[test]
fn runtime_timestamps_do_not_invalidate_the_reviewed_import() {
    let mut fixture = Fixture::new();
    let initial = fixture.preview(fixture.choices());
    assert_eq!(fixture.confirm(&initial)["ok"], true);

    let mut choices = fixture.choices();
    choices["choices"]["accounts"][0]["ceiling"] = json!(93);
    let plan = fixture.preview(choices);
    assert_eq!(plan["ready"], true);
    fixture
        .database()
        .execute_batch(
            "UPDATE accounts SET updated_at = updated_at + 1;
             UPDATE roles SET updated_at = updated_at + 1;",
        )
        .unwrap();
    assert_eq!(
        fixture.confirm(&plan)["result"],
        json!({"accounts":1,"pins":0,"roles":0})
    );
}

#[test]
fn rejects_bad_profiles_and_stale_previews_and_rolls_back() {
    let mut fixture = Fixture::new();
    let initial = fs::read(&fixture.accounts).unwrap();
    for (source, reason) in [
        (
            format!(r#"{{"{PRIVATE_MARKER}":"{PRIVATE_MARKER}"}}"#),
            "required_field",
        ),
        (
            r#"{"version":2,"accounts":[]}"#.into(),
            "unsupported_version",
        ),
        (
            r#"{"accounts":[{"id":"one","id":"two","client":"codex"}]}"#.into(),
            "duplicate_key",
        ),
        (
            r#"{"accounts":[{"id":"one","client":"codex"},{"id":"one","client":"codex"}]}"#.into(),
            "empty_or_duplicate_id",
        ),
        (
            r#"{"limits":{"waitReportLineChars":1.5},"accounts":[{"id":"one","client":"codex"}]}"#
                .into(),
            "expected_safe_integer",
        ),
        (
            format!(
                r#"{{"accounts":[{{"id":"one","client":"codex","credits":{{"finishOnly":"{PRIVATE_MARKER}"}}}}]}}"#
            ),
            "expected_boolean",
        ),
        ("{".into(), "malformed_json"),
    ] {
        fs::write(&fixture.accounts, source).unwrap();
        let reply = fixture.request("account.import.preview", fixture.args());
        assert_eq!(reply["error"]["details"]["reason"], reason, "{reply}");
        assert!(!reply.to_string().contains(PRIVATE_MARKER));
    }
    let mut unknown: Value = serde_json::from_slice(&initial).unwrap();
    unknown["futureSetting"] = json!(PRIVATE_MARKER);
    fs::write(&fixture.accounts, unknown.to_string()).unwrap();
    let accepted = fixture.preview(fixture.choices());
    assert_eq!(accepted["ready"], true, "{accepted}");
    assert!(
        accepted["not_imported"]
            .as_array()
            .unwrap()
            .contains(&json!("accounts.json/futureSetting"))
    );
    assert!(
        !accepted["without_effect"]
            .to_string()
            .contains("futureSetting")
    );
    assert!(
        !fs::read_to_string(&fixture.trace)
            .unwrap()
            .contains(PRIVATE_MARKER)
    );
    fs::write(&fixture.accounts, &initial).unwrap();
    let plan = fixture.preview(fixture.choices());
    let mut changed = initial.clone();
    changed.push(b' ');
    fs::write(&fixture.accounts, changed).unwrap();
    assert_eq!(
        fixture.confirm(&plan)["error"]["details"]["reason"],
        "source_changed"
    );
    fs::write(&fixture.accounts, &initial).unwrap();

    let stale = fixture.preview(fixture.choices());
    let db = fixture.database();
    db.execute("UPDATE projects SET name = 'Renamed', updated_at = 2", [])
        .unwrap();
    assert_eq!(
        fixture.confirm(&stale)["error"]["details"]["reason"],
        "destination_changed"
    );
    let plan = fixture.preview(fixture.choices());
    db.execute_batch(
        "CREATE TRIGGER fixture_rollback BEFORE INSERT ON account_import_roles
         WHEN new.session_id = 'fixture-vendor-session-full-002'
         BEGIN SELECT RAISE(ABORT, 'fixture'); END;",
    )
    .unwrap();
    assert_eq!(fixture.confirm(&plan)["ok"], false);
    assert_eq!(fixture.counts(), (0, 0, 0, 0, 0));
    db.execute_batch("DROP TRIGGER fixture_rollback").unwrap();
    assert_eq!(fixture.confirm(&plan)["ok"], true);
    assert_eq!(fixture.counts(), (1, 1, 3, 3, 1));
}

#[test]
fn imports_the_documented_shape_and_names_what_it_leaves_out() {
    let mut fixture = Fixture::new();
    fs::write(
        &fixture.accounts,
        json!({
            "ownerPolicy": {"fable": false, "maxEffort": {"default": "high"}, "note": PRIVATE_MARKER},
            "burstMax": 6,
            "limits": {"journalBytes": 1048576},
            "wtClean": {"otherTeams": false},
            "claudeSwitchAtPct": 98,
            "claudeReserveStays": ["critical"],
            "newWorkerRoomPct": 2,
            "claudePointer": PRIVATE_MARKER,
            "alertRoutes": {"info": ["never-run-source-command"], "needs-pm": [PRIVATE_MARKER]},
            "accounts": [
                {"id": "work", "client": "codex", "codexHome": fixture.home,
                 "usageConfigDir": PRIVATE_MARKER, "credits": {"weeklyMax": 10},
                 "priceUsd": 200, "oneShot": false},
                {"id": "metered", "client": "openai-api", "api": {
                    "keyFile": PRIVATE_MARKER, "budgetUsd": 10, "cycleEnd": "", "paused": null,
                    "projectCaps": {PRIVATE_MARKER: 5},
                    "billing": {"keyFile": PRIVATE_MARKER, "grantUsd": 10}
                }}
            ],
            "projects": [
                {"root": fixture.project, "name": "Fixture", "accounts": ["work"], "overflow": "auto"},
                {"name": "*", "accounts": ["work"]}
            ]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        &fixture.compact,
        json!({
            "focus": PRIVATE_MARKER,
            "sessions": [{
                "role": "Fixture PM seat", "project": fixture.project, "sessionId": FIRST_SESSION,
                "client": "codex", "account": "work", "model": "fixture-model", "effort": "high",
                "read": [fixture.read_path]
            }],
            "projects": [{"root": fixture.project, "decisions": false, "workers": false}],
            "duty": {"workspace": PRIVATE_MARKER, "restoreWaitMin": 8, "notes": PRIVATE_MARKER,
                     "rolesWorkspaces": {PRIVATE_MARKER: PRIVATE_MARKER}},
            "watch": {"pmTell": true}
        })
        .to_string(),
    )
    .unwrap();
    let mut args = fixture.args();
    args["choices"] = json!({
        "holds_reviewed": true,
        "accounts": [{"kind": "subscription", "overage": "none", "reviewed": true}],
        "pins": [{"apply": true}],
        "roles": [{"key": "pm", "account": "source:0"}],
    });
    let plan = fixture.preview(args);
    assert_eq!(plan["ready"], true, "{plan}");
    assert!(!plan.to_string().contains(PRIVATE_MARKER));
    let rules = plan["without_effect"].as_array().unwrap();
    assert_eq!(
        plan["without_effect"],
        json!([
            "accounts.json/accounts[]/api",
            "accounts.json/accounts[]/api/billing",
            "accounts.json/accounts[]/api/budgetUsd",
            "accounts.json/accounts[]/api/projectCaps",
            "accounts.json/accounts[]/credits",
            "accounts.json/accounts[]/credits/weeklyMax",
            "accounts.json/accounts[]/oneShot",
            "accounts.json/accounts[]/priceUsd",
            "accounts.json/newWorkerRoomPct",
            "accounts.json/ownerPolicy/note",
            "accounts.json/projects[]/overflow",
            "accounts.json/wtClean",
        ])
    );
    let left_out = plan["not_imported"].as_array().unwrap();
    assert!(rules.iter().all(|rule| left_out.contains(rule)));
    let ordinary: Vec<_> = left_out
        .iter()
        .filter(|field| !rules.contains(field))
        .collect();
    assert_eq!(
        json!(ordinary),
        json!([
            "accounts.json/accounts[]/usageConfigDir",
            "accounts.json/alertRoutes",
            "accounts.json/alertRoutes/needs-pm",
            "accounts.json/claudePointer",
            "accounts.json/limits",
            "compact.json/duty",
            "compact.json/duty/notes",
            "compact.json/duty/restoreWaitMin",
            "compact.json/focus",
            "compact.json/projects[]/decisions",
            "compact.json/projects[]/workers",
            "compact.json/sessions[]/account",
            "compact.json/sessions[]/client",
            "compact.json/watch",
        ])
    );
    assert_eq!(fixture.counts(), (0, 0, 0, 0, 0));
    let confirmed = fixture.confirm(&plan);
    assert_eq!(
        confirmed["result"],
        json!({"accounts": 1, "pins": 1, "roles": 1,
               "permissions": [{"role_id": fixture.role("pm")["id"], "title": "Fixture PM seat", "permission": "default"}]})
    );
    assert!(!confirmed.to_string().contains(PRIVATE_MARKER));
    let roles = fixture.request("role.list", json!({"project_id": fixture.project_id}));
    assert!(!roles.to_string().contains(PRIVATE_MARKER));
    assert_eq!(roles["result"]["roles"][0]["model"], "fixture-model");
    assert_eq!(fixture.invocations.load(Ordering::SeqCst), 0);
    assert!(
        !fs::read_to_string(&fixture.trace)
            .unwrap()
            .contains(PRIVATE_MARKER)
    );
}

#[test]
fn unknown_fields_do_not_hide_a_damaged_file() {
    let mut fixture = Fixture::new();
    for (source, field, reason) in [
        (
            r#"{"futureSetting":"MARKER","accounts":[{"id":"one","client":"codex","reservePct":"MARKER"}]}"#,
            "/accounts/0/reservePct",
            "expected_number",
        ),
        (
            r#"{"accounts":[{"futureSetting":"MARKER","client":"codex"}]}"#,
            "/accounts/0/id",
            "required_field",
        ),
        (
            r#"{"futureSetting":{"MARKER":"MARKER"},"projects":[]}"#,
            "/accounts",
            "required_field",
        ),
        (
            r#"{"futureSetting":{"MARKER":"MARKER""#,
            "",
            "malformed_json",
        ),
    ] {
        fs::write(&fixture.accounts, source.replace("MARKER", PRIVATE_MARKER)).unwrap();
        let reply = fixture.request("account.import.preview", fixture.args());
        assert_eq!(
            reply["error"]["details"],
            json!({"file": "accounts.json", "field": field, "reason": reason}),
            "{reply}"
        );
        assert!(!reply.to_string().contains(PRIVATE_MARKER));
        assert!(!reply.to_string().contains(&lossy(&fixture.accounts)));
    }
    let trace = fs::read_to_string(&fixture.trace).unwrap();
    assert!(!trace.contains(PRIVATE_MARKER));
    assert!(!trace.contains(&lossy(&fixture.accounts)));
}

#[test]
fn requires_explicit_choices_for_pauses_and_reserved_seats() {
    let mut fixture = Fixture::new();
    let mut accounts: Value =
        serde_json::from_slice(&fs::read(&fixture.accounts).unwrap()).unwrap();
    accounts["accounts"][0]["paused"] = json!(PRIVATE_MARKER);
    fs::write(&fixture.accounts, accounts.to_string()).unwrap();
    let held = fixture.preview(fixture.choices());
    assert_eq!(held["accounts"][0]["issue"], "hold_requires_zero_or_skip");
    let mut choice = fixture.choices();
    choice["choices"]["accounts"][0]["ceiling"] = json!(0);
    let zero = fixture.preview(choice);
    assert_eq!(zero["accounts"][0]["ceiling"], 0);
    assert_eq!(zero["pins"][0]["issue"], "pin_empty");
    assert_eq!(zero["roles"][0]["issue"], "choose_role_account");
    assert_eq!(fixture.counts(), (0, 0, 0, 0, 0));

    fixture.write_sources();
    let mut compact: Value = serde_json::from_slice(&fs::read(&fixture.compact).unwrap()).unwrap();
    compact["sessions"][1]["role"] = json!("PM in Fixture");
    fs::write(&fixture.compact, compact.to_string()).unwrap();
    let mut choice = fixture.choices();
    choice["choices"]["roles"][0]["key"] = Value::Null;
    choice["choices"]["roles"][1]["key"] = Value::Null;
    let duplicate = fixture.preview(choice);
    assert_eq!(duplicate["roles"][0]["issue"], "duplicate_role_key");
    assert_eq!(duplicate["roles"][1]["issue"], "duplicate_role_key");
    fixture.write_sources();
    fixture.database().execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, seat, created_at, updated_at)
         VALUES (?1, ?2, 'pm', 'Existing PM', 'codex', 'never_started', 'worker', 1, 1)",
        params![Uuid::now_v7().to_string(), fixture.project_id],
    ).unwrap();
    let conflict = fixture.preview(fixture.choices());
    assert_eq!(conflict["roles"][0]["issue"], "role_client_or_set_conflict");
    assert_eq!(fixture.counts(), (0, 0, 1, 0, 0));
}

#[cfg(feature = "test-loopback")]
#[test]
fn remote_owner_transport_cannot_open_an_import_preview() {
    use ade_core::supervisor::{LoopbackOptions, Options, run};
    use std::{
        net::{SocketAddr, TcpStream},
        thread,
        time::{Duration, Instant},
    };
    use tungstenite::{Message, client, client::IntoClientRequest, http::HeaderValue};

    let mut fixture = Fixture::new();
    let _ = fixture.core.stop(fixture.control.as_mut());
    let port_file = fixture._root.path().join("loopback.json");
    let origin = "http://fixture.invalid";
    let options = LoopbackOptions {
        test_root: fixture._root.path().to_owned(),
        port_file: port_file.clone(),
        origin: origin.into(),
    };
    fixture.core = Core::start_with(
        fixture.machine.another_instance(),
        fixture.machine.another_instance(),
        move |platform| {
            run(
                platform,
                Options {
                    loopback: Some(options),
                },
            )
        },
    );
    fixture.control = Fixture::connect(&fixture.core);
    fixture.core.wait_initialized(fixture.control.as_mut());
    let bound = Duration::from_secs(5);
    let until = Instant::now() + bound;
    let descriptor: Value = loop {
        if let Ok(bytes) = fs::read(&port_file)
            && let Ok(value) = serde_json::from_slice(&bytes)
        {
            break value;
        }
        assert!(
            Instant::now() < until,
            "loopback descriptor was unavailable"
        );
        thread::sleep(Duration::from_millis(10));
    };
    let address = SocketAddr::from(([127, 0, 0, 1], descriptor["port"].as_u64().unwrap() as u16));
    let stream = TcpStream::connect_timeout(&address, bound).unwrap();
    stream.set_read_timeout(Some(bound)).unwrap();
    stream.set_write_timeout(Some(bound)).unwrap();
    let mut request = format!("ws://{address}/").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("origin", HeaderValue::from_static("http://fixture.invalid"));
    request.headers_mut().insert(
        "sec-websocket-protocol",
        HeaderValue::from_static("ade-core.1"),
    );
    let (mut socket, _) = client(request, stream).unwrap();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts"]);
    greeting["auth"] = json!({"scheme":"loopback-token","proof":descriptor["token"]});
    socket
        .send(Message::Text(greeting.to_string().into()))
        .unwrap();
    let welcome: Value = serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(welcome["t"], "welcome");
    let request = json!({"t":"req","id":2,"op":"account.import.preview","args":fixture.args()});
    socket
        .send(Message::Text(request.to_string().into()))
        .unwrap();
    let reply: Value = serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(reply["error"]["details"]["reason"], "owner_only");
    assert_eq!(fixture.counts(), (0, 0, 0, 0, 0));
}

#[test]
fn accepts_a_legacy_pair_without_optional_fields() {
    let mut fixture = Fixture::new();
    fs::write(
        &fixture.accounts,
        json!({
            "accounts": [{"client":"codex", "id":"work", "codexHome":fixture.home}],
        })
        .to_string(),
    )
    .unwrap();
    fs::write(&fixture.compact, r#"{"sessions":[]}"#).unwrap();
    let mut args = fixture.args();
    args["choices"] = json!({
        "holds_reviewed": true,
        "accounts": [{"kind":"subscription","overage":"none"}],
    });
    let plan = fixture.preview(args);
    assert_eq!(plan["ready"], true);
    assert_eq!(plan["accounts"][0]["ceiling"], Value::Null);
    assert_eq!(
        fixture.confirm(&plan)["result"],
        json!({"accounts":1,"pins":0,"roles":0})
    );
}
