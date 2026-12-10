use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use ade_core::wire::accounts::Account;
use ade_platform::{
    BaseEnvironment, Environment, IpcStream, PlatformError, ShellInfo, Shells,
    fake::{FakeConfig, platform},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use uuid::Uuid;

use super::service_helpers::{Core, hello};

struct FixtureShells {
    delegate: Arc<dyn Shells>,
    environment: Environment,
}

impl Shells for FixtureShells {
    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.delegate.base_environment(refresh)?;
        base.env = self.environment.clone();
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.delegate.resolve_program(name, env)
    }

    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.delegate.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.delegate.available()
    }
}

struct Fixture {
    core: Core,
    control: Box<dyn IpcStream>,
    home: PathBuf,
    data: PathBuf,
    state: PathBuf,
    _root: TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self::without_program("")
    }

    fn without_program(missing: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
        let home = platform.paths.home().to_owned();
        let data = platform.paths.dirs().data.clone();
        let state = platform.paths.dirs().state.clone();
        fs::create_dir_all(&home).unwrap();
        let bin = root.path().join("bin");
        let mut environment = Environment::new();
        environment.set("HOME", home.as_os_str());
        environment.set("XDG_CONFIG_HOME", home.join("fixture-config").as_os_str());
        environment.set("QWEN_HOME", home.join(".qwen-second").as_os_str());
        environment.set("CODEX_HOME", home.join(".codex").as_os_str());
        environment.set("PATH", bin.as_os_str());
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells.clone(),
            environment,
        });
        for (program, version) in [
            ("claude", "2.1.340"),
            ("codex", "0.175.0"),
            ("qwen", "0.29.7"),
            ("agy", "1.5.27"),
        ] {
            if program == missing {
                continue;
            }
            machine.register_program(
                bin.join(program),
                Arc::new(move |ctx, args| {
                    assert_eq!(args, ["--version"]);
                    ctx.write_out(format!("{program} {version}\n").as_bytes())
                        .unwrap();
                }),
            );
        }
        let core = Core::start(platform, machine.another_instance());
        let mut control = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["accounts"]);
        core.write(&mut *control, &greeting);
        let welcome = core.read(&mut *control);
        assert_eq!(welcome["features"], json!(["accounts"]), "{welcome}");
        let ready = core.wait_initialized(&mut *control);
        assert_eq!(ready["result"]["core"]["state"], "ready", "{ready}");
        Self {
            core,
            control,
            home,
            data,
            state,
            _root: root,
        }
    }

    fn db(&self) -> Connection {
        let db = Connection::open(self.state.join("ade.sqlite3")).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        db
    }

    fn dir(&self, path: &str) -> PathBuf {
        let path = self.home.join(path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn read(&mut self, op: &str, args: Value) -> Value {
        self.core.request(&mut *self.control, 10, op, args)
    }

    fn write(&mut self, op: &str, args: Value) -> Value {
        self.write_id(op, args, Uuid::now_v7())
    }

    fn write_id(&mut self, op: &str, args: Value, op_id: Uuid) -> Value {
        self.core.write(
            &mut *self.control,
            &json!({"t":"req","id":10,"op":op,"op_id":op_id,"args":args}),
        );
        let frame = self.core.read(&mut *self.control);
        assert_eq!(frame["id"], 10, "{frame}");
        frame
    }

    fn register(&mut self, client: &str, path: &Path) -> Value {
        ok(self.write("account.register", register_args(client, path)))["account"].clone()
    }

    fn watch(&self, topics: &[&str]) -> (Box<dyn IpcStream>, Value) {
        let mut connection = self.core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["accounts"]);
        self.core.write(&mut *connection, &greeting);
        assert_eq!(
            self.core.read(&mut *connection)["features"],
            json!(["accounts"])
        );
        let response = self.core.request(
            &mut *connection,
            1,
            "events.subscribe",
            json!({"topics": topics,"snapshot":true}),
        );
        (connection, ok(response))
    }
}

