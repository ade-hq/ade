use super::*;

const RECOVERY: &[&str] = &[
    "accounts",
    "account_model_catalog",
    "account_profile_status",
    "account_profile_recovery",
];
const REVIEW: &str = "account.profile.review";
const CONFIRM: &str = "account.profile.confirm";
const CANCEL: &str = "account.profile.cancel";

fn negotiate(fx: &mut Fixture, requested: &[&str], expected: &[&str]) {
    let mut stream = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(requested);
    fx.core.write(&mut *stream, &greeting);
    let welcome = fx.core.read(&mut *stream);
    assert_eq!(welcome["principal"]["kind"], "owner");
    assert_eq!(welcome["features"], json!(expected));
    fx.control = stream;
}

#[test]
fn recovery_requires_status_and_separate_confirmation() {
    let mut fx = Fixture::new();
    let home = fx.dir("replacement");
    let account = fx.register("codex", &home);
    let id = account_id(&account);
    let review_args = json!({"account_id":id});
    // Simulate the saved identity of a former directory even on path-based fakes.
    assert_eq!(
        fx.db()
            .execute(
                "UPDATE accounts SET home_file_id = ?1 WHERE id = ?2",
                params!["retired-fixture-id", id],
            )
            .unwrap(),
        1
    );
    fx.restart();

    negotiate(
        &mut fx,
        &[
            "accounts",
            "account_model_catalog",
            "account_profile_recovery",
        ],
        &RECOVERY[..2],
    );
    refusal(fx.read(REVIEW, review_args.clone()), "unknown_op");
    negotiate(&mut fx, &RECOVERY[..3], &RECOVERY[..3]);
    refusal(fx.read(REVIEW, review_args.clone()), "unknown_op");
    refusal(
        fx.read(CANCEL, json!({"review_id":Uuid::now_v7()})),
        "unknown_op",
    );
    refusal(
        fx.write(
            CONFIRM,
            json!({"review_id":Uuid::now_v7(),"accept_new_registration":true}),
        ),
        "unknown_op",
    );

    negotiate(&mut fx, RECOVERY, RECOVERY);
    let first = ok(fx.read(REVIEW, review_args.clone()));
    assert_eq!(first["account_id"], id);
    assert_eq!(first["was_default"], account["is_default"]);
    assert_eq!(first["projects"], json!([]));
    assert_eq!(first["roles"], json!([]));
    assert_eq!(first.as_object().unwrap().len(), 6);
    assert!(first["expires_at"].is_string());
    assert_eq!(
        ok(fx.read(CANCEL, json!({"review_id":first["review_id"]}))),
        json!({"cancelled":true})
    );
    refusal(
        fx.write(
            CONFIRM,
            json!({"review_id":first["review_id"],"accept_new_registration":true}),
        ),
        "conflict",
    );
    let review = ok(fx.read(REVIEW, review_args));
    assert_ne!(review["review_id"], first["review_id"]);
    refusal(
        fx.write(
            CONFIRM,
            json!({"review_id":review["review_id"],"accept_new_registration":false}),
        ),
        "invalid_argument",
    );
    let args = json!({"review_id":review["review_id"],"accept_new_registration":true});
    let op = Uuid::now_v7();
    let mut ordinary = Fixture::connect_accounts(&fx.core);
    let subscription = ok(fx.core.request(
        &mut *ordinary,
        1,
        "events.subscribe",
        json!({"topics":["operations"], "snapshot":true}),
    ));
    assert_eq!(subscription["snapshot"]["operations"], json!([]));
    let mut observer = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(RECOVERY);
    fx.core.write(&mut *observer, &greeting);
    assert_eq!(fx.core.read(&mut *observer)["features"], json!(RECOVERY));
    let cursor = ok(fx.core.request(
        &mut *observer,
        1,
        "events.subscribe",
        json!({"topics":["operations"],"snapshot":true}),
    ))["cursor"]
        .clone();
    let registration = ok(fx.write_id(CONFIRM, args.clone(), op));
    assert_eq!(registration["account_id"], id);
    assert_ne!(registration["new_account_id"], id);
    assert!(registration["new_account_id"].is_string());
    assert!(registration["label"].is_string());
    assert_eq!(registration.as_object().unwrap().len(), 3);

    let event = fx.core.read(&mut *observer);
    assert_eq!(event["name"], "operation.updated");
    assert_eq!(event["data"]["operation"]["op_id"], json!(op));
    assert_eq!(event["data"]["operation"]["result"], registration);
    let lookup = json!({"op_id":op});
    assert_eq!(
        ok(fx.read("operation.get", lookup.clone()))["operation"]["result"],
        registration
    );

    // An unsolicited live or replayed receipt would arrive before the response
    // and fail the request ID check in Core::request.
    refusal(
        fx.core
            .request(&mut *ordinary, 2, "operation.get", lookup.clone()),
        "not_found",
    );
    let mut replay = Fixture::connect_accounts(&fx.core);
    ok(fx.core.request(
        &mut *replay,
        1,
        "events.subscribe",
        json!({"topics":["operations"],"cursor":cursor}),
    ));
    refusal(
        fx.core.request(&mut *replay, 2, "operation.get", lookup),
        "not_found",
    );
    drop((ordinary, observer, replay));

    fx.restart();
    negotiate(&mut fx, RECOVERY, RECOVERY);
    assert_eq!(ok(fx.write_id(CONFIRM, args.clone(), op)), registration);
    refusal(fx.write(CONFIRM, args), "conflict");
    let rows = ok(fx.read("account.list", json!({"client":"codex"})));
    let accounts = rows["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 2);
    assert!(accounts.iter().any(|row| row["id"] == id));
    let fresh = accounts
        .iter()
        .find(|row| row["id"] == registration["new_account_id"])
        .unwrap();
    assert_eq!(fresh["is_default"], false);
}

#[test]
fn only_negotiated_passive_reads_observe_cache_changes_without_starting_codex() {
    let mut fx = Fixture::new();
    let home = fx.dir("codex-catalogue");
    let cache = home.join("models_cache.json");
    let publish = |model: &str, effort: &str, time: &str| {
        fs::write(&cache, json!({
            "client_version":"0.178.0", "identity":"same-synthetic-account", "fetched_at":time,
            "models":[{"slug":model,"visibility":"list","supported_reasoning_levels":[{"effort":effort}]}]
        }).to_string()).unwrap();
    };
    publish("original", "low", "2026-01-01T00:00:00.000Z");
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(codex_request(&ctx)["method"],"account/read");
        codex_reply(&ctx,json!({"account":{"type":"chatgpt","email":"fixture@example.invalid","planType":"pro"},"requiresOpenaiAuth":true}));
    });
    let account = fx.register("codex", &home);
    let calls = Arc::new(AtomicUsize::new(0));
    let probes = calls.clone();
    fx.fake_codex(move |ctx, args| {
        probes.fetch_add(1, Ordering::SeqCst);
        assert_eq!(args, ["--version"]);
        ctx.write_out(b"codex-cli 0.178.0\n").unwrap();
    });
    let catalogue = [
        "accounts",
        "account_model_catalog",
        "account_model_catalog_passive",
    ];
    let op = "account.model_options";
    let passive = json!({"client":"codex","account_id":account_id(&account),"passive":true});
    negotiate(&mut fx, &catalogue[..2], &catalogue[..2]);
    refusal(fx.read(op, passive.clone()), "invalid_argument");
    negotiate(&mut fx, &catalogue, &catalogue);
    let invalid = refusal(
        fx.read(op, json!({"client":"qwen_code","passive":true})),
        "invalid_argument",
    );
    assert_eq!(invalid["pointer"], "/args/passive");
    let cold = ok(fx.read(op, passive.clone()));
    assert_eq!(cold["models"], json!([]));
    assert_eq!(cold["catalog"]["status"], "unavailable");
    // Nobody has read the version yet, so whether Codex would ask is unknown.
    assert_eq!(cold["codex_hooks_question"], Value::Null);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let first = ok(fx.read(
        op,
        json!({"client":"codex","account_id":account_id(&account)}),
    ));
    assert_eq!(first["models"][0]["id"], "original");
    assert_eq!(first["catalog"]["fetched_at"], "2026-01-01T00:00:00.000Z");
    assert_eq!(first["codex_hooks_question"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    fs::write(&cache, b"{").unwrap();
    let partial = ok(fx.read(op, passive.clone()));
    assert_eq!(partial["models"], first["models"]);
    assert_eq!(
        partial["catalog"]["fetched_at"],
        first["catalog"]["fetched_at"]
    );
    fs::rename(&cache, home.join("partial.json")).unwrap();
    publish("replacement", "high", "2026-01-01T00:01:00.000Z");
    let updated = ok(fx.read(op, passive));
    assert_eq!(updated["models"][0]["id"], "replacement");
    assert_eq!(updated["models"][0]["efforts"], json!(["high"]));
    assert_eq!(updated["catalog"]["fetched_at"], "2026-01-01T00:01:00.000Z");
    assert_eq!(updated["codex_hooks_question"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
