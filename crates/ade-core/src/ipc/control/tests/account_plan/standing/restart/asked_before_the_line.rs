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
    // The core has read the account at the limit by then, so no reading of its own takes these numbers.
    two_looks(core).await;
    vendor.says(2, now() + 300 * MINUTE);
    let check = json!({"account_id": pair.first.id});
    let checked = owner.req("account.check_sign_in", check).await;
    let told = &ok(&checked)["account"]["sign_in"];
    assert_eq!(told["method"], "claude.ai", "{checked}");
    // No more numbers: a reading of the core's own would show the room only now, and the agent has a
    // minute from then on.
    *vendor.five_hour.lock().unwrap() = None;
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

/// The person signs in with the plan again outside adehq: only the file in the folder changes.
fn signs_in_again(pair: &Pair, written: &str) {
    fs::write(pair.first.home.join(".credentials.json"), written).unwrap();
}

/// Event: the client has named the plan, for this line or a moment ago, and before the line is
/// written somebody signs in outside adehq. That answer does not count any more. Nothing is written
/// and no payer is named, and the next look asks again: the client names the plan, and the line comes
/// once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_after_the_answer_holds_the_line_until_the_plan_is_named_again() {
    if ade_platform::host_os() == ade_platform::HostOs::Macos {
        // The sign-in is in the keychain there, where adehq does not look.
        return;
    }
    for ago in [2 * MINUTE, 0] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let set = at_its_limit(&core, &vendor, &mut owner, &pair, ago).await;
        let Some((dialogue, role)) = set else {
            return;
        };
        let before = asked_who(&vendor);
        let line = Parked::line(&core, &role);
        has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
        assert!(line.0.parks_within(BOUND), "{ago}: the look at the line");
        let first = asked_who(&vendor) - before;
        assert_eq!(first, usize::from(ago > 0), "{ago}: questions before it");

        let next = Parked::line(&core, &role);
        signs_in_again(&pair, "{}");
        drop(line);
        assert!(
            next.0.parks_within(BOUND),
            "{ago}: the look that asks again"
        );
        assert_eq!(dialogue.told(), 0, "{ago}");
        assert_eq!(reasons(&core, &role), Vec::<String>::new(), "{ago}");
        let wait = waits(&mut owner, &pair, &role).await;
        assert_eq!(wait["obstacle"], Value::Null, "{ago}: {wait}");
        assert_eq!(wait["paid_elsewhere"], Value::Null, "{ago}: {wait}");
        drop(next);
        decided(&core, &role, &["sent", "delivered"]).await;
        assert_eq!(dialogue.told(), 1, "{ago}");
        let asked = asked_who(&vendor) - before;
        assert_eq!(asked, first + 1, "{ago}: questions in all");
    }
}

/// Event: somebody signs in again after the second answer too. The client is not asked at every look
/// then: the tab says that nobody knows who is signed in, and a minute later it is asked once more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_that_changes_again_is_asked_about_a_minute_later() {
    if ade_platform::host_os() == ade_platform::HostOs::Macos {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let set = at_its_limit(&core, &vendor, &mut owner, &pair, 2 * MINUTE).await;
    let Some((dialogue, role)) = set else {
        return;
    };
    let before = asked_who(&vendor);
    let mut line = Parked::line(&core, &role);
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    for (n, written) in ["{}", "{ }"].into_iter().enumerate() {
        assert!(line.0.parks_within(BOUND), "the look at the line, {n}");
        assert_eq!(asked_who(&vendor) - before, n + 1, "questions, {n}");
        let next = Parked::line(&core, &role);
        signs_in_again(&pair, written);
        // The one before is dropped, which lets that look go on.
        line = next;
    }
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    assert_eq!(wait["obstacle"], "sign_in_unanswered", "{wait}");
    assert_eq!(wait["paid_elsewhere"], Value::Null, "{wait}");
    two_looks(&core).await;
    assert_eq!(
        asked_who(&vendor) - before,
        2,
        "not before the minute is over"
    );
    assert_eq!(dialogue.told(), 0);

    core.service().pty.age_reset_proofs(MINUTE);
    drop(line);
    decided(&core, &role, &["sent", "delivered"]).await;
    assert_eq!(dialogue.told(), 1);
    assert_eq!(asked_who(&vendor) - before, 3, "questions in all");
}

/// Event: the client has named the plan a moment ago, and before the line is written adehq hears that
/// nobody is signed in any more. The line is not sent. The tab says that the limit is over, also once
/// somebody has signed in, and the person's button goes on from there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_line_goes_out_once_nobody_is_signed_in() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let set = at_its_limit(&core, &vendor, &mut owner, &pair, 0).await;
    let Some((dialogue, role)) = set else {
        return;
    };
    let line = Parked::line(&core, &role);
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    assert!(line.0.parks_within(BOUND), "the look at the line");
    *vendor.method.lock().unwrap() = Some(NOBODY);
    let check = json!({"account_id": pair.first.id});
    let checked = owner.req("account.check_sign_in", check).await;
    let told = &ok(&checked)["account"]["sign_in"];
    assert_eq!(told["state"], "signed_out", "the scene: {checked}");
    drop(line);
    decided(&core, &role, &["account"]).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    two_looks(&core).await;
    assert_eq!(dialogue.told(), 0, "a line without a sign-in: {wait}");

    *vendor.method.lock().unwrap() = None;
    let check = json!({"account_id": pair.first.id});
    ok(&owner.req("account.check_sign_in", check).await);
    two_looks(&core).await;
    let wait = waits(&mut owner, &pair, &role).await;
    assert_eq!(wait["reason"], "limit_reset", "it is lost: {wait}");
}