fn register_args(client: &str, path: &Path) -> Value {
    json!({"client":client,"path":path,"kind":"subscription"})
}

fn ok(frame: Value) -> Value {
    assert_eq!(frame["ok"], true, "{frame}");
    frame["result"].clone()
}

fn refusal(frame: Value, code: &str) -> Value {
    assert_eq!(frame["ok"], false, "{frame}");
    assert_eq!(frame["error"]["code"], code, "{frame}");
    assert_eq!(frame["error"]["admitted"], false, "{frame}");
    frame["error"]["details"].clone()
}

fn account_id(account: &Value) -> &str {
    account["id"].as_str().unwrap()
}

fn tree_hash(home: &Path) -> [u8; 32] {
    fn add(root: &Path, path: &Path, digest: &mut Sha256) {
        let mut entries = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        entries.sort();
        for path in entries {
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            digest.update(relative.len().to_le_bytes());
            digest.update(relative);
            if path.is_dir() {
                digest.update([0]);
                add(root, &path, digest);
            } else {
                let contents = fs::read(path).unwrap();
                digest.update([1]);
                digest.update(contents.len().to_le_bytes());
                digest.update(contents);
            }
        }
    }
    let mut digest = Sha256::new();
    add(home, home, &mut digest);
    digest.finalize().into()
}

#[test]
fn detects_only_documented_fixture_homes_and_leaves_their_tree_unchanged() {
    let mut fx = Fixture::new();
    let claude = fx.dir(".claude");
    let codex = fx.dir(".codex");
    let qwen = fx.dir(".qwen");
    let override_home = fx.dir(".qwen-second");
    let agy = fx.dir(".gemini/antigravity-cli");
    fx.dir(".qwen-unlisted");
    fs::write(
        claude.join("CLAUDE.md"),
        "# Local rules\n<!-- Generated by Rulesync -->\nPrivate fixture line",
    )
    .unwrap();
    fs::write(codex.join("auth.json"), "fixture bytes").unwrap();
    fs::write(qwen.join("oauth_creds.json"), "fixture bytes").unwrap();
    fs::write(claude.join(".credentials.json"), "fixture bytes").unwrap();
    fs::write(agy.join("settings.json"), r#"{"useG1Credits":false}"#).unwrap();
    let config = fx.dir("fixture-config/rulesync");
    fs::write(
        config.join("rulesync.jsonc"),
        "{\n  // Apply rules to home directories.\n  \"global\": true, /* Keep the trailing comma. */\n}\n",
    )
    .unwrap();
    let registered = fx.register("claude_code", &claude);
    let before = tree_hash(&fx.home);
    let result = ok(fx.read("account.detect", json!({})));
    assert_eq!(tree_hash(&fx.home), before);
    let clients = result["clients"].as_array().unwrap();
    assert_eq!(clients.len(), 4);
    for (row, (client, version)) in clients.iter().zip([
        ("claude_code", "2.1.340"),
        ("codex", "0.175.0"),
        ("qwen_code", "0.29.7"),
        ("antigravity", "1.5.27"),
    ]) {
        assert_eq!(row["client"], client);
        assert_eq!(row["version"], version);
        assert_eq!(row["installed"], true);
        assert!(Path::new(row["program"].as_str().unwrap()).is_absolute());
        assert_eq!(row["multi_account"], client != "antigravity");
    }
    assert!(clients[3]["home_variable"].is_null());
    let candidates = result["candidates"].as_array().unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|c| c["path"].clone())
            .collect::<Vec<_>>(),
        [claude, codex, qwen, override_home, agy].map(|path| json!(path))
    );
    assert_eq!(candidates[0]["account_id"], registered["id"]);
    assert_eq!(candidates[3]["found_by"], "environment");
    assert_eq!(
        candidates[0]["generator"]["evidence"],
        json!([
            "CLAUDE.md: <!-- Generated by Rulesync -->",
            "Rulesync configuration: global = true"
        ])
    );
    assert!(
        candidates
            .iter()
            .all(|row| row["exists"] == true && row.get("sign_in").is_none())
    );
    assert!(!result.to_string().contains("Private fixture line"));
}

