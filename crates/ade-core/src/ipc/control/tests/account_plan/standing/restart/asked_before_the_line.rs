//! A dialogue that stands after its reset: the client is asked who pays right before the line, as it is
//! before the restart of a terminal (docs/contracts/recovery.md, a role that stands at its limit).
use super::*;

/// An agent in the dialogue at its limit, which adehq may send on. Its client named the plan `ago`.
async fn at_its_limit(
    core: &Core,
    vendor: &Vendor,
    owner: &mut Client,
    pair: &Pair,
    ago: i64,
) -> Option<(Arc<Dialogue>, Role)> {
    let dialogue = Dialogue::install(core).await?;
    let role = dialogue.limited(core, owner, pair).await;
    allow(owner, &role, "ade", &["reset"], 0).await;
    vendor.says(2, now() + 300 * MINUTE);
    let check = json!({"account_id": pair.first.id});
    let checked = owner.req("account.check_sign_in", check).await;
    let told = &ok(&checked)["account"]["sign_in"];
    assert_eq!(told["method"], "claude.ai", "{checked}");
    core.service().accounts.proofs.age_plans(ago);
    Some((dialogue, role))
}

/// How often the client was asked who is signed in.
fn asked_who(vendor: &Vendor) -> usize {
    vendor.status_after.lock().unwrap().len()
}

/// Events: while the agent stood at its limit, the person has signed in outside adehq with a key, or
/// with a sign-in that may be billed by use, or nothing has changed. Only the client knows it. It is
/// asked once, and only the plan gets the line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_is_asked_who_pays_right_before_the_line() {
    for (method, payer) in [
        (Some("api_key"), Some("key")),
        (Some("oauth_token"), Some("way")),
        (None, None),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let set = at_its_limit(&core, &vendor, &mut owner, &pair, 2 * MINUTE).await;
        let Some((dialogue, role)) = set else {
            return;
        };
        *vendor.method.lock().unwrap() = method;
        let before = asked_who(&vendor);
        has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
        println!("{method:?}");
        if let Some(kind) = payer {
            decided(&core, &role, &["account"]).await;
            let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
            two_looks(&core).await;
            assert_eq!(dialogue.told(), 0, "{method:?}");
            assert_eq!(wait["paid_elsewhere"], json!({"kind": kind}), "{wait}");
        } else {
            decided(&core, &role, &["sent", "delivered"]).await;
            assert_eq!(dialogue.told(), 1);
        }
        assert_eq!(asked_who(&vendor) - before, 1, "{method:?}: questions");
    }
}

/// Event: the client says nothing when it is asked. No line is written, and the tab says why. A
/// minute later it is asked again and names the plan: the line goes out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_client_holds_the_line_back_until_it_names_the_plan() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let set = at_its_limit(&core, &vendor, &mut owner, &pair, 2 * MINUTE).await;
    let Some((dialogue, role)) = set else {
        return;
    };
    *vendor.method.lock().unwrap() = Some("silent");
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    assert_eq!(wait["obstacle"], "sign_in_unanswered", "{wait}");
    let asked = asked_who(&vendor);
    two_looks(&core).await;
    assert_eq!(asked_who(&vendor), asked, "not before the minute is over");
    assert_eq!(dialogue.told(), 0);
    assert_eq!(reasons(&core, &role), Vec::<String>::new());

    *vendor.method.lock().unwrap() = None;
    core.service().pty.age_reset_proofs(MINUTE);
    decided(&core, &role, &["sent", "delivered"]).await;
    assert_eq!(dialogue.told(), 1);
}

/// Events: the client has named the plan a moment ago, and since then nothing has happened, or the
/// person has signed in with a key outside adehq. The answer serves the line only while the sign-in is
/// the one that it was given for (docs/contracts/accounts.md 1.5, rule 9).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_of_this_minute_serves_the_line_while_the_same_sign_in_is_there() {
    for key in [false, true] {
        if key && ade_platform::host_os() == ade_platform::HostOs::Macos {
            // The sign-in is in the keychain there, where adehq does not look.
            continue;
        }
        let (core, vendor, mut owner, pair) = fixture().await;
        let set = at_its_limit(&core, &vendor, &mut owner, &pair, 0).await;
        let Some((dialogue, role)) = set else {
            return;
        };
        if key {
            let file = pair.first.home.join(".claude.json");
            let text = fs::read_to_string(&file).unwrap_or_else(|_| "{}".into());
            let mut state: Value = serde_json::from_str(&text).unwrap();
            state["primaryApiKey"] = json!("fixture");
            fs::write(file, state.to_string()).unwrap();
            *vendor.method.lock().unwrap() = Some("api_key");
        }
        let before = asked_who(&vendor);
        has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
        println!("a key since: {key}");
        if key {
            decided(&core, &role, &["account"]).await;
        } else {
            decided(&core, &role, &["sent", "delivered"]).await;
        }
        assert_eq!(dialogue.told(), usize::from(!key));
        let asked = asked_who(&vendor) - before;
        assert_eq!(asked, usize::from(key), "a key since: {key}");
    }
}
