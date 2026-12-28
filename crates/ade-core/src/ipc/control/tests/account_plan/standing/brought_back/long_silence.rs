//! A client that has not said for half an hour who is signed in: that waits for the person, once for
//! the account, and goes by itself (docs/contracts/accounts.md 1.7, waiting.md 2).
use super::{
    changed_payer::{asked_who, changed_row, later, shown_row, some_looks},
    changed_wait::{at_rest, at_rest_as, client_names, queued, waits},
    lifted::{held, press, tab},
    *,
};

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
        assert_eq!(queued(&core, role), 0);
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