#[test]
fn registration_checks_paths_uniqueness_and_antigravity_home() {
    let mut fx = Fixture::new();
    let claude = fx.dir(".claude");
    let other = fx.dir("more");
    let default_agy = fx.dir(".gemini/antigravity-cli");
    let file = fx.home.join("file");
    fs::write(&file, b"fixture").unwrap();

    refusal(
        fx.write(
            "account.register",
            register_args("claude_code", Path::new("relative")),
        ),
        "invalid_argument",
    );
    refusal(
        fx.write(
            "account.register",
            register_args("claude_code", &fx.home.join("missing")),
        ),
        "path_not_found",
    );
    refusal(
        fx.write("account.register", register_args("claude_code", &file)),
        "home_not_a_directory",
    );
    let first = fx.register("claude_code", &claude);
    assert_eq!(first["label"], "claude 1");
    assert_eq!(first["home"]["location"], "client_default");
    assert_eq!(first["home"]["origin"], "adopted");
    assert_eq!(first["is_default"], true);
    assert_eq!(first["sign_in"]["state"], "unknown");
    assert_eq!(first["overage"], "unknown");
    assert_eq!(first["projection"], "none");
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("claude_code", &claude)),
            "already_exists"
        )["id"],
        first["id"]
    );
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("codex", &claude)),
            "home_taken"
        )["account_id"],
        first["id"]
    );
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("antigravity", &other)),
            "invalid_argument"
        )["reason"],
        "home_fixed"
    );
    let agy = fx.register("antigravity", &default_agy);
    assert_eq!(
        refusal(
            fx.write("account.register", register_args("antigravity", &other)),
            "single_account_client"
        )["account_id"],
        agy["id"]
    );
    let listed = ok(fx.read("account.list", json!({"client":"claude_code"})));
    assert_eq!(listed["accounts"], json!([first]));
}

