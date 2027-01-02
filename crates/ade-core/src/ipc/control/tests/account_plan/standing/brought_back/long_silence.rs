//! A client that has not said for half an hour who is signed in: that waits for the person, once for
//! the account, and goes by itself (docs/contracts/accounts.md 1.7, waiting.md 2).
use super::{
    changed_payer::{asked_who, changed_row, later, shown_row, some_looks},
    changed_wait::{
        Parked, at_rest, at_rest_as, client_names, in_time, limit_is_handed_off, noted, queued,
        waits,
    },
    extra_charges::answers,
    lifted::{held, press, signs_in_anew, tab},
    signed_out::without_a_sign_in,
    *,
};
use crate::pty::tests_hook;

pub(super) const TOLD: &str = "changed_payer.silence_told";

/// A letter waits here, and the client has said nothing when it was asked for it.
async fn is_silent(core: &Core, vendor: &Vendor, pair: &Pair, role: &Role) {
    *vendor.method.lock().unwrap() = Some("silent");
    later(core, 2 * MINUTE);
    let before = asked_who(vendor);
    letter(core, pair, role);
    wait("the question", || {
        (asked_who(vendor) > before).then_some(())
    })
    .await;
    // The vendor has seen it before adehq knows that no answer came.
    wait("the silence", || {
        core.service().pty.silent_since(&pair.first.id)
    })
    .await;
    some_looks().await;
}

/// The row of this tab once it is there, or once it is gone.
pub(super) async fn row_that(core: &Core, role: &Role, there: bool) -> Value {
    let mut row = Value::Null;
    for _ in 0..40 {
        row = changed_row(core, role).await;
        if row.is_object() == there {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    row
}

/// Events: two agents on one account have a letter and a third one has none, and their client says
/// nothing for half an hour. The two wait for the person, who is told once. Then the client names the
/// plan: both letters go out and nobody waits any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn half_an_hour_of_silence_waits_for_the_person_until_the_client_answers() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let first = at_rest(&core, &mut owner, &pair).await;
    let second = at_rest_as(&core, &mut owner, &pair, "second").await;
    let idle = at_rest_as(&core, &mut owner, &pair, "idle").await;
    let mut opened = [
        waits(&core, &first, 60_000).await,
        waits(&core, &second, 60_000).await,
    ];
    is_silent(&core, &vendor, &pair, &first).await;
    letter(&core, &pair, &second);
    let service = core.service();
    service.pty.age_silence(29 * MINUTE, 0);
    some_looks().await;
    some_looks().await;
    for role in [&first, &second, &idle] {
        let row = changed_row(&core, role).await;
        assert_eq!(row, Value::Null, "a row before the half hour is over");
    }
    assert_eq!(traced(&core, TOLD), 0, "told before the half hour is over");

    service.pty.age_silence(MINUTE, 0);
    for role in [&first, &second] {
        let row = row_that(&core, role, true).await;
        assert_eq!(row["reason"], "payer_changed", "no row: {row}");
        assert_eq!(row["paid_elsewhere"], Value::Null, "nobody is named");
    }
    some_looks().await;
    some_looks().await;
    let row = changed_row(&core, &idle).await;
    assert_eq!(row, Value::Null, "nothing waits at this agent");
    assert_eq!(traced(&core, TOLD), 1, "told once for the account");

    *vendor.method.lock().unwrap() = None;
    later(&core, 2 * MINUTE);
    for open in &mut opened {
        let answer = open.read().await;
        assert_eq!(ok(&answer)["state"], "met", "{answer}");
    }
    for role in [&first, &second] {
        let row = row_that(&core, role, false).await;
        assert_eq!(row, Value::Null, "a row after the answer");
        noted(&core, role).await;
    }
    assert_eq!(traced(&core, TOLD), 1, "told again");
}

/// Event: the client names a key after the half hour. That is a change of the payer with a row of its
/// own, and the silence is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_that_is_named_takes_the_place_of_the_silence() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let _open = waits(&core, &role, 60_000).await;
    is_silent(&core, &vendor, &pair, &role).await;
    core.service().pty.age_silence(31 * MINUTE, 0);
    let silent = row_that(&core, &role, true).await;
    assert_eq!(silent["reason"], "payer_changed", "no row: {silent}");

    client_names(&vendor, &mut owner, &pair, "api_key").await;
    later(&core, 2 * MINUTE);
    let mut named = Value::Null;
    for _ in 0..40 {
        named = changed_row(&core, &role).await;
        if named["paid_elsewhere"].is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(named["paid_elsewhere"]["kind"], "key", "{named}");
    assert_ne!(named["id"], silent["id"], "the key is the silence");
    assert_eq!(queued(&core, &role), 1);
}

/// Event: the person lets the agent go on though the client is still silent. The letter comes, and
/// nothing waits for the person any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_press_ends_the_long_silence() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let mut open = waits(&core, &role, 60_000).await;
    is_silent(&core, &vendor, &pair, &role).await;
    core.service().pty.age_silence(31 * MINUTE, 0);
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["reason"], "payer_changed", "no row: {row}");
    let shown = held(&core, &role).await;
    assert_eq!(shown["id"], row["id"], "the tab and the row name one wait");

    ok(&press(&core, &role, &shown).await);
    let answer = open.read().await;
    assert_eq!(ok(&answer)["state"], "met", "{answer}");
    let row = row_that(&core, &role, false).await;
    assert_eq!(row, Value::Null, "a row after the press");
    assert_eq!(traced(&core, TOLD), 1, "told once");
}

