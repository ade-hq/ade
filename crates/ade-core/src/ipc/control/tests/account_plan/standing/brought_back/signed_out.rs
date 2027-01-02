//! The client has said that nobody is signed in there, or that the sign-in has expired. That is no
//! other payer, and no silence either: the tab says which of the two it is, and only a new sign-in
//! brings what waits (docs/contracts/accounts.md 1.7).
use super::{
    changed_payer::{asked_who, later, some_looks},
    changed_wait::{at_rest, in_time, noted, queued, still_open, waits},
    extra_charges::{answers, line_of},
    lifted::{held, press, signs_in_anew},
    *,
};

pub(super) const OVER: [(&str, &str); 2] = [(NOBODY, "nobody"), (EXPIRED, "expired")];

/// A letter waits in an open wait of the agent, since no sign-in is there any more. Gives the wait and
/// what the tab says.
pub(super) async fn without_a_sign_in(
    (core, vendor, pair): (&Core, &Vendor, &Pair),
    role: &Role,
    method: &'static str,
) -> (Client, Value) {
    let open = waits(core, role, 60_000).await;
    signs_in_anew(pair, "{}");
    answers(vendor, Some(method));
    later(core, 2 * MINUTE);
    letter(core, pair, role);
    let line = line_of(core, role).await;
    (open, line)
}

/// Events: the person signs out, or the sign-in expires, and a letter comes. It waits, and the tab says
/// which of the two it is. The same person signs in again: the letter comes by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tab_says_that_nobody_is_signed_in_until_somebody_is() {
    for (method, why) in OVER {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let scene = (&core, &*vendor, &pair);
        let (mut open, line) = without_a_sign_in(scene, &role, method).await;
        assert_eq!(line["signed_out"], why, "{method}: the tab says {line}");
        assert_eq!(line["paid_elsewhere"], Value::Null, "{method}: {line}");
        some_looks().await;
        assert!(still_open(&core, &role), "{method}: the wait ended");
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");

        signs_in_anew(&pair, "{ }");
        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let what = format!("the letter after the new sign-in, {method}");
        let answer = in_time(&mut open, &what).await;
        assert_eq!(ok(&answer)["state"], "met", "{method}: {answer}");
        noted(&core, &role).await;
        assert_eq!(held(&core, &role).await, Value::Null, "{method}: the line");
    }
}

/// Events: the same, and then somebody signs in with a key, or with a sign-in that may be billed by
/// use. The letter goes on waiting, and the line is that of the payer who has come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_or_a_token_after_that_is_another_payer() {
    for ((over, _), (method, kind)) in OVER
        .into_iter()
        .zip([("api_key", "key"), ("oauth_token", "way")])
    {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let scene = (&core, &*vendor, &pair);
        let (_open, line) = without_a_sign_in(scene, &role, over).await;
        assert!(line["signed_out"].is_string(), "{over}: the scene: {line}");

        signs_in_anew(&pair, "{ }");
        answers(&vendor, Some(method));
        later(&core, 2 * MINUTE);
        let line = names_a_payer(&core, &role).await;
        assert_eq!(line["paid_elsewhere"]["kind"], kind, "{method}: {line}");
        assert_eq!(line["signed_out"], Value::Null, "{method}: {line}");
        some_looks().await;
        assert!(still_open(&core, &role), "{method}: the wait ended");
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");
    }
}

/// The client is asked once more and says this.
pub(super) async fn says_next(core: &Core, vendor: &Vendor, method: Option<&'static str>) {
    let questions = || asked_who(vendor) + vendor.asked();
    let before = questions();
    answers(vendor, method);
    later(core, 2 * MINUTE);
    wait("the next question", || (questions() > before).then_some(())).await;
    some_looks().await;
}

/// What the tab says once it names a payer.
pub(super) async fn names_a_payer(core: &Core, role: &Role) -> Value {
    let mut line = Value::Null;
    for _ in 0..40 {
        line = held(core, role).await;
        if line["paid_elsewhere"].is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    line
}

/// Event: another person signs in to the same folder with a subscription of their own. adehq cannot
/// tell the two apart, a plan pays, and the letters go on. This is the limit that the contract names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subscription_of_another_person_in_the_folder_goes_on() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let mut open = waits(&core, &role, 20_000).await;
    signs_in_anew(&pair, "{ }");
    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    let answer = in_time(&mut open, "the letter on another subscription").await;
    assert_eq!(ok(&answer)["state"], "met", "{answer}");
    assert_eq!(held(&core, &role).await, Value::Null, "a line");
}

/// Events: the client says nothing, and the person begins to press. Meanwhile it says that nobody is
/// signed in. The press was for the silence, so it lets nothing through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_at_the_silence_does_not_answer_for_nobody() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (_open, silent) = without_a_sign_in(scene, &role, "silent").await;
    assert!(silent["id"].is_string(), "the scene: {silent}");
    assert_eq!(silent["signed_out"], Value::Null, "{silent}");

    answers(&vendor, Some(NOBODY));
    later(&core, 2 * MINUTE);
    let mut nobody = Value::Null;
    for _ in 0..40 {
        nobody = held(&core, &role).await;
        if nobody["signed_out"].is_string() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(nobody["signed_out"], "nobody", "{nobody}");
    assert_eq!(nobody["since"], silent["since"], "since when it waits");
    let answer = press(&core, &role, &silent).await;
    assert_eq!(
        answer["error"]["details"]["reason"], "payer_changed",
        "a press for the silence: {answer}"
    );
    some_looks().await;
    assert_eq!(queued(&core, &role), 1, "the letter was taken");
}

