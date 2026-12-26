use ade_core::wire::{DecodeError, RequestDecoder, requests::Request};
use serde_json::{Value, json};

const PROJECT: &str = "01a254bc-f780-7000-8000-5eed00000001";
const ACCOUNT: &str = "01a254bc-f780-7000-8000-5eed00000002";
const ROLE: &str = "01a254bc-f780-7000-8000-5eed00000003";

fn request(op: &str, args: Value) -> Value {
    json!({"t": "req", "id": 1, "op": op, "args": args})
}

#[test]
fn editor_decodes_zero_and_unlimited_without_changing_legacy_requests() {
    let decoder = RequestDecoder::new().unwrap();
    let plan = json!({
        "auto_move": true,
        "allowed": [{
            "account_id": ACCOUNT,
            "client": "codex",
            "spend_cap": null,
            "limit_share_percent": 0,
            "five_hour_share_percent": null,
        }],
        "overflow": [],
    });
    let message = request(
        "account.plan.set",
        json!({"project_id": PROJECT, "revision": 7, "plan": plan}),
    );
    assert!(matches!(
        decoder.decode(message.clone()),
        Err(DecodeError::UnknownOp { .. })
    ));
    let Request::AccountPlanSet(call) = decoder.decode_with_features(message, true, true).unwrap()
    else {
        panic!("expected an account plan replacement");
    };
    let stored = call.args.plan.unwrap();
    assert_eq!(call.args.revision, 7);
    assert_eq!(stored.allowed[0].limit_share_percent, Some(0));
    assert_eq!(stored.allowed[0].five_hour_share_percent, None);
    assert!(matches!(
        decoder.decode_with_features(
            request("account.project.get", json!({"project_id": PROJECT})),
            true,
            true
        ),
        Ok(Request::AccountProjectGet(_))
    ));

    let preview = request(
        "account.plan.preview",
        json!({"project_id": PROJECT, "role_id": ROLE, "plan": plan}),
    );
    assert!(matches!(
        decoder.decode_with_features(preview, true, true),
        Ok(Request::AccountPlanPreview(_))
    ));
}

#[test]
fn plan_editor_rejects_out_of_range_percentages_and_requires_a_revision() {
    let decoder = RequestDecoder::new().unwrap();
    for args in [
        json!({"plan": null}),
        json!({
            "revision": 1,
            "plan": {
                "auto_move": false, "allowed": [],
                "overflow": [{"account_id": ACCOUNT, "client": null,
                    "maximum": {"window": "seven_day", "max_percent": 101}}]
            }
        }),
    ] {
        assert!(
            decoder
                .decode_with_features(request("account.plan.set", args), true, true)
                .is_err()
        );
    }
    assert!(matches!(
        decoder.decode_with_features(
            request("account.plan.set", json!({"revision": 1, "plan": null})),
            true,
            true
        ),
        Ok(Request::AccountPlanSet(_))
    ));
}

mod service_helpers;

#[test]
fn editor_keeps_project_and_template_revisions_independent() {
    use ade_core::{
        store::{Change, ProjectRecord, Store},
        wire::projects::{ProjectOrigin, ProjectState},
    };
    use ade_platform::fake::{FakeConfig, platform};
    use service_helpers::{Core, hello};

    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let path = root.path().join("project");
    let git = path.join(".git");
    std::fs::create_dir_all(&git).unwrap();
    {
        let paths = platform.paths.as_ref();
        let instance = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &instance).unwrap();
        let at = chrono::Utc::now().timestamp_millis();
        store
            .apply(&[Change::PutProject(&ProjectRecord {
                id: PROJECT.into(),
                key: "project".into(),
                name: "Project".into(),
                path: path.to_string_lossy().into_owned(),
                canonical_path: paths.canonicalize(&path).unwrap(),
                file_id: paths.file_id(&path).unwrap(),
                common_dir: paths.canonicalize(&git).unwrap(),
                common_dir_file_id: paths.file_id(&git).unwrap(),
                default_branch: None,
                state: ProjectState::Ok,
                origin: ProjectOrigin::Local,
                added_at: at,
                updated_at: at,
                removed_at: None,
            })])
            .unwrap();
    }

    let mut core = Core::start(platform, machine.another_instance());
    let mut older = core.connect();
    core.greet(&mut *older);
    core.wait_initialized(&mut *older);
    let unsupported = core.request(&mut *older, 2, "account.plan.get", json!({}));
    assert_eq!(unsupported["error"]["code"], "unknown_op");

    drop(older);
    let mut accounts_only = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts"]);
    core.write(&mut *accounts_only, &greeting);
    assert_eq!(
        core.read(&mut *accounts_only)["features"],
        json!(["accounts"])
    );
    core.wait_initialized(&mut *accounts_only);
    let unsupported = core.request(&mut *accounts_only, 2, "account.plan.get", json!({}));
    assert_eq!(unsupported["error"]["code"], "unknown_op");
    drop(accounts_only);

    let mut stream = core.connect();
    greeting["features"] = json!(["accounts", "account_plan"]);
    core.write(&mut *stream, &greeting);
    assert_eq!(
        core.read(&mut *stream)["features"],
        json!(["accounts", "account_plan"])
    );
    core.wait_initialized(&mut *stream);

    let home = root.path().join("account-home");
    std::fs::create_dir_all(&home).unwrap();
    core.write(
        &mut *stream,
        &json!({"t":"req", "id":2, "op":"account.register", "op_id":uuid::Uuid::now_v7(),
            "args":{"client":"codex", "kind":"subscription", "path":home}}),
    );
    let registered = core.read(&mut *stream);
    assert_eq!(registered["ok"], true, "{registered}");

    let mut id = 2;
    let mut send = |op, args| {
        id += 1;
        core.request(&mut *stream, id, op, args)
    };
    let template = send("account.plan.get", json!({}));
    assert_eq!(template["result"]["mode"], "template");
    assert_eq!(template["result"]["plan"], Value::Null);
    let plan = json!({
        "auto_move": true,
        "allowed": [{"account_id": registered["result"]["account"]["id"], "client":"codex",
            "spend_cap": null, "limit_share_percent": null, "five_hour_share_percent": null}],
        "overflow": [],
    });
    let updated = send(
        "account.plan.set",
        json!({"revision": template["result"]["revision"], "plan": plan}),
    );
    assert_eq!(updated["result"]["plan"], plan);

    let project = send("account.plan.get", json!({"project_id": PROJECT}));
    assert_eq!(project["result"]["mode"], "legacy");
    assert_eq!(project["result"]["plan"]["auto_move"], false);
    let args = json!({
        "project_id": PROJECT,
        "revision": project["result"]["revision"],
        "plan": plan,
    });
    let saved = send("account.plan.set", args.clone());
    assert_eq!(saved["result"]["mode"], "managed");
    let conflicted = send("account.plan.set", args);
    assert_eq!(conflicted["error"]["code"], "conflict");
    assert_eq!(
        conflicted["error"]["details"]["revision"],
        saved["result"]["revision"]
    );

    let cleared = send(
        "account.plan.set",
        json!({"revision": updated["result"]["revision"], "plan": null}),
    );
    assert_eq!(cleared["result"]["plan"], Value::Null);
    let project = send("account.plan.get", json!({"project_id": PROJECT}));
    assert_eq!(project["result"]["mode"], "managed");
    assert_eq!(project["result"]["plan"], plan);
    core.stop(&mut *stream);
}
