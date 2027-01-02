//! The limits and the word about extra charges are those of one sign-in. Once the client has said that
//! it is over, both are gone, and after the next one they are read anew before the first letter comes
//! (docs/contracts/accounts.md 1.7).
use super::{
    changed_payer::{asked_who, later, some_looks},
    changed_wait::{Parked, at_rest, in_time, noted, queued, still_open, waits},
    extra_charges::{answers, line_of},
    lifted::{held, listed, signs_in_anew, takes_long},
    signed_out::{OVER, names_a_payer, without_a_sign_in},
    *,
};
use crate::{
    accounts::moves::RouteFailure, pty::tests_hook, supervisor::recovery_reason::RecoveryEndReason,
    wire::usage::UsageNoneWhy,
};
use rusqlite::OptionalExtension as _;

/// What adehq goes by: the state of the sign-in, how much of the five hours is used, and the extra
/// charges.
fn known(core: &Core, pair: &Pair) -> Value {
    let reading = "SELECT reading FROM account_readings WHERE account_id = ?1";
    let reading: Option<String> = (core.db())
        .query_row(reading, [&pair.first.id], |row| row.get(0))
        .optional()
        .unwrap();
    let reading: Value = reading.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap());
    let handle = store(core);
    let row = handle.lock().unwrap().account(&pair.first.id).unwrap();
    let account = row.unwrap().account;
    json!({
        "sign_in": account.sign_in.state,
        "charges": account.overage,
        "used": reading["windows"][0]["used_percent"],
    })
}

/// The account has 60 percent used and no extra charges, by the person's word.
async fn known_before(core: &Core, owner: &mut Client, pair: &Pair) {
    five_hour(
        core,
        &pair.first,
        (60, now() + 300 * MINUTE),
        now() - 5 * MINUTE,
    );
    let none = json!({"account_id": pair.first.id, "overage": "none"});
    ok(&owner.req("account.update", none).await);
    let known = known(core, pair);
    assert_eq!(known["used"], 60, "the scene: {known}");
    assert_eq!(known["charges"], "none", "the scene: {known}");
}

/// Events: the person signs out, or the sign-in expires. Nothing of it is known any more. The same
/// person signs in again: the new numbers are there once the letter begins a turn. The next letter asks
/// no more than any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limits_are_read_anew_before_the_first_letter_after_a_sign_out() {
    for (method, why) in OVER {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        known_before(&core, &mut owner, &pair).await;
        let scene = (&core, &*vendor, &pair);
        let (mut open, line) = without_a_sign_in(scene, &role, method).await;
        assert_eq!(line["signed_out"], why, "the scene: {line}");
        let gone = known(&core, &pair);
        assert_eq!(gone["used"], Value::Null, "{method}: old limits: {gone}");
        assert_ne!(gone["sign_in"], "signed_in", "{method}: {gone}");

        // The client goes on saying so, and that is asked with the letter and not once more.
        let asked = asked_who(&vendor) + vendor.asked();
        later(&core, 2 * MINUTE);
        wait("the next question", || {
            (asked_who(&vendor) + vendor.asked() > asked).then_some(())
        })
        .await;
        some_looks().await;
        let again = asked_who(&vendor) + vendor.asked() - asked;
        assert_eq!(again, 1, "{method}: questions about a sign-in that is over");

        vendor.says(7, now() + 300 * MINUTE);
        signs_in_anew(&pair, "{ }");
        answers(&vendor, None);
        let asked = vendor.asked();
        later(&core, 2 * MINUTE);
        let what = format!("the letter after the new sign-in, {method}");
        let answer = in_time(&mut open, &what).await;
        let now_known = known(&core, &pair);
        println!(
            "{method}: {} questions, {now_known}",
            vendor.asked() - asked
        );
        assert_eq!(ok(&answer)["state"], "met", "{method}: {answer}");
        assert_eq!(now_known["sign_in"], "signed_in", "{method}: {now_known}");
        assert_eq!(now_known["charges"], "unknown", "{method}: {now_known}");
        // On Windows adehq has no question about the limits.
        let new = if has_a_probe() { json!(7) } else { Value::Null };
        assert_eq!(now_known["used"], new, "{method}: the turn began first");

        let asked = asked_who(&vendor) + vendor.asked();
        later(&core, 2 * MINUTE);
        let mut next = waits(&core, &role, 20_000).await;
        letter(&core, &pair, &role);
        ok(&in_time(&mut next, "the next letter").await);
        // The one question who pays, which is about the limits where adehq can ask that.
        let again = asked_who(&vendor) + vendor.asked() - asked;
        assert_eq!(again, 1, "{method}: read once more");
    }
}

