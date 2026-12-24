use std::sync::mpsc;

use ade_platform::FileId;

use super::*;

fn connect_catalogue(fx: &Fixture) -> Box<dyn IpcStream> {
    let mut connection = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    fx.core.write(&mut *connection, &greeting);
    assert_eq!(
        fx.core.read(&mut *connection)["features"],
        greeting["features"]
    );
    connection
}

fn identity(email: &str) -> Value {
    json!({
        "account": {"type":"chatgpt","email":email,"planType":"pro"},
        "requiresOpenaiAuth":true,
    })
}

fn write_catalogue(home: &Path, model: &str) {
    fs::write(home.join("config.toml"), format!("model = \"{model}\"\n")).unwrap();
    fs::write(
        home.join("models_cache.json"),
        json!({
            "client_version":"0.178.0",
            "identity":model,
            "fetched_at":"2026-01-01T00:00:00Z",
            "models":[{"slug":model,"visibility":"list"}],
        })
        .to_string(),
    )
    .unwrap();
}

fn replace_home(fx: &Fixture, home: &Path, id: &str) {
    let paths = &fx.core.client.paths;
    let canonical = paths.canonicalize(home).unwrap();
    let old = paths.file_id(home).unwrap();
    let path_id: FileId = serde_json::from_value(Value::String(format!(
        "path:{}",
        fs::canonicalize(home).unwrap().display()
    )))
    .unwrap();
    // Keep the original directory alive so the file system cannot recycle its ID.
    fs::rename(home, home.with_extension("original")).unwrap();
    fs::create_dir(home).unwrap();
    assert_eq!(paths.canonicalize(home).unwrap(), canonical);
    let replacement = paths.file_id(home).unwrap();
    if old == path_id {
        assert_eq!(old, replacement);
        // The Windows fake represents the ID by path. Keep the two identities distinct
        // in this synthetic registry without changing the canonical path.
        assert_eq!(
            fx.db()
                .execute(
                    "UPDATE accounts SET home_file_id = ?1 WHERE id = ?2",
                    params!["original-test-directory-id", id]
                )
                .unwrap(),
            1
        );
    } else {
        assert_ne!(old, replacement);
    }
}

#[test]
fn signed_out_home_does_not_supply_model_choices() {
    let mut fx = Fixture::new();
    let home = fx.dir("signed-out-codex");
    write_catalogue(&home, "signed-out-model");
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(codex_request(&ctx)["method"], "account/read");
        codex_reply(&ctx, json!({"account":null,"requiresOpenaiAuth":true}));
    });
    let account = fx.register("codex", &home);
    assert_eq!(account["sign_in"]["state"], "signed_out");
    let args = json!({"client":"codex","account_id":account["id"]});
    let legacy = ok(fx.read("account.model_options", args.clone()));
    assert_eq!(legacy["default_model"], Value::Null);
    assert_eq!(legacy["models"], json!([]));
    let mut picker = connect_catalogue(&fx);
    assert_no_catalogue(&ok(fx.core.request(
        &mut *picker,
        1,
        "account.model_options",
        args,
    )));
}

fn assert_no_catalogue(options: &Value) {
    assert_eq!(options["default_model"], Value::Null);
    assert_eq!(options["models"], json!([]));
    assert_eq!(options["catalog"]["source"], Value::Null);
    assert_eq!(options["catalog"]["status"], "unavailable");
    assert_eq!(options["catalog"]["error"], "auth_required");
    assert_eq!(options["catalog"]["refreshable"], false);
}