/// Event: nothing waited for hours after a silence, or the computer slept. The next silence is another
/// one and has a half hour of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silence_after_a_long_pause_begins_anew() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let _open = waits(&core, &role, 60_000).await;
    is_silent(&core, &vendor, &pair, &role).await;
    core.service().pty.age_silence(60 * MINUTE, 20 * MINUTE);
    some_looks().await;
    let row = changed_row(&core, &role).await;
    assert_eq!(row, Value::Null, "nobody has asked for twenty minutes");
    let before = asked_who(&vendor);
    let first = core.service().pty.silent_since(&pair.first.id);
    later(&core, 2 * MINUTE);
    wait("the next question", || {
        (asked_who(&vendor) > before).then_some(())
    })
    .await;
    wait("the next silence", || {
        let next = core.service().pty.silent_since(&pair.first.id);
        next.filter(|_| next != first)
    })
    .await;
    some_looks().await;
    some_looks().await;
    let row = changed_row(&core, &role).await;
    assert_eq!(row, Value::Null, "the pause counted as silence");
    core.service().pty.age_silence(31 * MINUTE, 0);
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["reason"], "payer_changed", "no row: {row}");
}

/// Event: adehq is started again after the half hour. The session is over with it, so nothing waits for
/// the client there, and the letter is kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_ends_the_silence_and_keeps_the_letter() {
    let (mut core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let open = waits(&core, &role, 60_000).await;
    is_silent(&core, &vendor, &pair, &role).await;
    core.service().pty.age_silence(31 * MINUTE, 0);
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["reason"], "payer_changed", "no row: {row}");
    drop((open, owner));
    let told = traced(&core, TOLD);
    core.restart();
    some_looks().await;
    some_looks().await;
    // Its role is not to come back by itself, so the tab stays without a session.
    let over = tab(&core, &role).await;
    assert_eq!(over["state"], "lost", "the session after the restart");
    assert_eq!(over["letters_held"], Value::Null, "nothing asks there");
    let row = shown_row(&core, &role).await;
    assert_ne!(row["reason"], "payer_changed", "after the restart: {row}");
    assert_eq!(queued(&core, &role), 1, "the letter is kept");
    assert_eq!(traced(&core, TOLD), told, "told again");
}

/// The notices on the person's desktop in this language, from now on.
fn notices_in(core: &Core, language: &str) {
    let service = core.service();
    let paths = service.platform.paths.as_ref();
    let file = paths.dirs().state.join("ui-settings.json");
    crate::lan::records::save_json(paths, &file, &json!({"language": language})).unwrap();
    service.notifications.test_capture(&service);
}

/// The one notice after the half hour: its title, its text, and the tab that it opens.
async fn the_notice(core: &Core) -> (String, String, Option<String>) {
    let service = core.service();
    service.pty.age_silence(31 * MINUTE, 0);
    wait("the notice", || {
        let notices = service.notifications.test_desktop_notices();
        (!notices.is_empty()).then_some(())
    })
    .await;
    some_looks().await;
    some_looks().await;
    let notices = service.notifications.test_desktop_notices();
    assert_eq!(notices.len(), 1, "one notice for the account: {notices:?}");
    let one = &notices[0];
    (one.title.clone(), one.text.clone(), one.address.clone())
}

fn address_of(pair: &Pair, role: &Role) -> Option<String> {
    let terminal = role.terminal["id"].as_str().unwrap();
    let project = &pair.project;
    Some(format!(
        "?project={project}&tab=worktree&terminal={terminal}"
    ))
}