/// Events: the client says nothing, then that nobody is signed in or that the sign-in has expired, and
/// then nothing again, all about one sign-in. A press at the first line lets nothing through any more,
/// and the tab goes on saying what the client has said. Once another sign-in is in the folder its
/// silence is another one, and the old press is none for it either. On macOS adehq does not see that
/// sign-in, so there the tab says the same until the client answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silence_after_a_sign_out_brings_no_older_line_back() {
    for (method, why) in OVER {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let scene = (&core, &*vendor, &pair);
        let (mut open, first) = without_a_sign_in(scene, &role, "silent").await;
        assert!(first["id"].is_string(), "the scene: {first}");
        assert_eq!(first["signed_out"], Value::Null, "the scene: {first}");
        says_next(&core, &vendor, Some(method)).await;
        let over = held(&core, &role).await;
        assert_eq!(over["signed_out"], why, "{method}: the scene: {over}");

        says_next(&core, &vendor, Some("silent")).await;
        let line = held(&core, &role).await;
        let answer = press(&core, &role, &first).await;
        assert_eq!(
            answer["error"]["details"]["reason"], "payer_changed",
            "{method}: an old press lets it through: {answer}, the tab says {line}"
        );
        assert_eq!(
            line["signed_out"], why,
            "{method}: a silence took its place: {line}"
        );
        some_looks().await;
        assert!(still_open(&core, &role), "{method}: the wait ended");
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");

        if ade_platform::host_os() != ade_platform::HostOs::Macos {
            signs_in_anew(&pair, "{  }");
        }
        says_next(&core, &vendor, Some("silent")).await;
        let next = line_of(&core, &role).await;
        assert!(next["id"].is_string(), "{method}: held without a line");
        let unseen = ade_platform::host_os() == ade_platform::HostOs::Macos;
        let says = if unseen { json!(why) } else { Value::Null };
        assert_eq!(next["signed_out"], says, "{method}: {next}");
        assert_ne!(next["id"], first["id"], "{method}: one id for two silences");
        let answer = press(&core, &role, &first).await;
        assert_eq!(
            answer["error"]["details"]["reason"], "payer_changed",
            "{method}: a press for the silence before: {answer}"
        );
        comes_after_a_sign_in(scene, &role, &mut open).await;
    }
}

/// Events: nobody is signed in any more or the sign-in has expired, and then the client says nothing. The
/// person signs in in a terminal outside adehq and does nothing in adehq. The next question, 65 s after
/// the last one, takes the line away, and the letter comes once. That holds as well where adehq does not
/// see the new sign-in, as on macOS: here the folder then looks as it did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_outside_adehq_ends_the_line_at_the_next_question_also_after_a_silence() {
    for (method, why) in OVER {
        for seen in [true, false] {
            let what = format!("{method}, seen: {seen}");
            let (core, vendor, mut owner, pair) = fixture().await;
            let role = at_rest(&core, &mut owner, &pair).await;
            let scene = (&core, &*vendor, &pair);
            let (mut open, line) = without_a_sign_in(scene, &role, method).await;
            assert_eq!(line["signed_out"], why, "{what}: the scene: {line}");
            says_next(&core, &vendor, Some("silent")).await;
            let line = held(&core, &role).await;
            assert_eq!(line["signed_out"], why, "{what}: after the silence: {line}");
            assert!(still_open(&core, &role), "{what}: the wait ended");

            if seen {
                signs_in_anew(&pair, "{ }");
            }
            answers(&vendor, None);
            later(&core, 66_000);
            comes_once(
                scene,
                &role,
                &mut open,
                &format!("a sign-in outside, {what}"),
            )
            .await;
            assert_eq!(held(&core, &role).await, Value::Null, "{what}: the line");
        }
    }
}

/// Event: a page asks to let the agent go on although nobody is signed in there, or the sign-in has
/// expired. A letter would be spent on a turn that fails, so the core refuses it. The letter waits, and
/// comes once after the sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_letter_is_delivered_before_a_sign_in_is_back() {
    for (method, _) in OVER {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let scene = (&core, &*vendor, &pair);
        let (mut open, line) = without_a_sign_in(scene, &role, method).await;
        assert!(line["signed_out"].is_string(), "the scene: {line}");
        let answer = press(&core, &role, &line).await;
        assert_eq!(
            answer["error"]["details"]["reason"], "signed_out",
            "{method}: a press without a sign-in: {answer}"
        );
        some_looks().await;
        assert!(still_open(&core, &role), "{method}: the wait ended");
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");
        assert_eq!(held(&core, &role).await, line, "{method}: the line");
        comes_after_a_sign_in((&core, &*vendor, &pair), &role, &mut open).await;
    }
}