/// The account has 60 percent used and can charge extra, both by the client's own word. `person`: what
/// the person has said of the charges, which the client's word stands over. adehq asks the client only
/// who is signed in, as it does for each account on Windows.
pub(super) async fn known_by_the_client(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    person: &str,
) {
    let word = json!({"account_id": pair.first.id, "overage": person});
    ok(&owner.req("account.update", word).await);
    let reset = now() + 300 * MINUTE;
    five_hour(core, &pair.first, (60, reset), now() - 5 * MINUTE);
    says_only_who_is_signed_in(core, pair);
    let handle = store(core);
    {
        let store = handle.lock().unwrap();
        let mut row = store.account(&pair.first.id).unwrap().unwrap();
        let word = json!({"source": "claude_usage", "answer": "possible", "at": now()});
        let word = serde_json::from_value(word).unwrap();
        (store.save_charge_observation(&mut row, word, now())).unwrap();
    }
    let known = known(core, pair);
    assert_eq!(known["used"], 60, "the scene: {known}");
    assert_eq!(known["charges"], "possible", "the scene: {known}");
}

/// The client gives this account no numbers, so from now on it is asked only who is signed in.
pub(super) fn says_only_who_is_signed_in(core: &Core, pair: &Pair) {
    let handle = store(core);
    let mut store = handle.lock().unwrap();
    let mut row = store.account(&pair.first.id).unwrap().unwrap();
    let why = Some(UsageNoneWhy::ClaudePlanUnsupported);
    let reading = row.account.limits.clone();
    (store.save_claude_limits(&mut row, reading, why, now())).unwrap();
}

/// Why adehq would start nothing on the account by itself now.
fn own_start(core: &Core, pair: &Pair) -> String {
    let row = store(core).lock().unwrap().account(&pair.first.id).unwrap();
    let env = ade_platform::Environment::new();
    match (core.service()).new_plan_route(&row.unwrap(), core.root.path(), &env) {
        Ok(()) => "it starts".into(),
        Err(RouteFailure::Wait(why)) => why.into(),
        Err(RouteFailure::GiveUp(RecoveryEndReason::SignIn)) => "SignIn".into(),
        Err(RouteFailure::GiveUp(RecoveryEndReason::Metered)) => "Metered".into(),
        Err(RouteFailure::GiveUp(_)) => "another reason".into(),
    }
}

/// Events: the client is asked who pays, and before it answers a key comes into the settings. It says
/// that the sign-in is over. The tab names the key, and what the client told of the old sign-in is gone
/// at once. A "none" of the person stays, and nothing starts on it, neither by itself nor by the
/// person's press. The key goes and somebody signs in: the new limits are there before the first letter,
/// and that "none" is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_told_beside_another_payer_ends_what_was_known() {
    for ((over, _), person) in [(OVER[0], "unknown"), (OVER[0], "none"), (OVER[1], "none")] {
        let method = format!("{over}, the person said {person}");
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        known_by_the_client(&core, &mut owner, &pair, person).await;
        let mut open = waits(&core, &role, 60_000).await;
        let answer = takes_long(&vendor);
        let asked = asked_who(&vendor);
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        wait("the question", || {
            (asked_who(&vendor) > asked).then_some(())
        })
        .await;
        let key = Names::Key.written(&core, &pair.first);
        answer.send(Some(over)).unwrap();
        wait("the answer beside the key", || {
            (traced(&core, "changed_payer.unpaid") > 0).then_some(())
        })
        .await;
        let gone = known(&core, &pair);
        assert_eq!(gone["used"], Value::Null, "{method}: old limits: {gone}");
        assert_eq!(gone["charges"], person, "{method}: old charges: {gone}");
        assert_ne!(gone["sign_in"], "signed_in", "{method}: {gone}");
        let line = names_a_payer(&core, &role).await;
        assert_eq!(line["paid_elsewhere"]["kind"], "key", "{method}: {line}");
        assert_eq!(line["signed_out"], Value::Null, "{method}: {line}");
        assert!(still_open(&core, &role), "{method}: the wait ended");
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");

        fs::remove_file(key).unwrap();
        let refused = own_start(&core, &pair);
        assert_eq!(refused, "SignIn", "{method}: a start on the old word");
        let start = json!({
            "project_id": pair.project, "role": {"key": "late", "title": "late"},
            "client": "claude_code", "account_id": pair.first.id, "cwd": {"kind": "project"},
            "control": {"set": "worker"},
        });
        let pressed = owner.mutation("agent.start", start, Uuid::now_v7()).await;
        let why = if over == NOBODY {
            "signed_out"
        } else {
            "expired"
        };
        assert_eq!(
            pressed["error"]["details"]["reason"], why,
            "{method}: a person's start on the old word: {pressed}"
        );
        assert_no_launch(&core);
        vendor.says(7, now() + 300 * MINUTE);
        signs_in_anew(&pair, "{ }");
        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let what = format!("the letter once the key is gone, {method}");
        let come = in_time(&mut open, &what).await;
        let now_known = known(&core, &pair);
        assert_eq!(ok(&come)["state"], "met", "{method}: {come}");
        // On Windows adehq has no question about the limits.
        let new = if has_a_probe() { json!(7) } else { Value::Null };
        assert_eq!(now_known["used"], new, "{method}: the turn began first");
        assert_eq!(now_known["charges"], "unknown", "{method}: {now_known}");
        let refused = own_start(&core, &pair);
        assert_eq!(refused, "Metered", "{method}: a start on the new sign-in");
    }
}