/// Event: one agent waits for the silent client. The notice names it and its project, and the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notice_of_a_silence_names_its_only_agent() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let _open = waits(&core, &role, 60_000).await;
    is_silent(&core, &vendor, &pair, &role).await;
    notices_in(&core, "ru");
    let (title, text, address) = the_notice(&core).await;
    assert_eq!(title, "dev, team", "the title for one agent");
    assert_eq!(
        text,
        "Claude Code полчаса не отвечает, кто вошёл в «first». Письма ждут, adehq спросит ещё. Можно продолжить и без ответа, во вкладке агента."
    );
    let opens = address_of(&pair, &role);
    assert_eq!(address, opens, "what the notice opens");
}

/// Event: three agents of one account have a letter that waits for the silent client, and one of them
/// stands at a limit without a date. Its row is the limit, so the notice of the silence counts two.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notice_of_a_silence_counts_no_agent_at_its_limit() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let mut limited = at_rest_as(&core, &mut owner, &pair, "limited").await;
    let first = at_rest(&core, &mut owner, &pair).await;
    let second = at_rest_as(&core, &mut owner, &pair, "second").await;
    let _open = waits(&core, &first, 60_000).await;
    is_silent(&core, &vendor, &pair, &first).await;
    letter(&core, &pair, &second);
    letter(&core, &pair, &limited);
    meets_its_limit(&core, &mut limited).await;
    limit_is_handed_off(&core, &limited);
    let row = row_that(&core, &limited, true).await;
    assert_eq!(row["reason"], "limit", "the scene: {row}");
    let line = held(&core, &limited).await;
    let id = line["id"].as_str().unwrap_or_default();
    assert!(id.starts_with("payer_unanswered:"), "the scene: {line}");

    notices_in(&core, "en");
    let (title, text, address) = the_notice(&core).await;
    assert_eq!(title, "Agents waiting: 2", "who is counted");
    assert_eq!(
        text,
        "Claude Code has not said for half an hour who is signed in to “first”. Letters are waiting, and adehq will ask again. You can also go on without an answer, in the agent's tab."
    );
    let waiting = [address_of(&pair, &first), address_of(&pair, &second)];
    assert!(
        waiting.contains(&address),
        "opens the tab of none that waits: {address:?}"
    );
    let row = changed_row(&core, &limited).await;
    assert_eq!(row["reason"], "limit", "the limit stays its row: {row}");
}

/// Events: an agent waits for the person because its client is silent, and then it meets a limit without a
/// date. Who is signed in is no decision that the person owes there, so the silence keeps no row until the
/// limit has one, unlike another payer that is known.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_silence_keeps_no_row_at_a_limit() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let mut role = at_rest(&core, &mut owner, &pair).await;
    let _open = waits(&core, &role, 60_000).await;
    is_silent(&core, &vendor, &pair, &role).await;
    core.service().pty.age_silence(31 * MINUTE, 0);
    let silence = row_that(&core, &role, true).await;
    assert_eq!(silence["reason"], "payer_changed", "the scene: {silence}");
    assert_eq!(silence["paid_elsewhere"], Value::Null, "{silence}");

    meets_its_limit(&core, &mut role).await;
    let row = row_that(&core, &role, false).await;
    assert_eq!(row, Value::Null, "the silence keeps a row at the limit");
    limit_is_handed_off(&core, &role);
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["reason"], "limit", "the limit is not the row: {row}");
}

/// Event: the person lets the agent go on in the moment between adehq's finding the long silence and its
/// telling of it. Nothing waits any more, so nobody is told and no row is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silence_that_is_over_in_the_same_moment_is_not_told() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let mut open = waits(&core, &role, 60_000).await;
    is_silent(&core, &vendor, &pair, &role).await;
    notices_in(&core, "en");
    let service = core.service();
    let gate = Parked(tests_hook::park_at(
        "before silence is told",
        &pair.first.id,
    ));
    service.pty.age_silence(31 * MINUTE, 0);
    let parks = gate.0.clone();
    let parked = tokio::task::spawn_blocking(move || parks.parks_within(BOUND)).await;
    assert!(parked.unwrap(), "adehq has found the silence");
    let shown = held(&core, &role).await;
    ok(&press(&core, &role, &shown).await);
    let answer = open.read().await;
    assert_eq!(ok(&answer)["state"], "met", "{answer}");
    drop(gate);
    some_looks().await;
    some_looks().await;
    let notices = service.notifications.test_desktop_notices();
    assert!(
        notices.is_empty(),
        "told of a wait that is over: {notices:?}"
    );
    assert_eq!(traced(&core, TOLD), 0, "marked as told");
    let row = changed_row(&core, &role).await;
    assert_eq!(row, Value::Null, "a row after the press");
}