#[test]
fn a_replaced_home_cannot_supply_sign_in_or_model_choices() {
    let mut fx = Fixture::new();
    let home = fx.dir("selected-codex");
    let other_home = fx.dir("independent-codex");
    write_catalogue(&home, "original-model");
    write_catalogue(&other_home, "independent-model");
    let probes = Arc::new(AtomicUsize::new(0));
    let calls = probes.clone();
    let swapped = Arc::new(AtomicBool::new(false));
    let replacement = swapped.clone();
    fx.fake_codex(move |ctx, args| {
        calls.fetch_add(1, Ordering::SeqCst);
        if args == ["--version"] {
            ctx.write_out(b"codex-cli 0.178.0\n").unwrap();
        } else {
            assert_eq!(args, ["app-server"]);
            assert_eq!(codex_request(&ctx)["method"], "account/read");
            let email = if replacement.load(Ordering::SeqCst) {
                "replacement@example.invalid"
            } else {
                "original@example.invalid"
            };
            codex_reply(&ctx, identity(email));
        }
    });
    let account = fx.register("codex", &home);
    let other = fx.register("codex", &other_home);
    let id = account_id(&account);
    let args = json!({"client":"codex","account_id":id});
    let mut picker = connect_catalogue(&fx);
    let healthy = ok(fx
        .core
        .request(&mut *picker, 1, "account.model_options", args.clone()));
    assert_eq!(healthy["default_model"], "original-model");
    assert_eq!(healthy["models"][0]["id"], "original-model");
    assert_eq!(healthy["catalog"]["source"], "vendor_cache");
    assert_eq!(
        ok(fx.read("account.model_options", args.clone()))["models"][0]["id"],
        "original-model"
    );
    assert_eq!(account["sign_in"]["identity"], "original@example.invalid");

    replace_home(&fx, &home, id);
    write_catalogue(&home, "replacement-model");
    swapped.store(true, Ordering::SeqCst);
    // The start of the core asks this folder once whose sign-in it holds (accounts.md 1.3). A cold
    // version cache makes any other probe observable.
    let before = probes.load(Ordering::SeqCst) + 1;
    fx.restart();
    home_moves::wait_until(|| probes.load(Ordering::SeqCst) == before);
    let error = refusal(
        fx.read("account.check_sign_in", json!({"account_id":id})),
        "account_unusable",
    );
    assert_eq!(error, json!({"account_id":id,"reason":"home_changed"}));
    let stored = ok(fx.read("account.list", json!({"client":"codex"})));
    let original = stored["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap();
    assert_eq!(original["sign_in"], account["sign_in"]);
    assert_eq!(original["updated_at"], account["updated_at"]);

    let legacy = ok(fx.read("account.model_options", args.clone()));
    assert_eq!(legacy["default_model"], Value::Null);
    assert_eq!(legacy["models"], json!([]));
    assert!(legacy.get("catalog").is_none());
    let mut picker = connect_catalogue(&fx);
    assert_no_catalogue(&ok(fx.core.request(
        &mut *picker,
        2,
        "account.model_options",
        args.clone(),
    )));
    assert_no_catalogue(&ok(fx.core.request(
        &mut *picker,
        3,
        "account.model_options_refresh",
        json!({"client":"codex","account_id":id,"mode":"force"}),
    )));
    assert_eq!(
        refusal(fx.read("account.resolve", args), "account_unusable"),
        error
    );
    assert_eq!(
        refusal(
            fx.read("account.resolve", json!({"client":"codex"})),
            "account_unusable"
        ),
        error
    );
    assert_terminal_account_unusable(&mut fx, &account, "home_changed");
    let launches = fx.launches.lock().unwrap();
    assert_eq!(launches.len(), 1);
    assert_eq!(
        launches[0].env.get(OsStr::new("CODEX_HOME")),
        Some(fx.home.join(".codex").as_os_str())
    );
    drop(launches);
    assert_eq!(probes.load(Ordering::SeqCst), before);
    let other = ok(fx.core.request(
        &mut *picker,
        4,
        "account.model_options",
        json!({"client":"codex","account_id":other["id"]}),
    ));
    assert_eq!(other["default_model"], "independent-model");
    assert_eq!(other["models"][0]["id"], "independent-model");
    assert_eq!(probes.load(Ordering::SeqCst), before + 1);
}

#[test]
fn a_catalogue_read_discards_home_options_if_replaced_during_version_probe() {
    let mut fx = Fixture::new();
    let home = fx.dir("delayed-catalogue");
    write_catalogue(&home, "original-model");
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(codex_request(&ctx)["method"], "account/read");
        codex_reply(&ctx, identity("original@example.invalid"));
    });
    let account = fx.register("codex", &home);
    let id = account_id(&account);
    let (started, during) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    fx.fake_codex(move |ctx, args| {
        assert_eq!(args, ["--version"]);
        started.send(()).unwrap();
        resume
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        ctx.write_out(b"codex-cli 0.178.0\n").unwrap();
    });
    let mut picker = connect_catalogue(&fx);
    fx.core.write(
        &mut *picker,
        &json!({"t":"req","id":1,"op":"account.model_options",
        "args":{"client":"codex","account_id":id}}),
    );
    during.recv_timeout(Duration::from_secs(5)).unwrap();
    replace_home(&fx, &home, id);
    write_catalogue(&home, "replacement-model");
    release.send(()).unwrap();
    assert_no_catalogue(&ok(fx.core.read(&mut *picker)));
}

#[test]
fn a_delayed_limits_probe_cannot_overwrite_the_original_reading() {
    let mut fx = Fixture::new();
    let home = fx.dir("delayed-limits");
    let account = fx.register("codex", &home);
    let id = account_id(&account);
    let args = json!({"account_id":id});
    let prior = json!({
        "source":"codex_app_server","read_at":"2020-01-01T00:00:00.000Z","verdict":"room",
        "windows":[{"name":"primary","used_percent":23,"resets_at":"2100-01-01T00:00:00.000Z",
                    "window_minutes":300,"reached":false}],
    });
    fx.db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 1)",
            params![id, prior.to_string()],
        )
        .unwrap();
    let (started, during) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    fx.fake_codex(move |ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(codex_request(&ctx)["method"], "account/rateLimits/read");
        started.send(()).unwrap();
        resume
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        // The old probe can fail when its directory changes. An unknown result must not
        // replace a reading from the still-registered identity.
        codex_reply(
            &ctx,
            json!({"rateLimits":{"limitId":"codex","primary":{"usedPercent":"invalid"}}}),
        );
    });
    fx.core.write(
        &mut *fx.control,
        &json!({"t":"req","id":1,"op":"account.read_limits","args":args}),
    );
    during.recv_timeout(Duration::from_secs(5)).unwrap();
    replace_home(&fx, &home, id);
    release.send(()).unwrap();
    let details = refusal(fx.core.read(&mut *fx.control), "account_unusable");
    assert_eq!(details, json!({"account_id":id,"reason":"home_changed"}));
    let stored: (String, i64) = fx
        .db()
        .query_row(
            "SELECT reading, read_at FROM account_readings WHERE account_id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&stored.0).unwrap(), prior);
    assert_eq!(stored.1, 1);
}
