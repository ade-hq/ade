use super::{Fixture, account_id, codex_reply, codex_request, hello, ok};
use serde_json::{Value, json};
use std::fs;

fn configured_codex(default_model: &str) -> (Fixture, Value) {
    let mut fixture = Fixture::new();
    let home = fixture.dir(".codex");
    fs::write(
        home.join("config.toml"),
        format!("model_catalog_json = 'catalogue.json'\nmodel = '{default_model}'\n"),
    )
    .unwrap();
    fs::write(
        home.join("catalogue.json"),
        json!({"models": [
            {
                "slug": "gpt-6.2-sol",
                "visibility": "list",
                "display_name": "Priced fixture",
                "supported_reasoning_levels": [{"effort": "high"}]
            },
            {
                "slug": "fixture-unpriced",
                "visibility": "list",
                "display_name": "Unpriced fixture"
            }
        ]})
        .to_string(),
    )
    .unwrap();
    fixture.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(codex_request(&ctx)["method"], "account/read");
        codex_reply(
            &ctx,
            json!({"account":{"type":"chatgpt","planType":"pro"},"requiresOpenaiAuth":true}),
        );
    });
    let account = fixture.register("codex", &home);
    assert_eq!(account["sign_in"]["state"], "signed_in");
    (fixture, account)
}

#[test]
fn legacy_projects_the_scoped_configured_rows_in_source_order() {
    let (mut fixture, account) = configured_codex("fixture-unpriced");
    let args = json!({"client":"codex","account_id":account_id(&account)});

    let mut picker = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    fixture.core.write(&mut *picker, &greeting);
    assert_eq!(
        fixture.core.read(&mut *picker)["features"],
        greeting["features"]
    );
    let current = ok(fixture
        .core
        .request(&mut *picker, 1, "account.model_options", args.clone()));
    assert_eq!(current["catalog"]["account_id"], account["id"]);
    assert_eq!(current["catalog"]["source"], "configured");
    assert_eq!(current["catalog"]["status"], "ready");
    assert_eq!(current["catalog"]["fetched_at"], Value::Null);
    assert_eq!(current["default_model"], "fixture-unpriced");
    let mut expected_rows = json!([
        {"id":"gpt-6.2-sol","output_micros_per_mtok":10_000_000,"efforts":["high"]},
        {"id":"fixture-unpriced","output_micros_per_mtok":null,"efforts":null}
    ]);
    assert_eq!(
        ok(fixture.read("account.model_options", args)),
        json!({"default_model":"fixture-unpriced","models":expected_rows,"efforts":[]}),
    );
    expected_rows[0]["display_name"] = json!("Priced fixture");
    expected_rows[1]["display_name"] = json!("Unpriced fixture");
    assert_eq!(current["models"], expected_rows);
}

#[test]
fn an_unlisted_codex_default_leaves_both_catalogue_views_intact() {
    let (mut fixture, account) = configured_codex("fixture-default");
    let args = json!({"client":"codex","account_id":account_id(&account)});
    let legacy = ok(fixture.read("account.model_options", args.clone()));
    assert_eq!(
        legacy,
        json!({
            "default_model": null,
            "models": [
                {"id":"gpt-6.2-sol","output_micros_per_mtok":10_000_000,"efforts":["high"]},
                {"id":"fixture-unpriced","output_micros_per_mtok":null,"efforts":null}
            ],
            "efforts": []
        }),
    );

    let mut picker = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    fixture.core.write(&mut *picker, &greeting);
    assert_eq!(
        fixture.core.read(&mut *picker)["features"],
        greeting["features"]
    );
    let current = ok(fixture
        .core
        .request(&mut *picker, 1, "account.model_options", args));
    assert_eq!(current.get("default_model"), Some(&Value::Null));
    assert_eq!(current["catalog"]["source"], "configured");
    assert_eq!(current["catalog"]["status"], "ready");
    let mut expected_rows = legacy["models"].clone();
    expected_rows[0]["display_name"] = json!("Priced fixture");
    expected_rows[1]["display_name"] = json!("Unpriced fixture");
    assert_eq!(current["models"], expected_rows);
}

#[test]
fn an_unusable_claude_home_supplies_neither_default_nor_catalogue() {
    let mut fixture = Fixture::start("", true);
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        let program_files = fixture.dir("ProgramFiles");
        fixture
            .environment
            .set("ProgramFiles", program_files.as_os_str());
        fixture.restart();
    }
    let home = fixture.dir(".claude");
    fs::write(home.join("settings.json"), r#"{"model":"fixture-default"}"#).unwrap();
    let account = fixture.register("claude_code", &home);
    assert_eq!(account["sign_in"]["state"], "signed_in");
    let args = json!({"client":"claude_code","account_id":account_id(&account)});
    let before = ok(fixture.read("account.model_options", args.clone()));
    assert_eq!(before["default_model"], "fixture-default");
    fs::rename(&home, home.with_extension("moved")).unwrap();

    let legacy = ok(fixture.read("account.model_options", args.clone()));
    assert_eq!(
        legacy,
        json!({"default_model":null,"models":[],"efforts":before["efforts"]}),
    );
    let mut picker = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    fixture.core.write(&mut *picker, &greeting);
    assert_eq!(
        fixture.core.read(&mut *picker)["features"],
        greeting["features"]
    );
    let current = ok(fixture
        .core
        .request(&mut *picker, 1, "account.model_options", args));
    assert_eq!(current["catalog"]["account_id"], account["id"]);
    assert_eq!(current["catalog"]["status"], "unavailable");
    assert_eq!(current["catalog"]["error"], "auth_required");
    assert_eq!(current["default_model"], Value::Null);
    assert_eq!(current["models"], json!([]));
}
