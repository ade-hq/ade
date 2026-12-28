use super::*;

const APP: &str = "document_language";
const PROJECT: &str = "project_document_language";

fn check(response: &Value, value: &str, configured: bool) {
    let result = ok(response);
    assert_eq!(result["value"], value, "{result}");
    assert_eq!(result["configured"], configured, "{result}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_phone_reads_writes_and_resets_only_the_document_language_ids() {
    let mut core = start();
    let mut owner = person(&core).await;
    let first = core.project("first");
    let second = core.project("second");
    let app = json!({"id":APP});
    let project = json!({"id":PROJECT,"project_id":first});
    let other = json!({"id":PROJECT,"project_id":second});
    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let lan = owner
        .req(
            "lan.configure",
            json!({"enabled":true,"port":address.port()}),
        )
        .await;
    assert_eq!(ok(&lan)["state"], "listening");
    let code = ok(&owner.req("lan.pairing_code", json!({})).await)["code"].clone();
    let mut pairing = Phone::connect(address, json!({"scheme":"phone-pairing"}));
    let pair = pairing.req("device.pair", &json!({"code":code,"name":"Fixture phone"}));
    let paired = ok(&pair);
    let mut phone = Phone::connect(
        address,
        json!({"scheme":"phone-session","proof":paired["token"]}),
    );

    check(&phone.req("settings.get", &app), "en", false);
    check(&phone.req("settings.get", &project), "inherit", false);
    for (id, named, value) in [(APP, &app, "ru"), (PROJECT, &project, "en")] {
        let mut set = named.clone();
        set["value"] = json!(value);
        check(&phone.req("settings.set", &set), value, true);
        check(&phone.req("settings.get", named), value, true);
        assert_eq!(
            ok(&owner.req("settings.get", named.clone()).await)["setting"]["id"],
            id
        );
        check(
            &phone.req("settings.reset", named),
            if id == APP { "en" } else { "inherit" },
            false,
        );
        check(&phone.req("settings.set", &set), value, true);
    }
    check(&phone.req("settings.get", &other), "inherit", false);
    for (op, args) in [
        ("settings.get", json!({"id":"theme"})),
        ("settings.set", json!({"id":"theme","value":"dark"})),
        ("settings.reset", json!({"id":"theme"})),
    ] {
        reason(&phone.req(op, &args), "owner_only");
    }
    let refused = phone.req("settings.set", &json!({"id":APP,"value":"system"}));
    assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
    assert_eq!(refused["error"]["details"]["expected"], "ru, en");
    ok(&owner
        .req("device.revoke", json!({"device_id":paired["device_id"]}))
        .await);
    let bye: Value = serde_json::from_str(phone.0.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(bye["t"], "bye", "{bye}");
    assert_eq!(bye["code"], "capability_revoked", "{bye}");
    drop(phone);
    drop(pairing);
    drop(owner);
    core.restart();
    let mut owner = person(&core).await;
    check(&owner.req("settings.get", app).await, "ru", true);
    check(
        &owner.req("settings.get", project.clone()).await,
        "en",
        true,
    );
    let mut inherit = project.clone();
    inherit["value"] = json!("inherit");
    check(&owner.req("settings.set", inherit).await, "inherit", false);
    check(&owner.req("settings.get", project).await, "inherit", false);
}