#[test]
fn projection_handover_and_metering_are_explicit() {
    let mut fx = Fixture::new();
    let folder = fx.dir("adopted");
    let before = tree_hash(&folder);
    let mut args = register_args("codex", &folder);
    args["projection"] = json!("ade");
    let denied = refusal(
        fx.write("account.register", args.clone()),
        "projection_needs_confirm",
    );
    assert_eq!(denied["path"], json!(folder));
    args["confirm_sole_writer"] = json!(true);
    args["overage"] = json!("none");
    let registered = ok(fx.write("account.register", args));
    let id = account_id(&registered["account"]);
    let account: Account = serde_json::from_value(registered["account"].clone()).unwrap();
    assert!(!account.is_metered());
    assert_eq!(
        account.home.location,
        ade_core::wire::accounts::HomeLocation::Elsewhere
    );
    let db = fx.db();
    let confirmation = || {
        db.query_row(
            "SELECT sole_writer_confirmed_at FROM accounts WHERE id = ?1",
            [id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .unwrap()
    };
    assert!(confirmation().is_some());
    let external = ok(fx.read(
        "account.update",
        json!({"account_id":id,"label":"Fixture renamed","projection":"external","kind":"api_key"}),
    ));
    assert_eq!(external["account"]["label"], "Fixture renamed");
    assert!(confirmation().is_none());
    assert!(
        serde_json::from_value::<Account>(external["account"].clone())
            .unwrap()
            .is_metered()
    );
    let denied = refusal(
        fx.read(
            "account.update",
            json!({"account_id":id,"projection":"ade","confirm_sole_writer":false}),
        ),
        "projection_needs_confirm",
    );
    assert_eq!(denied["account_id"], id);
    let confirmed = ok(fx.read(
        "account.update",
        json!({"account_id":id,"projection":"ade","confirm_sole_writer":true,"overage":"possible"}),
    ));
    assert_eq!(confirmed["account"]["projection"], "ade");
    assert!(confirmation().is_some());
    assert_eq!(tree_hash(&folder), before);
}

#[test]
fn create_and_default_changes_publish_committed_accounts() {
    let mut fx = Fixture::new();
    let (mut watch, snapshot) = fx.watch(&["accounts"]);
    assert_eq!(snapshot["snapshot"]["accounts"], json!([]));
    assert_eq!(
        refusal(
            fx.write(
                "account.create",
                json!({"client":"antigravity","label":"Fixed","kind":"subscription"})
            ),
            "invalid_argument"
        )["reason"],
        "home_fixed"
    );
    let first = ok(fx.write(
        "account.create",
        json!({"client":"codex","label":"First","kind":"subscription"}),
    ))["account"]
        .clone();
    let id = account_id(&first);
    assert_eq!(first["is_default"], true);
    assert_eq!(first["projection"], "ade");
    assert_eq!(first["home"]["origin"], "created");
    assert_eq!(first["home"]["location"], "ade");
    let path = fx.data.join("accounts").join("codex").join(id);
    assert_eq!(first["home"]["path"], json!(path));
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    assert_eq!(fx.core.read(&mut *watch)["name"], "account.added");
    let second = ok(fx.write(
        "account.create",
        json!({"client":"codex","label":"Second","kind":"subscription"}),
    ))["account"]
        .clone();
    let second_id = account_id(&second);
    assert_eq!(second["is_default"], false);
    assert_eq!(fx.core.read(&mut *watch)["name"], "account.added");
    let result = ok(fx.read("account.set_default", json!({"account_id":second_id})));
    assert_eq!(result["previous_default_id"], id);
    assert_eq!(result["account"]["is_default"], true);
    let unset = fx.core.read(&mut *watch);
    let set = fx.core.read(&mut *watch);
    assert_eq!(unset["name"], "account.updated");
    assert_eq!(unset["data"]["account"]["id"], id);
    assert_eq!(unset["data"]["account"]["is_default"], false);
    assert_eq!(set["data"]["account"], result["account"]);
    refusal(
        fx.read("account.set_default", json!({"account_id":Uuid::now_v7()})),
        "not_found",
    );
    refusal(
        fx.read(
            "account.update",
            json!({"account_id":Uuid::now_v7(),"label":"Missing"}),
        ),
        "not_found",
    );
}

#[test]
fn receipts_restore_the_same_id_and_removing_a_default_leaves_none() {
    let mut fx = Fixture::new();
    let first_path = fx.dir(".codex");
    let second_path = fx.dir("codex-second");
    fs::write(first_path.join("history.fixture"), b"history").unwrap();
    let digest = tree_hash(&first_path);
    let op = Uuid::now_v7();
    let args = register_args("codex", &first_path);
    let first = ok(fx.write_id("account.register", args.clone(), op));
    assert_eq!(ok(fx.write_id("account.register", args, op)), first);
    refusal(
        fx.write_id("account.register", register_args("codex", &second_path), op),
        "op_id_conflict",
    );
    let second = fx.register("codex", &second_path);
    let id = account_id(&first["account"]);
    let remove = Uuid::now_v7();
    let removed = ok(fx.write_id("account.remove", json!({"account_id":id}), remove));
    assert_eq!(removed["account_id"], id);
    assert_eq!(
        ok(fx.write_id("account.remove", json!({"account_id":id}), remove)),
        removed
    );
    refusal(
        fx.write("account.remove", json!({"account_id":id})),
        "not_found",
    );
    let no_default = refusal(
        fx.read("account.resolve", json!({"client":"codex"})),
        "no_account",
    );
    assert_eq!(no_default["client"], "codex");
    let restored = ok(fx.write("account.register", register_args("codex", &first_path)));
    assert_eq!(restored["outcome"], "restored");
    assert_eq!(restored["account"]["id"], id);
    assert_eq!(restored["account"]["is_default"], false);
    assert_eq!(tree_hash(&first_path), digest);
    let mut args = register_args("claude_code", &fx.dir("claude-other"));
    args["make_default"] = json!(true);
    assert_eq!(
        ok(fx.write("account.register", args))["account"]["is_default"],
        true
    );
    assert_ne!(second["id"], restored["account"]["id"]);
}

#[test]
fn resolution_uses_explicit_role_project_then_default_and_never_falls_through() {
    let mut fx = Fixture::without_program("agy");
    let default_path = fx.dir(".claude");
    let project_path = fx.dir("project-claude");
    let role_path = fx.dir("role-claude");
    let explicit_path = fx.dir("explicit-claude");
    let default = fx.register("claude_code", &default_path);
    let project = fx.register("claude_code", &project_path);
    let role = fx.register("claude_code", &role_path);
    let explicit = fx.register("claude_code", &explicit_path);
    let other_client = fx.register("codex", &fx.dir(".codex"));
    let db = fx.db();
    let (project_id, role_id) = project_and_role(&db);
    db.execute(
        "INSERT INTO project_accounts VALUES (?1, ?2, 0, NULL)",
        params![project_id, account_id(&other_client)],
    )
    .unwrap();
    db.execute(
        "INSERT INTO project_accounts VALUES (?1, ?2, 1, NULL)",
        params![project_id, account_id(&project)],
    )
    .unwrap();
    db.execute(
        "INSERT INTO project_accounts VALUES (?1, ?2, 2, NULL)",
        params![project_id, account_id(&role)],
    )
    .unwrap();
    db.execute(
        "INSERT INTO role_accounts VALUES (?1, 'claude_code', ?2)",
        params![role_id, account_id(&role)],
    )
    .unwrap();
    for (args, target, source) in [
        (json!({"client":"claude_code"}), &default, "client_default"),
        (
            json!({"client":"claude_code","project_id":project_id}),
            &project,
            "project",
        ),
        (
            json!({"client":"claude_code","project_id":project_id,"role_id":role_id}),
            &role,
            "role",
        ),
        (
            json!({"client":"claude_code","project_id":project_id,"role_id":role_id,"account_id":explicit["id"]}),
            &explicit,
            "explicit",
        ),
    ] {
        let resolved = ok(fx.read("account.resolve", args));
        assert_eq!(resolved["binding"]["resolved_by"], source);
        assert_eq!(resolved["binding"]["account_id"], target["id"]);
        assert_eq!(resolved["account"], target.clone());
    }
    refusal(
        fx.read(
            "account.resolve",
            json!({"client":"claude_code","account_id":Uuid::now_v7()}),
        ),
        "not_found",
    );
    refusal(
        fx.read(
            "account.resolve",
            json!({"client":"claude_code","account_id":other_client["id"]}),
        ),
        "invalid_argument",
    );
    fs::remove_dir(&role_path).unwrap();
    let selected = json!({"client":"claude_code","project_id":project_id,"role_id":role_id});
    assert_eq!(
        refusal(
            fx.read("account.resolve", selected.clone()),
            "account_unusable"
        ),
        json!({"account_id":role["id"],"reason":"home_missing"})
    );
    fs::write(&role_path, b"not a directory").unwrap();
    assert_eq!(
        refusal(
            fx.read("account.resolve", selected.clone()),
            "account_unusable"
        )["reason"],
        "home_missing"
    );
    let accounts = ok(fx.read("account.list", json!({})));
    assert_eq!(
        accounts["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == role["id"])
            .unwrap()["home"]["state"],
        "not_a_directory"
    );
    fs::remove_file(&role_path).unwrap();
    fs::create_dir(&role_path).unwrap();
    for state in ["signed_out", "expired"] {
        db.execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2",
            params![state, account_id(&role)],
        )
        .unwrap();
        assert_eq!(
            refusal(
                fx.read("account.resolve", selected.clone()),
                "account_unusable"
            )["reason"],
            state
        );
    }
    let agy_path = fx.dir(".gemini/antigravity-cli");
    let agy = fx.register("antigravity", &agy_path);
    assert_eq!(
        refusal(
            fx.read("account.resolve", json!({"client":"antigravity"})),
            "account_unusable"
        ),
        json!({"account_id":agy["id"],"reason":"client_not_installed"})
    );
}

#[test]
fn removal_rejects_a_live_binding_and_clears_project_and_role_preferences() {
    let mut fx = Fixture::new();
    let path = fx.dir("removable");
    let account = fx.register("claude_code", &path);
    let id = account_id(&account);
    let db = fx.db();
    let (project, role) = project_and_role(&db);
    let terminal = Uuid::now_v7().to_string();
    db.execute("INSERT INTO terminals         (id, project_id, cwd, cwd_canonical, shell_program, shell_args, env_names, cols, rows, state, generation, position, created_at, updated_at)         VALUES (?1, ?2, '/fixture', '/fixture', '/fixture/shell', '[]', '[]', 80, 24, 'running', 1, 0, 1, 1)",params![terminal, project]).unwrap();
    db.execute(
        "INSERT INTO terminal_accounts VALUES (?1, 'claude_code', ?2, 'client_default')",
        params![terminal, id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO project_accounts VALUES (?1, ?2, 0, NULL)",
        params![project, id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO role_accounts VALUES (?1, 'claude_code', ?2)",
        params![role, id],
    )
    .unwrap();
    assert_eq!(
        refusal(
            fx.write("account.remove", json!({"account_id":id})),
            "conflict"
        ),
        json!({"state":"in_use","terminal_ids":[terminal]})
    );
    db.execute(
        "UPDATE terminals SET state = 'exited' WHERE id = ?1",
        [&terminal],
    )
    .unwrap();
    let (mut watch, _) = fx.watch(&["accounts"]);
    ok(fx.write("account.remove", json!({"account_id":id})));
    assert_eq!(fx.core.read(&mut *watch)["name"], "account.removed");
    let event = fx.core.read(&mut *watch);
    assert_eq!(event["name"], "account.project.updated");
    assert_eq!(
        event["data"]["settings"],
        json!({"project_id":project,"auto_move":false,"allowed":[]})
    );
    let count: (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM project_accounts), (SELECT count(*) FROM role_accounts)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(count, (0, 0));
    assert!(path.is_dir());
}

#[test]
fn accounts_feature_gates_requests_topics_and_receipts() {
    let mut fx = Fixture::new();
    let mut plain = fx.core.connect();
    assert_eq!(fx.core.greet(&mut *plain)["features"], json!([]));
    refusal(
        fx.core.request(&mut *plain, 2, "account.list", json!({})),
        "unknown_op",
    );
    let refused = refusal(
        fx.core.request(
            &mut *plain,
            3,
            "events.subscribe",
            json!({"topics":["accounts"]}),
        ),
        "invalid_argument",
    );
    assert_eq!(refused["pointer"], "/args/topics/0");
    let subscription = ok(fx.core.request(
        &mut *plain,
        4,
        "events.subscribe",
        json!({"topics":["operations"],"snapshot":true}),
    ));
    assert_eq!(subscription["snapshot"]["operations"], json!([]));
    let op_id = Uuid::now_v7();
    let path = fx.dir(".claude");
    let registered = ok(fx.write_id(
        "account.register",
        register_args("claude_code", &path),
        op_id,
    ));
    assert_eq!(
        ok(fx.read("operation.get", json!({"op_id":op_id})))["operation"]["result"],
        registered
    );
    refusal(
        fx.core
            .request(&mut *plain, 5, "operation.get", json!({"op_id":op_id})),
        "not_found",
    );
}

fn project_and_role(db: &Connection) -> (String, String) {
    let project = Uuid::now_v7().to_string();
    let role = Uuid::now_v7().to_string();
    db.execute("INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir, common_dir_file_id, state, added_at, updated_at)         VALUES (?1, 'fixture', 'Fixture', '/fixture', '/fixture', '1:1', '/fixture/.git', '1:2', 'ok', 1, 1)", [&project]).unwrap();
    db.execute("INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)         VALUES (?1, ?2, 'fixture', 'Fixture', 'claude_code', 'never_started', 1, 1)",params![role,project]).unwrap();
    (project, role)
}