/// Events: the client is asked who pays, and before it answers adehq stores another sign-in for the
/// account. The answer is about the one before: nobody is signed in, or it has expired. It takes nothing
/// from the new sign-in and does not reach the tab. The client is asked again: the letter says so while
/// it waits, and comes once. The folder looks as before, as it does on macOS.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_word_about_the_sign_in_before_does_not_reach_the_tab() {
    for (method, _) in OVER {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        known_by_the_client(&core, &mut owner, &pair, "unknown").await;
        let mut open = waits(&core, &role, 60_000).await;
        let answer = takes_long(&vendor);
        let asked = asked_who(&vendor);
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        wait("the question", || {
            (asked_who(&vendor) > asked).then_some(())
        })
        .await;
        let handle = store(&core);
        {
            let mut store = handle.lock().unwrap();
            let mut row = store.account(&pair.first.id).unwrap().unwrap();
            let mut anew = row.account.sign_in.clone();
            anew.checked_at = Some(timestamp(now() + 1));
            let stored = store.save_account_sign_in(&mut row, anew, now()).unwrap();
            assert!(stored, "the scene: another sign-in");
        }
        let heard = || {
            traced(&core, "changed_payer.unanswered") + traced(&core, "changed_payer.late_answer")
        };
        let before = heard();
        answer.send(Some(method)).unwrap();
        wait("the late answer", || (heard() > before).then_some(())).await;
        some_looks().await;
        let line = held(&core, &role).await;
        assert_eq!(line, Value::Null, "{method}: an old answer on the tab");
        let kept = known(&core, &pair);
        assert_eq!(kept["sign_in"], "signed_in", "{method}: {kept}");
        assert_eq!(kept["used"], 60, "{method}: the new limits: {kept}");
        assert!(still_open(&core, &role), "{method}: the wait ended");
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");
        let id = "SELECT id FROM messages WHERE to_role_id = ?1";
        let id = (core.db()).query_row(id, [role.id.as_str()], |row| row.get::<_, String>(0));
        let id = json!(id.unwrap());
        let mut kept = Value::Null;
        for _ in 0..40 {
            kept = listed(&mut owner, &pair, &id).await["kept"].clone();
            if !kept.is_null() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert_eq!(kept, "asking", "{method}: what the letter says meanwhile");

        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let come = in_time(&mut open, "the letter after the next question").await;
        let messages = ok(&come)["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1, "{method}: {come}");
        noted(&core, &role).await;
    }
}

/// Where adehq is about to store the sign-in that the client has just named.
const RENEWAL: &str = "claude sign-in renewal";

/// What is stored of the account: which folder it is, and who is signed in there.
fn registered(core: &Core, pair: &Pair) -> (Value, Value) {
    let handle = store(core);
    let row = handle.lock().unwrap().account(&pair.first.id).unwrap();
    let row = row.unwrap();
    (json!(row.file_id), json!(row.account.sign_in))
}

/// Events: nobody is signed in and a letter waits. Somebody signs in, the client names the plan, and
/// before adehq has stored that, another folder stands at the account's path. The answer was about the
/// folder before: nothing of it is stored, no limits are read for it, the letter waits, and adehq asks
/// again. `taken`: the person has said meanwhile that the new folder is this account, and nobody is
/// signed in there. Otherwise adehq does not know the folder yet, and no client can be started in it.
async fn a_plan_named_for_the_folder_before(taken: bool) {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    known_before(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (_open, line) = without_a_sign_in(scene, &role, OVER[0].0).await;
    assert_eq!(line["signed_out"], OVER[0].1, "the scene: {line}");
    let (before, _) = registered(&core, &pair);

    let renewal = Parked(tests_hook::park_at(RENEWAL, &pair.first.id));
    vendor.says(7, now() + 300 * MINUTE);
    signs_in_anew(&pair, "{ }");
    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    let reached = tokio::time::timeout(BOUND, renewal.0.arrived()).await;
    reached.expect("the scene: adehq was not about to store the new sign-in");

    let home = &pair.first.home;
    let name = home.file_name().unwrap().to_str().unwrap();
    fs::rename(home, home.with_file_name(format!("{name}-before"))).unwrap();
    fs::create_dir(home).unwrap();
    let service = core.service();
    let paths = &service.platform.paths;
    if json!(paths.file_id(home).unwrap()) == before {
        let canonical = paths.canonicalize(home).unwrap();
        let replacement = serde_json::from_value(json!("replacement-account-folder")).unwrap();
        core.machine.set_faults(|faults| {
            faults.paths.file_id_override = Some((canonical.as_path().to_owned(), replacement));
        });
    }
    assert_ne!(
        json!(paths.file_id(home).unwrap()),
        before,
        "the scene: the replacement is a different folder"
    );
    fs::write(home.join(".credentials.json"), "{  }").unwrap();
    if taken {
        answers(&vendor, Some(OVER[0].0));
        let (service, id) = (core.service(), pair.first.id.clone());
        let taking = tokio::task::spawn_blocking(move || service.same_account(&id, None));
        let taken = taking.await.unwrap();
        assert!(taken.is_ok(), "the scene: the new folder was not taken");
    }
    some_looks().await;
    let (folder, sign_in) = registered(&core, &pair);
    assert_eq!(
        folder != before,
        taken,
        "the scene: the folder that is stored"
    );
    let limits = (vendor.asked(), known(&core, &pair)["used"].clone());
    let late = traced(&core, "changed_payer.late_answer");
    let tries =
        || traced(&core, "changed_payer.unanswered") + traced(&core, "changed_payer.late_answer");
    let asked = (asked_who(&vendor) + vendor.asked(), tries());

    renewal.0.open();
    let mut told_late = false;
    for _ in 0..40 {
        told_late = traced(&core, "changed_payer.late_answer") > late;
        if told_late {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    some_looks().await;
    let stored = registered(&core, &pair);
    assert_eq!(stored, (folder, sign_in), "the answer of the folder before");
    let read = (vendor.asked(), known(&core, &pair)["used"].clone());
    assert_eq!(read, limits, "limits were read for the folder before");
    assert_eq!(queued(&core, &role), 1, "the letter was taken");
    assert!(still_open(&core, &role), "the wait ended");
    assert!(told_late, "the answer was not left as a late one");

    later(&core, 2 * MINUTE);
    if taken {
        wait("the next question", || {
            (asked_who(&vendor) + vendor.asked() > asked.0).then_some(())
        })
        .await;
    } else {
        // No client is started in a folder that adehq does not know.
        wait("the next try", || (tries() > asked.1 + 1).then_some(())).await;
        assert_eq!(queued(&core, &role), 1, "the letter was taken later");
    }
}

/// The folder at the same path is another one, and adehq has not been told so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_named_before_the_folder_was_replaced_renews_nothing() {
    a_plan_named_for_the_folder_before(false).await;
}

/// The same, and the person has already said that the new folder is this account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_named_before_another_folder_was_taken_renews_nothing() {
    a_plan_named_for_the_folder_before(true).await;
}

/// Events: the sign-in expires, and another person signs in with a subscription that can charge extra.
/// That is known before the first letter begins a turn, in place of the earlier "none".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_extra_charges_of_another_subscription_are_known_before_the_letter() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    known_before(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (mut open, _) = without_a_sign_in(scene, &role, EXPIRED).await;

    let home = pair.first.home.clone();
    vendor.extra_usage.lock().unwrap().insert(home, true);
    signs_in_anew(&pair, "{ }");
    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    let answer = in_time(&mut open, "the letter on another subscription").await;
    let now_known = known(&core, &pair);
    assert_eq!(ok(&answer)["state"], "met", "{answer}");
    let charges = if has_a_probe() { "possible" } else { "unknown" };
    assert_eq!(now_known["charges"], charges, "the turn began first");
}

/// Event: after the new sign-in the client gives no numbers that adehq can read. They stay unknown, and
/// the letter comes all the same, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_comes_once_where_the_new_limits_cannot_be_read() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    known_before(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (mut open, _) = without_a_sign_in(scene, &role, NOBODY).await;
    // Without numbers its answer is unreadable.
    signs_in_anew(&pair, "{ }");
    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    let answer = in_time(&mut open, "the letter without new limits").await;
    let now_known = known(&core, &pair);
    let messages = ok(&answer)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{answer}");
    assert_eq!(now_known["used"], Value::Null, "{now_known}");
    assert_eq!(now_known["charges"], "unknown", "{now_known}");
    noted(&core, &role).await;
}

