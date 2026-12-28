//! The client has said that nobody is signed in there, or that the sign-in has expired. That is no
//! other payer, and no silence either: the tab says which of the two it is, and only a new sign-in
//! brings what waits (docs/contracts/accounts.md 1.7).
use super::{
    changed_payer::{later, some_looks},
    changed_wait::{at_rest, in_time, queued, still_open, waits},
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
        assert_eq!(queued(&core, &role), 0, "{method}: it came and still waits");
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

/// What the tab says once it names a payer.
async fn names_a_payer(core: &Core, role: &Role) -> Value {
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
/// signed in. The press was for the silence, so it lets nothing through. One at the new line does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_at_the_silence_does_not_answer_for_nobody() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let scene = (&core, &*vendor, &pair);
    let (mut open, silent) = without_a_sign_in(scene, &role, "silent").await;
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

    ok(&press(&core, &role, &nobody).await);
    let answer = in_time(&mut open, "the letter after the press").await;
    assert_eq!(ok(&answer)["state"], "met", "{answer}");
}