/// Event: the client said nobody is signed in, or that the sign-in expired, and half an hour passes.
/// That is not silence: adehq sends one desktop notice per account with sign-out wording, never the
/// silence wording, and delivers the held letter once the person signs in again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signed_out_account_is_never_told_as_silent() {
    let cases = [
        (
            NOBODY,
            "nobody",
            "ru",
            "В «first» никто не вошёл. Письма для агента ждут полчаса. Войдите в аккаунт, и adehq их передаст.",
        ),
        (
            EXPIRED,
            "expired",
            "ru",
            "Вход в «first» истёк. Письма для агента ждут полчаса. Войдите в аккаунт, и adehq их передаст.",
        ),
        (
            NOBODY,
            "nobody",
            "en",
            "Nobody is signed in to “first”. Letters for the agent have waited for half an hour. Sign in, and adehq delivers them.",
        ),
        (
            EXPIRED,
            "expired",
            "en",
            "The sign-in to “first” has expired. Letters for the agent have waited for half an hour. Sign in, and adehq delivers them.",
        ),
    ];
    for (method, why, lang, expected) in cases {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let scene = (&core, &*vendor, &pair);
        let (mut open, line) = without_a_sign_in(scene, &role, method).await;
        assert_eq!(line["signed_out"], why, "{method} ({lang}): {line}");
        notices_in(&core, lang);
        let (title, text, address) = the_notice(&core).await;
        assert_eq!(title, "dev, team", "{method} ({lang}): title");
        assert_eq!(text, expected, "{method} ({lang}): text");
        assert!(
            !text.contains("не отвечает") && !text.contains("has not said"),
            "{method} ({lang}): silence words in {text}"
        );
        assert_eq!(address, address_of(&pair, &role), "{method} ({lang}): tab");
        assert_eq!(traced(&core, TOLD), 1, "{method} ({lang}): told once");
        assert_eq!(
            traced(&core, "notifications.silent_about_payer"),
            0,
            "{method} ({lang}): silence notice trace"
        );

        signs_in_anew(&pair, "{ }");
        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let answer = in_time(&mut open, "the letter after signing in again").await;
        assert_eq!(ok(&answer)["state"], "met", "{method} ({lang}): {answer}");
        noted(&core, &role).await;
        let row = row_that(&core, &role, false).await;
        assert_eq!(row, Value::Null, "{method} ({lang}): row after sign-in");
        assert_eq!(
            core.service().notifications.test_desktop_notices().len(),
            1,
            "{method} ({lang}): told once"
        );
    }

    let plural = [
        (
            NOBODY,
            "ru",
            "Агенты ждут: 2",
            "В «first» никто не вошёл. Письма для агентов ждут полчаса. Войдите в аккаунт, и adehq их передаст.",
        ),
        (
            EXPIRED,
            "en",
            "Agents waiting: 2",
            "The sign-in to “first” has expired. Letters for the agents have waited for half an hour. Sign in, and adehq delivers them.",
        ),
    ];
    for (method, lang, expected_title, expected_text) in plural {
        let (core, vendor, mut owner, pair) = fixture().await;
        let first = at_rest(&core, &mut owner, &pair).await;
        let second = at_rest_as(&core, &mut owner, &pair, "second").await;
        let scene = (&core, &*vendor, &pair);
        let (_open_first, _) = without_a_sign_in(scene, &first, method).await;
        let _open_second = waits(&core, &second, 60_000).await;
        letter(&core, &pair, &second);
        notices_in(&core, lang);
        let (title, text, address) = the_notice(&core).await;
        assert_eq!(title, expected_title, "{method} ({lang}): plural title");
        assert_eq!(text, expected_text, "{method} ({lang}): plural text");
        let waiting = [address_of(&pair, &first), address_of(&pair, &second)];
        assert!(
            waiting.contains(&address),
            "{method} ({lang}): opens waiting tab: {address:?}"
        );
        assert_eq!(traced(&core, TOLD), 1, "{method} ({lang}): told once");
        assert_eq!(
            traced(&core, "notifications.silent_about_payer"),
            0,
            "{method} ({lang}): silence notice trace"
        );
    }
}