/// Events: the person has signed in again, and signs out while the limits are read. The letter is held
/// with its line, and comes once after the next sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_lost_again_during_the_reading_loses_no_letter() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    known_before(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (mut open, _) = without_a_sign_in(scene, &role, NOBODY).await;
    vendor.says(7, now() + 300 * MINUTE);
    // The first question names the plan, the second one is the reading.
    let reading = vendor.asked() + 2;
    *vendor.then.lock().unwrap() = Some((reading, Then::Nobody));
    signs_in_anew(&pair, "{ }");
    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    wait("the reading", || (vendor.asked() >= reading).then_some(())).await;
    some_looks().await;
    assert!(still_open(&core, &role), "a turn began without a sign-in");
    assert_eq!(queued(&core, &role), 1, "the letter was taken");
    let line = line_of(&core, &role).await;
    assert_eq!(
        line["signed_out"], "nobody",
        "held without its line: {line}"
    );

    signs_in_anew(&pair, "{  }");
    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    let answer = in_time(&mut open, "the letter after the next sign-in").await;
    let messages = ok(&answer)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{answer}");
    noted(&core, &role).await;
}

/// Event: the person stops the agent while the limits are read. Nothing begins a turn there any more,
/// and the letter stays in the mailbox.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_the_reading_wins() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    known_before(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (_open, _) = without_a_sign_in(scene, &role, NOBODY).await;
    vendor.says(7, now() + 300 * MINUTE);
    let reading = vendor.asked() + 2;
    *vendor.then.lock().unwrap() = Some((reading, Then::Silent));
    signs_in_anew(&pair, "{ }");
    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    wait("the reading", || (vendor.asked() >= reading).then_some(())).await;
    some_looks().await;
    assert!(still_open(&core, &role), "a turn began before the numbers");

    let stop = json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
        "grace_ms": 0});
    ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
    *vendor.then.lock().unwrap() = None;
    some_looks().await;
    assert_eq!(
        queued(&core, &role),
        1,
        "the letter went to a stopped agent"
    );
}