/// Events: the client says nothing, and the person lets the agent go on. Then the client says that
/// nobody is signed in, or that the sign-in has expired. The person's word was for the silence, so from
/// then on a letter waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_for_the_silence_is_none_for_nobody() {
    for (method, why) in OVER {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let scene = (&core, &*vendor, &pair);
        let (mut open, silent) = without_a_sign_in(scene, &role, "silent").await;
        ok(&press(&core, &role, &silent).await);
        ok(&in_time(&mut open, "the letter after the press").await);
        noted(&core, &role).await;

        // The client is asked again, before the next letter or with it. adehq promises neither: a
        // letter that is there first still comes on the person's word.
        let questions = || asked_who(&vendor) + vendor.asked();
        let before = questions();
        answers(&vendor, Some(method));
        later(&core, 2 * MINUTE);
        let mut open = waits(&core, &role, 60_000).await;
        letter(&core, &pair, &role);
        wait("the question", || (questions() > before).then_some(())).await;
        some_looks().await;
        if !still_open(&core, &role) {
            ok(&in_time(&mut open, "the letter on the word of the person").await);
            noted(&core, &role).await;
            open = waits(&core, &role, 60_000).await;
            letter(&core, &pair, &role);
        }
        let line = line_of(&core, &role).await;
        assert_eq!(
            line["signed_out"], why,
            "{method}: the word goes on: {line}"
        );
        some_looks().await;
        assert!(still_open(&core, &role), "{method}: the wait ended");
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");
        comes_after_a_sign_in((&core, &*vendor, &pair), &role, &mut open).await;
    }
}

/// Somebody signs in, and the letter that waited comes, once.
async fn comes_after_a_sign_in(scene: (&Core, &Vendor, &Pair), role: &Role, open: &mut Client) {
    let (core, vendor, pair) = scene;
    signs_in_anew(pair, "{ }");
    answers(vendor, None);
    later(core, 2 * MINUTE);
    comes_once(scene, role, open, "the sign-in").await;
}

/// The letter that waited comes, once: the next wait of the agent, open before adehq has noted that,
/// gets nothing.
async fn comes_once(
    (core, _, _): (&Core, &Vendor, &Pair),
    role: &Role,
    open: &mut Client,
    after: &str,
) {
    let answer = in_time(open, &format!("the letter after {after}")).await;
    let messages = ok(&answer)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{answer}");
    let _next = waits(core, role, 60_000).await;
    noted(core, role).await;
    some_looks().await;
    assert!(still_open(core, role), "the letter came twice");
}

/// From where adehq hears that the sign-in is over.
#[derive(Clone, Copy)]
enum Hears {
    /// A question about the limits.
    Limits,
    /// The person checks the account.
    Check,
}

/// The client names the plan and a letter comes. Within that minute adehq hears that nobody is signed in
/// any more: the word of the plan is over, and the next letter waits until somebody signs in.
async fn the_plan_is_over(hears: Hears) {
    for (method, why) in OVER {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let long_ago = now() - 20 * MINUTE;
        five_hour(&core, &pair.first, (60, now() + 300 * MINUTE), long_ago);
        later(&core, 2 * MINUTE);
        let mut open = waits(&core, &role, 20_000).await;
        letter(&core, &pair, &role);
        ok(&in_time(&mut open, "the letter on the plan").await);
        noted(&core, &role).await;

        answers(&vendor, Some(method));
        match hears {
            Hears::Limits => {
                let (service, id) = (core.service(), pair.first.id.clone());
                let read = move || service.read_limits_beside_session(&id).map(|_| ());
                let read = tokio::task::spawn_blocking(read).await.unwrap();
                assert!(read.is_ok(), "{method}: the scene");
            }
            Hears::Check => {
                let check = json!({"account_id": pair.first.id});
                ok(&owner.req("account.check_sign_in", check).await);
            }
        }
        let state = "SELECT json_extract(sign_in, '$.state') FROM accounts WHERE id = ?1";
        let state: String = (core.db())
            .query_row(state, [&pair.first.id], |row| row.get(0))
            .unwrap();
        assert_ne!(state, "signed_in", "{method}: the scene");

        let mut open = waits(&core, &role, 60_000).await;
        letter(&core, &pair, &role);
        some_looks().await;
        assert!(
            still_open(&core, &role),
            "{method}: a turn began on an older word"
        );
        assert_eq!(queued(&core, &role), 1, "{method}: the letter was taken");
        later(&core, 2 * MINUTE);
        let line = line_of(&core, &role).await;
        assert_eq!(line["signed_out"], why, "{method}: {line}");
        comes_after_a_sign_in((&core, &*vendor, &pair), &role, &mut open).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_waits_once_the_limits_say_that_nobody_is_signed_in() {
    if has_a_probe() {
        the_plan_is_over(Hears::Limits).await;
    } else {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_waits_once_the_check_says_that_nobody_is_signed_in() {
    the_plan_is_over(Hears::Check).await;
}