/// Event: the plan pays as before, and a letter comes while the client is asked once more. It waits for
/// that question only, with the one that began it, and no line comes on the tab meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_during_an_ordinary_question_waits_for_that_one_without_a_line() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let mut open = waits(&core, &role, 60_000).await;
    later(&core, 2 * MINUTE);
    let answer = takes_long(&vendor);
    letter(&core, &pair, &role);
    some_looks().await;
    letter(&core, &pair, &role);
    for _ in 0..20 {
        assert_eq!(held(&core, &role).await, Value::Null, "a line on the tab");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(still_open(&core, &role), "nobody was asked");
    assert_eq!(queued(&core, &role), 2, "the scene");
    answer.send(None).unwrap();
    let come = in_time(&mut open, "both letters after the one question").await;
    let messages = ok(&come)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "{come}");
    assert_eq!(held(&core, &role).await, Value::Null, "a line after it");
}

/// Events: after a sign-out somebody signs in, and the first question gets no answer. The letter waits
/// as with any silence, and comes once the client answers. On macOS adehq does not see that sign-in, so
/// until then the tab goes on saying what the client has said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_without_an_answer_after_a_sign_out_holds_nothing_for_good() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (mut open, _) = without_a_sign_in(scene, &role, NOBODY).await;
    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        signs_in_anew(&pair, "{ }");
    }
    answers(&vendor, Some("silent"));
    let before = asked_who(&vendor);
    later(&core, 2 * MINUTE);
    wait("the question", || {
        (asked_who(&vendor) > before).then_some(())
    })
    .await;
    some_looks().await;
    let line = line_of(&core, &role).await;
    assert!(line["id"].is_string(), "held without a line: {line}");
    let unseen = ade_platform::host_os() == ade_platform::HostOs::Macos;
    let says = if unseen { json!("nobody") } else { Value::Null };
    assert_eq!(line["signed_out"], says, "{line}");

    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    let come = in_time(&mut open, "the letter after the silence").await;
    let messages = ok(&come)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{come}");
}
